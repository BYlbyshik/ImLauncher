use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::core::{
    config::{load_instances, save_instance},
    models::{Instance, InstanceSource, LaunchSettings, LoaderKind},
    paths::AppPaths,
};

use super::sanitize_pack_path;

const MAX_JSON: usize = 16 * 1024 * 1024;
const MAX_FILE_SIZE: u64 = 1024 * 1024 * 1024;
const MAX_PACK_SIZE: u64 = 16 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackFile {
    pub relative_path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackManifest {
    pub protocol: u32,
    pub pack_id: String,
    #[serde(default)] pub source_id: String,
    pub name: String,
    pub minecraft: String,
    pub loader: String,
    pub loader_version: Option<String>,
    pub files: Vec<PackFile>,
}

#[derive(Debug, Clone)]
pub struct SharedPack {
    pub root: PathBuf,
    pub manifest: PackManifest,
}

pub type SharedPackState = Arc<Mutex<Option<SharedPack>>>;

/// Called from the game preparation worker, after queued content is installed.
/// Publishing a live session must use that game's pack, including when Play was
/// clicked directly in the library. Browsing the UI never needs to hash a pack.
pub fn prepare_session_pack(instance:&Instance,state:&SharedPackState,publish:bool)->io::Result<bool>{
    if !publish{return Ok(false)}
    let pack=build_shared_pack(instance)?;
    *state.lock().map_err(|_|io::Error::other(crate::locale::tr("Состояние передачи сборки недоступно")))?=Some(pack);
    Ok(true)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Manifest,
    File { path: String, sha256: String },
}

#[derive(Debug, Serialize, Deserialize)]
struct FileHeader {
    ok: bool,
    size: u64,
    error: String,
}

pub fn build_shared_pack(instance: &Instance) -> io::Result<SharedPack> {
    let mut files = Vec::new();
    let mut total = 0u64;
    for folder in ["mods", "config", "defaultconfigs", "resourcepacks", "shaderpacks", "kubejs", "scripts"] {
        let base = instance.game_dir.join(folder);
        if !base.is_dir() { continue; }
        for entry in WalkDir::new(&base).follow_links(false).follow_root_links(false) {
            let entry = entry.map_err(io::Error::other)?;
            if !entry.file_type().is_file() || entry.file_type().is_symlink() { continue; }
            let meta = entry.metadata().map_err(io::Error::other)?;
            if meta.len() > MAX_FILE_SIZE { return Err(io::Error::new(io::ErrorKind::InvalidData, crate::locale::formatted("Файл слишком велик для передачи: {}", &[format!("{}", entry.path().display())], &[]))); }
            let rel = entry.path().strip_prefix(&instance.game_dir).map_err(io::Error::other)?;
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !crate::pack_link::valid_path(&rel) { continue; }
            // Apply the same privacy policy as .impack, hashing the exact settings
            // bytes inspected so a concurrent save cannot publish private data.
            let sha256 = if matches!(folder, "config" | "defaultconfigs" | "kubejs" | "scripts") {
                if meta.len() > 8 * 1024 * 1024 { continue; }
                let bytes = fs::read(entry.path())?;
                if bytes.len() as u64 != meta.len() || crate::pack_link::private_text(&bytes) { continue; }
                hex::encode(Sha256::digest(&bytes))
            } else {
                sha256_file(entry.path())?
            };
            total = total.saturating_add(meta.len());
            if total > MAX_PACK_SIZE || files.len() >= MAX_FILES {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "pack exceeds ImLink safety limits"));
            }
            files.push(PackFile { relative_path: rel, size: meta.len(), sha256 });
        }
    }
    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    let mut manifest_hasher = Sha256::new();
    manifest_hasher.update(instance.minecraft_version.as_bytes());
    manifest_hasher.update(instance.loader.label().as_bytes());
    if let Some(v) = instance.loader_version.as_deref() { manifest_hasher.update(v.as_bytes()); }
    for f in &files {
        manifest_hasher.update(f.relative_path.as_bytes());
        manifest_hasher.update(f.sha256.as_bytes());
    }
    let pack_id = hex::encode(manifest_hasher.finalize());
    Ok(SharedPack {
        root: instance.game_dir.clone(),
        manifest: PackManifest {
            protocol: 1,
            pack_id,
            source_id: instance.id.to_string(),
            name: instance.name.clone(),
            minecraft: instance.minecraft_version.clone(),
            loader: instance.loader.label().to_string(),
            loader_version: instance.loader_version.clone(),
            files,
        },
    })
}

