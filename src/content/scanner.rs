use std::{fs::{self, File}, io::{self, Read}, path::Path};

use serde_json::Value as JsonValue;
use sha2::{Digest, Sha512};
use zip::ZipArchive;

use crate::core::models::{InstalledMod, ModEnvironment};

pub fn inspect_mod_jar(path: &Path) -> io::Result<InstalledMod> {
    let file = File::open(path)?;
    let mut zip = ZipArchive::new(file).map_err(io::Error::other)?;

    let jar_version=manifest_version(&mut zip);
    if let Ok(mut metadata) = zip.by_name("fabric.mod.json") {
        let mut text = String::new();
        if metadata.size()>2*1024*1024 {return Err(io::Error::other(crate::locale::tr("Слишком большие метаданные мода")));}
        metadata.take(2*1024*1024+1).read_to_string(&mut text)?;
        if text.len()>2*1024*1024 {return Err(io::Error::other(crate::locale::tr("Слишком большие метаданные мода")));}
        if let Ok(json) = serde_json::from_str::<JsonValue>(&text) {
            let id = json.get("id").and_then(JsonValue::as_str).map(ToOwned::to_owned);
            let name = json.get("name").and_then(JsonValue::as_str).map(ToOwned::to_owned)
                .or_else(|| id.clone()).unwrap_or_else(|| fallback_name(path));
            let version = json.get("version").and_then(JsonValue::as_str).map(ToOwned::to_owned);
            let env = match json.get("environment").and_then(JsonValue::as_str) {
                Some("client") => ModEnvironment::ClientOnly,
                Some("server") => ModEnvironment::ServerOnly,
                Some("*") => ModEnvironment::ClientAndServer,
                _ => ModEnvironment::Unknown,
            };
            return Ok(base(path, name, id, version, env));
        }
    }

    for metadata_name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        if let Ok(mut metadata) = zip.by_name(metadata_name) {
            let mut text = String::new();
            if metadata.size()>2*1024*1024 {return Err(io::Error::other(crate::locale::tr("Слишком большие метаданные мода")));}
        metadata.take(2*1024*1024+1).read_to_string(&mut text)?;
        if text.len()>2*1024*1024 {return Err(io::Error::other(crate::locale::tr("Слишком большие метаданные мода")));}
            if let Ok(value) = toml::from_str::<toml::Value>(&text) {
                if let Some(first) = value.get("mods").and_then(toml::Value::as_array).and_then(|a| a.first()) {
                    let id = first.get("modId").and_then(toml::Value::as_str).map(ToOwned::to_owned);
                    let name = first.get("displayName").and_then(toml::Value::as_str).map(ToOwned::to_owned)
                        .or_else(|| id.clone()).unwrap_or_else(|| fallback_name(path));
                    let version = first.get("version").and_then(toml::Value::as_str).map(|v|{
                        if let Some(value)=jar_version.as_deref(){v.replace("${file.jarVersion}",value)}else{v.to_string()}
                    }).filter(|v|!v.contains("${"));
                    return Ok(base(path, name, id, version, ModEnvironment::Unknown));
                }
            }
        }
    }

    Ok(base(path, fallback_name(path), None, None, ModEnvironment::Unknown))
}

fn manifest_version<R:std::io::Read+std::io::Seek>(zip:&mut ZipArchive<R>)->Option<String>{
    let file=zip.by_name("META-INF/MANIFEST.MF").ok()?;if file.size()>512*1024{return None}
    let mut text=String::new();file.take(512*1024+1).read_to_string(&mut text).ok()?;
    let mut lines=Vec::<String>::new();for line in text.lines(){if let Some(rest)=line.strip_prefix(' '){if let Some(previous)=lines.last_mut(){previous.push_str(rest);}}else{lines.push(line.into());}}
    lines.iter().filter_map(|l|l.split_once(':')).find(|(key,_)|key.eq_ignore_ascii_case("Implementation-Version")).map(|(_,value)|value.trim().to_string()).filter(|s|!s.is_empty()&&!s.contains("${"))
}

