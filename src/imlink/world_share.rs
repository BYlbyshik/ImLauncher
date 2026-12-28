use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

const PROTOCOL: u32 = 1;
const MAX_JSON: usize = 32 * 1024 * 1024;
const MAX_FILE_SIZE: u64 = 1024 * 1024 * 1024;
const MAX_WORLD_SIZE: u64 = 16 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 20_000;
const MAX_PENDING_OFFERS: usize = 16;
const OFFER_TTL_SECS: u64 = 10 * 60;
pub const DEFAULT_WORLD_SHARE_PORT: u16 = 48_890;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldFile {
    pub relative_path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldManifest {
    pub protocol: u32,
    pub offer_id: String,
    pub world_name: String,
    pub total_size: u64,
    pub files: Vec<WorldFile>,
}

#[derive(Debug, Clone)]
pub struct SharedWorld {
    pub root: PathBuf,
    pub manifest: WorldManifest,
}

pub type SharedWorldState = Arc<Mutex<Option<SharedWorld>>>;

#[derive(Debug, Clone)]
pub struct IncomingWorldOffer {
    pub offer_id: String,
    pub world_name: String,
    pub total_size: u64,
    pub file_count: usize,
    pub sender_nickname: String,
    pub sender_ip: IpAddr,
    pub sender_port: u16,
    pub received_unix: u64,
}

pub type IncomingWorldOfferState = Arc<Mutex<Vec<IncomingWorldOffer>>>;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Offer {
        offer_id: String,
        world_name: String,
        total_size: u64,
        file_count: usize,
        sender_nickname: String,
        sender_port: u16,
    },
    Manifest { offer_id: String },
    File { offer_id: String, path: String, sha256: String },
}

#[derive(Debug, Serialize, Deserialize)]
struct Ack {
    ok: bool,
    error: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileHeader {
    ok: bool,
    size: u64,
    error: String,
}

pub fn start_world_server(
    port: u16,
    shared: SharedWorldState,
    incoming: IncomingWorldOfferState,
    enabled: Arc<AtomicBool>,
) -> io::Result<(u16, thread::JoinHandle<()>)> {
    let listener = crate::network::bind_lan_listener(port)?;
    let bound_port = listener.local_addr()?.port();
    let workers = Arc::new(());
    Ok((bound_port, thread::spawn(move || loop {
        match listener.accept() {
            Ok((stream, from)) => {
                // One Arc in this loop, plus at most eight in-flight clients.
                if !enabled.load(Ordering::Relaxed) || !is_private_or_local(from.ip()) || Arc::strong_count(&workers) > 8 {
                    continue;
                }
                let worker = Arc::clone(&workers);
                let shared = Arc::clone(&shared);
                let incoming = Arc::clone(&incoming);
                thread::spawn(move || {
                    let _worker = worker;
                    let _ = handle_client(stream, from, shared, incoming);
                });
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    })))
}

pub fn build_shared_world(
    world_root: &Path,
    world_name: &str,
    mut progress: impl FnMut(String, i32),
) -> io::Result<SharedWorld> {
    if !world_root.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "world directory not found"));
    }
    let offer_id = uuid::Uuid::new_v4().to_string();
    let mut candidates: Vec<(PathBuf, String, u64)> = Vec::new();
    let mut total = 0u64;

    // First enumerate the world so every percentage shown during hashing is based
    // on a real, known file count rather than a guessed scan length.
    progress(crate::locale::tr("Проверяем структуру мира").into(), 2);
    for entry in WalkDir::new(world_root).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        if !entry.file_type().is_file() || entry.file_type().is_symlink() {
            continue;
        }
        let meta = entry.metadata().map_err(io::Error::other)?;
        if meta.len() > MAX_FILE_SIZE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "world contains a file larger than ImLink safety limit"));
        }
        let relative = entry.path().strip_prefix(world_root).map_err(io::Error::other)?;
        let relative = relative.to_string_lossy().replace('\\', "/");
        let Some(relative) = sanitize_world_path(&relative) else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "world contains an unsafe path"));
        };
        total = total.saturating_add(meta.len());
        if total > MAX_WORLD_SIZE || candidates.len() >= MAX_FILES {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "world exceeds ImLink safety limits"));
        }
        candidates.push((entry.path().to_path_buf(), relative, meta.len()));
    }

    let file_count = candidates.len();
    let mut files = Vec::with_capacity(file_count);
    if file_count == 0 {
        progress(crate::locale::tr("Пустой мир проверен").into(), 90);
    } else {
        for (index, (path, relative_path, size)) in candidates.into_iter().enumerate() {
            let completed = index + 1;
            let percent = 5 + ((completed * 85) / file_count) as i32;
            progress(crate::locale::formatted("Хешируем мир · {completed}/{file_count} файлов", &[], &[("completed", format!("{}", completed)), ("file_count", format!("{}", file_count))]), percent.min(90));
            files.push(WorldFile {
                relative_path,
                size,
                sha256: sha256_file(&path)?,
            });
        }
    }
    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    progress(crate::locale::formatted("Мир готов к предложению · {} файлов", &[format!("{}", files.len())], &[]), 90);
    Ok(SharedWorld {
        root: world_root.to_path_buf(),
        manifest: WorldManifest {
            protocol: PROTOCOL,
            offer_id,
            world_name: world_name.chars().take(96).collect(),
            total_size: total,
            files,
        },
    })
}