pub fn start_sync_server(port: u16, state: SharedPackState, enabled: Arc<AtomicBool>, sharing_allowed: Arc<AtomicBool>, trusted: Option<super::social::SocialState>) -> io::Result<(u16, thread::JoinHandle<()>)> {
    let listener = crate::network::bind_lan_listener(port)?;
    let bound_port = listener.local_addr()?.port();
    // One TCP connection per file. A blocking accept avoids a polling delay
    // between files. Always check enabled after waking up.
    Ok((bound_port, thread::spawn(move || loop {
        match listener.accept() {
            Ok((stream, from)) => {
                if !enabled.load(Ordering::Relaxed) || !is_private_or_local(from.ip()) || !sharing_allowed.load(Ordering::Relaxed) || trusted.as_ref().is_some_and(|s|!s.can_share_with(from.ip())) { continue; }
                let state = Arc::clone(&state);
                thread::spawn(move || { let _ = handle_client(stream, state); });
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    })))
}

fn handle_client(mut stream: TcpStream, state: SharedPackState) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let req: Request = read_json_frame(&mut stream)?;
    let pack = state.lock().expect("imlink share lock").clone();
    match (req, pack) {
        (Request::Manifest, Some(pack)) => write_json_frame(&mut stream, &pack.manifest),
        (Request::Manifest, None) => write_json_frame(&mut stream, &PackManifest {
            protocol: 1, pack_id: String::new(), source_id: String::new(), name: String::new(), minecraft: String::new(),
            loader: String::new(), loader_version: None, files: Vec::new(),
        }),
        (Request::File { path, sha256 }, Some(pack)) => {
            let Some(safe) = sanitize_pack_path(&path) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "unsafe path".into() });
            };
            let Some(expected) = pack.manifest.files.iter().find(|f| f.relative_path == safe && f.sha256.eq_ignore_ascii_case(&sha256)) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "file not in manifest".into() });
            };
            if expected.size > MAX_FILE_SIZE {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "file too large".into() });
            }
            let path = pack.root.join(&safe);
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == expected.size) {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "file changed".into() });
            }
            let Ok(file) = File::open(&path) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "file unavailable".into() });
            };
            if !sha256_file(&path).is_ok_and(|h| h.eq_ignore_ascii_case(&expected.sha256)) {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "hash changed".into() });
            }
            write_json_frame(&mut stream, &FileHeader { ok: true, size: expected.size, error: String::new() })?;
            io::copy(&mut file.take(expected.size), &mut stream)?;
            Ok(())
        }
        (Request::File { .. }, None) => write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "no shared pack".into() }),
    }
}

pub fn fetch_manifest(ip: IpAddr, port: u16) -> io::Result<PackManifest> {
    let mut stream = connect(ip, port)?;
    write_json_frame(&mut stream, &Request::Manifest)?;
    let mut manifest: PackManifest = read_json_frame(&mut stream).map_err(|error| {
        if matches!(error.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset) {
            io::Error::new(error.kind(), crate::locale::tr("Соединение прервалось. Проверь VPN и обнови ImLauncher на обоих компьютерах."))
        } else { error }
    })?;
    validate_manifest(&manifest)?;
    // Older senders included personal paths. Ignore those without dropping
    // the rest of the session or replacing the recipient's own configuration.
    manifest.files.retain(|file| crate::pack_link::valid_path(&file.relative_path));
    Ok(manifest)
}

