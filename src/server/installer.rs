use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use reqwest::blocking::Client;
use serde_json::Value;
use sha1::{Digest as Sha1Digest, Sha1};

use crate::{
    core::{
        models::{Instance, LoaderKind},
        paths::AppPaths,
        process::hide_console_window,
    },
    runtime::java::resolve_or_install_java,
};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ServerLaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
}

pub fn ensure_server_runtime(
    paths: &AppPaths,
    instance: &Instance,
    server_dir: &Path,
    memory_mb: u32,
    progress: &mut dyn FnMut(String),
) -> Result<ServerLaunchSpec, String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Подготовка сервера"));crate::downloads::check()?;
    fs::create_dir_all(server_dir).map_err(|e| e.to_string())?;
    let mut launch_settings = instance.effective_launch_settings();
    launch_settings.max_memory_mb = memory_mb.max(1024);
    let java = resolve_or_install_java(paths, instance, &launch_settings, None, progress)?;
    let client = crate::network::build_client(
        "ImLauncher/0.2.0-beta.2 ",
        Duration::from_secs(15),
        Duration::from_secs(120),
    )?;

    match instance.loader {
        LoaderKind::Vanilla => {
            progress(crate::locale::tr("Готовим Vanilla server.jar…").into());
            ensure_vanilla_server(&client, server_dir, &instance.minecraft_version)?;
            Ok(java_jar_spec(java, server_dir, memory_mb, "server.jar"))
        }
        LoaderKind::Fabric => {
            let loader = resolve_fabric_loader(&client, instance)?;
            let installer = latest_fabric_installer(&client)?;
            let jar = server_dir.join("fabric-server-launch.jar");
            let url = format!(
                "https://meta.fabricmc.net/v2/versions/loader/{}/{}/{}/server/jar",
                instance.minecraft_version, loader, installer
            );
            progress(crate::locale::formatted("Скачиваем Fabric Server Launcher {loader}…", &[], &[("loader", format!("{}", loader))]));
            download_retry(&client, &[url], &jar, None)?;
            Ok(java_jar_spec(
                java,
                server_dir,
                memory_mb,
                "fabric-server-launch.jar",
            ))
        }
        LoaderKind::Quilt => {
            let loader = resolve_quilt_loader(&client, instance)?;
            let (installer_version, installer_url, installer_sha1) =
                latest_quilt_installer(&client)?;
            let installer = paths
                .cache
                .join("loaders")
                .join(format!("quilt-installer-{installer_version}.jar"));
            progress(crate::locale::formatted("Скачиваем Quilt installer {installer_version}…", &[], &[("installer_version", format!("{}", installer_version))]));
            download_retry(
                &client,
                &[installer_url],
                &installer,
                installer_sha1.as_deref(),
            )?;
            progress(crate::locale::formatted("Устанавливаем Quilt Loader {loader} для {}…", &[format!("{}", instance.minecraft_version)], &[("loader", format!("{}", loader))]));
            let mut command = Command::new(console_java(&java));
            command
                .current_dir(server_dir)
                .arg("-jar")
                .arg(&installer)
                .arg("install")
                .arg("server")
                .arg(&instance.minecraft_version)
                .arg(&loader)
                .arg("--download-server")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            hide_console_window(&mut command);
            let status = command
                .output()
                .map_err(|e| crate::locale::formatted("Не удалось запустить Quilt installer: {e}", &[], &[("e", format!("{}", e))]))?;
            if !status.status.success() {
                return Err(format!(
                    "Quilt installer: {}",
                    String::from_utf8_lossy(&status.stderr)
                ));
            }
            let launch_jar = if server_dir.join("quilt-server-launch.jar").is_file() {
                "quilt-server-launch.jar"
            } else if server_dir
                .join("server")
                .join("quilt-server-launch.jar")
                .is_file()
            {
                // Some installer versions create a server subdirectory.
                move_quilt_server_contents(&server_dir.join("server"), server_dir)?;
                "quilt-server-launch.jar"
            } else {
                return Err(
                    crate::locale::tr("Quilt installer завершился, но quilt-server-launch.jar не найден").into(),
                );
            };
            Ok(java_jar_spec(java, server_dir, memory_mb, launch_jar))
        }
        LoaderKind::Forge | LoaderKind::NeoForge => {
            let loader = instance
                .loader_version
                .as_deref()
                .ok_or_else(|| crate::locale::formatted("Не указана версия {}", &[format!("{}", instance.loader.label())], &[]))?;
            let (urls, filename) = installer_urls(instance, loader)?;
            let installer = paths.cache.join("loaders").join(filename);
            progress(crate::locale::formatted("Скачиваем {} installer…", &[format!("{}", instance.loader.label())], &[]));
            download_retry(&client, &urls, &installer, None)?;
            if instance.loader==LoaderKind::NeoForge {
                crate::runtime::launcher::prefetch_installer_libraries(&client,&installer,server_dir,progress)?;
            }
            progress(crate::locale::formatted("Устанавливаем {} server runtime…", &[format!("{}", instance.loader.label())], &[]));
            let mut command = Command::new(console_java(&java));
            command
                .current_dir(server_dir)
                .arg("-jar")
                .arg(&installer)
                .arg("--installServer")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            hide_console_window(&mut command);
            let output = command
                .output()
                .map_err(|e| crate::locale::formatted("Не удалось запустить installer: {e}", &[], &[("e", format!("{}", e))]))?;
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            fs::write(server_dir.join("loader-installer-last.log"), &combined)
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err(crate::locale::formatted("{} installer завершился с ошибкой. См. loader-installer-last.log", &[format!("{}", instance.loader.label())], &[]));
            }
            write_user_jvm_args(server_dir, memory_mb)?;
            if cfg!(windows) {
                if !server_dir.join("run.bat").is_file() {
                    return Err(crate::locale::tr("Installer не создал run.bat").into());
                }
                Ok(ServerLaunchSpec {
                    program: command_shell(),
                    args: vec![
                        "/D".into(),
                        "/S".into(),
                        "/C".into(),
                        "run.bat nogui".into(),
                    ],
                    working_dir: server_dir.to_path_buf(),
                })
            } else {
                if !server_dir.join("run.sh").is_file() {
                    return Err(crate::locale::tr("Installer не создал run.sh").into());
                }
                Ok(ServerLaunchSpec {
                    program: command_shell(),
                    args: vec!["run.sh".into(), "nogui".into()],
                    working_dir: server_dir.to_path_buf(),
                })
            }
        }
        LoaderKind::Unknown => Err(crate::locale::tr("Нельзя подготовить сервер для неизвестного loader").into()),
    }
}