fn base(
    path: &Path,
    display_name: String,
    mod_id: Option<String>,
    display_version: Option<String>,
    environment: ModEnvironment,
) -> InstalledMod {
    InstalledMod {
        file_name: path.file_name().unwrap_or_default().to_string_lossy().to_string(),
        display_name,
        mod_id,
        display_version,
        project_id: None,
        version_id: None,
        sha512: None,
        environment,
    }
}

fn fallback_name(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().to_string()
}

pub fn scan_mod_directory(mods_dir: &Path) -> io::Result<Vec<InstalledMod>> {
    scan_mods(mods_dir,None,true)
}

#[derive(Default,serde::Serialize,serde::Deserialize)]
struct MetadataCache { #[serde(default)] schema:u32,directory:std::path::PathBuf,entries:std::collections::HashMap<String,CachedMod> }
#[derive(serde::Serialize,serde::Deserialize)]
struct CachedMod { stamp:[u64;3],item:InstalledMod }

/// Display-only cache. Installation/verification keeps using the full scanner.
pub fn scan_mod_directory_cached(mods_dir:&Path, cache:&Path)->io::Result<Vec<InstalledMod>> {
    scan_mods(mods_dir,Some(cache),true)
}
/// Card previews need metadata, not content verification. Keep the full scanner
/// for installation, repair and integrity checks.
pub fn scan_mod_directory_preview_cached(mods_dir:&Path,cache:&Path)->io::Result<Vec<InstalledMod>> {
    scan_mods(mods_dir,Some(cache),false)
}
fn scan_mods(mods_dir:&Path,cache_file:Option<&Path>,hash_files:bool)->io::Result<Vec<InstalledMod>> {
    let mut mods = Vec::new();
    if !mods_dir.is_dir() {
        return Ok(mods);
    }
    let directory=fs::canonicalize(mods_dir)?;
    let previous=cache_file.and_then(|p|fs::read(p).ok()).and_then(|b|serde_json::from_slice::<MetadataCache>(&b).ok()).filter(|c|c.schema==1&&c.directory==directory).unwrap_or_default();
    let mut next=MetadataCache{schema:1,directory,entries:Default::default()};
    for entry in fs::read_dir(mods_dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_name = path.file_name().and_then(|v| v.to_str()).unwrap_or_default();
        if file_name.to_ascii_lowercase().starts_with(crate::cosmetics::INTERNAL_RUNTIME_MOD_PREFIX) {
            continue;
        }
        if path.extension().and_then(|v| v.to_str()).map(|v| v.eq_ignore_ascii_case("jar")) != Some(true) {
            continue;
        }
        let metadata=entry.metadata()?;
        let modified=metadata.modified().ok().and_then(|t|t.duration_since(std::time::UNIX_EPOCH).ok());
        let stamp=[metadata.len(),modified.map(|t|t.as_secs()).unwrap_or(0),modified.map(|t|t.subsec_nanos() as u64).unwrap_or(0)];
        if cache_file.is_some() && stamp[1]!=0 {
            if let Some(cached)=previous.entries.get(file_name).filter(|c|c.stamp==stamp&&(!hash_files||c.item.sha512.is_some())) {
                let info=cached.item.clone();next.entries.insert(file_name.into(),CachedMod{stamp,item:info.clone()});mods.push(info);continue;
            }
        }
        let parsed=inspect_mod_jar(&path);
        let cacheable=parsed.is_ok();
        let mut info = match parsed {
            Ok(info) => info,
            Err(_) => InstalledMod {
                file_name: path.file_name().unwrap_or_default().to_string_lossy().to_string(),
                display_name: fallback_name(&path),
                mod_id: None,
                display_version: None,
                project_id: None,
                version_id: None,
                sha512: None,
                environment: ModEnvironment::Unknown,
            },
        };
        if hash_files {info.sha512 = sha512_file(&path).ok();}
        if cacheable {next.entries.insert(file_name.into(),CachedMod{stamp,item:info.clone()});}
        mods.push(info);
    }
    mods.sort_by(|a, b| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()));
    if let Some(file)=cache_file {
        if let Some(parent)=file.parent(){let _=fs::create_dir_all(parent);}
        if let Ok(bytes)=serde_json::to_vec(&next){let _=crate::core::files::atomic_write(file,&bytes);}
    }
    Ok(mods)
}

fn sha512_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha512::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 { break; }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()))
}