pub fn synchronize_pack(
    paths: &AppPaths,
    ip: IpAddr,
    port: u16,
    manifest: &PackManifest,
    mut progress: impl FnMut(String, i32),
) -> io::Result<Instance> {
    validate_manifest(manifest)?;
    let identity = if manifest.source_id.is_empty() { &manifest.pack_id } else { &manifest.source_id };
    let source_tag = format!("ImLink:{identity}");
    let existing = load_instances(paths).unwrap_or_default().into_iter().find(|i| {
        matches!(&i.source, InstanceSource::Imported { launcher, .. } if launcher == &source_tag || launcher == &format!("ImLink:{}", manifest.pack_id))
    });
    let mut instance = if let Some(instance) = existing {
        instance
    } else {
        let id = uuid::Uuid::new_v4();
        let game_dir = paths.instances.join(id.to_string()).join("game");
        for dir in ["mods", "config", "defaultconfigs", "resourcepacks", "shaderpacks", "saves"] {
            fs::create_dir_all(game_dir.join(dir))?;
        }
        Instance {
            id,
            name: format!("{} · ImLink", manifest.name),
            minecraft_version: manifest.minecraft.clone(),
            loader: LoaderKind::from_text(&manifest.loader),
            loader_version: manifest.loader_version.clone(),
            game_dir,
            icon_path: None,
            java_path: None,
            memory_mb: 4096,
            launch: LaunchSettings { max_memory_mb: 4096, ..Default::default() },
            source: InstanceSource::Imported { launcher: source_tag.clone(), original_path: PathBuf::from("ImLink") },
            mods: Vec::new(),
        }
    };

    let root = instance.game_dir.clone();
    fs::create_dir_all(&root)?;
    let prior = fs::read(root.join(".imlauncher/sync-manifest.json")).ok().and_then(|b|serde_json::from_slice::<PackManifest>(&b).ok());
    if prior.as_ref().is_some_and(|old|old.pack_id==manifest.pack_id)
        && instance.minecraft_version==manifest.minecraft && instance.loader_version==manifest.loader_version
        && instance.loader==LoaderKind::from_text(&manifest.loader)
    {
        let canonical=fs::canonicalize(&root)?;
        let mut current=true;
        for file in &manifest.files {
            let target=safe_destination(&root,&canonical,&file.relative_path)?;
            if !target.is_file() || fs::metadata(&target)?.len()!=file.size || !sha256_file(&target)?.eq_ignore_ascii_case(&file.sha256) {current=false;break;}
        }
        if current {
            instance.mods=crate::content::scanner::scan_mod_directory(&root.join("mods"))?;
            save_instance(paths,&instance)?;
            progress(crate::locale::tr("Сборка уже актуальна: повторная загрузка и backup не нужны").into(),100);
            return Ok(instance);
        }
    }
    let stage = root.with_file_name(format!(".sync-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&stage)?;
    let stage_canon = fs::canonicalize(&stage)?;
    const AREAS: &[&str] = &["mods", "config", "defaultconfigs", "resourcepacks", "shaderpacks", "kubejs", "scripts"];
    let result = (|| -> io::Result<()> {
        for area in AREAS {
            fs::create_dir_all(stage.join(area))?;
            if root.join(area).is_dir() {
                for entry in WalkDir::new(root.join(area)).follow_links(false) {
                    let entry = entry.map_err(io::Error::other)?;
                    if entry.file_type().is_symlink() { return Err(io::Error::new(io::ErrorKind::PermissionDenied,crate::locale::tr("Ссылка в области синхронизации"))); }
                    let target = stage.join(entry.path().strip_prefix(&root).map_err(io::Error::other)?);
                    if entry.file_type().is_dir() { fs::create_dir_all(&target)?; }
                    else { fs::copy(entry.path(), target)?; }
                }
            }
        }
        let new_paths: std::collections::HashSet<_> = manifest.files.iter().map(|f| f.relative_path.as_str()).collect();
        if let Some(previous) = &prior {
            for old in &previous.files {
                if !new_paths.contains(old.relative_path.as_str()) && crate::pack_link::valid_path(&old.relative_path) {
                    let target = safe_destination(&stage, &stage_canon, &old.relative_path)?;
                    if target.is_file() && sha256_file(&target)?.eq_ignore_ascii_case(&old.sha256) {
                        if matches!(old.relative_path.split('/').next(), Some("config" | "defaultconfigs" | "scripts" | "kubejs"))
                            && (old.size > 8 * 1024 * 1024 || crate::pack_link::private_text(&fs::read(&target)?)) {
                            continue;
                        }
                        fs::remove_file(target)?;
                    }
                }
            }
        }
        let total_files = manifest.files.len().max(1);
        for (index, file) in manifest.files.iter().enumerate() {
            let target = safe_destination(&stage, &stage_canon, &file.relative_path)?;
            let current = target.is_file() && fs::metadata(&target)?.len() == file.size && sha256_file(&target)?.eq_ignore_ascii_case(&file.sha256);
            if !current {
                progress(crate::locale::formatted("Получаем {}", &[format!("{}", file.relative_path)], &[]), (index * 90 / total_files) as i32);
                for attempt in 0..3 {
                    match download_file(paths, ip, port, file, &target) {
                        Ok(()) => break,
                        Err(e) if attempt == 2 || e.kind() == io::ErrorKind::PermissionDenied => return Err(e),
                        Err(_) => thread::sleep(Duration::from_millis(200 * (attempt + 1))),
                    }
                }
            }
        }
        Ok(())
    })();
    if let Err(e) = result { let _ = fs::remove_dir_all(&stage); return Err(e); }
    // Keep the previous managed state as a recoverable backup. Saves and
    // screenshots are outside these swaps and are never moved or overwritten.
    let backup = root.join(".imlauncher/sync-backups").join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&backup)?;
    let mut swapped = Vec::new();
    let commit = (|| -> io::Result<()> {
        for area in AREAS {
            if root.join(area).exists() { fs::rename(root.join(area), backup.join(area))?; }
            if let Err(e) = fs::rename(stage.join(area), root.join(area)) {
                if backup.join(area).exists() { let _ = fs::rename(backup.join(area), root.join(area)); }
                return Err(e);
            }
            swapped.push(*area);
        }
        instance.minecraft_version = manifest.minecraft.clone();
        instance.loader = LoaderKind::from_text(&manifest.loader);
        instance.loader_version = manifest.loader_version.clone();
        instance.source = InstanceSource::Imported { launcher: source_tag, original_path: PathBuf::from("ImLink") };
        instance.mods = crate::content::scanner::scan_mod_directory(&root.join("mods"))?;
        save_instance(paths, &instance)?;
        crate::core::files::atomic_write(&root.join(".imlauncher/sync-manifest.json"), &serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?)?;
        Ok(())
    })();
    if commit.is_err() {
        for area in swapped.into_iter().rev() {
            let _ = fs::remove_dir_all(root.join(area));
            if backup.join(area).exists() { let _ = fs::rename(backup.join(area), root.join(area)); }
        }
    }
    let _ = fs::remove_dir_all(&stage);
    commit?;
    // Retain three recent sync snapshots. Only our UUID-named directories are
    // considered; unknown user files and other backup types are untouched.
    let backup_root=root.join(".imlauncher/sync-backups");
    if let Ok(entries)=fs::read_dir(&backup_root) {
        let mut snapshots=entries.filter_map(Result::ok).filter(|e|uuid::Uuid::parse_str(&e.file_name().to_string_lossy()).is_ok())
            .filter_map(|e|e.metadata().ok().filter(|m|m.is_dir()&&!m.file_type().is_symlink()).map(|m|(m.modified().ok(),e.path())))
            .collect::<Vec<_>>();
        snapshots.sort_by_key(|row|row.0);
        let count=snapshots.len().saturating_sub(3);
        for (_,path) in snapshots.into_iter().take(count){let _=fs::remove_dir_all(path);}
    }
    progress(crate::locale::tr("Сборка обновлена; локальные миры сохранены").into(), 100);
    Ok(instance)
}

fn download_file(paths: &AppPaths, ip: IpAddr, port: u16, file: &PackFile, target: &Path) -> io::Result<()> {
    if file.size > MAX_FILE_SIZE { return Err(io::Error::new(io::ErrorKind::InvalidData, "file exceeds safety limit")); }
    fs::create_dir_all(paths.objects.join("sha256"))?;
    let object = paths.objects.join("sha256").join(&file.sha256);
    if !fs::metadata(&object).is_ok_and(|m| m.is_file() && m.len() == file.size)
        || !sha256_file(&object).is_ok_and(|h| h.eq_ignore_ascii_case(&file.sha256)) {
        let mut stream = connect(ip, port)?;
        write_json_frame(&mut stream, &Request::File { path: file.relative_path.clone(), sha256: file.sha256.clone() })?;
        let header: FileHeader = read_json_frame(&mut stream)?;
        if !header.ok { return Err(io::Error::new(io::ErrorKind::PermissionDenied, header.error)); }
        if header.size != file.size || header.size > MAX_FILE_SIZE { return Err(io::Error::new(io::ErrorKind::InvalidData, "remote size mismatch")); }
        let mut out = tempfile::NamedTempFile::new_in(paths.objects.join("sha256"))?;
        let mut remaining = file.size;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        while remaining > 0 {
            let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
            let got = stream.read(&mut buf[..want])?;
            if got == 0 { return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed file transfer")); }
            hasher.update(&buf[..got]);
            out.write_all(&buf[..got])?;
            remaining -= got as u64;
        }
        out.flush()?;
        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(&file.sha256) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "SHA-256 verification failed"));
        }
        out.persist(&object).map_err(|error| error.error)?;
    }
    if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
    if target.exists() { fs::remove_file(target)?; }
    fs::copy(&object, target)?;
    if !sha256_file(target)?.eq_ignore_ascii_case(&file.sha256) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "destination hash mismatch"));
    }
    Ok(())
}