pub fn send_offer(
    receiver_ip: IpAddr,
    receiver_port: u16,
    shared: &SharedWorld,
    sender_nickname: &str,
    sender_port: u16,
) -> io::Result<()> {
    validate_manifest(&shared.manifest)?;
    let mut stream = connect(receiver_ip, receiver_port)?;
    write_json_frame(&mut stream, &Request::Offer {
        offer_id: shared.manifest.offer_id.clone(),
        world_name: shared.manifest.world_name.clone(),
        total_size: shared.manifest.total_size,
        file_count: shared.manifest.files.len(),
        sender_nickname: sender_nickname.chars().take(48).collect(),
        sender_port,
    })?;
    let ack: Ack = read_json_frame(&mut stream)?;
    if ack.ok { Ok(()) } else { Err(io::Error::new(io::ErrorKind::PermissionDenied, ack.error)) }
}

pub fn accept_offer(
    game_dir: &Path,
    offer: &IncomingWorldOffer,
    mut progress: impl FnMut(String, i32),
) -> io::Result<PathBuf> {
    progress(crate::locale::tr("Получаем список файлов мира").into(), 4);
    let manifest = fetch_manifest(offer.sender_ip, offer.sender_port, &offer.offer_id)?;
    if manifest.offer_id != offer.offer_id || manifest.world_name != offer.world_name
        || manifest.total_size != offer.total_size || manifest.files.len() != offer.file_count {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "world no longer matches the accepted offer"));
    }

    let saves = game_dir.join("saves");
    fs::create_dir_all(&saves)?;
    // Use a local, unique staging directory, independent of the remote offer ID.
    let staging = tempfile::Builder::new().prefix(".imlauncher-receive-").tempdir_in(&saves)?;
    let temp = staging.path();
    let temp_canon = fs::canonicalize(temp)?;

    let total_files = manifest.files.len().max(1);
    for (index, file) in manifest.files.iter().enumerate() {
        let target = safe_destination(temp, &temp_canon, &file.relative_path)?;
        let percent = 8 + (((index as f64 / total_files as f64) * 86.0) as i32);
        progress(format!("{} · {}/{}", file.relative_path, index + 1, manifest.files.len()), percent);
        for attempt in 0..3 {
            match download_world_file(offer.sender_ip, offer.sender_port, &offer.offer_id, file, &target) {
                Ok(()) => break,
                Err(e) if attempt == 2 || e.kind() == io::ErrorKind::PermissionDenied => return Err(e),
                Err(_) => thread::sleep(Duration::from_millis(250 * (attempt + 1))),
            }
        }
    }

    let folder = unique_world_destination(&saves, &manifest.world_name);
    fs::rename(temp, &folder)?;
    progress(crate::locale::tr("Мир получен и проверен").into(), 100);
    Ok(folder)
}

pub fn peek_offer(state: &IncomingWorldOfferState) -> Option<IncomingWorldOffer> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut guard = state.lock().ok()?;
    guard.retain(|offer| now.saturating_sub(offer.received_unix) <= OFFER_TTL_SECS);
    guard.first().cloned()
}

pub fn dismiss_offer(state: &IncomingWorldOfferState, offer_id: &str) -> bool {
    let Ok(mut guard) = state.lock() else { return false; };
    let before = guard.len();
    guard.retain(|offer| offer.offer_id != offer_id);
    before != guard.len()
}

