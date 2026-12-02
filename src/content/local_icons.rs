use std::{fs::{self, File}, io::Read, path::{Path, PathBuf}};

use serde_json::Value as JsonValue;
use sha1::{Digest, Sha1};
use zip::ZipArchive;

pub fn cache_mod_icon(mod_jar: &Path, cache_root: &Path) -> Option<PathBuf> {
    let file = File::open(mod_jar).ok()?;
    let mut zip = ZipArchive::new(file).ok()?;

    let mut candidates = Vec::new();
    if let Ok(mut metadata) = zip.by_name("fabric.mod.json") {
        let mut text = String::new();
        if metadata.read_to_string(&mut text).is_ok() {
            if let Ok(json) = serde_json::from_str::<JsonValue>(&text) {
                match json.get("icon") {
                    Some(JsonValue::String(value)) => candidates.push(value.clone()),
                    Some(JsonValue::Object(map)) => {
                        let mut numeric = map.iter().filter_map(|(key, value)| {
                            Some((key.parse::<u32>().ok()?, value.as_str()?.to_string()))
                        }).collect::<Vec<_>>();
                        numeric.sort_by_key(|(size, _)| *size);
                        if let Some((_, value)) = numeric.pop() { candidates.push(value); }
                    }
                    _ => {}
                }
            }
        }
    }

    for metadata_name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        if let Ok(mut metadata) = zip.by_name(metadata_name) {
            let mut text = String::new();
            if metadata.read_to_string(&mut text).is_ok() {
                if let Ok(value) = toml::from_str::<toml::Value>(&text) {
                    if let Some(first) = value.get("mods").and_then(toml::Value::as_array).and_then(|items| items.first()) {
                        if let Some(icon) = first.get("logoFile").and_then(toml::Value::as_str) {
                            candidates.push(icon.to_string());
                        }
                    }
                }
            }
        }
    }
    candidates.extend(["icon.png".into(), "logo.png".into(), "assets/icon.png".into()]);
    extract_first_zip_icon(&mut zip, mod_jar, &candidates, cache_root, "mod")
}

pub fn cache_pack_icon(path: &Path, cache_root: &Path, namespace: &str) -> Option<PathBuf> {
    if path.is_dir() {
        for file in ["pack.png", "icon.png"] {
            let candidate = path.join(file);
            if candidate.is_file() {
                return copy_local_icon(&candidate, cache_root, namespace);
            }
        }
        return None;
    }
    let file = File::open(path).ok()?;
    let mut zip = ZipArchive::new(file).ok()?;
    extract_first_zip_icon(
        &mut zip,
        path,
        &[
            "pack.png".into(),
            "icon.png".into(),
            "logo.png".into(),
            "preview.png".into(),
            "thumbnail.png".into(),
            "cover.png".into(),
            "shaderpack.png".into(),
            "shaders/preview.png".into(),
            "shaders/icon.png".into(),
        ],
        cache_root,
        namespace,
    )
}

pub fn cache_world_icon(world_dir: &Path, cache_root: &Path) -> Option<PathBuf> {
    let icon = world_dir.join("icon.png");
    if icon.is_file() { copy_local_icon(&icon, cache_root, "world") } else { None }
}

pub fn cached_project_icon(cache_root: &Path, project_id: &str) -> Option<PathBuf> {
    let safe_id: String = project_id.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let icons = cache_root.join("icons");
    let entries = fs::read_dir(&icons).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() { continue; }
        let stem = path.file_stem().and_then(|v| v.to_str()).unwrap_or_default();
        if stem.eq_ignore_ascii_case(&safe_id) {
            return Some(path);
        }
    }
    None
}

fn extract_first_zip_icon(
    zip: &mut ZipArchive<File>,
    source: &Path,
    candidates: &[String],
    cache_root: &Path,
    namespace: &str,
) -> Option<PathBuf> {
    for candidate in candidates {
        if let Ok(mut entry) = zip.by_name(candidate.trim_start_matches('/')) {
            if entry.size() > 8 * 1024 * 1024 { continue; }
            let ext = Path::new(candidate).extension().and_then(|v| v.to_str()).unwrap_or("png");
            let destination = icon_destination(source, cache_root, namespace, ext);
            if destination.is_file() { return Some(destination); }
            if let Some(parent) = destination.parent() { fs::create_dir_all(parent).ok()?; }
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut bytes).ok()?;
            fs::write(&destination, bytes).ok()?;
            return Some(destination);
        }
    }
    None
}

fn copy_local_icon(source: &Path, cache_root: &Path, namespace: &str) -> Option<PathBuf> {
    let ext = source.extension().and_then(|v| v.to_str()).unwrap_or("png");
    let destination = icon_destination(source, cache_root, namespace, ext);
    if destination.is_file() { return Some(destination); }
    if let Some(parent) = destination.parent() { fs::create_dir_all(parent).ok()?; }
    fs::copy(source, &destination).ok()?;
    Some(destination)
}

fn icon_destination(source: &Path, cache_root: &Path, namespace: &str, ext: &str) -> PathBuf {
    let fingerprint = format!("{}:{}", source.to_string_lossy(), fs::metadata(source).ok().and_then(|m| m.modified().ok()).and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0));
    let hash = hex::encode(Sha1::digest(fingerprint.as_bytes()));
    cache_root.join("icons").join("local").join(namespace).join(format!("{hash}.{ext}"))
}
