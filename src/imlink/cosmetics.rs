use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::Duration,
};

use image::GenericImageView;
use serde::{Deserialize, Serialize};

use crate::{
    cosmetics,
    core::{models::OfflineProfile, paths::AppPaths},
    imlink::social::SocialState,
};

pub const DEFAULT_COSMETICS_PORT: u16 = 48_893;
const PROTOCOL: u32 = 3;
const MAX_OBJECT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CosmeticsManifest {
    pub protocol: u32,
    pub profile_id: String,
    pub nickname: String,
    pub minecraft_uuid: String,
    pub model: String,
    pub revision: u64,
    pub skin_hash: String,
}

#[derive(Debug, Clone)]
pub struct CosmeticsShare {
    pub manifest: CosmeticsManifest,
    pub manifest_bytes: Vec<u8>,
    pub objects: HashMap<String, PathBuf>,
}

pub type SharedCosmeticsState = Arc<Mutex<Option<CosmeticsShare>>>;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Manifest { protocol: u32 },
    Object { protocol: u32, hash: String },
}

pub fn build_share(paths: &AppPaths, profile: &OfflineProfile) -> Result<CosmeticsShare, String> {
    let manifest = CosmeticsManifest {
        protocol: PROTOCOL,
        profile_id: profile.id.to_string(),
        nickname: profile.name.clone(),
        minecraft_uuid: profile.minecraft_uuid.clone(),
        model: profile.cosmetics.model.clone(),
        revision: profile.cosmetics.revision,
        skin_hash: profile.cosmetics.skin_hash.clone(),
    };
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
    let objects = cosmetics::shareable_objects(paths, profile);
    Ok(CosmeticsShare { manifest, manifest_bytes, objects })
}

