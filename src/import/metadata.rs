//! Recover real game/loader identity from launcher metadata, never from assets or schema versions.
use crate::core::models::{Instance, InstanceSource, LoaderKind};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone)]
pub struct Detected {
    pub minecraft: Option<String>,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
}
impl Default for Detected {
    fn default() -> Self {
        Self {
            minecraft: None,
            loader: LoaderKind::Unknown,
            loader_version: None,
        }
    }
}
pub fn is_game_version(value: &str) -> bool {
    static PATTERN: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re=PATTERN.get_or_init(||Regex::new(r"^(?:1\.\d{1,2}(?:\.\d{1,2})?(?:-(?:pre|rc)\d+)?|(?:2[6-9]|3\d)\.\d{1,2}(?:\.\d{1,2})?(?:-(?:snapshot-|pre-|rc-)\d+)?|\d{2}w\d{2}[a-z]|[ab]1\.\d+(?:\.\d+)?|inf-\d+)$").expect("game version pattern"));
    re.is_match(value.trim())
}
fn infer_id(value: &str) -> Option<String> {
    if is_game_version(value) {
        return Some(value.trim().into());
    }
    value
        .split(|c: char| c == '-' || c == '_' || c.is_whitespace())
        .find(|s| is_game_version(s))
        .map(str::to_string)
}
fn tokens(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => {
            for item in items {
                tokens(item, out)
            }
        }
        Value::Object(map) => {
            if let Some(value) = map.get("values").or_else(|| map.get("value")) {
                tokens(value, out)
            }
        }
        _ => {}
    }
}
fn argument(args: &[String], key: &str) -> Option<String> {
    for (i, arg) in args.iter().enumerate() {
        if arg.eq_ignore_ascii_case(key) {
            return args.get(i + 1).cloned();
        }
        if let Some((k, v)) = arg.split_once('=') {
            if k.eq_ignore_ascii_case(key) {
                return Some(v.into());
            }
        }
    }
    None
}
fn string_value(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| {
            value
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}
fn path_string(value: &Value, paths: &[&str]) -> Option<String> {
    paths
        .iter()
        .find_map(|path| value.pointer(path).and_then(string_value))
}
pub fn normalize_loader_version(
    loader: &LoaderKind,
    version: &str,
    minecraft: &str,
) -> Option<String> {
    let mut value = version.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        return None;
    }
    for prefix in [
        "fabric-loader-",
        "quilt-loader-",
        "neoforge-",
        "forge-",
        "fabric-",
        "quilt-",
    ] {
        if value.to_ascii_lowercase().starts_with(prefix) {
            value = &value[prefix.len()..];
            break;
        }
    }
    if let Some(v) = value.strip_prefix(&format!("{minecraft}-")) {
        value = v;
    }
    if matches!(loader, LoaderKind::Fabric | LoaderKind::Quilt) {
        // Legacy launcher IDs append Minecraft to the loader version. A dash
        // inside a real pre-release (or +build suffix) must remain intact.
        value = value.strip_suffix(&format!("-{minecraft}")).unwrap_or(value);
    }
    if value
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b".-_+".contains(&c))
        && value.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && !value.is_empty()
    {
        Some(value.into())
    } else {
        None
    }
}
pub fn from_document(id: &str, value: &Value) -> Detected {
    let mut out = Detected::default();
    let mut args = Vec::new();
    if let Some(game) = value.pointer("/arguments/game") {
        tokens(game, &mut args);
    }
    if let Some(legacy) = value.get("minecraftArguments").and_then(Value::as_str) {
        args.extend(
            legacy
                .split_whitespace()
                .map(|s| s.trim_matches(['\'', '"']).to_string()),
        );
    }
    out.minecraft = argument(&args, "--fml.mcVersion").filter(|v| is_game_version(v));
    if let Some(version) = argument(&args, "--fml.neoForgeVersion") {
        out.loader = LoaderKind::NeoForge;
        out.loader_version = Some(version);
    } else if let Some(version) = argument(&args, "--fml.forgeVersion") {
        out.loader = LoaderKind::Forge;
        out.loader_version = Some(version);
    }
    if out.minecraft.is_none() {
        for key in [
            "/minecraftVersion",
            "/minecraft_version",
            "/minecraftVersionName",
            "/gameVersion",
            "/baseModLoader/minecraftVersion",
            "/game_version",
            "/mcVersion",
            "/minecraft/version",
            "/metadata/game_version",
            "/modpackVersion/gameVersion",
            "/modpackVersion/minecraftVersion",
            "/version/gameVersion",
            "/version/minecraftVersion",
            "/modpack/gameVersion",
        ] {
            if let Some(version) = value
                .pointer(key)
                .and_then(string_value)
                .filter(|v| is_game_version(v))
            {
                out.minecraft = Some(version);
                break;
            }
        }
    }
    if let Some(dependencies) = value.get("dependencies").and_then(Value::as_object) {
        if out.minecraft.is_none() { out.minecraft = dependencies.get("minecraft").and_then(Value::as_str).filter(|v|is_game_version(v)).map(str::to_string); }
        if out.loader == LoaderKind::Unknown {
            for (key, kind) in [("fabric-loader",LoaderKind::Fabric),("quilt-loader",LoaderKind::Quilt),("forge",LoaderKind::Forge),("neoforge",LoaderKind::NeoForge)] {
                if let Some(version) = dependencies.get(key).and_then(Value::as_str) { out.loader=kind;out.loader_version=Some(version.into());break; }
            }
        }
    }
    if out.loader == LoaderKind::Unknown {
        if let Some(loaders) = value.pointer("/minecraft/modLoaders").and_then(Value::as_array) {
            if let Some(id) = loaders.iter().find(|l|l.get("primary").and_then(Value::as_bool)==Some(true)).or_else(||loaders.first()).and_then(|l|l.get("id")).and_then(Value::as_str) {
                let kind=LoaderKind::from_text(id);
                if kind!=LoaderKind::Unknown {out.loader=kind;out.loader_version=Some(id.into());}
            }
        }
    }
    let explicit_loader = path_string(
        value,
        &[
            "/baseModLoader/name",
            "/loader/type",
            "/loader/loader_type",
            "/loader",
            "/metadata/loader",
            "/modLoader/type",
            "/modpackVersion/minecraftVersionType/name",
            "/version/minecraftVersionType/name",
        ],
    );
    if out.loader == LoaderKind::Unknown {
        if let Some(text) = explicit_loader.as_deref() {
            out.loader = LoaderKind::from_text(text);
        }
    }
    if out.loader_version.is_none() {
        out.loader_version = path_string(
            value,
            &[
                "/baseModLoader/forgeVersion",
                "/baseModLoader/version",
                "/loader/version",
                "/loader_version/version",
                "/loader_version/id",
                "/loader_version",
                "/metadata/loader_version",
                "/modLoader/version",
                "/modpackVersion/forgeVersion",
                "/version/forgeVersion",
            ],
        );
        if out.loader_version.is_none() {
            out.loader_version = explicit_loader.filter(|s| s.bytes().any(|c| c.is_ascii_digit()));
        }
    }
    if let Some(components) = value.get("components").and_then(Value::as_array) {
        for component in components {
            let uid = component["uid"].as_str().unwrap_or("");
            let version = component["version"].as_str().unwrap_or("");
            if uid == "net.minecraft" && is_game_version(version) {
                out.minecraft = Some(version.into());
            }
            let family = if uid.contains("fabric-loader") {
                LoaderKind::Fabric
            } else if uid.contains("quilt-loader") {
                LoaderKind::Quilt
            } else if uid.contains("neoforged") {
                LoaderKind::NeoForge
            } else if uid == "net.minecraftforge" {
                LoaderKind::Forge
            } else {
                LoaderKind::Unknown
            };
            if family != LoaderKind::Unknown {
                out.loader = family;
                out.loader_version = Some(version.into());
            }
        }
    }
    if out.loader == LoaderKind::Unknown {
        let hint = id.to_ascii_lowercase();
        if hint.starts_with("quilt-loader-") {
            out.loader = LoaderKind::Quilt;
        } else if hint.starts_with("fabric-loader-") {
            out.loader = LoaderKind::Fabric;
        }
    }
    if let Some(libs) = value.get("libraries").and_then(Value::as_array) {
        for lib in libs {
            let Some(name) = lib
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| lib.as_str())
            else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            let parts = name.split(':').collect::<Vec<_>>();
            let version = parts.get(2).copied();
            let family = if lower.starts_with("net.fabricmc:fabric-loader:") {
                LoaderKind::Fabric
            } else if lower.starts_with("org.quiltmc:quilt-loader:") {
                LoaderKind::Quilt
            } else if lower.starts_with("net.neoforged:neoforge:")
                || lower.starts_with("net.neoforged:forge:")
            {
                LoaderKind::NeoForge
            } else if lower.starts_with("net.minecraftforge:forge:") {
                LoaderKind::Forge
            } else {
                LoaderKind::Unknown
            };
            if family != LoaderKind::Unknown {
                if out.loader == LoaderKind::Unknown || out.loader == LoaderKind::Vanilla {
                    out.loader = family.clone();
                }
                if out.loader == family && out.loader_version.is_none() {
                    out.loader_version = version.map(str::to_string);
                }
                if out.loader == family && out.minecraft.is_none() {
                    out.minecraft = version
                        .and_then(|v| v.split('-').next())
                        .filter(|v| is_game_version(v))
                        .map(str::to_string);
                }
            }
            if out.loader == LoaderKind::Unknown
                && lower.starts_with("net.neoforged.fancymodloader:")
            {
                out.loader = LoaderKind::NeoForge;
            }
        }
    }
    if out.minecraft.is_none() {
        out.minecraft = value
            .get("inheritsFrom")
            .and_then(Value::as_str)
            .filter(|v| is_game_version(v))
            .map(str::to_string);
    }
    if out.minecraft.is_none() {
        out.minecraft =
            infer_id(id).or_else(|| value.get("id").and_then(Value::as_str).and_then(infer_id));
    }
    if out.loader == LoaderKind::Unknown {
        out.loader = LoaderKind::from_text(id);
        if out.loader == LoaderKind::Unknown
            && out.minecraft.is_some()
            && value
                .get("mainClass")
                .and_then(Value::as_str)
                .is_some_and(|s| s == "net.minecraft.client.main.Main")
        {
            out.loader = LoaderKind::Vanilla;
        }
    }
    if out.loader_version.is_none() {
        let lower = id.to_ascii_lowercase();
        for prefix in ["fabric-loader-", "quilt-loader-", "neoforge-", "forge-"] {
            if let Some((_, rest)) = lower.split_once(prefix) {
                out.loader_version = Some(rest.into());
                break;
            }
        }
    }
    if let Some(version) = out.loader_version.take() {
        out.loader_version = normalize_loader_version(
            &out.loader,
            &version,
            out.minecraft.as_deref().unwrap_or(""),
        );
    }
    out
}
fn read_json(path: &Path) -> Option<Value> {
    if fs::metadata(path).ok()?.len() > 16 * 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let bytes = bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes);
    serde_json::from_slice(bytes).ok()
}
fn absorb(target: &mut Detected, next: Detected) {
    if target.minecraft.is_none() {
        target.minecraft = next.minecraft;
    }
    if target.loader == LoaderKind::Unknown
        || (target.loader == LoaderKind::Vanilla
            && next.loader != LoaderKind::Vanilla
            && next.loader != LoaderKind::Unknown)
    {
        target.loader = next.loader;
        target.loader_version = next.loader_version;
    } else if target.loader_version.is_none() && target.loader == next.loader {
        target.loader_version = next.loader_version;
    }
}
fn chain(id: &str, value: &Value, roots: &[PathBuf], seen: &mut HashSet<String>) -> Detected {
    let mut out = from_document(id, value);
    if seen.len() >= 16 {
        return out;
    }
    if let Some(parent) = value.get("inheritsFrom").and_then(Value::as_str) {
        if !parent.contains(['/', '\\', ':']) && seen.insert(parent.to_string()) {
            for root in roots {
                let path = root.join(parent).join(format!("{parent}.json"));
                if let Some(v) = read_json(&path) {
                    absorb(&mut out, chain(parent, &v, roots, seen));
                    break;
                }
            }
        }
    }
    out
}
pub fn refine(instance: &mut Instance, force: bool) -> bool {
    let original = (instance.minecraft_version.clone(), instance.loader.clone(), instance.loader_version.clone());
    instance.loader_version = instance.loader_version.as_deref()
        .and_then(|v|normalize_loader_version(&instance.loader,v,&instance.minecraft_version));
    if !force && is_game_version(&instance.minecraft_version) && instance.loader != LoaderKind::Unknown
        && (instance.loader == LoaderKind::Vanilla || instance.loader_version.is_some()) {
        return original.2 != instance.loader_version;
    }
    let mut bases = vec![instance.game_dir.clone()];
    if let Some(parent) = instance.game_dir.parent() {
        if [
            "mmc-pack.json",
            "instance.cfg",
            "instance.json",
            "profile.json",
            "minecraftinstance.json", "manifest.json", "modrinth.index.json",
        ]
        .iter()
        .any(|name| parent.join(name).is_file())
        {
            bases.push(parent.into());
        }
    }
    if let InstanceSource::Imported { original_path, .. } = &instance.source {
        if !bases.contains(original_path) {
            bases.push(original_path.clone());
        }
    }
    let mut roots = Vec::new();
    for base in &bases {
        roots.push(base.join("versions"));
        for ancestor in base.ancestors().take(5) {
            if ancestor.file_name().is_some_and(|s| s == "versions") {
                roots.push(ancestor.into());
            }
        }
    }
    let mut detected = Detected::default();
    for base in &bases {
        let mut candidates = [
            "mmc-pack.json",
            "profile.json",
            "minecraftinstance.json",
            "instance.json",
            "manifest.json", "modrinth.index.json",
        ]
        .iter()
        .map(|n| base.join(n))
        .collect::<Vec<_>>();
        let mut jsons = fs::read_dir(base)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    && !candidates.contains(p)
                    && p.file_name().is_none_or(|n| {
                        n != "TlauncherProfiles.json"
                            && n != "launcher_accounts.json"
                            && n != "usercache.json"
                    })
            })
            .collect::<Vec<_>>();
        jsons.sort();
        candidates.extend(jsons);
        for path in candidates {
            let Some(value) = read_json(&path) else {
                continue;
            };
            let metadata = value.get("arguments").is_some()
                || value.get("inheritsFrom").is_some()
                || value.get("components").is_some()
                || value.get("minecraftVersion").is_some()
                || value.get("minecraft_version").is_some()
                || value.get("minecraftVersionName").is_some()
                || value.get("mcVersion").is_some()
                || value.pointer("/minecraft/version").is_some()
                || value.pointer("/dependencies/minecraft").is_some()
                || value.get("game_version").is_some()
                || value.pointer("/metadata/game_version").is_some()
                || value.get("gameVersion").is_some()
                || value.get("baseModLoader").is_some()
                || value.get("modpackVersion").is_some()
                || value.get("version").is_some_and(Value::is_object);
            if !metadata {
                continue;
            }
            let hint = path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
            absorb(
                &mut detected,
                chain(hint, &value, &roots, &mut HashSet::new()),
            );
        }
        if detected.minecraft.is_some()
            && detected.loader != LoaderKind::Unknown
            && (detected.loader == LoaderKind::Vanilla || detected.loader_version.is_some())
        {
            break;
        }
    }
    if (force || !is_game_version(&instance.minecraft_version)) && detected.minecraft.is_some() {
        instance.minecraft_version = detected.minecraft.clone().unwrap();
    }
    if force || instance.loader == LoaderKind::Unknown {
        if detected.loader != LoaderKind::Unknown {
            instance.loader = detected.loader.clone();
        }
    }
    if (force || instance.loader_version.is_none()) && detected.loader == instance.loader
        && detected.minecraft.as_deref().is_none_or(|version| version == instance.minecraft_version)
        && detected.loader_version.is_some() {
        instance.loader_version = detected.loader_version;
    }
    instance.loader_version = instance
        .loader_version
        .as_deref()
        .and_then(|v| normalize_loader_version(&instance.loader, v, &instance.minecraft_version));
    original
        != (
            instance.minecraft_version.clone(),
            instance.loader.clone(),
            instance.loader_version.clone(),
        )
}
pub(crate) fn matching_loader_profiles(root: &Path, loader: &LoaderKind, minecraft: &str) -> Vec<String> {
    let mut results = Vec::new();
    let roots = [root.to_path_buf()];
    let Ok(entries) = fs::read_dir(root) else { return results };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) { continue; }
        let name = entry.file_name();
        let Some(id) = name.to_str() else { continue; };
        let path = entry.path().join(format!("{id}.json"));
        let Some(document) = read_json(&path) else { continue; };
        let detected = chain(id, &document, &roots, &mut HashSet::new());
        if detected.loader == *loader && detected.minecraft.as_deref() == Some(minecraft) {
            if let Some(version) = detected.loader_version { results.push(version); }
        }
    }
    results
}

