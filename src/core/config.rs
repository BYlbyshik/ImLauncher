use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use super::{models::{Instance, OfflineProfile}, paths::AppPaths};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub auto_updates: bool,
    pub language: String,
    pub setup_completed: bool,
    pub game: super::models::LaunchSettings,
    pub runtime: RuntimeSettings,
    pub content: ContentSettings,
    pub imlink: ImLinkSettings,
    pub downloads: DownloadSettings,
    pub versions: VersionSettings,
    pub appearance: AppearanceSettings,
    pub network: NetworkSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeSettings {
    pub low_power_while_game_running: bool,
    pub minimize_on_launch: bool,
    pub lower_launcher_priority: bool,
    pub pause_background_scans: bool,
    pub restore_after_game: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContentSettings {
    pub active_provider: String,
    pub curseforge_first: bool,
    pub modrinth_api_base: String,
    pub modrinth_black_site: String,
    pub mirror_api_base: Option<String>,
    pub user_agent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ImLinkSettings {
    pub enabled: bool,
    pub lan_skins: bool,
    pub show_playing: bool,
    pub show_pack_name: bool,
    pub show_joinable_session: bool,
    pub network_name: String,
    pub discovery_port: u16,
    pub friends: Vec<ImLinkFriend>,
    pub pending_friend_requests: Vec<ImLinkPendingFriendRequest>,
    pub groups: Vec<ImLinkGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ImLinkFriend {
    pub address: String,
    pub nickname: String,
    pub profile_id: String,
    pub added_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ImLinkPendingFriendRequest {
    pub request_id: String,
    pub address: String,
    pub nickname: String,
    pub created_unix: u64,
    pub profile_id:String,
    pub social_port:Option<u16>,
    pub delivered:bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImLinkGroupMember {
    pub address: String,
    pub nickname: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImLinkGroup {
    pub id: String,
    pub name: String,
    pub members: Vec<ImLinkGroupMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    pub parallel_downloads: u8,
    pub bandwidth_limit_kib: u32,
}


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub preset: String,
    pub primary: String,
    pub background: String,
    pub panel: String,
    pub surface: String,
    pub border: String,
    pub text: String,
    pub muted: String,
    pub danger: String,
    pub warning: String,
    pub cyan: String,
    pub violet: String,
    pub background_image_enabled: bool,
    pub background_image_path: String,
    pub background_dim_percent: u8,
    pub ui_transparency_percent: u8,
    pub background_fit: String,
}


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkSettings {
    pub zapret_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VersionSettings {
    pub show_releases: bool,
    pub show_snapshots: bool,
    pub show_old_beta: bool,
    pub show_old_alpha: bool,
}

impl ContentSettings {
    pub fn active_api_base(&self) -> &str {
        if self.active_provider == "modrinth_black" {
            if let Some(base) = self.mirror_api_base.as_deref() {
                return base;
            }
        }
        &self.modrinth_api_base
    }

    pub fn active_provider_label(&self) -> &'static str {
        if self.active_provider == "modrinth_black" { crate::locale::tr("Каталог модов") } else { crate::locale::tr("Каталог модов") }
    }
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            low_power_while_game_running: true,
            minimize_on_launch: true,
            lower_launcher_priority: true,
            pause_background_scans: true,
            restore_after_game: true,
        }
    }
}

impl Default for ContentSettings {
    fn default() -> Self {
        Self {
            active_provider: "modrinth_black".into(),
            curseforge_first: false,
            modrinth_api_base: "https://api.modrinth.com/v2".into(),
            modrinth_black_site: "https://modrinth.black".into(),
            mirror_api_base: None,
            user_agent: concat!("ImLauncher/", env!("CARGO_PKG_VERSION")).into(),
        }
    }
}

impl Default for ImLinkSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            lan_skins: true,
            show_playing: true,
            show_pack_name: true,
            show_joinable_session: true,
            network_name: "Player".into(),
            discovery_port: 48888,
            friends: Vec::new(),
            pending_friend_requests: Vec::new(),
            groups: Vec::new(),
        }
    }
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self { parallel_downloads: 8, bandwidth_limit_kib: 0 }
    }
}


impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            preset: "graphite".into(),
            primary: "#A4E3AD".into(),
            background: "#111318".into(),
            panel: "#1B1F27".into(),
            surface: "#15191F".into(),
            border: "#303640".into(),
            text: "#EDF1F7".into(),
            muted: "#939CA9".into(),
            danger: "#B95A4F".into(),
            warning: "#F4C55E".into(),
            cyan: "#5CC8D9".into(),
            violet: "#A777D7".into(),
            background_image_enabled: false,
            background_image_path: String::new(),
            background_dim_percent: 48,
            ui_transparency_percent: 8,
            background_fit: "cover".into(),
        }
    }
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self { zapret_path: String::new() }
    }
}

impl Default for VersionSettings {
    fn default() -> Self {
        Self {
            show_releases: true,
            show_snapshots: false,
            show_old_beta: false,
            show_old_alpha: false,
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: "ru".into(),
            setup_completed: false,
            auto_updates: true,
            game: super::models::LaunchSettings { max_memory_mb: 4096, use_launcher_settings: false, ..Default::default() },
            runtime: RuntimeSettings::default(),
            content: ContentSettings::default(),
            imlink: ImLinkSettings::default(),
            downloads: DownloadSettings::default(),
            versions: VersionSettings::default(),
            appearance: AppearanceSettings::default(),
            network: NetworkSettings::default(),
        }
    }
}

