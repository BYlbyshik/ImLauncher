use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::{
    content::scanner::inspect_mod_jar,
    core::{models::{Instance, ModEnvironment}, paths::AppPaths},
    server::builder::{self, ServerSettings},
};

pub const DEFAULT_MULTISERVER_PORT: u16 = 48_892;
const PROTOCOL: u32 = 1;
const MAX_JSON: usize = 48 * 1024 * 1024;
const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024 * 1024;
const MAX_STATE_SIZE: u64 = 32 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 50_000;
const HOST_CLAIM_TTL: Duration = Duration::from_secs(10);


#[derive(Debug, Clone)]
struct HostReservation {
    claimant: String,
    expires: Instant,
}

#[derive(Debug, Clone, Default)]
pub struct HostClaimRegistry {
    inner: Arc<Mutex<HashMap<String, HostReservation>>>,
}

impl HostClaimRegistry {
    pub fn reserve(&self, server_id: &str, claimant: &str) -> bool {
        if !valid_server_id(server_id) || claimant.is_empty() || claimant.len() > 96 { return false; }
        let mut guard = self.inner.lock().expect("multiserver claim lock");
        let now = Instant::now();
        guard.retain(|_, reservation| reservation.expires > now);
        let current = guard.get(server_id).map(|reservation| reservation.claimant.clone());
        match current.as_deref() {
            Some(owner) if owner == claimant => {
                guard.insert(server_id.to_string(), HostReservation { claimant: claimant.to_string(), expires: now + HOST_CLAIM_TTL });
                true
            }
            Some(owner) if claimant >= owner => false,
            _ => {
                guard.insert(server_id.to_string(), HostReservation { claimant: claimant.to_string(), expires: now + HOST_CLAIM_TTL });
                true
            }
        }
    }

    pub fn owns(&self, server_id: &str, claimant: &str) -> bool {
        let mut guard = self.inner.lock().expect("multiserver claim lock");
        let now = Instant::now();
        guard.retain(|_, reservation| reservation.expires > now);
        guard.get(server_id).is_some_and(|reservation| reservation.claimant == claimant)
    }

