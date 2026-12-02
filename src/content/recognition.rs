//! Exact Modrinth matches for local mod JARs. No filename guesses.
use std::{collections::HashMap, fs, path::Path, time::UNIX_EPOCH};
use serde::{Deserialize, Serialize};
use crate::core::models::InstalledMod;
use super::modrinth::ModrinthProvider;

#[derive(Default, Serialize, Deserialize)]
struct Cache { #[serde(default)] entries: HashMap<String, Match> }

#[derive(Clone, Serialize, Deserialize)]
struct Match {
    stamp: [u64; 3], hash: String, project_id: String,
    version_id: String, version_number: String,
}

fn cache_path(game_dir: &Path) -> std::path::PathBuf {
    game_dir.join(".imlauncher").join("modrinth-recognition.json")
}

fn stamp(path: &Path) -> Option<[u64; 3]> {
    let metadata = fs::metadata(path).ok()?;
    let changed = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some([metadata.len(), changed.as_secs(), changed.subsec_nanos() as u64])
}

pub fn enrich(game_dir: &Path, mods: &mut [InstalledMod]) {
    let cache = fs::read(cache_path(game_dir)).ok()
        .and_then(|bytes| serde_json::from_slice::<Cache>(&bytes).ok()).unwrap_or_default();
    for item in mods {
        let Some(found) = cache.entries.get(&item.file_name) else { continue };
        if stamp(&game_dir.join("mods").join(&item.file_name)) != Some(found.stamp) { continue }
        item.project_id = Some(found.project_id.clone());
        item.version_id = Some(found.version_id.clone());
        item.display_version = Some(found.version_number.clone());
        item.sha512 = Some(found.hash.clone());
    }
}

pub struct Report { pub total: usize, pub recognized: usize, pub unknown: usize }

pub fn scan(game_dir: &Path, provider: &ModrinthProvider) -> Result<Report, String> {
    let mods_dir = game_dir.join("mods");
    let mut items = super::scanner::scan_mod_directory_cached(
        &mods_dir, &game_dir.join(".imlauncher").join("mod-metadata-hashed.json"),
    ).map_err(|e| e.to_string())?;
    items.extend(super::toggle::scan_disabled(&mods_dir).map_err(|e| e.to_string())?);
    let total = items.len();
    let mut hashes = Vec::new();
    let mut files = Vec::new();
    for item in items {
        let path = mods_dir.join(&item.file_name);
        let Some(stamp) = stamp(&path) else { continue };
        let hash = match item.sha512 { Some(hash) => hash, None => ModrinthProvider::sha512_path(&path)? };
        hashes.push(hash.clone());
        files.push((item.file_name, stamp, hash));
    }
    let found = provider.versions_from_sha512(&hashes)?;
    let mut cache = Cache::default();
    for (name, stamp, hash) in files {
        if let Some(version) = found.get(&hash) {
            cache.entries.insert(name, Match {
                stamp, hash, project_id: version.project_id.clone(),
                version_id: version.id.clone(), version_number: version.version_number.clone(),
            });
        }
    }
    let recognized = cache.entries.len();
    let bytes = serde_json::to_vec_pretty(&cache).map_err(|e| e.to_string())?;
    crate::core::files::atomic_write(&cache_path(game_dir), &bytes).map_err(|e| e.to_string())?;
    Ok(Report { total, recognized, unknown: total.saturating_sub(recognized) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::models::ModEnvironment;

    #[test]
    fn recognized_version_is_ignored_after_jar_changes() {
        let dir = std::env::temp_dir().join(format!("imlauncher-recognition-{}", uuid::Uuid::new_v4()));
        let mods = dir.join("mods");
        fs::create_dir_all(&mods).unwrap();
        let jar = mods.join("sample.jar");
        fs::write(&jar, b"initial").unwrap();
        let cache = Cache { entries: HashMap::from([("sample.jar".into(), Match {
            stamp: stamp(&jar).unwrap(), hash: "abc".into(), project_id: "project".into(),
            version_id: "release".into(), version_number: "2.0".into(),
        })]) };
        fs::create_dir_all(cache_path(&dir).parent().unwrap()).unwrap();
        fs::write(cache_path(&dir), serde_json::to_vec(&cache).unwrap()).unwrap();
        let item = || InstalledMod {
            file_name: "sample.jar".into(), display_name: "Sample".into(), mod_id: None,
            display_version: None, project_id: None, version_id: None, sha512: None,
            environment: ModEnvironment::Unknown,
        };
        let mut rows = vec![item()];
        enrich(&dir, &mut rows);
        assert_eq!(rows[0].project_id.as_deref(), Some("project"));
        assert_eq!(rows[0].display_version.as_deref(), Some("2.0"));
        fs::write(&jar, b"different contents").unwrap();
        let mut rows = vec![item()];
        enrich(&dir, &mut rows);
        assert!(rows[0].project_id.is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
