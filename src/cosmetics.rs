pub mod catalog;
pub mod lan_runtime;
pub mod render3d;

use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use image::{DynamicImage, ImageFormat, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::core::{
    models::{CosmeticSelection, LoaderKind, OfflineProfile},
    paths::AppPaths,
};

pub const MIN_MINECRAFT_VERSION: &str = "1.16.5";

#[derive(Debug, Clone)]
pub struct RuntimeSupport {
    pub supported: bool,
    pub label: String,
    pub adapter: String,
}

pub fn runtime_support(version: &str, loader: &LoaderKind) -> RuntimeSupport {
    let Some(family) = runtime_family(version) else {
        return RuntimeSupport {
            supported: false,
            label: crate::locale::formatted("Скины поддерживаются с Minecraft {MIN_MINECRAFT_VERSION}", &[], &[("MIN_MINECRAFT_VERSION", format!("{}", MIN_MINECRAFT_VERSION))]),
            adapter: "unsupported".into(),
        };
    };
    if !matches!(loader,LoaderKind::Vanilla)&&!lan_runtime::supports(version,loader){
        return RuntimeSupport{supported:false,label:crate::locale::formatted("{} · Minecraft {version}: автоматический модуль скинов не добавляется для неподтверждённой версии", &[format!("{}", loader.label())], &[("version", format!("{}", version))]),adapter:"unsupported".into()};
    }
    let (loader_id, loader_label) = match loader {
        LoaderKind::Vanilla => ("vanilla-skin-bridge", "Vanilla skin bridge"),
        LoaderKind::Forge => ("forge", "Forge adapter"),
        LoaderKind::Fabric => ("fabric", "Fabric adapter"),
        LoaderKind::Quilt => ("quilt", "Quilt adapter"),
        LoaderKind::NeoForge => ("neoforge", "NeoForge adapter"),
        LoaderKind::Unknown => ("universal-inject", "Universal injection"),
    };
    RuntimeSupport {
        supported: true,
        label: crate::locale::formatted("{loader_label} · ветка {family} · Minecraft {version}", &[], &[("loader_label", format!("{}", loader_label)), ("family", format!("{}", family)), ("version", format!("{}", version))]),
        adapter: format!("{loader_id}/{family}"),
    }
}

pub fn supports_minecraft_version(version: &str) -> bool {
    runtime_family(version).is_some()
}

pub fn runtime_family(version: &str) -> Option<&'static str> {
    let (major, minor, patch) = parse_version(version)?;
    if (major, minor, patch) < (1, 16, 5) { return None; }
    if major == 1 && minor == 16 { return Some("1.16.5"); }
    if major == 1 && (17..=18).contains(&minor) { return Some("1.17-1.18.2"); }
    if major == 1 && minor == 19 { return Some("1.19-1.19.4"); }
    if major == 1 && minor == 20 { return Some("1.20-1.20.6"); }
    if major > 1 || (major == 1 && minor >= 21) { return Some("1.21+"); }
    None
}

fn parse_version(version: &str) -> Option<(u32, u32, u32)> {
    let clean = version.trim_start_matches(|c: char| !c.is_ascii_digit());
    let mut it = clean.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty());
    let major = it.next()?.parse().ok()?;
    let minor = it.next().unwrap_or("0").parse().ok()?;
    let patch = it.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn ensure_primary_profile(paths: &AppPaths, fallback_name: &str) -> io::Result<OfflineProfile> {
    let mut profiles = crate::core::config::load_profiles(paths)?;
    if let Some(profile) = profiles.first().cloned() {
        return Ok(profile);
    }
    let name = if crate::is_valid_minecraft_username(fallback_name) { fallback_name } else { "Player" };
    let profile = OfflineProfile::new(name);
    profiles.push(profile.clone());
    crate::core::config::save_profiles(paths, &profiles)?;
    Ok(profile)
}

pub fn save_primary_profile(paths: &AppPaths, profile: &OfflineProfile) -> io::Result<()> {
    let mut profiles = crate::core::config::load_profiles(paths)?;
    if profiles.is_empty() {
        profiles.push(profile.clone());
    } else {
        profiles[0] = profile.clone();
    }
    crate::core::config::save_profiles(paths, &profiles)
}