    pub fn release(&self, server_id: &str, claimant: &str) {
        let mut guard = self.inner.lock().expect("multiserver claim lock");
        if guard.get(server_id).is_some_and(|reservation| reservation.claimant == claimant) {
            guard.remove(server_id);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MultiServerRecord {
    pub id: String,
    pub name: String,
    pub instance_id: String,
    pub instance_name: String,
    pub minecraft: String,
    pub loader: String,
    pub loader_version: String,
    pub revision: u64,
    pub updated_unix: u64,
    pub last_host: String,
    pub state_hash: String,
    pub server_mod_hash: String,
}

impl Default for MultiServerRecord {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: "MultiServer".into(),
            instance_id: String::new(),
            instance_name: String::new(),
            minecraft: String::new(),
            loader: String::new(),
            loader_version: String::new(),
            revision: 0,
            updated_unix: 0,
            last_host: String::new(),
            state_hash: String::new(),
            server_mod_hash: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MultiServerAdvert {
    pub id: String,
    pub name: String,
    pub instance_name: String,
    pub minecraft: String,
    pub loader: String,
    pub loader_version: String,
    pub revision: u64,
    pub updated_unix: u64,
    pub last_host: String,
    pub state_hash: String,
    pub server_mod_hash: String,
    pub active: bool,
    pub ready: bool,
    pub game_port: u16,
    pub players_online: u32,
    pub max_players: u32,
    pub uptime_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultiServerFile {
    pub relative_path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MultiServerManifest {
    pub protocol: u32,
    pub server_id: String,
    pub name: String,
    pub instance_name: String,
    pub minecraft: String,
    pub loader: String,
    pub loader_version: String,
    pub revision: u64,
    pub updated_unix: u64,
    pub last_host: String,
    pub total_size: u64,
    pub state_hash: String,
    #[serde(default)]
    pub server_mod_hash: String,
    pub settings: ServerSettings,
    pub files: Vec<MultiServerFile>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ActiveRuntimeSummary {
    pub ready: bool,
    pub players_online: u32,
    pub uptime_seconds: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Manifest { server_id: String },
    File { server_id: String, revision: u64, path: String, sha256: String },
    ClaimHost { server_id: String, revision: u64, state_hash: String, claimant: String },
    ReleaseHost { server_id: String, claimant: String },
}

#[derive(Debug, Serialize, Deserialize)]
struct ManifestResponse {
    ok: bool,
    error: String,
    manifest: Option<MultiServerManifest>,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileHeader {
    ok: bool,
    size: u64,
    error: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ClaimResponse {
    ok: bool,
    owner: String,
    error: String,
}

pub fn root(paths: &AppPaths) -> PathBuf {
    paths.root.join("multiservers")
}

pub fn server_root(paths: &AppPaths, id: &str) -> PathBuf {
    root(paths).join(id).join("server")
}

fn record_path(paths: &AppPaths, id: &str) -> PathBuf {
    root(paths).join(id).join("multiserver.json")
}

fn current_manifest_path(paths: &AppPaths, id: &str) -> PathBuf {
    root(paths).join(id).join("current-manifest.json")
}

fn revision_manifest_path(paths: &AppPaths, id: &str, revision: u64) -> PathBuf {
    root(paths).join(id).join("revisions").join(format!("rev-{revision:08}.json"))
}

pub fn load_records(paths: &AppPaths) -> io::Result<Vec<MultiServerRecord>> {
    let base = root(paths);
    if !base.is_dir() { return Ok(Vec::new()); }
    let mut rows = Vec::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() { continue; }
        let file = entry.path().join("multiserver.json");
        let Ok(bytes) = fs::read(file) else { continue; };
        let Ok(record) = serde_json::from_slice::<MultiServerRecord>(&bytes) else { continue; };
        if valid_server_id(&record.id) { rows.push(record); }
    }
    rows.sort_by(|a, b| b.updated_unix.cmp(&a.updated_unix).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(rows)
}

pub fn load_record(paths: &AppPaths, id: &str) -> io::Result<MultiServerRecord> {
    if !valid_server_id(id) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer id")); }
    let bytes = fs::read(record_path(paths, id))?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn save_record(paths: &AppPaths, record: &MultiServerRecord) -> io::Result<()> {
    let dir = root(paths).join(&record.id);
    fs::create_dir_all(&dir)?;
    crate::core::files::atomic_write(&dir.join("multiserver.json"), &serde_json::to_vec_pretty(record).map_err(io::Error::other)?)
}

pub fn create_from_instance(paths: &AppPaths, instance: &Instance, nickname: &str) -> io::Result<MultiServerRecord> {
    let id = uuid::Uuid::new_v4().to_string();
    let server_dir = server_root(paths, &id);
    fs::create_dir_all(&server_dir)?;

    let normal_server = paths.servers.join(instance.id.to_string());
    let mut settings = if normal_server.is_dir() {
        builder::load_server_settings(&normal_server)
    } else {
        let mut settings = ServerSettings::default();
        settings.name = format!("{} · MultiServer", instance.name);
        settings
    };
    if settings.name.trim().is_empty() { settings.name = format!("{} · MultiServer", instance.name); }

    builder::build_server_scaffold_at(paths, instance, &settings, &server_dir)?;
    if normal_server.is_dir() {
        copy_seed_state(&normal_server, &server_dir)?;
        if builder::eula_is_accepted(&normal_server) {
            // The same local user has already explicitly accepted the EULA for
            // this prepared server. EULA is never transferred to another PC.
            builder::accept_eula(&server_dir)?;
        }
    }

    let mut record = MultiServerRecord {
        id,
        name: settings.name.clone(),
        instance_id: instance.id.to_string(),
        instance_name: instance.name.clone(),
        minecraft: instance.minecraft_version.clone(),
        loader: instance.loader.label().to_string(),
        loader_version: instance.loader_version.clone().unwrap_or_default(),
        revision: 0,
        updated_unix: unix_now(),
        last_host: nickname.chars().take(48).collect(),
        state_hash: String::new(),
        server_mod_hash: String::new(),
    };
    save_record(paths, &record)?;
    record = publish_revision(paths, &record.id, nickname)?;
    Ok(record)
}

pub fn delete(paths: &AppPaths, id: &str) -> io::Result<()> {
    if !valid_server_id(id) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer id")); }
    let dir = root(paths).join(id);
    if dir.is_dir() { fs::remove_dir_all(dir)?; }
    Ok(())
}

pub fn publish_revision(paths: &AppPaths, id: &str, nickname: &str) -> io::Result<MultiServerRecord> {
    let mut record = load_record(paths, id)?;
    let server_dir = server_root(paths, id);
    let settings = builder::load_server_settings(&server_dir);
    let files = collect_managed_files(&server_dir)?;
    let server_mod_hash = server_mod_hash(&server_dir)?;
    // The revision identity includes executable server-compatible mods as well
    // as world/config state. This lets the LAN host-lock detect two PCs that
    // accidentally produced the same revision number with different modsets.
    let state_hash = state_hash(&settings, &files, &server_mod_hash)?;
    let changed = state_hash != record.state_hash || server_mod_hash != record.server_mod_hash || !current_manifest_path(paths, id).is_file();
    let revision = if changed { record.revision.saturating_add(1) } else { record.revision };
    let updated = unix_now();
    let total_size = files.iter().map(|f| f.size).sum();
    let manifest = MultiServerManifest {
        protocol: PROTOCOL,
        server_id: record.id.clone(),
        name: settings.name.clone(),
        instance_name: record.instance_name.clone(),
        minecraft: record.minecraft.clone(),
        loader: record.loader.clone(),
        loader_version: record.loader_version.clone(),
        revision,
        updated_unix: updated,
        last_host: nickname.chars().take(48).collect(),
        total_size,
        state_hash: state_hash.clone(),
        server_mod_hash: server_mod_hash.clone(),
        settings: settings.clone(),
        files,
    };
    validate_manifest(&manifest)?;
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?;
    fs::write(current_manifest_path(paths, id), &bytes)?;
    if changed {
        let history = revision_manifest_path(paths, id, revision);
        if let Some(parent) = history.parent() { fs::create_dir_all(parent)?; }
        fs::write(history, &bytes)?;
    }

    record.name = settings.name.clone();
    record.revision = revision;
    record.updated_unix = updated;
    record.last_host = manifest.last_host.clone();
    record.state_hash = state_hash;
    record.server_mod_hash = server_mod_hash;
    save_record(paths, &record)?;
    Ok(record)
}

pub fn current_manifest(paths: &AppPaths, id: &str) -> io::Result<MultiServerManifest> {
    if !valid_server_id(id) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer id")); }
    let bytes = fs::read(current_manifest_path(paths, id))?;
    let manifest = serde_json::from_slice::<MultiServerManifest>(&bytes).map_err(io::Error::other)?;
    validate_manifest(&manifest)?;
    if manifest.server_id != id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "MultiServer manifest belongs to another server"));
    }
    Ok(manifest)
}

pub fn list_adverts(
    paths: &AppPaths,
    active_id: Option<&str>,
    runtime: ActiveRuntimeSummary,
    nickname: &str,
) -> Vec<MultiServerAdvert> {
    let mut rows = load_records(paths).unwrap_or_default();
    // Keep ImLink UDP presence below the legacy 4 KiB packet limit even with
    // long user-visible names. The active server is always advertised first.
    rows.sort_by(|a, b| {
        let a_active = active_id == Some(a.id.as_str());
        let b_active = active_id == Some(b.id.as_str());
        b_active.cmp(&a_active).then_with(|| b.updated_unix.cmp(&a.updated_unix))
    });
    rows.truncate(3);
    rows.into_iter().map(|record| {
        let settings = builder::load_server_settings(&server_root(paths, &record.id));
        let active = active_id == Some(record.id.as_str());
        MultiServerAdvert {
            id: record.id,
            name: record.name,
            instance_name: record.instance_name,
            minecraft: record.minecraft,
            loader: record.loader,
            loader_version: record.loader_version,
            revision: record.revision,
            updated_unix: record.updated_unix,
            last_host: if active { nickname.to_string() } else { record.last_host },
            state_hash: record.state_hash,
            server_mod_hash: record.server_mod_hash,
            active,
            ready: active && runtime.ready,
            game_port: settings.port,
            players_online: if active { runtime.players_online } else { 0 },
            max_players: settings.max_players,
            uptime_seconds: if active { runtime.uptime_seconds } else { 0 },
        }
    }).collect()
}

pub fn start_sync_server(
    port: u16,
    paths: AppPaths,
    enabled: Arc<AtomicBool>,
    active_host: Arc<Mutex<Option<String>>>,
    claims: HostClaimRegistry,
) -> io::Result<(u16, thread::JoinHandle<()>)> {
    let listener = crate::network::bind_lan_listener(port)?;
    let bound_port = listener.local_addr()?.port();
    let connections=Arc::new(AtomicUsize::new(0));
    Ok((bound_port, thread::spawn(move || loop {
        match listener.accept() {
            Ok((stream, from)) => {
                if !enabled.load(Ordering::Relaxed) || !is_private_or_local(from.ip()) { continue; }
                if connections.fetch_add(1,Ordering::SeqCst)>=4 {connections.fetch_sub(1,Ordering::SeqCst);continue;}
                let connections=connections.clone();
                let paths = paths.clone();
                let active = Arc::clone(&active_host);
                let claims = claims.clone();
                thread::spawn(move || { let _ = handle_client(stream, paths, active, claims);connections.fetch_sub(1,Ordering::SeqCst); });
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    })))
}

pub fn claim_host_on_peer(
    ip: IpAddr,
    port: u16,
    server_id: &str,
    revision: u64,
    state_hash: &str,
    claimant: &str,
) -> io::Result<()> {
    if !valid_server_id(server_id)
        || claimant.is_empty() || claimant.len() > 96
        || state_hash.len() != 64 || !state_hash.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer host claim"));
    }
    let mut stream = connect(ip, port)?;
    write_json_frame(&mut stream, &Request::ClaimHost {
        server_id: server_id.to_string(),
        revision,
        state_hash: state_hash.to_string(),
        claimant: claimant.to_string(),
    })?;
    let response: ClaimResponse = read_json_frame(&mut stream)?;
    if response.ok { Ok(()) } else {
        Err(io::Error::new(io::ErrorKind::WouldBlock, if response.error.is_empty() { "host claim denied".into() } else { response.error }))
    }
}

pub fn release_host_on_peer(ip: IpAddr, port: u16, server_id: &str, claimant: &str) -> io::Result<()> {
    if !valid_server_id(server_id) || claimant.is_empty() || claimant.len() > 96 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer host release"));
    }
    let mut stream = connect(ip, port)?;
    write_json_frame(&mut stream, &Request::ReleaseHost { server_id: server_id.to_string(), claimant: claimant.to_string() })?;
    let response: ClaimResponse = read_json_frame(&mut stream)?;
    if response.ok { Ok(()) } else { Err(io::Error::new(io::ErrorKind::Other, response.error)) }
}

pub fn fetch_manifest(ip: IpAddr, port: u16, server_id: &str) -> io::Result<MultiServerManifest> {
    if !valid_server_id(server_id) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer id")); }
    let mut stream = connect(ip, port)?;
    write_json_frame(&mut stream, &Request::Manifest { server_id: server_id.to_string() })?;
    let response: ManifestResponse = read_json_frame(&mut stream)?;
    if !response.ok { return Err(io::Error::new(io::ErrorKind::PermissionDenied, response.error)); }
    let manifest = response.manifest.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing MultiServer manifest"))?;
    validate_manifest(&manifest)?;
    if manifest.server_id != server_id {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "MultiServer manifest belongs to another server"));
    }
    Ok(manifest)
}

pub fn synchronize_from_peer(
    paths: &AppPaths,
    instance: &Instance,
    ip: IpAddr,
    port: u16,
    server_id: &str,
    mut progress: impl FnMut(String, i32),
) -> io::Result<MultiServerRecord> {
    progress(crate::locale::tr("Получаем ревизию MultiServer").into(), 3);
    let manifest = fetch_manifest(ip, port, server_id)?;
    if manifest.minecraft != instance.minecraft_version || !manifest.loader.eq_ignore_ascii_case(instance.loader.label()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::locale::formatted("нужна сборка Minecraft {} · {}, выбрана {} · {}", &[format!("{}", manifest.minecraft), format!("{}", manifest.loader), format!("{}", instance.minecraft_version), format!("{}", instance.loader.label())], &[])));
    }
    if !manifest.loader_version.is_empty() {
        let local_loader = instance.loader_version.clone().unwrap_or_default();
        if !local_loader.is_empty() && local_loader != manifest.loader_version {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::locale::formatted("версия loader отличается: сервер {} / локально {}", &[format!("{}", manifest.loader_version), format!("{}", local_loader)], &[])));
        }
    }

    let local_mod_hash = instance_server_mod_hash(instance)?;
    if !manifest.server_mod_hash.is_empty() && local_mod_hash != manifest.server_mod_hash {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            crate::locale::tr("на двух компьютерах различается набор server-compatible модов. Сначала синхронизируй/обнови сборку, затем повтори MultiServer sync")));
    }

    let existing = load_record(paths, server_id).ok();
    if let Some(record) = &existing {
        if record.revision > manifest.revision {
            return Err(io::Error::new(io::ErrorKind::InvalidData, crate::locale::tr("локальная ревизия новее удалённой; автоматическое слияние запрещено")));
        }
    }
    let multi_dir = root(paths).join(server_id);
    let server_dir = multi_dir.join("server");
    fs::create_dir_all(&multi_dir)?;
    if !server_dir.is_dir() {
        let mut initial_settings = manifest.settings.clone();
        // RAM belongs to the machine, not to shared world state.
        initial_settings.memory_mb = 4096;
        builder::build_server_scaffold_at(paths, instance, &initial_settings, &server_dir)?;
    }
    // Executable mods are never received from the world-sync channel. Mirror
    // them from this PC's already installed/trusted instance instead. Do this
    // even when the world revision is already current so a damaged/stale local
    // server mods directory can be repaired by pressing Sync again.
    mirror_server_mods(instance,&server_dir)?;

    // Even when revision/hash are already equal, keep walking the manifest.
    // This makes the Sync button a real repair operation: missing/corrupted
    // world/config files are re-downloaded instead of trusting only metadata.
    let old_manifest = current_manifest(paths, server_id).ok();
    let old_by_path: HashMap<String, MultiServerFile> = old_manifest.as_ref()
        .map(|m| m.files.iter().cloned().map(|f| (f.relative_path.clone(), f)).collect())
        .unwrap_or_default();

    let stage = multi_dir.join(format!(".sync-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&stage)?;
    let total = manifest.files.len().max(1);
    let mut changed = Vec::new();
    let result = (|| -> io::Result<()> {
        for (index, file) in manifest.files.iter().enumerate() {
            let target = safe_destination(&server_dir, &file.relative_path)?;
            let current = target.is_file()
                && fs::metadata(&target).map(|m| m.len() == file.size).unwrap_or(false)
                && sha256_file(&target).map(|h| h.eq_ignore_ascii_case(&file.sha256)).unwrap_or(false);
            let percent = 8 + (((index as f64 / total as f64) * 82.0) as i32);
            if current {
                progress(crate::locale::formatted("Проверено {} · {}/{}", &[format!("{}", file.relative_path), format!("{}", index + 1), format!("{}", manifest.files.len())], &[]), percent);
                continue;
            }
            let staged = safe_destination(&stage, &file.relative_path)?;
            progress(crate::locale::formatted("Получаем {} · {}/{}", &[format!("{}", file.relative_path), format!("{}", index + 1), format!("{}", manifest.files.len())], &[]), percent);
            download_file(ip, port, &manifest, file, &staged)?;
            changed.push(file.relative_path.clone());
        }
        Ok(())
    })();
    if let Err(err) = result {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    progress(crate::locale::tr("Применяем проверенную ревизию").into(), 92);
    let new_paths: HashSet<&str> = manifest.files.iter().map(|f| f.relative_path.as_str()).collect();
    let removed=old_by_path.keys().filter(|path|!new_paths.contains(path.as_str())).cloned().collect::<Vec<_>>();
    commit_files(&server_dir,&stage,&changed,&removed,|_|Ok(()))?;
    let _ = fs::remove_dir_all(&stage);

    let mut local_settings = manifest.settings.clone();
    let previous_memory = builder::load_server_settings(&server_dir).memory_mb.max(1024);
    local_settings.memory_mb = previous_memory;
    builder::save_server_settings(&server_dir, &local_settings)?;
    // EULA acceptance intentionally remains local and is not part of the manifest.

    let record = MultiServerRecord {
        id: manifest.server_id.clone(),
        name: manifest.name.clone(),
        instance_id: instance.id.to_string(),
        instance_name: instance.name.clone(),
        minecraft: manifest.minecraft.clone(),
        loader: manifest.loader.clone(),
        loader_version: manifest.loader_version.clone(),
        revision: manifest.revision,
        updated_unix: manifest.updated_unix,
        last_host: manifest.last_host.clone(),
        state_hash: manifest.state_hash.clone(),
        server_mod_hash: manifest.server_mod_hash.clone(),
    };
    save_record(paths, &record)?;
    crate::core::files::atomic_write(&current_manifest_path(paths, server_id), &serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?)?;
    let history = revision_manifest_path(paths, server_id, manifest.revision);
    if let Some(parent) = history.parent() { fs::create_dir_all(parent)?; }
    if !history.exists() { fs::write(history, serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?)?; }
    progress(crate::locale::tr("MultiServer синхронизирован").into(), 100);
    Ok(record)
}

fn handle_client(mut stream: TcpStream, paths: AppPaths, active_host: Arc<Mutex<Option<String>>>, claims: HostClaimRegistry) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    match read_json_frame::<Request>(&mut stream)? {
        Request::Manifest { server_id } => {
            if active_host.lock().expect("multiserver host lock").as_deref() == Some(server_id.as_str()) {
                return write_json_frame(&mut stream, &ManifestResponse { ok: false, error: crate::locale::tr("сервер сейчас запущен; синхронизация доступна после корректной остановки").into(), manifest: None });
            }
            match current_manifest(&paths, &server_id) {
                Ok(manifest) => write_json_frame(&mut stream, &ManifestResponse { ok: true, error: String::new(), manifest: Some(manifest) }),
                Err(err) => write_json_frame(&mut stream, &ManifestResponse { ok: false, error: err.to_string(), manifest: None }),
            }
        }
        Request::File { server_id, revision, path, sha256 } => {
            if active_host.lock().expect("multiserver host lock").as_deref() == Some(server_id.as_str()) {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "server is active".into() });
            }
            let manifest = match current_manifest(&paths, &server_id) {
                Ok(value) if value.revision == revision => value,
                Ok(_) => return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "revision changed".into() }),
                Err(err) => return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: err.to_string() }),
            };
            let Some(expected) = manifest.files.iter().find(|f| f.relative_path == path && f.sha256.eq_ignore_ascii_case(&sha256)) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "file not present in manifest".into() });
            };
            let file_path = safe_destination(&server_root(&paths, &server_id), &expected.relative_path)?;
            if !fs::metadata(&file_path).is_ok_and(|m| m.is_file() && m.len() == expected.size)
                || !sha256_file(&file_path).is_ok_and(|h| h.eq_ignore_ascii_case(&expected.sha256)) {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "shared file changed; publish a new revision".into() });
            }
            let Ok(file) = File::open(file_path) else {
                return write_json_frame(&mut stream, &FileHeader { ok: false, size: 0, error: "shared file unavailable".into() });
            };
            write_json_frame(&mut stream, &FileHeader { ok: true, size: expected.size, error: String::new() })?;
            io::copy(&mut file.take(expected.size), &mut stream)?;
            Ok(())
        }
        Request::ClaimHost { server_id, revision, state_hash, claimant } => {
            if !valid_server_id(&server_id)
                || claimant.is_empty() || claimant.len() > 96
                || state_hash.len() != 64 || !state_hash.chars().all(|c| c.is_ascii_hexdigit())
            {
                return write_json_frame(&mut stream, &ClaimResponse { ok: false, owner: String::new(), error: "invalid host claim".into() });
            }
            let local_active = active_host.lock().expect("multiserver host lock").clone();
            if local_active.as_deref() == Some(server_id.as_str()) {
                return write_json_frame(&mut stream, &ClaimResponse { ok: false, owner: "active-local-host".into(), error: crate::locale::tr("эта копия уже является активным хостом").into() });
            }
            if let Ok(record) = load_record(&paths, &server_id) {
                if record.revision > revision {
                    return write_json_frame(&mut stream, &ClaimResponse { ok: false, owner: String::new(), error: crate::locale::formatted("локальная ревизия #{} новее #{}", &[format!("{}", record.revision), format!("{}", revision)], &[]) });
                }
                if record.revision == revision && !record.state_hash.is_empty() && !state_hash.is_empty() && record.state_hash != state_hash {
                    return write_json_frame(&mut stream, &ClaimResponse { ok: false, owner: String::new(), error: crate::locale::tr("одинаковый номер ревизии имеет другое содержимое; host lock отклонён").into() });
                }
            }
            let ok = claims.reserve(&server_id, &claimant);
            write_json_frame(&mut stream, &ClaimResponse {
                ok,
                owner: if ok { claimant } else { crate::locale::tr("другая заявка").into() },
                error: if ok { String::new() } else { crate::locale::tr("другой компьютер одновременно получает host lock; повтори запуск через несколько секунд").into() },
            })
        }
        Request::ReleaseHost { server_id, claimant } => {
            if !valid_server_id(&server_id) || claimant.is_empty() || claimant.len() > 96 {
                return write_json_frame(&mut stream, &ClaimResponse { ok: false, owner: String::new(), error: "invalid host release".into() });
            }
            claims.release(&server_id, &claimant);
            write_json_frame(&mut stream, &ClaimResponse { ok: true, owner: String::new(), error: String::new() })
        }
    }
}