fn handle_client(
    mut stream: TcpStream,
    from: SocketAddr,
    shared: SharedWorldState,
    incoming: IncomingWorldOfferState,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(90)))?;
    let request: Request = read_json_frame(&mut stream)?;
    match request {
        Request::Offer { offer_id, world_name, total_size, file_count, sender_nickname, sender_port } => {
            if !valid_offer(&offer_id, &world_name, total_size, file_count, &sender_nickname, sender_port) {
                return write_json_frame(&mut stream, &Ack { ok: false, error: "invalid world offer".into() });
            }
            let incoming_offer = IncomingWorldOffer {
                offer_id: offer_id.clone(),
                world_name,
                total_size,
                file_count,
                sender_nickname,
                sender_ip: from.ip(),
                sender_port,
                received_unix: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
            };
            let mut guard = incoming.lock().expect("incoming world offer lock");
            guard.retain(|offer| offer.offer_id != offer_id);
            if guard.len() >= MAX_PENDING_OFFERS { guard.remove(0); }
            guard.push(incoming_offer);
            drop(guard);
            write_json_frame(&mut stream, &Ack { ok: true, error: String::new() })
        }
        Request::Manifest { offer_id } => {
            let snapshot = shared.lock().expect("shared world lock").clone();
            let Some(world) = snapshot.filter(|world| world.manifest.offer_id == offer_id) else {
                return write_json_frame(&mut stream, &Ack { ok: false, error: "world offer is no longer available".into() });
            };
            write_json_frame(&mut stream, &world.manifest)
        }
        Request::File { offer_id, path, sha256 } => {
            let snapshot = shared.lock().expect("shared world lock").clone();
            let Some(world) = snapshot.filter(|world| world.manifest.offer_id == offer_id) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "world offer is no longer available".into() });
            };
            let Some(safe) = sanitize_world_path(&path) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "unsafe world path".into() });
            };
            let Some(expected) = world.manifest.files.iter().find(|file| file.relative_path == safe && file.sha256.eq_ignore_ascii_case(&sha256)) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "file not in world manifest".into() });
            };
            if expected.size > MAX_FILE_SIZE {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "world file too large".into() });
            }
            let source = world.root.join(Path::new(&safe));
            if !fs::symlink_metadata(&source).is_ok_and(|m| m.is_file() && m.len() == expected.size) {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "world file changed".into() });
            }
            if !sha256_file(&source).is_ok_and(|h| h.eq_ignore_ascii_case(&expected.sha256)) {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "world file hash changed".into() });
            }
            let Ok(file) = File::open(source) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "world file unavailable".into() });
            };
            write_json_frame(&mut stream, &FileHeader { ok: true, size: expected.size, error: String::new() })?;
            io::copy(&mut file.take(expected.size), &mut stream)?;
            Ok(())
        }
    }
}

fn fetch_manifest(ip: IpAddr, port: u16, offer_id: &str) -> io::Result<WorldManifest> {
    let mut stream = connect(ip, port)?;
    write_json_frame(&mut stream, &Request::Manifest { offer_id: offer_id.to_string() })?;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Response { Manifest(WorldManifest), Rejected(Ack) }
    let manifest = match read_json_frame(&mut stream)? {
        Response::Manifest(manifest) => manifest,
        Response::Rejected(ack) => return Err(io::Error::new(io::ErrorKind::NotFound, ack.error)),
    };
    validate_manifest(&manifest)?;
    Ok(manifest)
}

fn download_world_file(
    ip: IpAddr,
    port: u16,
    offer_id: &str,
    file: &WorldFile,
    target: &Path,
) -> io::Result<()> {
    let mut stream = connect(ip, port)?;
    write_json_frame(&mut stream, &Request::File {
        offer_id: offer_id.to_string(),
        path: file.relative_path.clone(),
        sha256: file.sha256.clone(),
    })?;
    let header: FileHeader = read_json_frame(&mut stream)?;
    if !header.ok {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, header.error));
    }
    if header.size != file.size || header.size > MAX_FILE_SIZE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "remote world file size mismatch"));
    }
    if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
    let part = target.with_extension(format!("{}.impart", target.extension().and_then(|v| v.to_str()).unwrap_or("file")));
    let mut out = File::create(&part)?;
    let mut remaining = file.size;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    while remaining > 0 {
        let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
        let read = stream.read(&mut buf[..want])?;
        if read == 0 {
            let _ = fs::remove_file(&part);
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed world transfer"));
        }
        hasher.update(&buf[..read]);
        out.write_all(&buf[..read])?;
        remaining -= read as u64;
    }
    out.flush()?;
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(&file.sha256) {
        let _ = fs::remove_file(&part);
        return Err(io::Error::new(io::ErrorKind::InvalidData, "world SHA-256 verification failed"));
    }
    drop(out);
    fs::rename(part, target)?;
    Ok(())
}

fn validate_manifest(manifest: &WorldManifest) -> io::Result<()> {
    if manifest.protocol != PROTOCOL || uuid::Uuid::parse_str(&manifest.offer_id).is_err() || manifest.world_name.is_empty() || manifest.world_name.chars().count() > 96 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid world manifest"));
    }
    if manifest.files.len() > MAX_FILES || manifest.total_size > MAX_WORLD_SIZE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "world manifest exceeds safety limits"));
    }
    let mut total = 0u64;
    for file in &manifest.files {
        if sanitize_world_path(&file.relative_path).is_none()
            || file.sha256.len() != 64
            || !file.sha256.chars().all(|c| c.is_ascii_hexdigit())
            || file.size > MAX_FILE_SIZE
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unsafe file in world manifest"));
        }
        total = total.saturating_add(file.size);
        if total > MAX_WORLD_SIZE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "world exceeds safety limit"));
        }
    }
    if total != manifest.total_size {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "world manifest size mismatch"));
    }
    Ok(())
}