fn java_jar_spec(java: PathBuf, server_dir: &Path, memory_mb: u32, jar: &str) -> ServerLaunchSpec {
    ServerLaunchSpec {
        program: console_java(&java),
        args: vec![
            format!("-Xms{}M", 1024u32.min(memory_mb.max(1024))),
            format!("-Xmx{}M", memory_mb.max(1024)),
            "-jar".into(),
            jar.into(),
            "nogui".into(),
        ],
        working_dir: server_dir.to_path_buf(),
    }
}

fn ensure_vanilla_server(client: &Client, dir: &Path, version: &str) -> Result<(), String> {
    let manifest: Value = get_json_retry(
        client,
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
    )?;
    let url = manifest
        .get("versions")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|v| v.get("id").and_then(Value::as_str) == Some(version))
        })
        .and_then(|v| v.get("url"))
        .and_then(Value::as_str)
        .ok_or_else(|| crate::locale::formatted("Minecraft {version} отсутствует в manifest Mojang", &[], &[("version", format!("{}", version))]))?;
    let meta: Value = get_json_retry(client, url)?;
    let server = meta
        .get("downloads")
        .and_then(|v| v.get("server"))
        .ok_or_else(|| crate::locale::formatted("Для Minecraft {version} нет dedicated server JAR", &[], &[("version", format!("{}", version))]))?;
    let server_url = server
        .get("url")
        .and_then(Value::as_str)
        .ok_or(crate::locale::tr("В metadata нет server URL"))?
        .to_string();
    let sha1 = server
        .get("sha1")
        .and_then(Value::as_str)
        .map(str::to_string);
    download_retry(
        client,
        &[server_url],
        &dir.join("server.jar"),
        sha1.as_deref(),
    )
}

fn resolve_fabric_loader(client: &Client, instance: &Instance) -> Result<String, String> {
    if let Some(v) = instance
        .loader_version
        .as_deref()
        .filter(|v| !v.trim().is_empty() && *v != "auto")
    {
        return Ok(normalize_loader(v, &instance.minecraft_version));
    }
    let url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{}",
        instance.minecraft_version
    );
    let json: Value = get_json_retry(client, &url)?;
    json.as_array()
        .and_then(|a| {
            a.iter().find(|v| {
                v.get("loader")
                    .and_then(|l| l.get("stable"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
            })
        })
        .and_then(|v| v.get("loader"))
        .and_then(|l| l.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            crate::locale::formatted("Не найдена совместимая версия Fabric Loader для {}", &[format!("{}", instance.minecraft_version)], &[])
        })
}