/// Preserve old files with renames and roll back every touched path on failure.
/// The backup contains only changed/removed files; no full world copy is made.
fn commit_files(root:&Path,stage:&Path,changed:&[String],removed:&[String],before:impl Fn(usize)->io::Result<()>)->io::Result<()> {
    let backup=root.parent().ok_or_else(||io::Error::other("Missing server parent"))?.join("sync-recovery").join(uuid::Uuid::new_v4().to_string());
    let mut operations=changed.iter().map(|p|(p.clone(),true)).chain(removed.iter().map(|p|(p.clone(),false))).collect::<Vec<_>>();
    operations.sort_by(|a,b|a.0.cmp(&b.0));operations.dedup_by(|a,b|a.0==b.0);
    for (relative,replace) in &operations {
        let target=safe_destination(root,relative)?;
        if target.is_dir(){return Err(io::Error::other("A directory occupies a managed file path"));}
        if *replace&&!safe_destination(stage,relative)?.is_file(){return Err(io::Error::other("Missing verified staged file"));}
    }
    fs::create_dir_all(&backup)?;
    crate::core::files::atomic_write(&backup.join("journal.json"),&serde_json::to_vec_pretty(&operations).map_err(io::Error::other)?)?;
    let mut touched=Vec::new();
    let outcome=(||{
        for (index,(relative,replace)) in operations.iter().enumerate() {
            before(index)?;
            let target=safe_destination(root,relative)?;
            let original=backup.join(relative);
            let existed=target.exists();
            if existed {if let Some(parent)=original.parent(){fs::create_dir_all(parent)?;}fs::rename(&target,&original)?;}
            touched.push((relative.clone(),existed));
            if *replace {if let Some(parent)=target.parent(){fs::create_dir_all(parent)?;}fs::rename(safe_destination(stage,relative)?,&target)?;}
        }
        Ok::<(),io::Error>(())
    })();
    if let Err(error)=outcome {
        let mut rollback_error=None;
        for (relative,existed) in touched.iter().rev() {
            let restore=(||{let target=safe_destination(root,relative)?;if target.is_file(){fs::remove_file(&target)?;}if *existed {fs::rename(backup.join(relative),target)?;}Ok::<(),io::Error>(())})();
            if let Err(error)=restore {rollback_error=Some(error);}
        }
        return Err(io::Error::other(format!("{error}; recovery: {}{}",backup.display(),rollback_error.map(|e|format!("; rollback error: {e}")).unwrap_or_default())));
    }
    crate::core::files::atomic_write(&backup.join("complete"),b"Previous files retained for manual recovery\n")?;
    Ok(())
}
pub(crate) fn probe_commit(root:&Path)->io::Result<()> {
    let server=root.join("server");let stage=root.join("stage");
    fs::create_dir_all(server.join("world"))?;fs::create_dir_all(stage.join("world"))?;
    fs::write(server.join("world/a.dat"),b"original-a")?;fs::write(server.join("world/b.dat"),b"original-b")?;
    fs::write(stage.join("world/a.dat"),b"updated-a")?;fs::write(stage.join("world/b.dat"),b"updated-b")?;
    let changed=vec!["world/a.dat".into(),"world/b.dat".into()];
    assert!(commit_files(&server,&stage,&changed,&[],|index|if index==1{Err(io::Error::other("Injected commit failure"))}else{Ok(())}).is_err());
    assert_eq!(fs::read(server.join("world/a.dat"))?,b"original-a");
    assert_eq!(fs::read(server.join("world/b.dat"))?,b"original-b");
    fs::write(stage.join("world/a.dat"),b"updated-a")?;
    commit_files(&server,&stage,&changed,&[],|_|Ok(()))?;
    assert_eq!(fs::read(server.join("world/a.dat"))?,b"updated-a");assert_eq!(fs::read(server.join("world/b.dat"))?,b"updated-b");
    Ok(())
}