fn safe_destination(root: &Path, root_canon: &Path, relative: &str) -> io::Result<PathBuf> {
    let rel = Path::new(relative);
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unsafe destination path"));
    }
    let target = root.join(rel);
    let parent = target.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing parent"))?;
    fs::create_dir_all(parent)?;
    let parent_canon = fs::canonicalize(parent)?;
    if !parent_canon.starts_with(root_canon) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "destination escaped instance directory"));
    }
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() { return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink destination rejected")); }
    }
    Ok(target)
}

fn validate_manifest(manifest: &PackManifest) -> io::Result<()> {
    if manifest.pack_id.is_empty() || manifest.minecraft.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, crate::locale::tr("У друга выключена передача сборок")));
    }
    if manifest.protocol != 1 || (!manifest.source_id.is_empty() && uuid::Uuid::parse_str(&manifest.source_id).is_err()) || manifest.pack_id.len() > 128 || manifest.name.chars().count() > 128 || manifest.minecraft.len() > 32 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid ImLink manifest"));
    }
    if manifest.files.len() > MAX_FILES { return Err(io::Error::new(io::ErrorKind::InvalidData, "too many files")); }
    let mut total = 0u64;
    for file in &manifest.files {
        if sanitize_pack_path(&file.relative_path).is_none() || file.sha256.len() != 64 || !file.sha256.chars().all(|c| c.is_ascii_hexdigit()) || file.size > MAX_FILE_SIZE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unsafe file in manifest"));
        }
        total = total.saturating_add(file.size);
        if total > MAX_PACK_SIZE { return Err(io::Error::new(io::ErrorKind::InvalidData, "pack too large")); }
    }
    if serde_json::to_vec(manifest).map_err(io::Error::other)?.len() > MAX_JSON { return Err(io::Error::new(io::ErrorKind::InvalidData, crate::locale::tr("Список файлов сборки слишком велик"))); }
    Ok(())
}