pub fn ensure_launchable(instance: &mut Instance) -> io::Result<()> {
    refine(instance, false);
    if !is_game_version(&instance.minecraft_version) || instance.loader == LoaderKind::Unknown {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::locale::tr("Не удалось однозначно определить Minecraft/загрузчик. Открой «Параметры» импорта или «Определить версию повторно»; название сборки не является версией игры."),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn perfect_world_values_reveal_actual_neoforge_identity() {
        let value: Value =
            serde_json::from_str(include_str!("testdata/perfect-world.json")).unwrap();
        let detected = from_document("PerfectWorld", &value);
        assert_eq!(detected.minecraft.as_deref(), Some("1.21.1"));
        assert_eq!(detected.loader, LoaderKind::NeoForge);
        assert_eq!(detected.loader_version.as_deref(), Some("21.1.248"));
    }
    #[test]
    fn curseforge_loader_name_is_not_used_as_installer_version() {
        let d = from_document(
            "Pack",
            &json!({"gameVersion":"1.20.1","baseModLoader":{"name":"forge-47.4.0"}}),
        );
        assert_eq!(d.loader, LoaderKind::Forge);
        assert_eq!(d.loader_version.as_deref(), Some("47.4.0"));
    }
    #[test]
    fn pack_names_and_neoforge_versions_are_not_minecraft_versions() {
        assert!(!is_game_version("PerfectWorld"));
        assert!(!is_game_version("21.1.248"));
        assert!(!is_game_version("unknown"));
        assert!(is_game_version("1.21.8"));
        assert!(is_game_version("26.1.2"));
        assert!(is_game_version("25w14a"));
        let d = from_document(
            "PerfectWorld",
            &json!({"javaVersion":{"majorVersion":21},"assetIndex":{"id":"17"}}),
        );
        assert!(d.minecraft.is_none());
    }
    #[test]
    fn modern_and_legacy_forge_arguments_are_supported() {
        for value in [
            json!({"minecraftArguments":"--fml.mcVersion 1.20.1 --fml.forgeVersion 47.4.0"}),
            json!({"arguments":{"game":[{"value":["--fml.mcVersion","1.20.1","--fml.forgeVersion=47.4.0"]}]}}),
        ] {
            let d = from_document("NotAVersion", &value);
            assert_eq!(d.minecraft.as_deref(), Some("1.20.1"));
            assert_eq!(d.loader_version.as_deref(), Some("47.4.0"));
        }
    }
}

pub fn resolve_instance(paths:&crate::core::paths::AppPaths,id:&str)->Result<Instance,String> {
    let observed=crate::core::config::load_instances(paths).map_err(|e|e.to_string())?.into_iter()
        .find(|i|i.id.to_string()==id).ok_or(crate::locale::tr("Сборка не найдена или уже удалена"))?;
    let mut repaired=observed.clone();
    if refine(&mut repaired,false) {
        crate::core::config::merge_instance_identity(paths,&observed,&repaired).map_err(|e|e.to_string())
    } else {Ok(repaired)}
}
