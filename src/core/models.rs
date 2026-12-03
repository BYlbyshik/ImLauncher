use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LoaderKind {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    Unknown,
}

impl LoaderKind {
    pub fn from_text(value: &str) -> Self {
        let lower = value.to_ascii_lowercase().replace(['_', '-', ' '], "");
        if lower.contains("neoforge") {
            Self::NeoForge
        } else if lower.contains("forge") {
            Self::Forge
        } else if lower.contains("fabric") {
            Self::Fabric
        } else if lower.contains("quilt") {
            Self::Quilt
        } else if lower.contains("vanilla") || lower == "minecraft" {
            Self::Vanilla
        } else {
            Self::Unknown
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Vanilla => "Vanilla",
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
            Self::Unknown => crate::locale::tr("Неизвестно"),
        }
    }

    pub fn modrinth_slug(&self) -> Option<&'static str> {
        match self {
            Self::Fabric => Some("fabric"),
            Self::Quilt => Some("quilt"),
            Self::Forge => Some("forge"),
            Self::NeoForge => Some("neoforge"),
            _ => None,
        }
    }

    pub fn accent(&self) -> &'static str {
        match self {
            Self::Fabric => "Fabric",
            Self::Quilt => "Quilt",
            Self::Forge => "Forge",
            Self::NeoForge => "NeoForge",
            Self::Vanilla => "Vanilla",
            Self::Unknown => "Custom",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledMod {
    pub file_name: String,
    pub display_name: String,
    pub mod_id: Option<String>,
    #[serde(default)]
    pub display_version: Option<String>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub sha512: Option<String>,
    pub environment: ModEnvironment,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModEnvironment {
    ClientAndServer,
    ClientOnly,
    ServerOnly,
    Unknown,
}

impl ModEnvironment {
    pub fn label(self) -> &'static str {
        match self {
            Self::ClientAndServer => crate::locale::tr("Клиент + сервер"),
            Self::ClientOnly => crate::locale::tr("Только клиент"),
            Self::ServerOnly => crate::locale::tr("Только сервер"),
            Self::Unknown => crate::locale::tr("Среда не указана"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchSettings {
    pub garbage_collector: GarbageCollectorSettings,
    pub use_launcher_settings: bool,
    pub advanced: bool,
    pub extra_jvm_args: String,
    pub graphics: GameGraphics,
    /// 0 means "use the compatibility default" and is used while migrating
    /// instance.json files created by older alpha versions.
    pub min_memory_mb: u32,
    pub max_memory_mb: u32,
    pub resolution_width: u32,
    pub resolution_height: u32,
    pub fullscreen: bool,
    /// "auto" or "custom". Kept as a string to make future UI presets
    /// backwards compatible without changing the instance schema.
    pub java_mode: String,
    pub java_path: Option<PathBuf>,
    /// "balanced", "smooth" or "memory".
    pub gc_preset: String,
    /// Allows the user to deliberately exceed the normal 80% RAM safety cap.
    /// Off by default and enabled only after an explicit warning in the UI.
    pub allow_unsafe_memory: bool,
    /// Empty means the first local profile in ImLauncher.
    pub profile_name: String,
}

impl Default for LaunchSettings {
    fn default() -> Self {
        Self {
            garbage_collector: GarbageCollectorSettings::default(),
            use_launcher_settings: true,
            advanced: false,
            extra_jvm_args: String::new(),
            graphics: GameGraphics::default(),
            min_memory_mb: 1024,
            max_memory_mb: 0,
            resolution_width: 1280,
            resolution_height: 720,
            fullscreen: false,
            java_mode: "auto".into(),
            java_path: None,
            gc_preset: "balanced".into(),
            allow_unsafe_memory: false,
            profile_name: String::new(),
        }
    }
}

#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(default)]
pub struct GarbageCollectorSettings {
    pub collector:String,
    pub pause_ms:u32,
    pub parallel_threads:u32,
    pub concurrent_threads:u32,
    pub string_deduplication:bool,
    pub pre_touch:bool,
    pub disable_explicit_gc:bool,
    pub generational:bool,
    pub custom_enabled:bool,
    pub custom_args:String,
}
impl Default for GarbageCollectorSettings {
    fn default()->Self{Self{collector:"auto".into(),pause_ms:0,parallel_threads:0,concurrent_threads:0,string_deduplication:false,pre_touch:false,disable_explicit_gc:false,generational:true,custom_enabled:false,custom_args:String::new()}}
}

impl LaunchSettings {
    pub fn imported(memory_mb: u32, java_path: Option<PathBuf>) -> Self {
        Self {
            use_launcher_settings: true,
            max_memory_mb: memory_mb.max(1024),
            java_mode: if java_path.is_some() { "custom".into() } else { "auto".into() },
            java_path,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GameGraphics {
    pub render_distance: u32,
    pub simulation_distance: u32,
    pub max_fps: u32,
    pub vsync: bool,
    pub fancy: bool,
    pub clouds: bool,
    pub entity_shadows: bool,
    pub particles: u32,
    pub mipmap_levels: u32,
    pub entity_distance_percent: u32,
}
impl Default for GameGraphics {
    fn default() -> Self { Self { render_distance: 12, simulation_distance: 8, max_fps: 120, vsync: true, fancy: true, clouds: true, entity_shadows: true, particles: 0, mipmap_levels: 4, entity_distance_percent: 100 } }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Instance {
    pub id: Uuid,
    pub name: String,
    pub minecraft_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub game_dir: PathBuf,
    pub icon_path: Option<PathBuf>,
    /// Legacy alpha fields kept for transparent migration.
    pub java_path: Option<PathBuf>,
    pub memory_mb: u32,
    #[serde(default)]
    pub launch: LaunchSettings,
    pub source: InstanceSource,
    #[serde(default)]
    pub mods: Vec<InstalledMod>,
}

impl Instance {
    pub fn effective_launch_settings(&self) -> LaunchSettings {
        let mut settings = self.launch.clone();
        if settings.max_memory_mb == 0 {
            settings.max_memory_mb = self.memory_mb.max(1024);
        }
        if settings.min_memory_mb == 0 {
            settings.min_memory_mb = 1024.min(settings.max_memory_mb);
        }
        if settings.min_memory_mb > settings.max_memory_mb {
            settings.min_memory_mb = settings.max_memory_mb;
        }
        if settings.resolution_width < 640 {
            settings.resolution_width = 1280;
        }
        if settings.resolution_height < 360 {
            settings.resolution_height = 720;
        }
        if settings.java_path.is_none() {
            settings.java_path = self.java_path.clone();
        }
        if settings.java_mode.trim().is_empty() {
            settings.java_mode = if settings.java_path.is_some() { "custom".into() } else { "auto".into() };
        }
        if settings.gc_preset.trim().is_empty() {
            settings.gc_preset = "balanced".into();
        }
        settings
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceSource {
    Native,
    Imported { launcher: String, original_path: PathBuf },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CosmeticSelection {
    /// "wide" = Steve arms, "slim" = Alex arms.
    pub model: String,
    pub skin_hash: String,
    /// Local revision used by ImLink skin sync.
    pub revision: u64,
}

impl Default for CosmeticSelection {
    fn default() -> Self {
        Self { model: "wide".into(), skin_hash: String::new(), revision: 0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineProfile {
    pub id: Uuid,
    pub name: String,
    pub minecraft_uuid: String,
    #[serde(default)]
    pub cosmetics: CosmeticSelection,
}

impl OfflineProfile {
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        let digest = md5::compute(format!("OfflinePlayer:{name}"));
        let mut bytes = digest.0;
        bytes[6] = (bytes[6] & 0x0f) | 0x30;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let minecraft_uuid = Uuid::from_bytes(bytes).to_string();
        Self { id: Uuid::new_v4(), name, minecraft_uuid, cosmetics: CosmeticSelection::default() }
    }
}