pub fn start_server(
    port: u16,
    state: SharedCosmeticsState,
    enabled: Arc<AtomicBool>,
    social: SocialState,
) -> io::Result<(u16, thread::JoinHandle<()>)> {
    let listener = crate::network::bind_lan_listener(port)?;
    let bound_port = listener.local_addr()?.port();
    Ok((bound_port, thread::spawn(move || loop {
        match listener.accept() {
            Ok((stream, from)) => {
                if !enabled.load(Ordering::Relaxed) || !is_private_or_local(from.ip()) || !social.is_trusted_peer(from.ip()) {
                    drop(stream);
                    continue;
                }
                let state = Arc::clone(&state);
                thread::spawn(move || { let _ = handle_client(stream, state); });
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    })))
}

fn handle_client(mut stream: TcpStream, state: SharedCosmeticsState) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut line = String::new();
    {
        let mut reader = BufReader::new(stream.try_clone()?).take(1025);
        reader.read_line(&mut line)?;
    }
    if line.len() > 1024 { return Err(io::Error::new(io::ErrorKind::InvalidData, "request too large")); }
    let request: Request = serde_json::from_str(line.trim()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    // Slow reads/writes must not hold up the profile updater.
    let snapshot = state.lock().map_err(|_| io::Error::other("skin state lock"))?.clone();
    let Some(share) = snapshot else { return write_response(&mut stream, false, b"not ready"); };
    match request {
        Request::Manifest { protocol } if protocol == PROTOCOL => write_response(&mut stream, true, &share.manifest_bytes),
        Request::Object { protocol, hash } if protocol == PROTOCOL && valid_hash(&hash) => {
            let Some(path) = share.objects.get(&hash) else { return write_response(&mut stream, false, b"unknown object"); };
            let Ok(file) = fs::File::open(path) else { return write_response(&mut stream, false, b"object unavailable"); };
            let mut bytes = Vec::new();
            if file.take(MAX_OBJECT_BYTES + 1).read_to_end(&mut bytes).is_err() {
                return write_response(&mut stream, false, b"object unavailable");
            }
            if bytes.len() as u64 > MAX_OBJECT_BYTES { return write_response(&mut stream, false, b"object too large"); }
            write_response(&mut stream, true, &bytes)
        }
        _ => write_response(&mut stream, false, b"bad request"),
    }
}

fn write_response(stream: &mut TcpStream, ok: bool, bytes: &[u8]) -> io::Result<()> {
    let mut header=vec![if ok{1}else{0}];header.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    crate::network::write_lan_frame(stream,&header,bytes)
}

pub fn sync_peer(ip: IpAddr, port: u16, paths: &AppPaths) -> Result<CosmeticsManifest, String> {
    if !is_private_or_local(ip) { return Err(crate::locale::tr("Синхронизация скинов доступна только в LAN").into()); }
    let manifest_bytes = request(ip, port, &Request::Manifest { protocol: PROTOCOL }, MAX_MANIFEST_BYTES as u64)?;
    let manifest: CosmeticsManifest = serde_json::from_slice(&manifest_bytes).map_err(|e| e.to_string())?;
    validate_manifest(&manifest)?;

    let peer_root = paths.cosmetics.join("peers").join(&manifest.profile_id);
    let objects = paths.cosmetics.join("peer_objects");
    fs::create_dir_all(&peer_root).map_err(|e| e.to_string())?;
    fs::create_dir_all(&objects).map_err(|e| e.to_string())?;

    if !manifest.skin_hash.is_empty() {
        let target = objects.join(&manifest.skin_hash);
        if !target.is_file() || fs::read(&target).map(|bytes| !cosmetics::sha256_hex(&bytes).eq_ignore_ascii_case(&manifest.skin_hash)).unwrap_or(true) {
            let bytes = request(ip, port, &Request::Object { protocol: PROTOCOL, hash: manifest.skin_hash.clone() }, MAX_OBJECT_BYTES)?;
            if !cosmetics::sha256_hex(&bytes).eq_ignore_ascii_case(&manifest.skin_hash) { return Err(crate::locale::tr("Хэш LAN-скина не совпал").into()); }
            validate_skin_bytes(&bytes)?;
            crate::core::files::atomic_write(&target, &bytes).map_err(|e|e.to_string())?;
        }
    }

    crate::core::files::atomic_write(&peer_root.join("manifest.json"), &serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(manifest)
}

fn validate_skin_bytes(bytes: &[u8]) -> Result<(), String> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|_| crate::locale::tr("LAN-скин должен быть PNG").to_string())?;
    let (w, h) = image.dimensions();
    if !matches!((w, h), (64, 64) | (64, 32)) {
        return Err(crate::locale::formatted("Некорректный размер LAN-скина: {w}x{h}", &[], &[("w", format!("{}", w)), ("h", format!("{}", h))]));
    }
    Ok(())
}

fn request(ip: IpAddr, port: u16, request: &Request, max_bytes: u64) -> Result<Vec<u8>, String> {
    let addr = SocketAddr::new(ip, port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
    let mut line = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    line.push(b'\n');
    stream.write_all(&line).map_err(|e| e.to_string())?;
    let mut status = [0u8; 1];
    stream.read_exact(&mut status).map_err(|e| e.to_string())?;
    let mut size = [0u8; 8];
    stream.read_exact(&mut size).map_err(|e| e.to_string())?;
    let size = u64::from_le_bytes(size);
    if size > max_bytes { return Err(crate::locale::tr("Ответ синхронизации скинов слишком большой").into()); }
    let mut bytes = vec![0u8; size as usize];
    stream.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    if status[0] != 1 { return Err(String::from_utf8_lossy(&bytes).to_string()); }
    Ok(bytes)
}

fn validate_manifest(m: &CosmeticsManifest) -> Result<(), String> {
    if m.protocol != PROTOCOL { return Err(crate::locale::tr("Несовместимая версия skin protocol").into()); }
    if uuid::Uuid::parse_str(&m.profile_id).is_err() { return Err(crate::locale::tr("Некорректный profile id").into()); }
    if m.nickname.len() > 48 || m.minecraft_uuid.len() > 64 { return Err(crate::locale::tr("Некорректный manifest скина").into()); }
    if !matches!(m.model.as_str(), "wide" | "slim") { return Err(crate::locale::tr("Некорректная модель рук").into()); }
    if !m.skin_hash.is_empty() && !valid_hash(&m.skin_hash) { return Err(crate::locale::tr("Некорректный hash скина").into()); }
    Ok(())
}

fn valid_hash(hash: &str) -> bool { hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) }

fn is_private_or_local(ip: IpAddr) -> bool { super::is_private_or_local(ip) }