pub fn import_skin(paths: &AppPaths, source: &Path) -> Result<String, String> {
    let bytes = fs::read(source).map_err(|e| crate::locale::formatted("Не удалось прочитать скин: {e}", &[], &[("e", format!("{}", e))]))?;
    import_skin_bytes(paths, &bytes)
}

pub fn import_skin_bytes(paths: &AppPaths, bytes: &[u8]) -> Result<String, String> {
    if bytes.len()>4*1024*1024 {return Err(crate::locale::tr("PNG скина превышает 4 МБ").into());}
    let dimensions=image::ImageReader::with_format(std::io::Cursor::new(bytes),ImageFormat::Png).into_dimensions().map_err(|_|crate::locale::tr("Не удалось прочитать PNG скина"))?;
    if dimensions!=(64,64)&&dimensions!=(64,32){return Err(crate::locale::formatted("Нужен Minecraft skin 64x64 PNG (также принимается legacy 64x32), получено {}x{}", &[format!("{}", dimensions.0), format!("{}", dimensions.1)], &[]));}
    let mut image = image::load_from_memory_with_format(bytes, ImageFormat::Png)
        .map_err(|_| crate::locale::tr("Скин должен быть PNG").to_string())?
        .to_rgba8();
    let (w, h) = image.dimensions();
    if (w, h) == (64, 32) {
        let mut converted = RgbaImage::new(64, 64);
        imageops::overlay(&mut converted, &image, 0, 0);
        // Legacy textures reuse the right arm and leg. Mirror all six faces
        // into the modern left-limb slots instead of leaving half the body blank.
        for (sx,sy,w,h,dx,dy) in [
            (4,16,4,4,20,48),(8,16,4,4,24,48),(8,20,4,12,16,52),(4,20,4,12,20,52),(0,20,4,12,24,52),(12,20,4,12,28,52),
            (44,16,4,4,36,48),(48,16,4,4,40,48),(48,20,4,12,32,52),(44,20,4,12,36,52),(40,20,4,12,40,52),(52,20,4,12,44,52),
        ] {
            let face=imageops::crop_imm(&image,sx,sy,w,h).to_image();
            imageops::overlay(&mut converted,&imageops::flip_horizontal(&face),dx,dy);
        }
        image = converted;
    } else if (w, h) != (64, 64) {
        return Err(crate::locale::formatted("Нужен Minecraft skin 64x64 PNG (также принимается legacy 64x32), получено {w}x{h}", &[], &[("w", format!("{}", w)), ("h", format!("{}", h))]));
    }
    let mut encoded = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut encoded), ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    store_object(paths, &encoded, "png")
}

pub fn object_path(paths: &AppPaths, hash: &str, extension: &str) -> PathBuf {
    paths.cosmetics.join("objects").join(format!("{hash}.{extension}"))
}

pub fn find_object(paths: &AppPaths, hash: &str) -> Option<PathBuf> {
    if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) { return None; }
    let dir = paths.cosmetics.join("objects");
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_stem().and_then(|s| s.to_str()).is_some_and(|stem| stem.eq_ignore_ascii_case(hash)) {
            return Some(path);
        }
    }
    None
}

/// Returns the validated local PNG selected by the current profile.
/// Kept as a small public seam so launcher/runtime adapters never need to
/// know how the content-addressed cosmetics store is laid out.
pub fn selected_skin_path(paths: &AppPaths, profile: &OfflineProfile) -> Option<PathBuf> {
    let hash = profile.cosmetics.skin_hash.trim();
    if hash.is_empty() { return None; }
    find_object(paths, hash).filter(|path| path.is_file())
}

fn store_object(paths: &AppPaths, bytes: &[u8], extension: &str) -> Result<String, String> {
    let hash = sha256_hex(bytes);
    let dir = paths.cosmetics.join("objects");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(format!("{hash}.{extension}"));
    if !target.is_file() {
        fs::write(&target, bytes).map_err(|e| e.to_string())?;
    }
    Ok(hash)
}

