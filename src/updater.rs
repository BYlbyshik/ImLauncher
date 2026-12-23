use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use slint::ComponentHandle;

use crate::{
    LauncherUpdateState, MainWindow,
    core::{config::AppConfig, paths::AppPaths},
};

const API: &str = "https://api.github.com/repos/BYlbyshik/ImLauncher/releases";
const REPOSITORY: &str = "https://github.com/BYlbyshik/ImLauncher";
const USER_AGENT: &str = concat!("ImLauncher/", env!("CARGO_PKG_VERSION"));
const DOWNLOAD_LIMIT: u64 = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    browser_download_url: String,
    digest: Option<String>,
}

struct Candidate {
    version: Version,
    asset: Asset,
    sha256: [u8; 32],
}

fn select_release(releases: Vec<Release>, current: &Version) -> Option<Candidate> {
    releases
        .into_iter()
        .filter_map(|release| {
            if release.draft || (current.pre.is_empty() && release.prerelease) {
                return None;
            }
            let version = Version::parse(release.tag_name.trim_start_matches('v')).ok()?;
            if version <= *current || (current.pre.is_empty() && !version.pre.is_empty()) {
                return None;
            }
            let name = format!("ImLauncher-{version}-Windows-x64.zip");
            let expected_url =
                format!("{REPOSITORY}/releases/download/{}/{name}", release.tag_name);
            let asset = release.assets.into_iter().find(|asset| {
                asset.name == name
                    && asset.state == "uploaded"
                    && asset.browser_download_url == expected_url
                    && (1..=DOWNLOAD_LIMIT).contains(&asset.size)
            })?;
            let mut sha256 = [0; 32];
            hex::decode_to_slice(
                asset.digest.as_deref()?.strip_prefix("sha256:")?,
                &mut sha256,
            )
            .ok()?;
            Some(Candidate {
                version,
                asset,
                sha256,
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

fn client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .user_agent(USER_AGENT)
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let allowed = matches!(
                attempt.url().host_str(),
                Some(
                    "github.com"
                        | "release-assets.githubusercontent.com"
                        | "objects.githubusercontent.com"
                )
            );
            if allowed && attempt.url().scheme() == "https" && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.error("Unexpected GitHub release redirect")
            }
        }))
        .build()
}

fn find_update(client: &Client) -> Result<Option<Candidate>, Box<dyn std::error::Error>> {
    let mut body = Vec::new();
    client
        .get(API)
        .query(&[("per_page", "30")])
        .header("Accept", "application/vnd.github+json")
        .send()?
        .error_for_status()?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut body)?;
    if body.len() > 4 * 1024 * 1024 {
        return Err("GitHub release list is too large".into());
    }
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    Ok(select_release(serde_json::from_slice(&body)?, &current))
}

struct PreparedUpdate {
    version: String,
    executable: tempfile::NamedTempFile,
}

fn download_update(
    client: &Client,
    candidate: Candidate,
    progress: impl Fn(i32),
) -> Result<PreparedUpdate, Box<dyn std::error::Error>> {
    let asset = candidate.asset;
    let mut response = client
        .get(&asset.browser_download_url)
        .send()?
        .error_for_status()?;
    let mut archive = tempfile::tempfile()?;
    let mut downloaded = 0u64;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut last_percent = 0;
    loop {
        crate::downloads::check()?;
        let count = response.read(&mut buf)?;
        if count == 0 {
            break;
        }
        downloaded += count as u64;
        if downloaded > asset.size {
            return Err("GitHub asset exceeds its declared size".into());
        }
        digest.update(&buf[..count]);
        archive.write_all(&buf[..count])?;
        let percent = (downloaded * 100 / asset.size) as i32;
        if percent != last_percent {
            progress(percent);
            last_percent = percent;
        }
    }
    let actual: [u8; 32] = digest.finalize().into();
    if downloaded != asset.size || actual != candidate.sha256 {
        return Err("GitHub asset size or SHA-256 mismatch".into());
    }
    Ok(PreparedUpdate {
        version: candidate.version.to_string(),
        executable: extract_executable(archive)?,
    })
}