fn valid_offer(
    offer_id: &str,
    world_name: &str,
    total_size: u64,
    file_count: usize,
    sender_nickname: &str,
    sender_port: u16,
) -> bool {
    uuid::Uuid::parse_str(offer_id).is_ok()
        && !world_name.trim().is_empty()
        && world_name.chars().count() <= 96
        && total_size <= MAX_WORLD_SIZE
        && file_count <= MAX_FILES
        && sender_nickname.chars().count() <= 48
        && sender_port >= 1024
}

fn sanitize_world_path(raw: &str) -> Option<String> {
    let value = raw.replace('\\', "/");
    if value.is_empty() || value.len() > 768 || value.starts_with('/') || value.contains("../") || value.contains(':') || value.chars().any(char::is_control) {
        return None;
    }
    let path = Path::new(&value);
    if path.is_absolute() || path.components().any(|component| !matches!(component, Component::Normal(_))) {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let blocked = [".exe", ".dll", ".bat", ".cmd", ".ps1", ".scr", ".msi", ".com", ".lnk"];
    if blocked.iter().any(|suffix| lower.ends_with(suffix)) { return None; }
    Some(value)
}

fn safe_destination(root: &Path, root_canon: &Path, relative: &str) -> io::Result<PathBuf> {
    let safe = sanitize_world_path(relative)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unsafe world destination"))?;
    let target = root.join(Path::new(&safe));
    let parent = target.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "world destination has no parent"))?;
    fs::create_dir_all(parent)?;
    let parent_canon = fs::canonicalize(parent)?;
    if !parent_canon.starts_with(root_canon) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "world destination escaped saves directory"));
    }
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink destination rejected"));
        }
    }
    Ok(target)
}

fn unique_world_destination(saves: &Path, world_name: &str) -> PathBuf {
    let base = safe_world_folder_name(world_name);
    let first = saves.join(&base);
    if !first.exists() { return first; }
    for index in 2..10_000 {
        let candidate = saves.join(format!("{base} - ImLink {index}"));
        if !candidate.exists() { return candidate; }
    }
    saves.join(format!("{base} - ImLink {}", uuid::Uuid::new_v4()))
}

fn safe_world_folder_name(raw: &str) -> String {
    let filtered: String = raw.chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect();
    let trimmed = filtered.trim().trim_matches('.').trim();
    if trimmed.is_empty() { "ImLink World".into() } else { trimmed.chars().take(72).collect() }
}

fn connect(ip: IpAddr, port: u16) -> io::Result<TcpStream> {
    if !is_private_or_local(ip) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "ImLink world sharing is LAN-only"));
    }
    let addr = SocketAddr::new(ip, port);
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(8))?;
    stream.set_read_timeout(Some(Duration::from_secs(90)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    Ok(stream)
}

fn write_json_frame<T: Serialize>(stream: &mut TcpStream, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > MAX_JSON {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "world JSON frame too large"));
    }
    let len = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    crate::network::write_lan_frame(stream,&len.to_be_bytes(),&bytes)
}

fn read_json_frame<T: for<'de> Deserialize<'de>>(stream: &mut TcpStream) -> io::Result<T> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 || len > MAX_JSON {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid world JSON frame size"));
    }
    let mut bytes = vec![0u8; len];
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 { break; }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn is_private_or_local(ip: IpAddr) -> bool { super::is_private_or_local(ip) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_offers_handle_unicode_and_check_the_accepted_size() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let title = "Мой мир ".repeat(9);
        let shared = build_shared_world(root.path(), &title, |_, _| {})?;
        let id = shared.manifest.offer_id.clone();
        assert!(valid_offer(&id, &title, 0, 0, "Друг", DEFAULT_WORLD_SHARE_PORT));
        assert!(!valid_offer("../other", &title, 0, 0, "Друг", DEFAULT_WORLD_SHARE_PORT));
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let worker = thread::spawn(move || {
            let (stream, from) = listener.accept()?;
            handle_client(stream, from, Arc::new(Mutex::new(Some(shared))), Default::default())
        });
        let offer = IncomingWorldOffer {
            offer_id: id, world_name: title, total_size: 1, file_count: 0,
            sender_nickname: "Друг".into(), sender_ip: address.ip(), sender_port: address.port(),
            received_unix: 0,
        };
        let error = accept_offer(root.path(), &offer, |_, _| {}).unwrap_err();
        worker.join().unwrap()?;
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!root.path().join("saves").exists());
        Ok(())
    }
}