pub fn generate_skin_preview(paths: &AppPaths, skin_hash: &str, slim: bool) -> Result<PathBuf, String> {
    let skin_path = find_object(paths, skin_hash).ok_or_else(|| crate::locale::tr("Файл скина не найден").to_string())?;
    let skin = image::open(&skin_path).map_err(|e| e.to_string())?.to_rgba8();
    if skin.dimensions() != (64, 64) { return Err(crate::locale::tr("Скин должен быть 64x64 после импорта").into()); }

    let mut tiny = RgbaImage::new(16, 32);
    blit_face(&skin, &mut tiny, 8, 8, 8, 8, 4, 0);        // head
    blit_face_alpha(&skin, &mut tiny, 40, 8, 8, 8, 4, 0); // hat / hair
    blit_face(&skin, &mut tiny, 20, 20, 8, 12, 4, 8);     // body
    blit_face_alpha(&skin, &mut tiny, 20, 36, 8, 12, 4, 8);// jacket
    let arm_w = if slim { 3 } else { 4 };
    blit_face(&skin, &mut tiny, 44, 20, arm_w, 12, 4 - arm_w, 8);
    blit_face_alpha(&skin, &mut tiny, 44, 36, arm_w, 12, 4 - arm_w, 8);
    blit_face(&skin, &mut tiny, 36, 52, arm_w, 12, 12, 8);
    blit_face_alpha(&skin, &mut tiny, 52, 52, arm_w, 12, 12, 8);
    blit_face(&skin, &mut tiny, 4, 20, 4, 12, 4, 20);     // right leg
    blit_face_alpha(&skin, &mut tiny, 4, 36, 4, 12, 4, 20);
    blit_face(&skin, &mut tiny, 20, 52, 4, 12, 8, 20);    // left leg
    blit_face_alpha(&skin, &mut tiny, 4, 52, 4, 12, 8, 20);

    let preview = imageops::resize(&tiny, 160, 320, imageops::FilterType::Nearest);
    let preview_dir = paths.cosmetics.join("previews");
    fs::create_dir_all(&preview_dir).map_err(|e| e.to_string())?;
    let target = preview_dir.join(format!("skin-{skin_hash}.png"));
    preview.save(&target).map_err(|e| e.to_string())?;
    Ok(target)
}


pub fn generate_skin_head_preview(paths: &AppPaths, skin_hash: &str) -> Result<PathBuf, String> {
    let skin_path = find_object(paths, skin_hash).ok_or_else(|| crate::locale::tr("Файл скина не найден").to_string())?;
    let skin = image::open(&skin_path).map_err(|e| e.to_string())?.to_rgba8();
    if skin.dimensions() != (64, 64) { return Err(crate::locale::tr("Скин должен быть 64x64 после импорта").into()); }

    let mut head = RgbaImage::new(8, 8);
    blit_face(&skin, &mut head, 8, 8, 8, 8, 0, 0);
    blit_face_alpha(&skin, &mut head, 40, 8, 8, 8, 0, 0);
    let preview = imageops::resize(&head, 128, 128, imageops::FilterType::Nearest);
    let preview_dir = paths.cosmetics.join("previews");
    fs::create_dir_all(&preview_dir).map_err(|e| e.to_string())?;
    let target = preview_dir.join(format!("head-{skin_hash}.png"));
    preview.save(&target).map_err(|e| e.to_string())?;
    Ok(target)
}

fn blit_face(src: &RgbaImage, dst: &mut RgbaImage, sx: u32, sy: u32, w: u32, h: u32, dx: u32, dy: u32) {
    for y in 0..h { for x in 0..w { dst.put_pixel(dx + x, dy + y, *src.get_pixel(sx + x, sy + y)); } }
}
fn blit_face_alpha(src: &RgbaImage, dst: &mut RgbaImage, sx: u32, sy: u32, w: u32, h: u32, dx: u32, dy: u32) {
    for y in 0..h { for x in 0..w {
        let top = *src.get_pixel(sx + x, sy + y);
        if top[3] == 0 { continue; }
        let mut base = *dst.get_pixel(dx + x, dy + y);
        let a = top[3] as u16;
        let ia = 255 - a;
        for i in 0..3 { base[i] = ((top[i] as u16 * a + base[i] as u16 * ia) / 255) as u8; }
        base[3] = 255;
        dst.put_pixel(dx + x, dy + y, base);
    }}
}

pub fn touch_revision(cosmetics: &mut CosmeticSelection) {
    cosmetics.revision = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis().min(u64::MAX as u128) as u64;
}

pub fn cosmetic_hash(profile: &OfflineProfile) -> String {
    let bytes = serde_json::to_vec(&profile.cosmetics).unwrap_or_default();
    sha256_hex(&bytes)
}