fn extract_executable(
    mut archive: impl Read + Seek,
) -> Result<tempfile::NamedTempFile, Box<dyn std::error::Error>> {
    archive.rewind()?;
    let mut archive = zip::ZipArchive::new(archive)?;
    let mut executable = tempfile::NamedTempFile::new()?;
    {
        let mut entry = archive.by_name("ImLauncher.exe")?;
        if entry.is_dir() || entry.is_symlink() || !(1..=DOWNLOAD_LIMIT).contains(&entry.size()) {
            return Err("Invalid ImLauncher.exe in release ZIP".into());
        }
        let declared = entry.size();
        let copied = io::copy(
            &mut entry.by_ref().take(DOWNLOAD_LIMIT + 1),
            &mut executable,
        )?;
        if copied != declared || copied > DOWNLOAD_LIMIT {
            return Err("Invalid executable size in release ZIP".into());
        }
    }
    executable.as_file().sync_all()?;
    validate_executable(executable.path())?;
    crate::downloads::check()?;
    Ok(executable)
}

fn validate_executable(path: &Path) -> io::Result<()> {
    use std::io::SeekFrom;
    let mut file = File::open(path)?;
    let mut header = [0u8; 64];
    file.read_exact(&mut header)?;
    let offset = u32::from_le_bytes(header[60..64].try_into().unwrap());
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut signature = [0u8; 6];
    file.read_exact(&mut signature)?;
    if &header[..2] != b"MZ" || signature != *b"PE\0\0\x64\x86" {
        return Err(io::Error::other("Update is not a Windows x64 executable"));
    }
    Ok(())
}

pub fn register(
    ui: &MainWindow,
    paths: AppPaths,
    config: Arc<Mutex<AppConfig>>,
    game_running: Arc<AtomicBool>,
    server: Arc<Mutex<Option<crate::server::manager::ManagedServer>>>,
) {
    ui.set_launcher_version(env!("CARGO_PKG_VERSION").into());
    ui.set_update_supported(cfg!(all(windows, target_arch = "x86_64")));
    ui.set_auto_updates(config.lock().unwrap().auto_updates);
    ui.on_copy_support_address(|| {
        let _ = arboard::Clipboard::new().and_then(|mut clipboard| {
            clipboard.set_text("bc1qm43lfll2fm088jhnnaa37p48zxxc5dvuakzteu")
        });
    });
    let config_for_toggle = config.clone();
    let weak = ui.as_weak();
    ui.on_set_auto_updates(move |enabled| {
        let mut config = config_for_toggle.lock().unwrap();
        let previous = config.auto_updates;
        config.auto_updates = enabled;
        if let Err(error) = config.save(&paths) {
            config.auto_updates = previous;
            if let Some(ui) = weak.upgrade() {
                ui.set_auto_updates(previous);
                ui.set_update_error(error.to_string().into());
                ui.set_update_state(LauncherUpdateState::Failed);
            }
        }
    });

    let prepared = Arc::new(Mutex::new(None::<PreparedUpdate>));
    let download_slot = prepared.clone();
    let weak = ui.as_weak();
    ui.on_check_launcher_update(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_update_supported()
            || matches!(
                ui.get_update_state(),
                LauncherUpdateState::Checking
                    | LauncherUpdateState::Downloading
                    | LauncherUpdateState::Ready
                    | LauncherUpdateState::Restarting
                    | LauncherUpdateState::Occupied
                    | LauncherUpdateState::Retry
            )
        {
            return;
        }
        ui.set_update_state(LauncherUpdateState::Checking);
        ui.set_update_error("".into());
        let download_slot = download_slot.clone();
        let target = weak.clone();
        thread::spawn(move || {
            let result = (|| {
                let client = client()?;
                let Some(candidate) = find_update(&client)? else {
                    return Ok(None);
                };
                let version = candidate.version.to_string();
                let weak = target.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_update_version(version.into());
                        ui.set_launcher_update_progress(0);
                        ui.set_update_state(LauncherUpdateState::Downloading);
                    }
                });
                let _download = crate::downloads::Scope::new("ImLauncher · GitHub");
                download_update(&client, candidate, |percent| {
                    let weak = target.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_launcher_update_progress(percent);
                        }
                    });
                })
                .map(Some)
            })();
            let result = result.map_err(|error: Box<dyn std::error::Error>| error.to_string());
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = target.upgrade() else { return };
                match result {
                    Ok(Some(update)) => {
                        ui.set_update_version(update.version.clone().into());
                        *download_slot.lock().unwrap() = Some(update);
                        ui.set_update_state(LauncherUpdateState::Ready);
                    }
                    Ok(None) => ui.set_update_state(LauncherUpdateState::Current),
                    Err(error) => {
                        ui.set_update_error(error.into());
                        ui.set_update_state(LauncherUpdateState::Failed);
                    }
                }
            });
        });
    });

    let weak = ui.as_weak();
    ui.on_apply_launcher_update(move || {
        let Some(ui) = weak.upgrade() else { return };
        if game_running.load(Ordering::SeqCst)
            || ui.get_launch_busy()
            || ui.get_download_active()
            || ui.get_project_install_busy()
            || !ui.get_content_operation_project().is_empty()
            || ui.get_update_busy()
            || ui.get_loader_update_busy()
            || ui.get_import_busy()
            || ui.get_exchange_busy()
            || ui.get_world_operation_busy()
            || ui.get_world_share_busy()
            || ui.get_delete_operation_busy()
            || ui.get_imcraft_busy()
            || ui.get_normal_busy()
            || ui.get_multi_busy()
            || ui.get_server_busy()
            || server
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|server| server.is_running())
        {
            ui.set_update_state(LauncherUpdateState::Occupied);
            return;
        }
        let update = prepared.lock().unwrap();
        let Some(update) = update.as_ref() else {
            return;
        };
        match start_helper(update.executable.path()) {
            Ok(()) => {
                ui.set_update_state(LauncherUpdateState::Restarting);
                let _ = slint::quit_event_loop();
            }
            Err(error) => {
                ui.set_update_error(error.to_string().into());
                ui.set_update_state(LauncherUpdateState::Retry);
            }
        }
    });

    if std::env::args_os().any(|arg| arg == "--launcher-update-failed") {
        ui.set_update_state(LauncherUpdateState::Rollback);
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_secs(4), move || {
        if let Some(ui) = weak.upgrade() {
            if ui.get_auto_updates() && ui.get_update_state() == LauncherUpdateState::Idle {
                ui.invoke_check_launcher_update();
            }
        }
    });
}