fn connect(ip: IpAddr, port: u16) -> io::Result<TcpStream> {
    let addr = SocketAddr::new(ip, port);
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(8))?;
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    Ok(stream)
}

fn write_json_frame<T: Serialize>(stream: &mut TcpStream, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > MAX_JSON { return Err(io::Error::new(io::ErrorKind::InvalidData, "JSON frame too large")); }
    let len = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    crate::network::write_lan_frame(stream,&len.to_be_bytes(),&bytes)
}

fn read_json_frame<T: for<'de> Deserialize<'de>>(stream: &mut TcpStream) -> io::Result<T> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > MAX_JSON { return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid JSON frame size")); }
    let mut bytes = vec![0u8; len];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let got = file.read(&mut buf)?;
        if got == 0 { break; }
        hasher.update(&buf[..got]);
    }
    Ok(hex::encode(hasher.finalize()))
}


fn is_private_or_local(ip: IpAddr) -> bool { super::is_private_or_local(ip) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_live_request_preserves_mods_but_omits_personal_config() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let game = dir.path();
        fs::create_dir_all(game.join("config"))?;
        fs::create_dir_all(game.join("mods"))?;
        fs::write(game.join("mods/test.jar"), b"jar")?;
        fs::write(game.join("config/accounts.json"), b"private")?;
        fs::write(game.join("config/general.toml"), b"api_key = 'private'")?;
        fs::write(game.join("config/play.toml"), b"difficulty = 3")?;
        let instance = Instance {
            id: uuid::Uuid::new_v4(), name: "Test".into(), minecraft_version: "1.21.1".into(),
            loader: LoaderKind::NeoForge, loader_version: Some("21.1.268".into()),
            game_dir: game.into(), icon_path: None, java_path: None, memory_mb: 4096,
            launch: Default::default(), source: InstanceSource::Native, mods: vec![],
        };
        let state = Arc::new(Mutex::new(Some(build_shared_pack(&instance)?)));
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let mut client = TcpStream::connect(listener.local_addr()?)?;
        client.set_read_timeout(Some(Duration::from_secs(3)))?;
        let (server, _) = listener.accept()?;
        server.set_nonblocking(true)?;
        let packet = serde_json::to_vec(&Request::Manifest)?;
        client.write_all(&(packet.len() as u32).to_be_bytes()[..2])?;
        let worker = thread::spawn(move || handle_client(server, state));
        thread::sleep(Duration::from_millis(40));
        client.write_all(&(packet.len() as u32).to_be_bytes()[2..])?;
        client.write_all(&packet)?;
        let manifest: PackManifest = read_json_frame(&mut client)?;
        worker.join().unwrap()?;
        validate_manifest(&manifest)?;
        assert_eq!(manifest.loader_version.as_deref(), Some("21.1.268"));
        let files: Vec<_> = manifest.files.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(files, ["config/play.toml", "mods/test.jar"]);
        Ok(())
    }

    #[test]
    fn verified_cache_works_without_reopening_a_connection() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let paths = AppPaths::at(root.path().to_owned());
        let bytes = b"existing bytes";
        let file = PackFile {
            relative_path: "mods/a.jar".into(), size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        };
        fs::create_dir_all(paths.objects.join("sha256"))?;
        fs::write(paths.objects.join("sha256").join(&file.sha256), bytes)?;
        let target = root.path().join("copy.jar");
        download_file(&paths, "127.0.0.1".parse().unwrap(), 0, &file, &target)?;
        assert_eq!(fs::read(target)?, bytes);
        Ok(())
    }

    #[test]
    fn disabled_listener_does_not_queue_requests_for_reenable() -> io::Result<()> {
        let ip = "127.0.0.1".parse().unwrap();
        let trusted = super::super::social::SocialState::default();
        trusted.trust_peer(ip);
        let enabled = Arc::new(AtomicBool::new(false));
        let allowed = Arc::new(AtomicBool::new(true));
        let pack = SharedPack {
            root: PathBuf::new(),
            manifest: PackManifest {
                protocol: 1, pack_id: "a".repeat(64), source_id: String::new(),
                name: "Test".into(), minecraft: "1.21.1".into(), loader: "Vanilla".into(),
                loader_version: None, files: vec![],
            },
        };
        let (port, _) = start_sync_server(0, Arc::new(Mutex::new(Some(pack))),
            enabled.clone(), allowed.clone(), Some(trusted))?;
        let rejected = || -> io::Result<()> {
            let mut socket = connect(ip, port)?;
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;
            let result = write_json_frame(&mut socket, &Request::Manifest)
                .and_then(|_| read_json_frame::<PackManifest>(&mut socket));
            assert!(matches!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof |
                io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::BrokenPipe));
            Ok(())
        };
        rejected()?;
        enabled.store(true, Ordering::SeqCst);
        assert_eq!(fetch_manifest(ip, port)?.name, "Test");
        allowed.store(false, Ordering::SeqCst);
        rejected()?;
        allowed.store(true, Ordering::SeqCst);
        assert_eq!(fetch_manifest(ip, port)?.name, "Test");
        enabled.store(false, Ordering::SeqCst);
        Ok(())
    }
}