pub fn shareable_objects(paths: &AppPaths, profile: &OfflineProfile) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    let hash = profile.cosmetics.skin_hash.trim();
    if !hash.is_empty() {
        if let Some(path) = find_object(paths, hash) {
            map.insert(hash.to_string(), path);
        }
    }
    map
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeDescriptor {
    pub format: u32,
    pub enabled: bool,
    pub min_minecraft: String,
    pub minecraft: String,
    pub loader: String,
    pub adapter: String,
    pub profile_id: String,
    pub nickname: String,
    pub minecraft_uuid: String,
    pub model: String,
    pub skin_path: String,
    pub peer_manifest_dir: String,
    pub peer_object_dir: String,
}

impl Default for RuntimeDescriptor {
    fn default() -> Self {
        Self {
            format: 2,
            enabled: false,
            min_minecraft: MIN_MINECRAFT_VERSION.into(),
            minecraft: String::new(),
            loader: String::new(),
            adapter: String::new(),
            profile_id: String::new(),
            nickname: String::new(),
            minecraft_uuid: String::new(),
            model: "wide".into(),
            skin_path: String::new(),
            peer_manifest_dir: String::new(),
            peer_object_dir: String::new(),
        }
    }
}

pub(crate) const VANILLA_SKIN_PACK_DIR: &str = "ImLauncher_LocalSkin";
const VANILLA_SKIN_PACK_ID: &str = "file/ImLauncher_LocalSkin";

/// Internal client runtime JARs are deliberately named with this prefix so all
/// launcher scanners, ImLink pack sharing and server builders can ignore them.
pub(crate) const INTERNAL_RUNTIME_MOD_PREFIX: &str = "__imlauncher_runtime_";
const NEOFORGE_1211_RUNTIME_JAR_NAME: &str = "__imlauncher_runtime_neoforge_1.21.1.jar";
const NEOFORGE_1211_RUNTIME_JAR: &[u8] = include_bytes!("../assets/runtime-adapters/imlauncher-runtime-neoforge-1.21.1.jar");

/// Installs the small, launcher-managed client hook needed by loaders where
/// a resource-pack/profile-properties fallback cannot bind an arbitrary local
/// PNG to the local player's PlayerSkin. The file is entirely managed by
/// ImLauncher and is never exposed as a user mod.
pub fn prepare_loader_skin_adapter(
    paths: &AppPaths,
    instance: &crate::core::models::Instance,
    profile: &OfflineProfile,
) -> Result<Option<PathBuf>, String> {
    lan_runtime::prepare(paths, instance, profile)
}

/// Loader-agnostic local skin fallback.
///
/// The managed resource pack overrides only the bundled default-skin texture
/// selected by this offline UUID. It works with Vanilla and remains useful as
/// a fallback under Fabric/Quilt/Forge/NeoForge when no richer adapter is active.
pub fn prepare_vanilla_skin_bridge(
    paths: &AppPaths,
    instance: &crate::core::models::Instance,
    profile: &OfflineProfile,
) -> Result<Option<PathBuf>, String> {
    if !matches!(instance.loader, LoaderKind::Vanilla) && instance.game_dir.join("CustomSkinLoader/ImLauncher").is_dir() {
        // The per-player provider handles multiplayer identities. Replacing a
        // bundled Steve/Alex texture here would also change unrelated players.
        disable_managed_skin_pack(&instance.game_dir)?;
        return Ok(None);
    }
    if !supports_minecraft_version(&instance.minecraft_version) {
        disable_managed_skin_pack(&instance.game_dir)?;
        return Ok(None);
    }

    let pack_dir = instance.game_dir.join("resourcepacks").join(VANILLA_SKIN_PACK_DIR);
    if profile.cosmetics.skin_hash.is_empty() {
        disable_managed_skin_pack(&instance.game_dir)?;
        return Ok(None);
    }

    let skin_path = find_object(paths, &profile.cosmetics.skin_hash)
        .ok_or_else(|| crate::locale::tr("Файл выбранного скина не найден в локальном хранилище").to_string())?;
    let skin_bytes = fs::read(&skin_path).map_err(|e| crate::locale::formatted("Не удалось прочитать выбранный скин: {e}", &[], &[("e", format!("{}", e))]))?;
    let profile_uuid = Uuid::parse_str(&profile.minecraft_uuid)
        .map_err(|_| crate::locale::tr("Некорректный UUID локального профиля").to_string())?;
    let texture_rel = vanilla_default_skin_texture(&instance.minecraft_version, profile_uuid)?;
    let format = resource_pack_format(&instance.minecraft_version)
        .ok_or_else(|| crate::locale::formatted("Неизвестный формат ресурсов для Minecraft {}", &[format!("{}", instance.minecraft_version)], &[]))?;

    if pack_dir.exists() {
        fs::remove_dir_all(&pack_dir).map_err(|e| crate::locale::formatted("Не удалось обновить локальный skin bridge: {e}", &[], &[("e", format!("{}", e))]))?;
    }
    let texture_path = pack_dir.join(&texture_rel);
    if let Some(parent) = texture_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&texture_path, &skin_bytes).map_err(|e| crate::locale::formatted("Не удалось записать skin bridge: {e}", &[], &[("e", format!("{}", e))]))?;

    let pack_json = if format.0 >= 65 {
        let version = match format.1 {
            Some(minor) => serde_json::json!([format.0, minor]),
            None => serde_json::json!(format.0),
        };
        serde_json::json!({
            "pack": {
                "description": "ImLauncher local skin bridge",
                "min_format": version,
                "max_format": version
            }
        })
    } else {
        serde_json::json!({
            "pack": {
                "pack_format": format.0,
                "description": "ImLauncher local skin bridge"
            }
        })
    };
    fs::write(
        pack_dir.join("pack.mcmeta"),
        serde_json::to_vec_pretty(&pack_json).map_err(|e| e.to_string())?,
    ).map_err(|e| crate::locale::formatted("Не удалось записать pack.mcmeta: {e}", &[], &[("e", format!("{}", e))]))?;

    set_managed_pack_enabled(&instance.game_dir, true)?;
    Ok(Some(texture_path))
}