fn download_file(ip: IpAddr, port: u16, manifest: &MultiServerManifest, file: &MultiServerFile, target: &Path) -> io::Result<()> {
    for attempt in 0..3 {
        crate::downloads::check().map_err(io::Error::other)?;
        match download_file_once(ip,port,manifest,file,target) {
            Ok(())=>return Ok(()),
            Err(error) if attempt<2 && matches!(error.kind(),io::ErrorKind::TimedOut|io::ErrorKind::UnexpectedEof|io::ErrorKind::ConnectionReset|io::ErrorKind::ConnectionAborted|io::ErrorKind::WouldBlock)=>{
                thread::sleep(Duration::from_millis(300*(attempt+1)));
            },
            Err(error)=>return Err(error),
        }
    }
    unreachable!()
}
fn download_file_once(ip: IpAddr, port: u16, manifest: &MultiServerManifest, file: &MultiServerFile, target: &Path) -> io::Result<()> {
    let mut stream = connect(ip, port)?;
    write_json_frame(&mut stream, &Request::File {
        server_id: manifest.server_id.clone(),
        revision: manifest.revision,
        path: file.relative_path.clone(),
        sha256: file.sha256.clone(),
    })?;
    let header: FileHeader = read_json_frame(&mut stream)?;
    if !header.ok { return Err(io::Error::new(io::ErrorKind::PermissionDenied, header.error)); }
    if header.size != file.size || header.size > MAX_FILE_SIZE { return Err(io::Error::new(io::ErrorKind::InvalidData, "remote file size mismatch")); }
    if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
    let mut out = File::create(target)?;
    let mut remaining = file.size;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    while remaining > 0 {
        crate::downloads::check().map_err(io::Error::other)?;
        let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
        let got = stream.read(&mut buf[..want])?;
        if got == 0 { return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "peer closed MultiServer transfer")); }
        hasher.update(&buf[..got]);
        out.write_all(&buf[..got])?;
        remaining -= got as u64;
    }
    out.flush()?;
    let actual = hex::encode(hasher.finalize());
    if !actual.eq_ignore_ascii_case(&file.sha256) {
        let _ = fs::remove_file(target);
        return Err(io::Error::new(io::ErrorKind::InvalidData, "SHA-256 verification failed"));
    }
    Ok(())
}