fn latest_fabric_installer(client: &Client) -> Result<String, String> {
    let json: Value = get_json_retry(client, "https://meta.fabricmc.net/v2/versions/installer")?;
    json.as_array()
        .and_then(|a| {
            a.iter()
                .find(|v| v.get("stable").and_then(Value::as_bool).unwrap_or(true))
        })
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| crate::locale::tr("Fabric Meta не вернул installer version").into())
}

fn resolve_quilt_loader(client: &Client, instance: &Instance) -> Result<String, String> {
    if let Some(v) = instance
        .loader_version
        .as_deref()
        .filter(|v| !v.trim().is_empty() && *v != "auto")
    {
        return Ok(normalize_loader(v, &instance.minecraft_version));
    }
    let url = format!(
        "https://meta.quiltmc.org/v3/versions/loader/{}",
        instance.minecraft_version
    );
    let json: Value = get_json_retry(client, &url)?;
    json.as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.get("loader"))
        .and_then(|l| l.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            json.as_array()
                .and_then(|a| a.first())
                .and_then(|v| v.get("version"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .ok_or_else(|| {
            crate::locale::formatted("Не найдена версия Quilt Loader для {}", &[format!("{}", instance.minecraft_version)], &[])
        })
}

fn latest_quilt_installer(client: &Client) -> Result<(String, String, Option<String>), String> {
    let json: Value = get_json_retry(client, "https://meta.quiltmc.org/v3/versions/installer")?;
    let first = json
        .as_array()
        .and_then(|a| a.first())
        .ok_or(crate::locale::tr("Quilt Meta не вернул installer"))?;
    let version = first
        .get("version")
        .and_then(Value::as_str)
        .ok_or("Quilt installer version missing")?
        .to_string();
    let url = first
        .get("url")
        .and_then(Value::as_str)
        .ok_or("Quilt installer URL missing")?
        .to_string();
    let sha1 = first
        .get("hashes")
        .and_then(|h| h.get("sha1"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((version, url, sha1))
}

fn installer_urls(instance: &Instance, raw_loader: &str) -> Result<(Vec<String>, String), String> {
    let loader = normalize_loader(raw_loader, &instance.minecraft_version);
    match instance.loader {
        LoaderKind::Forge => {
            let coordinate = format!("{}-{loader}", instance.minecraft_version);
            Ok((
                vec![
                    format!(
                        "https://maven.minecraftforge.net/net/minecraftforge/forge/{coordinate}/forge-{coordinate}-installer.jar"
                    ),
                    format!(
                        "https://files.minecraftforge.net/maven/net/minecraftforge/forge/{coordinate}/forge-{coordinate}-installer.jar"
                    ),
                ],
                format!("forge-{coordinate}-installer.jar"),
            ))
        }
        LoaderKind::NeoForge => Ok((
            vec![format!(
                "https://maven.neoforged.net/releases/net/neoforged/neoforge/{loader}/neoforge-{loader}-installer.jar"
            )],
            format!("neoforge-{loader}-installer.jar"),
        )),
        _ => Err("loader does not use installer".into()),
    }
}

fn normalize_loader(raw: &str, minecraft: &str) -> String {
    let mut value = raw.trim().to_string();
    for prefix in ["net.minecraftforge:forge:", "net.neoforged:neoforge:"] {
        if let Some(v) = value.strip_prefix(prefix) {
            value = v.to_string();
        }
    }
    for prefix in [
        format!("{minecraft}-forge-"),
        format!("{minecraft}-neoforge-"),
        format!("{minecraft}-"),
        "forge-".into(),
        "neoforge-".into(),
        "fabric-loader-".into(),
        "quilt-loader-".into(),
    ] {
        if let Some(v) = value.strip_prefix(&prefix) {
            value = v.to_string();
            break;
        }
    }
    value
}

fn move_quilt_server_contents(source: &Path, dest: &Path) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let target = dest.join(entry.file_name());
        if target.exists() {
            continue;
        }
        fs::rename(entry.path(), target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn command_shell() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("COMSPEC")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_file())
            .unwrap_or_else(|| {
                PathBuf::from(
                    std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()),
                )
                .join("System32/cmd.exe")
            })
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/bin/sh")
    }
}

pub fn write_user_jvm_args(dir: &Path, memory_mb: u32) -> Result<(), String> {
    let path = dir.join("user_jvm_args.txt");
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    let kept = existing
        .lines()
        .filter(|line| {
            !line.trim_start().starts_with("-Xms") && !line.trim_start().starts_with("-Xmx")
        })
        .collect::<Vec<_>>()
        .join("\n");
    crate::core::files::atomic_write(
        &path,
        format!(
            "-Xms{}M\n-Xmx{}M\n{}\n",
            1024u32.min(memory_mb.max(1024)),
            memory_mb.max(1024),
            kept
        )
        .as_bytes(),
    )
    .map_err(|e| e.to_string())
}

fn get_json_retry(_client:&Client,url:&str)->Result<Value,String>{
    let mut last=String::new();for attempt in 1..=4u64{
        crate::downloads::check()?;
        match crate::network::stream::json::<Value>(url,"ImLauncher",&[],None){Ok(value)=>return Ok(value),Err(e)=>{if crate::downloads::is_cancelled_error(&e){return Err(e)}last=e;}}
        if attempt<4{thread::sleep(Duration::from_millis(350*attempt));}
    }Err(crate::locale::formatted("Сеть: {last}", &[], &[("last", format!("{}", last))]))
}

fn download_retry(
    _client: &Client,
    urls: &[String],
    dest: &Path,
    expected_sha1: Option<&str>,
) -> Result<(), String> {
    let valid_archive = |path: &Path| {
        if !dest
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jar"))
        {
            return true;
        }
        File::open(path)
            .ok()
            .and_then(|f| zip::ZipArchive::new(f).ok())
            .is_some()
    };
    if dest.is_file()
        && valid_archive(dest)
        && urls.first().and_then(|url| crate::network::installer::version(url)).is_none_or(|version| crate::network::installer::verify(dest, &version).is_ok())
        && expected_sha1.is_none_or(|h| {
            sha1_file(dest)
                .ok()
                .is_some_and(|s| s.eq_ignore_ascii_case(h))
        })
    {
        return Ok(());
    }
    let recovered=if expected_sha1.is_none(){urls.first().and_then(|url|crate::network::official_installer_sha1(url))}else{None};
    let expected_sha1=expected_sha1.or(recovered.as_deref());
    let sources=urls.iter().flat_map(|url|crate::network::installer::sources(url,expected_sha1.is_some())).collect::<Vec<_>>();
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut last = String::new();
    for attempt in 1..=2 {
        for url in &sources {
            let part = dest.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
            let result = (|| -> Result<(), String> {
                crate::downloads::check()?;
                crate::network::stream::download_to_path(url,"ImLauncher",&part,1024*1024*1024,&mut|_,_|{})?;
                crate::downloads::check()?;
                if let Some(expected) = expected_sha1 {
                    if !sha1_file(&part)
                        .map_err(|e| e.to_string())?
                        .eq_ignore_ascii_case(expected)
                    {
                        return Err(crate::locale::tr("Контрольная сумма серверного файла не совпадает").into());
                    }
                }
                if let Some(version)=urls.first().and_then(|url|crate::network::installer::version(url)){crate::network::installer::verify(&part,&version)?;}
                if !valid_archive(&part) {
                    return Err(crate::locale::tr("Скачанный файл не является корректным JAR").into());
                }
                fs::rename(&part, dest).map_err(|e| e.to_string())?;
                crate::network::installer::record_success(url);
                Ok(())
            })();
            let _ = fs::remove_file(&part);
            match result {
                Ok(()) => return Ok(()),
                Err(e) => {if crate::downloads::is_cancelled_error(&e){return Err(e)}last = crate::locale::formatted("{url}, попытка {attempt}/2: {e}", &[], &[("url", format!("{}", url)), ("attempt", format!("{}", attempt)), ("e", format!("{}", e))]);},
            }
        }
    }
    Err(last)
}

fn sha1_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let got = file.read(&mut buf)?;
        if got == 0 {
            break;
        }
        hasher.update(&buf[..got]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn console_java(java: &Path) -> PathBuf {
    if cfg!(windows)
        && java
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("javaw.exe"))
    {
        let sibling = java.with_file_name("java.exe");
        if sibling.is_file() {
            return sibling;
        }
    }
    java.to_path_buf()
}