fn disable_managed_skin_pack(game_dir: &Path) -> Result<(), String> {
    let pack_dir = game_dir.join("resourcepacks").join(VANILLA_SKIN_PACK_DIR);
    if pack_dir.exists() {
        let _ = fs::remove_dir_all(pack_dir);
    }
    set_managed_pack_enabled(game_dir, false)
}

fn set_managed_pack_enabled(game_dir: &Path, enabled: bool) -> Result<(), String> {
    let options = game_dir.join("options.txt");
    let original = fs::read_to_string(&options).unwrap_or_default();
    let mut lines = original.lines().map(str::to_string).collect::<Vec<_>>();
    let mut found_resource_packs = false;

    for line in &mut lines {
        if let Some(value) = line.strip_prefix("resourcePacks:") {
            found_resource_packs = true;
            let mut packs = serde_json::from_str::<Vec<String>>(value).unwrap_or_else(|_| vec!["vanilla".into()]);
            packs.retain(|item| item != VANILLA_SKIN_PACK_ID);
            if enabled { packs.push(VANILLA_SKIN_PACK_ID.into()); }
            *line = format!("resourcePacks:{}", serde_json::to_string(&packs).map_err(|e| e.to_string())?);
        } else if let Some(value) = line.strip_prefix("incompatibleResourcePacks:") {
            if let Ok(mut packs) = serde_json::from_str::<Vec<String>>(value) {
                packs.retain(|item| item != VANILLA_SKIN_PACK_ID);
                *line = format!("incompatibleResourcePacks:{}", serde_json::to_string(&packs).map_err(|e| e.to_string())?);
            }
        }
    }

    if enabled && !found_resource_packs {
        lines.push(format!("resourcePacks:{}", serde_json::to_string(&vec!["vanilla", VANILLA_SKIN_PACK_ID]).map_err(|e| e.to_string())?));
    }
    if original.is_empty() && !enabled {
        return Ok(());
    }
    let mut output = lines.join("\n");
    if !output.is_empty() { output.push('\n'); }
    if let Some(parent) = options.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    fs::write(options, output).map_err(|e| crate::locale::formatted("Не удалось обновить options.txt для локального скина: {e}", &[], &[("e", format!("{}", e))]))
}