fn collect_managed_files(server_dir: &Path) -> io::Result<Vec<MultiServerFile>> {
    let mut files = Vec::new();
    let mut total = 0u64;
    if !server_dir.is_dir() { return Ok(files); }
    for entry in WalkDir::new(server_dir).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        if !entry.file_type().is_file() || entry.file_type().is_symlink() { continue; }
        let relative = entry.path().strip_prefix(server_dir).map_err(io::Error::other)?;
        let relative_text = relative.to_string_lossy().replace('\\', "/");
        if !is_managed_path(&relative_text) { continue; }
        let size = entry.metadata().map_err(io::Error::other)?.len();
        if size > MAX_FILE_SIZE { return Err(io::Error::new(io::ErrorKind::InvalidData, "MultiServer contains an oversized file")); }
        total = total.saturating_add(size);
        if total > MAX_STATE_SIZE || files.len() >= MAX_FILES {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "MultiServer state exceeds safety limits"));
        }
        files.push(MultiServerFile { relative_path: relative_text, size, sha256: sha256_file(entry.path())? });
    }
    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(files)
}

fn is_managed_path(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or("");
    if first == "config" || first == "defaultconfigs" || first == "kubejs" || first.starts_with("world") {
        return true;
    }
    if relative.contains('/') { return false; }
    matches!(relative,
        "whitelist.json" | "ops.json" | "banned-players.json" | "banned-ips.json" |
        "usercache.json" | "server-icon.png"
    )
}

