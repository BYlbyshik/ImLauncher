use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::Value;
use uuid::Uuid;

use super::discovery::LauncherKind;
use crate::core::models::{Instance, InstanceSource, LaunchSettings, LoaderKind};

pub fn enumerate_instances(kind: &LauncherKind, root: &Path) -> io::Result<Vec<Instance>> {
    let mut items = match kind {
        LauncherKind::TLauncher => parse_tlauncher(root)?,
        LauncherKind::Prism | LauncherKind::MultiMc => parse_prism(root)?,
        LauncherKind::Modrinth => parse_modrinth(root)?,
        LauncherKind::CurseForge => parse_curseforge(root)?,
        LauncherKind::AtLauncher
        | LauncherKind::Ftb
        | LauncherKind::GdLauncher
        | LauncherKind::Technic
        | LauncherKind::Xmcl
        | LauncherKind::Millida => super::adapters::enumerate(kind, root)?,
        LauncherKind::Minecraft => super::adapters::minecraft(root)?,
    };
    for instance in &mut items {
        refine_detected_metadata(instance);
    }
    Ok(items)
}

fn refine_detected_metadata(instance: &mut Instance) {
    if !super::metadata::is_game_version(&instance.minecraft_version)
        || instance.loader == LoaderKind::Unknown
        || (instance.loader != LoaderKind::Vanilla && instance.loader_version.is_none())
    {
        super::metadata::refine(instance, false);
    }
}

fn parse_tlauncher(root: &Path) -> io::Result<Vec<Instance>> {
    let mut out = Vec::new();
    let profile_json = read_json(&root.join("TlauncherProfiles.json")).unwrap_or(Value::Null);
    let selected_version = find_tlauncher_selected_version(&profile_json, root);

    // Main TLauncher game directory. TLauncher stores ordinary worlds/mods in
    // .minecraft, while its modpack system can use per-version directories.
    let selected_is_pack = selected_version
        .as_ref()
        .is_some_and(|id| has_user_content(&root.join("versions").join(id)));
    if !selected_is_pack && (has_user_content(root) || selected_version.is_some()) {
        let version_id = selected_version.clone().unwrap_or_else(|| "unknown".into());
        let version_meta = read_version_metadata(root, &version_id).unwrap_or(Value::Null);
        let (minecraft, loader, loader_version) = identify_version(&version_id, &version_meta);
        out.push(Instance {
            id: Uuid::new_v4(),
            name: crate::locale::tr("TLauncher — основной профиль").into(),
            minecraft_version: minecraft,
            loader,
            loader_version,
            game_dir: root.to_path_buf(),
            icon_path: None,
            java_path: detect_tlauncher_java(root, &profile_json),
            memory_mb: find_memory_mb(&profile_json).unwrap_or(4096),
            launch: LaunchSettings::imported(find_memory_mb(&profile_json).unwrap_or(4096), None),
            source: InstanceSource::Imported {
                launcher: "TLauncher".into(),
                original_path: root.to_path_buf(),
            },
            mods: vec![],
        });
    }

    let versions = root.join("versions");
    if versions.is_dir() {
        for entry in fs::read_dir(&versions)? {
            let entry = entry?;
            let dir = entry.path();
            if !dir.is_dir() || !has_user_content(&dir) {
                continue;
            }

            let version_id = entry.file_name().to_string_lossy().to_string();
            let value = read_version_json_from_dir(&dir, &version_id).unwrap_or(Value::Null);
            let (minecraft, loader, loader_version) = identify_version(&version_id, &value);
            out.push(Instance {
                id: Uuid::new_v4(),
                name: version_id.clone(),
                minecraft_version: minecraft,
                loader,
                loader_version,
                game_dir: dir.clone(),
                icon_path: find_icon(&dir),
                java_path: detect_tlauncher_java(root, &profile_json),
                memory_mb: find_memory_mb(&profile_json).unwrap_or(4096),
                launch: LaunchSettings::imported(
                    find_memory_mb(&profile_json).unwrap_or(4096),
                    None,
                ),
                source: InstanceSource::Imported {
                    launcher: "TLauncher".into(),
                    original_path: dir,
                },
                mods: vec![],
            });
        }
    }

    deduplicate_instances(&mut out);

    // If TLauncher is definitely present but the profile format is unfamiliar,
    // still expose a recoverable main profile instead of reporting zero builds.
    if out.is_empty() {
        out.push(Instance {
            id: Uuid::new_v4(),
            name: crate::locale::tr("TLauncher — основной профиль").into(),
            minecraft_version: "unknown".into(),
            loader: LoaderKind::Unknown,
            loader_version: None,
            game_dir: root.to_path_buf(),
            icon_path: None,
            java_path: detect_tlauncher_java(root, &profile_json),
            memory_mb: find_memory_mb(&profile_json).unwrap_or(4096),
            launch: LaunchSettings::imported(find_memory_mb(&profile_json).unwrap_or(4096), None),
            source: InstanceSource::Imported {
                launcher: "TLauncher".into(),
                original_path: root.to_path_buf(),
            },
            mods: vec![],
        });
    }

    Ok(out)
}