fn vanilla_default_skin_texture(version: &str, uuid: Uuid) -> Result<PathBuf, String> {
    let hash = java_uuid_hash(uuid);
    let parsed = parse_version(version).ok_or_else(|| crate::locale::formatted("Некорректная версия Minecraft: {version}", &[], &[("version", format!("{}", version))]))?;
    if parsed < (1, 19, 3) {
        let file = if hash & 1 == 1 { "alex.png" } else { "steve.png" };
        return Ok(PathBuf::from("assets/minecraft/textures/entity").join(file));
    }

    const NAMES: [&str; 9] = ["alex", "ari", "efe", "kai", "makena", "noor", "steve", "sunny", "zuri"];
    let index = hash.rem_euclid(18) as usize;
    let model = if index < 9 { "slim" } else { "wide" };
    let name = NAMES[index % 9];
    Ok(PathBuf::from("assets/minecraft/textures/entity/player").join(model).join(format!("{name}.png")))
}

fn java_uuid_hash(uuid: Uuid) -> i32 {
    let raw = uuid.as_u128();
    let most = (raw >> 64) as u64;
    let least = raw as u64;
    let hilo = most ^ least;
    ((hilo >> 32) as u32 ^ hilo as u32) as i32
}

/// Resource-pack format for released Java versions supported by ImLauncher.
/// Values after 1.21.8 use the newer min_format/max_format metadata form.
fn resource_pack_format(version: &str) -> Option<(u32, Option<u32>)> {
    let (major, minor, patch) = parse_version(version)?;
    if major == 1 {
        return Some(match minor {
            16 if patch >= 2 => (6, None),
            17 => (7, None),
            18 => (8, None),
            19 if patch <= 2 => (9, None),
            19 if patch == 3 => (12, None),
            19 => (13, None),
            20 if patch <= 1 => (15, None),
            20 if patch == 2 => (18, None),
            20 if patch <= 4 => (22, None),
            20 => (32, None),
            21 if patch <= 1 => (34, None),
            21 if patch <= 3 => (42, None),
            21 if patch == 4 => (46, None),
            21 if patch == 5 => (55, None),
            21 if patch == 6 => (63, None),
            21 if patch <= 8 => (64, None),
            21 if patch <= 10 => (69, None),
            21 => (75, None),
            _ => return None,
        });
    }
    Some(match (major, minor) {
        (26, 1) => (84, None),
        (26, 2) => (88, None),
        (26, 3) => (97, Some(1)),
        _ => return None,
    })
}


#[derive(Debug, Clone)]
pub struct LocalTextureSession {
    pub profile_properties_json: String,
    pub base_url: String,
    pub has_skin: bool,
}

/// Starts a loopback-only HTTP endpoint for the current local skin and returns
/// a standard authlib `textures` property.
pub fn start_local_texture_session(paths: &AppPaths, profile: &OfflineProfile) -> Result<Option<LocalTextureSession>, String> {
    let skin = if profile.cosmetics.skin_hash.is_empty() { None } else {
        find_object(paths, &profile.cosmetics.skin_hash).and_then(|p| fs::read(p).ok())
    };
    let Some(skin) = skin else { return Ok(None); };

    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| crate::locale::formatted("Не удалось запустить локальный скин: {e}", &[], &[("e", format!("{}", e))]))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let token = Uuid::new_v4().simple().to_string();
    let base_url = format!("http://127.0.0.1:{}/{token}", addr.port());
    let skin_url = format!("{base_url}/skin.png");

    let mut skin_entry = serde_json::Map::new();
    skin_entry.insert("url".into(), serde_json::Value::String(skin_url));
    if profile.cosmetics.model == "slim" {
        skin_entry.insert("metadata".into(), serde_json::json!({"model":"slim"}));
    }
    let payload = serde_json::json!({
        "timestamp": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
        "profileId": profile.minecraft_uuid.replace('-', ""),
        "profileName": profile.name.clone(),
        "textures": {"SKIN": serde_json::Value::Object(skin_entry)},
    });
    let encoded = base64_standard(serde_json::to_string(&payload).map_err(|e| e.to_string())?.as_bytes());
    let profile_properties_json = serde_json::to_string(&serde_json::json!({"textures":[encoded]})).map_err(|e| e.to_string())?;

    let skin = Arc::new(skin);
    let token_thread = token.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break; };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
            serve_texture_request(&mut stream, &token_thread, skin.as_ref());
        }
    });

    Ok(Some(LocalTextureSession { profile_properties_json, base_url, has_skin: true }))
}