fn copy_seed_state(source: &Path, destination: &Path) -> io::Result<()> {
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        if !entry.file_type().is_file() || entry.file_type().is_symlink() { continue; }
        let relative = entry.path().strip_prefix(source).map_err(io::Error::other)?;
        let relative_text = relative.to_string_lossy().replace('\\', "/");
        if !is_managed_path(&relative_text) { continue; }
        let target = destination.join(relative);
        if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
        fs::copy(entry.path(), target)?;
    }
    Ok(())
}

pub fn instance_server_mod_hash(instance: &Instance) -> io::Result<String> {
    let mods = instance.game_dir.join("mods");
    let mut rows = Vec::new();
    if mods.is_dir() {
        for entry in fs::read_dir(&mods)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() { continue; }
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.to_ascii_lowercase().starts_with(crate::cosmetics::INTERNAL_RUNTIME_MOD_PREFIX) { continue; }
            if !path.extension().and_then(|value| value.to_str()).is_some_and(|value| value.eq_ignore_ascii_case("jar")) { continue; }
            let include = match inspect_mod_jar(&path) {
                Ok(info) => info.environment != ModEnvironment::ClientOnly,
                Err(_) => true,
            };
            if !include { continue; }
            rows.push((entry.file_name().to_string_lossy().to_string(), sha256_file(&path)?));
        }
    }
    Ok(hash_mod_rows(rows))
}