fn parse_prism(root: &Path) -> io::Result<Vec<Instance>> {
    let mut out = Vec::new();
    for dir in super::adapters::instance_dirs(root) {
        if super::discovery::direct_kind(&dir) != Some(LauncherKind::MultiMc) {
            continue;
        }
        let cfg = read_ini_like(&dir.join("instance.cfg"));
        let name = cfg.get("name").cloned().unwrap_or_else(|| {
            dir.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
        let mut minecraft = "unknown".to_string();
        let mut loader = LoaderKind::Vanilla;
        let mut loader_version = None;
        if let Ok(value) = read_json(&dir.join("mmc-pack.json")) {
            if let Some(components) = value.get("components").and_then(Value::as_array) {
                for component in components {
                    let uid = component.get("uid").and_then(Value::as_str).unwrap_or("");
                    let version = component
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match uid {
                        "net.minecraft" => minecraft = version.to_string(),
                        x if x.contains("fabric-loader") => {
                            loader = LoaderKind::Fabric;
                            loader_version = Some(version.to_string());
                        }
                        x if x.contains("quilt-loader") => {
                            loader = LoaderKind::Quilt;
                            loader_version = Some(version.to_string());
                        }
                        "net.minecraftforge" => {
                            loader = LoaderKind::Forge;
                            loader_version = Some(version.to_string());
                        }
                        x if x.contains("neoforged") => {
                            loader = LoaderKind::NeoForge;
                            loader_version = Some(version.to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
        let memory_mb = cfg
            .get("MaxMemAlloc")
            .and_then(|v| v.parse().ok())
            .unwrap_or(4096);
        let java_path = cfg
            .get("JavaPath")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let game_dir = if dir.join(".minecraft").is_dir() {
            dir.join(".minecraft")
        } else if dir.join("minecraft").is_dir() {
            dir.join("minecraft")
        } else {
            dir.clone()
        };
        out.push(Instance {
            id: Uuid::new_v4(),
            name,
            minecraft_version: minecraft,
            loader,
            loader_version,
            game_dir,
            icon_path: find_icon(&dir),
            java_path: java_path.clone(),
            memory_mb,
            launch: LaunchSettings::imported(memory_mb, java_path),
            source: InstanceSource::Imported {
                launcher: "Prism/MultiMC".into(),
                original_path: dir,
            },
            mods: vec![],
        });
    }
    Ok(out)
}

fn parse_modrinth(root: &Path) -> io::Result<Vec<Instance>> {
    let mut out = Vec::new();
    for dir in super::adapters::instance_dirs(root) {
        if super::discovery::direct_kind(&dir) != Some(LauncherKind::Modrinth) {
            continue;
        }
        let value = read_json(&dir.join("profile.json")).unwrap_or(Value::Null);
        let name = str_at(&value, &["name"]).unwrap_or_else(|| {
            dir.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
        let minecraft = str_at(&value, &["game_version"])
            .or_else(|| str_at(&value, &["metadata", "game_version"]))
            .unwrap_or_else(|| "unknown".into());
        let loader_text = str_at(&value, &["loader"])
            .or_else(|| str_at(&value, &["metadata", "loader"]))
            .unwrap_or_else(|| "vanilla".into());
        let loader_version = str_at(&value, &["loader_version"])
            .or_else(|| str_at(&value, &["metadata", "loader_version"]));
        let icon_path = dir.join("icon.png");
        out.push(Instance {
            id: Uuid::new_v4(),
            name,
            minecraft_version: minecraft,
            loader: LoaderKind::from_text(&loader_text),
            loader_version,
            game_dir: dir.clone(),
            icon_path: icon_path.exists().then_some(icon_path),
            java_path: None,
            memory_mb: 4096,
            launch: LaunchSettings::imported(4096, None),
            source: InstanceSource::Imported {
                launcher: "Modrinth App".into(),
                original_path: dir,
            },
            mods: vec![],
        });
    }
    Ok(out)
}

fn parse_curseforge(root: &Path) -> io::Result<Vec<Instance>> {
    let mut out = Vec::new();
    for dir in super::adapters::instance_dirs(root) {
        if super::discovery::direct_kind(&dir) != Some(LauncherKind::CurseForge) {
            continue;
        }
        let value = read_json(&dir.join("minecraftinstance.json")).unwrap_or(Value::Null);
        let name = str_at(&value, &["name"]).unwrap_or_else(|| {
            dir.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
        let minecraft = str_at(&value, &["gameVersion"]).unwrap_or_else(|| "unknown".into());
        let base_loader =
            str_at(&value, &["baseModLoader", "name"]).unwrap_or_else(|| "vanilla".into());
        out.push(Instance {
            id: Uuid::new_v4(),
            name,
            minecraft_version: minecraft,
            loader: LoaderKind::from_text(&base_loader),
            loader_version: Some(base_loader.clone()),
            game_dir: dir.clone(),
            icon_path: find_icon(&dir),
            java_path: None,
            memory_mb: 4096,
            launch: LaunchSettings::imported(4096, None),
            source: InstanceSource::Imported {
                launcher: "CurseForge".into(),
                original_path: dir,
            },
            mods: vec![],
        });
    }
    Ok(out)
}

fn identify_version(version_id: &str, value: &Value) -> (String, LoaderKind, Option<String>) {
    let detected = super::metadata::from_document(version_id, value);
    (
        detected.minecraft.unwrap_or_else(|| "unknown".into()),
        detected.loader,
        detected.loader_version,
    )
}

fn read_version_metadata(root: &Path, version_id: &str) -> io::Result<Value> {
    if version_id == "unknown" {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "unknown TLauncher version",
        ));
    }
    read_version_json_from_dir(&root.join("versions").join(version_id), version_id)
}

fn read_version_json_from_dir(dir: &Path, version_id: &str) -> io::Result<Value> {
    let exact = dir.join(format!("{version_id}.json"));
    if exact.is_file() {
        return read_json(&exact);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.eq_ignore_ascii_case("json"))
        {
            if let Ok(value) = read_json(&path) {
                if value.get("arguments").is_some()
                    || value.get("libraries").is_some()
                    || value.get("inheritsFrom").is_some()
                    || value.get("mainClass").is_some()
                {
                    return Ok(value);
                }
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "version json not found",
    ))
}

fn find_tlauncher_selected_version(value: &Value, root: &Path) -> Option<String> {
    let preferred_keys = [
        "selectedVersion",
        "selected-version",
        "lastVersion",
        "last-version",
        "versionName",
        "version-name",
        "selectedVersionName",
    ];
    if let Some(version) = find_string_for_keys(value, &preferred_keys)
        .filter(|v| !v.trim().is_empty() && !v.contains(['/', '\\', ':']) && v != "." && v != "..")
    {
        return Some(version);
    }

    // Some TLauncher profile revisions use a generic `version` key. Accept it
    // only when a matching installed version directory exists, avoiding schema
    // version numbers being mistaken for Minecraft versions.
    find_string_for_keys(value, &["version"])
        .filter(|version| root.join("versions").join(version).is_dir())
}

fn find_memory_mb(value: &Value) -> Option<u32> {
    let keys = [
        "ram",
        "memory",
        "memoryMb",
        "memory-mb",
        "maxMemory",
        "max-memory",
    ];
    find_number_for_keys(value, &keys).and_then(|v| {
        let value = u32::try_from(v).ok()?;
        if (256..=131_072).contains(&value) {
            Some(value)
        } else {
            None
        }
    })
}

fn detect_tlauncher_java(root: &Path, value: &Value) -> Option<PathBuf> {
    let keys = ["java", "javaPath", "java-path", "javaDir", "java-dir"];
    if let Some(path) = find_string_for_keys(value, &keys)
        .map(PathBuf::from)
        .filter(|p| p.exists())
    {
        return Some(path);
    }

    let runtime = root.join("runtime");
    if !runtime.is_dir() {
        return None;
    }
    let candidates = [
        "java-runtime-gamma",
        "java-runtime-beta",
        "java-runtime-alpha",
        "jre-legacy",
    ];
    for name in candidates {
        let base = runtime.join(name).join("windows").join(name).join("bin");
        for exe in ["javaw.exe", "java.exe"] {
            let path = base.join(exe);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn find_string_for_keys(value: &Value, keys: &[&str]) -> Option<String> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if keys.iter().any(|wanted| key.eq_ignore_ascii_case(wanted)) {
                    if let Some(text) = child.as_str() {
                        return Some(text.to_string());
                    }
                }
            }
            for child in map.values() {
                if let Some(found) = find_string_for_keys(child, keys) {
                    return Some(found);
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_string_for_keys(child, keys) {
                    return Some(found);
                }
            }
        }
        _ => {}
    }
    None
}

fn find_number_for_keys(value: &Value, keys: &[&str]) -> Option<u64> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if keys.iter().any(|wanted| key.eq_ignore_ascii_case(wanted)) {
                    if let Some(number) = child.as_u64() {
                        return Some(number);
                    }
                    if let Some(text) = child.as_str() {
                        if let Ok(number) = text.parse() {
                            return Some(number);
                        }
                    }
                }
            }
            for child in map.values() {
                if let Some(found) = find_number_for_keys(child, keys) {
                    return Some(found);
                }
            }
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_number_for_keys(child, keys) {
                    return Some(found);
                }
            }
        }
        _ => {}
    }
    None
}

fn deduplicate_instances(items: &mut Vec<Instance>) {
    let mut seen = BTreeSet::new();
    items.retain(|item| seen.insert(item.game_dir.to_string_lossy().to_ascii_lowercase()));
}

fn has_user_content(root: &Path) -> bool {
    [
        "mods",
        "config",
        "saves",
        "resourcepacks",
        "shaderpacks",
        "screenshots",
    ]
    .iter()
    .any(|name| root.join(name).exists())
}

fn find_icon(dir: &Path) -> Option<PathBuf> {
    ["icon.png", "instance.png", "logo.png"]
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

pub(super) fn read_json(path: &Path) -> io::Result<Value> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > 16 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::locale::tr("Слишком большой файл метаданных"),
        ));
    }
    let mut bytes = Vec::new();
    file.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::locale::tr("Слишком большой файл метаданных"),
        ));
    }
    let bytes = bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes);
    serde_json::from_slice(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn read_ini_like(path: &Path) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    if fs::metadata(path).is_ok_and(|m| m.len() > 1024 * 1024) {
        return out;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            out.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    out
}

fn str_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut cursor = value;
    for key in path {
        cursor = cursor.get(*key)?;
    }
    cursor.as_str().map(ToOwned::to_owned)
}