impl AppConfig {
    pub fn load_or_create(paths: &AppPaths) -> io::Result<Self> {
        let file = paths.settings_file();
        if file.exists() {
            let bytes = fs::read(&file)?;
            if let Ok(cfg) = serde_json::from_slice(&bytes) {
                return Ok(cfg);
            }
            super::files::preserve_damaged(&file)?;
        }
        let cfg = Self::default();
        cfg.save(paths)?;
        Ok(cfg)
    }

    pub fn save(&self, paths: &AppPaths) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        super::files::atomic_write(&paths.settings_file(), &bytes)
    }
}

// A background scan must not recreate metadata after the user removed a build.
pub(crate) static INSTANCE_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub(crate) fn removed_instance_marker(paths: &AppPaths, id: uuid::Uuid) -> PathBuf {
    paths.root.join("removed-instances").join(id.to_string())
}

#[derive(Debug,serde::Serialize)]
pub struct InstanceReadIssue {pub file:PathBuf,pub error:String}
pub struct InstanceReadReport {pub instances:Vec<Instance>,pub issues:Vec<InstanceReadIssue>}
pub fn read_instances_report(paths:&AppPaths)->io::Result<InstanceReadReport>{
 let mut report=InstanceReadReport{instances:vec![],issues:vec![]};if !paths.instances.exists(){return Ok(report)}
 for entry in fs::read_dir(&paths.instances)?{
  let entry=match entry{Ok(v)=>v,Err(e)=>{report.issues.push(InstanceReadIssue{file:paths.instances.clone(),error:e.to_string()});continue}};
  let file=entry.path().join("instance.json");if !file.is_file(){continue}
  let result=(||->Result<Instance,String>{
   if fs::metadata(&file).map_err(|e|e.to_string())?.len()>16*1024*1024{return Err(crate::locale::tr("Запись сборки больше 16 MiB").into())}
   let bytes=fs::read(&file).map_err(|e|e.to_string())?;
   serde_json::from_slice::<Instance>(bytes.strip_prefix(&[239,187,191]).unwrap_or(&bytes)).map_err(|e|e.to_string())
  })();
  match result{Ok(i)=>if !removed_instance_marker(paths,i.id).exists(){report.instances.push(i)},Err(error)=>report.issues.push(InstanceReadIssue{file,error})}
 }
 report.instances.sort_by(|a,b|a.name.to_lowercase().cmp(&b.name.to_lowercase()));Ok(report)
}
pub fn load_instances(paths:&AppPaths)->io::Result<Vec<Instance>>{read_instances_report(paths).map(|r|r.instances)}

pub fn save_instance(paths: &AppPaths, instance: &Instance) -> io::Result<PathBuf> {
    let _guard = INSTANCE_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if removed_instance_marker(paths, instance.id).exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, crate::locale::tr("Сборка удалена; фоновое сохранение отменено")));
    }
    let root = paths.instances.join(instance.id.to_string());
    fs::create_dir_all(&root)?;
    let file = root.join("instance.json");
    let bytes = serde_json::to_vec_pretty(instance)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    super::files::atomic_write(&file, &bytes)?;
    Ok(file)
}


/// Save recovered identity without overwriting settings changed by the user during the scan.
pub fn merge_instance_identity(paths: &AppPaths, observed: &Instance, repaired: &Instance) -> io::Result<Instance> {
    let _guard = INSTANCE_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if observed.id != repaired.id || removed_instance_marker(paths, observed.id).exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, crate::locale::tr("Сборка удалена; восстановление отменено")));
    }
    let file = paths.instances.join(observed.id.to_string()).join("instance.json");
    if fs::metadata(&file)?.len() > 16*1024*1024 { return Err(io::Error::new(io::ErrorKind::InvalidData,crate::locale::tr("Слишком большие метаданные сборки"))); }
    let bytes=fs::read(&file)?;
    let mut current: Instance = serde_json::from_slice(bytes.strip_prefix(&[239,187,191]).unwrap_or(&bytes)).map_err(|e|io::Error::new(io::ErrorKind::InvalidData,e))?;
    if current.game_dir != observed.game_dir || current.minecraft_version != observed.minecraft_version
        || current.loader != observed.loader || current.loader_version != observed.loader_version { return Ok(current); }
    current.minecraft_version = repaired.minecraft_version.clone();
    current.loader = repaired.loader.clone();
    current.loader_version = repaired.loader_version.clone();
    super::files::atomic_write(&file, &serde_json::to_vec_pretty(&current).map_err(|e|io::Error::new(io::ErrorKind::InvalidData,e))?)?;
    Ok(current)
}

pub fn load_profiles(paths: &AppPaths) -> io::Result<Vec<OfflineProfile>> {
    let file = paths.profiles_file();
    if !file.is_file() {
        return Ok(Vec::new());
    }
    let bytes = fs::read(file)?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn save_profiles(paths: &AppPaths, profiles: &[OfflineProfile]) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(profiles)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    super::files::atomic_write(&paths.profiles_file(), &bytes)
}

pub fn merge_offline_profile_names(paths: &AppPaths, names: impl IntoIterator<Item = String>) -> io::Result<usize> {
    let mut profiles = load_profiles(paths)?;
    let mut added = 0usize;
    for name in names {
        let name = name.trim();
        if name.is_empty() || profiles.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        profiles.push(OfflineProfile::new(name));
        added += 1;
    }
    save_profiles(paths, &profiles)?;
    Ok(added)
}