fn serve_texture_request(stream: &mut TcpStream, token: &str, skin: &Vec<u8>) {
    let mut request = [0u8; 2048];
    let Ok(read) = stream.read(&mut request) else { return; };
    if read == 0 { return; }
    let text = String::from_utf8_lossy(&request[..read]);
    let path = text.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/");
    let skin_path = format!("/{token}/skin.png");
    if path == skin_path {
        let header = format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", skin.len());
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(skin);
    } else {
        let body = b"not found";
        let header = format!("HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body);
    }
}

fn base64_standard(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    let mut i = 0usize;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | input[i + 2] as u32;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    match input.len() - i {
        1 => {
            let n = (input[i] as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push('='); out.push('=');
        }
        2 => {
            let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}
pub fn write_runtime_descriptor(paths: &AppPaths, instance: &crate::core::models::Instance, profile: &OfflineProfile) -> Result<PathBuf, String> {
    let support = runtime_support(&instance.minecraft_version, &instance.loader);
    let descriptor = RuntimeDescriptor {
        format: 2,
        enabled: support.supported,
        min_minecraft: MIN_MINECRAFT_VERSION.into(),
        minecraft: instance.minecraft_version.clone(),
        loader: instance.loader.label().into(),
        adapter: support.adapter,
        profile_id: profile.id.to_string(),
        nickname: profile.name.clone(),
        minecraft_uuid: profile.minecraft_uuid.clone(),
        model: profile.cosmetics.model.clone(),
        skin_path: find_object(paths, &profile.cosmetics.skin_hash).map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
        peer_manifest_dir: paths.cosmetics.join("peers").to_string_lossy().to_string(),
        peer_object_dir: paths.cosmetics.join("peer_objects").to_string_lossy().to_string(),
    };
    let dir = instance.game_dir.join(".imlauncher");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("cosmetics-runtime.json");
    fs::write(&path, serde_json::to_vec_pretty(&descriptor).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_support_starts_at_1_16_5() {
        assert!(!supports_minecraft_version("1.16.4"));
        assert!(supports_minecraft_version("1.16.5"));
        assert!(supports_minecraft_version("1.20.1"));
        assert!(supports_minecraft_version("1.21.8"));
    }

    #[test]
    fn runtime_families_match_adapter_boundaries() {
        assert_eq!(runtime_family("1.16.5"), Some("1.16.5"));
        assert_eq!(runtime_family("1.18.2"), Some("1.17-1.18.2"));
        assert_eq!(runtime_family("1.19.4"), Some("1.19-1.19.4"));
        assert_eq!(runtime_family("1.20.6"), Some("1.20-1.20.6"));
        assert_eq!(runtime_family("1.21.1"), Some("1.21+"));
    }

    #[test]
    fn loader_matrix_keeps_vanilla_and_modloaders_enabled() {
        for loader in [LoaderKind::Vanilla, LoaderKind::Forge, LoaderKind::Fabric, LoaderKind::Quilt, LoaderKind::NeoForge] {
            let support = runtime_support(if loader==LoaderKind::NeoForge{"1.21.1"}else{"1.20.1"}, &loader);
            assert!(support.supported);
            assert!(!support.adapter.is_empty());
        }
        assert!(!runtime_support("1.21.1-pre1",&LoaderKind::NeoForge).supported);
        assert!(!runtime_support("1.21.1",&LoaderKind::Unknown).supported);
    }

    #[test]
    fn vanilla_skin_bridge_uses_one_default_texture_slot() {
        let uuid = Uuid::parse_str("5d0e9dfb-2ee7-11ef-b069-f02f74958d22").unwrap();
        let old = vanilla_default_skin_texture("1.16.5", uuid).unwrap();
        assert!(old.ends_with("steve.png") || old.ends_with("alex.png"));
        let modern = vanilla_default_skin_texture("1.20.1", uuid).unwrap();
        let text = modern.to_string_lossy();
        assert!(modern.components().any(|c| c.as_os_str() == "player"));
        assert!(text.ends_with(".png"));
    }

    #[test]
    fn resource_pack_formats_cover_supported_release_families() {
        assert_eq!(resource_pack_format("1.16.5"), Some((6, None)));
        assert_eq!(resource_pack_format("1.20.1"), Some((15, None)));
        assert_eq!(resource_pack_format("1.21.8"), Some((64, None)));
        assert_eq!(resource_pack_format("1.21.11"), Some((75, None)));
        assert_eq!(resource_pack_format("26.3"), Some((97, Some(1))));
    }
}