pub fn current_server_mod_hash(paths: &AppPaths, server_id: &str) -> io::Result<String> {
    if !valid_server_id(server_id) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer id")); }
    server_mod_hash(&server_root(paths, server_id))
}

/// Rebuild the MultiServer executable mod directory from the already installed
/// local instance. World synchronization never downloads executable JARs from
/// another LAN peer, so the local instance remains the trust/source boundary.
/// If the bound instance itself changed, publishing here creates a new revision
/// before host-lock negotiation, making the modset change visible to peers.
pub fn refresh_server_mods_from_instance(
    paths: &AppPaths,
    server_id: &str,
    instance: &Instance,
    nickname: &str,
) -> io::Result<MultiServerRecord> {
    if !valid_server_id(server_id) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid MultiServer id")); }
    let expected = instance_server_mod_hash(instance)?;
    let server_dir = server_root(paths, server_id);
    let actual = server_mod_hash(&server_dir)?;
    if actual != expected {
        mirror_server_mods(instance,&server_dir)?;
        let repaired = server_mod_hash(&server_dir)?;
        if repaired != expected {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "server-compatible mod mirror hash mismatch"));
        }
    }
    // Publishing is cheap here: if the effective shared state is unchanged it
    // keeps the same revision; if the instance modset changed it atomically
    // creates the next revision before this PC can become host.
    publish_revision(paths, server_id, nickname)
}