#[cfg(windows)]
fn update_paths(target: &Path, id: uuid::Uuid) -> io::Result<(PathBuf, PathBuf)> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("Launcher location is unknown"))?;
    Ok((
        parent.join(format!(".imlauncher-staged-{id}.exe")),
        parent.join(format!(".imlauncher-helper-{id}.exe")),
    ))
}

#[cfg(windows)]
fn start_helper(download: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    let target = std::env::current_exe()?;
    let id = uuid::Uuid::new_v4();
    let (staged, helper) = update_paths(&target, id)?;
    let result = (|| {
        fs::copy(download, &staged)?;
        fs::copy(&target, &helper)?;
        std::process::Command::new(&helper)
            .arg("--apply-launcher-update")
            .arg(&target)
            .arg(id.to_string())
            .arg(std::process::id().to_string())
            .creation_flags(0x08000000)
            .spawn()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
        let _ = fs::remove_file(helper);
    }
    result
}

#[cfg(not(windows))]
fn start_helper(_: &Path) -> io::Result<()> {
    Err(io::Error::other("Self-update is supported on Windows only"))
}

pub fn handle_helper() -> Result<bool, Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        let args = std::env::args_os().skip(1).collect::<Vec<_>>();
        if args.len() == 2
            && (args[0] == "--cleanup-launcher-update" || args[0] == "--launcher-update-failed")
        {
            let id = uuid::Uuid::parse_str(&args[1].to_string_lossy())?;
            let (_, helper) = update_paths(&std::env::current_exe()?, id)?;
            thread::spawn(move || {
                for _ in 0..50 {
                    match fs::remove_file(&helper) {
                        Ok(()) => break,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                        Err(_) => thread::sleep(Duration::from_millis(100)),
                    }
                }
            });
            return Ok(false);
        }
        if args.len() == 4 && args[0] == "--apply-launcher-update" {
            let target = PathBuf::from(&args[1]);
            let id = uuid::Uuid::parse_str(&args[2].to_string_lossy())?;
            let pid = args[3].to_string_lossy().parse::<u32>()?;
            let (staged, helper) = update_paths(&target, id)?;
            if !target.is_absolute() || std::env::current_exe()? != helper || target == staged {
                return Err("Invalid update helper location".into());
            }
            wait_for_exit(pid)?;
            let previous = target.with_extension("exe.previous");
            let result = (|| -> io::Result<()> {
                validate_executable(&staged)?;
                let mut saved = tempfile::NamedTempFile::new_in(previous.parent().unwrap())?;
                io::copy(&mut File::open(&target)?, &mut saved)?;
                saved.as_file().sync_all()?;
                saved.persist(&previous)?;
                fs::rename(&staged, &target)?;
                if let Err(error) = std::process::Command::new(&target)
                    .arg("--cleanup-launcher-update")
                    .arg(id.to_string())
                    .spawn()
                {
                    fs::rename(&previous, &target)?;
                    return Err(error);
                }
                Ok(())
            })();
            if result.is_err() {
                let _ = fs::remove_file(&staged);
                std::process::Command::new(&target)
                    .arg("--launcher-update-failed")
                    .arg(id.to_string())
                    .spawn()?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(windows)]
fn wait_for_exit(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject},
    };
    let process = unsafe { OpenProcess(0x00100000, 0, pid) }; // SYNCHRONIZE
    if process.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(())
        } else {
            Err(error)
        };
    }
    let result = unsafe { WaitForSingleObject(process, 30_000) };
    unsafe { CloseHandle(process) };
    if result == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(io::Error::other("Launcher did not exit before update"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;

    fn release(version: &str, prerelease: bool) -> Release {
        let name = format!("ImLauncher-{version}-Windows-x64.zip");
        let tag_name = format!("v{version}");
        Release {
            draft: false,
            prerelease,
            assets: vec![Asset {
                browser_download_url: format!("{REPOSITORY}/releases/download/{tag_name}/{name}"),
                name,
                state: "uploaded".to_owned(),
                size: 1024,
                digest: Some(format!("sha256:{}", "ab".repeat(32))),
            }],
            tag_name,
        }
    }

    #[test]
    fn stable_installs_skip_betas_and_unverifiable_assets() {
        let mut bad = release("1.2.0", false);
        bad.assets[0].digest = None;
        let releases = vec![bad, release("1.1.0-beta.30", true), release("1.0.1", false)];
        let stable = Version::parse("1.0.0").unwrap();
        assert_eq!(
            select_release(releases, &stable)
                .unwrap()
                .version
                .to_string(),
            "1.0.1"
        );
    }

    #[test]
    fn beta_installs_use_semantic_version_order_and_skip_drafts() {
        let mut draft = release("1.0.0", false);
        draft.draft = true;
        let releases = vec![
            release("1.0.0-beta.9", true),
            draft,
            release("1.0.0-beta.11", true),
        ];
        let current = Version::parse("1.0.0-beta.8").unwrap();
        assert_eq!(
            select_release(releases, &current)
                .unwrap()
                .version
                .to_string(),
            "1.0.0-beta.11"
        );
    }

    #[test]
    fn extracts_the_root_executable_and_rejects_an_invalid_file() {
        let mut binary = vec![0; 70];
        binary[0..2].copy_from_slice(b"MZ");
        binary[60] = 64;
        binary[64..70].copy_from_slice(&[b'P', b'E', 0, 0, 0x64, 0x86]);
        for (name, bytes, valid) in [
            ("ImLauncher.exe", binary.as_slice(), true),
            ("nested/ImLauncher.exe", binary.as_slice(), false),
            ("ImLauncher.exe", b"invalid".as_slice(), false),
        ] {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
            let result = extract_executable(writer.finish().unwrap());
            assert_eq!(result.is_ok(), valid);
            if let Ok(executable) = result {
                assert_eq!(fs::read(executable.path()).unwrap(), bytes);
            }
        }
    }
}