/// Prepare and verify the replacement before changing the current server mod set.
fn mirror_server_mods(instance:&Instance,server:&Path)->io::Result<()> {
    let expected=instance_server_mod_hash(instance)?;
    if server_mod_hash(server)?==expected{return Ok(())}
    let root=server.parent().ok_or_else(||io::Error::other("Missing server parent"))?;
    let staging=tempfile::Builder::new().prefix(".mods-").tempdir_in(root)?;
    builder::prepare_mods(&instance.game_dir.join("mods"),&staging.path().join("mods"))?;
    if server_mod_hash(staging.path())?!=expected {return Err(io::Error::other("Prepared server mod set failed verification"));}
    let current=server.join("mods");
    if fs::symlink_metadata(&current).is_ok_and(|m|m.file_type().is_symlink()){return Err(io::Error::other("Server mods cannot be a symbolic link"));}
    let backup=root.join("sync-recovery").join(uuid::Uuid::new_v4().to_string());fs::create_dir_all(&backup)?;
    let previous=current.exists();if previous{fs::rename(&current,backup.join("mods"))?;}
    if let Err(error)=fs::rename(staging.path().join("mods"),&current) {
        if previous {fs::rename(backup.join("mods"),&current)?;}
        return Err(error);
    }
    Ok(())
}
fn server_mod_hash(server_dir: &Path) -> io::Result<String> {
    let mods = server_dir.join("mods");
    let mut rows = Vec::new();
    if mods.is_dir() {
        for entry in fs::read_dir(&mods)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() { continue; }
            if !path.extension().and_then(|value| value.to_str()).is_some_and(|value| value.eq_ignore_ascii_case("jar")) { continue; }
            rows.push((entry.file_name().to_string_lossy().to_string(), sha256_file(&path)?));
        }
    }
    Ok(hash_mod_rows(rows))
}

fn hash_mod_rows(mut rows: Vec<(String, String)>) -> String {
    rows.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    let mut hasher = Sha256::new();
    for (name, hash) in rows {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(hash.as_bytes());
        hasher.update([0]);
    }
    hex::encode(hasher.finalize())
}

fn state_hash(settings: &ServerSettings, files: &[MultiServerFile], server_mod_hash: &str) -> io::Result<String> {
    let mut shared_settings = settings.clone();
    // RAM is a local machine preference and must not create a world revision.
    shared_settings.memory_mb = 0;
    let bytes = serde_json::to_vec(&(shared_settings, server_mod_hash, files)).map_err(io::Error::other)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn validate_manifest(manifest: &MultiServerManifest) -> io::Result<()> {
    if manifest.protocol != PROTOCOL
        || !valid_server_id(&manifest.server_id)
        || manifest.name.is_empty() || manifest.name.len() > 128
        || manifest.instance_name.len() > 128
        || manifest.minecraft.is_empty() || manifest.minecraft.len() > 32
        || manifest.loader.is_empty() || manifest.loader.len() > 32
        || manifest.loader_version.len() > 64
        || manifest.last_host.len() > 48
        || manifest.state_hash.len() != 64
        || !manifest.state_hash.chars().all(|c| c.is_ascii_hexdigit())
        || manifest.server_mod_hash.len() != 64
        || !manifest.server_mod_hash.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid MultiServer manifest"));
    }
    if manifest.files.len() > MAX_FILES { return Err(io::Error::new(io::ErrorKind::InvalidData, "too many MultiServer files")); }
    let mut total = 0u64;
    let mut seen = HashSet::new();
    for file in &manifest.files {
        if !is_managed_path(&file.relative_path) || sanitize_relative(&file.relative_path).is_none() || file.sha256.len() != 64 || !file.sha256.chars().all(|c| c.is_ascii_hexdigit()) || file.size > MAX_FILE_SIZE || !seen.insert(file.relative_path.clone()) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "unsafe file in MultiServer manifest"));
        }
        total = total.saturating_add(file.size);
        if total > MAX_STATE_SIZE { return Err(io::Error::new(io::ErrorKind::InvalidData, "MultiServer state too large")); }
    }
    if total != manifest.total_size { return Err(io::Error::new(io::ErrorKind::InvalidData, "MultiServer total size mismatch")); }
    Ok(())
}

fn safe_destination(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let relative = sanitize_relative(relative).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unsafe MultiServer path"))?;
    let target = root.join(&relative);
    let parent = target.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing parent"))?;
    fs::create_dir_all(parent)?;
    let root_canon = fs::canonicalize(root)?;
    let parent_canon = fs::canonicalize(parent)?;
    if !parent_canon.starts_with(&root_canon) { return Err(io::Error::new(io::ErrorKind::PermissionDenied, "MultiServer path escaped root")); }
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() { return Err(io::Error::new(io::ErrorKind::PermissionDenied, "symlink destination rejected")); }
    }
    Ok(target)
}

fn sanitize_relative(relative: &str) -> Option<PathBuf> {
    if relative.is_empty() || relative.len() > 512 || relative.contains('\0') || relative.contains('\\') { return None; }
    let path = Path::new(relative);
    if path.is_absolute() || path.components().any(|part| !matches!(part, Component::Normal(_))) { return None; }
    Some(path.to_path_buf())
}

fn remove_file_or_dir(path: &Path) -> io::Result<()> {
    if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
}

fn valid_server_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn connect(ip: IpAddr, port: u16) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_secs(8))?;
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    Ok(stream)
}

fn write_json_frame<T: Serialize>(stream: &mut TcpStream, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.is_empty() || bytes.len() > MAX_JSON { return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid JSON frame size")); }
    crate::network::write_lan_frame(stream,&(bytes.len() as u32).to_be_bytes(),&bytes)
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
