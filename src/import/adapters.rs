//! Vendor manifests are data only: launch hooks, wrappers and credentials are never executed.
use super::{
    discovery::{LauncherKind, child_dirs, direct_kind},
    metadata::{self, Detected},
    parsers::read_json,
};
use crate::core::models::{Instance, InstanceSource, LaunchSettings, LoaderKind};
use serde_json::Value;
use std::{
    io,
    path::{Path, PathBuf},
};

fn text(v: &Value, paths: &[&str]) -> Option<String> {
    paths.iter().find_map(|p| {
        v.pointer(p)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
    })
}
fn number(v: &Value, paths: &[&str]) -> Option<u32> {
    paths.iter().find_map(|p| {
        v.pointer(p)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| (256..=131072).contains(n))
    })
}
pub fn identity(value: &Value) -> Detected {
    let mut d = metadata::from_document("", value);
    if d.minecraft.is_none() {
        d.minecraft = text(
            value,
            &[
                "/game_configuration/version/release",
                "/loader/mcVersion",
                "/runtime/minecraft",
                "/id",
            ],
        )
        .filter(|s| metadata::is_game_version(s));
    }
    let mut loader = text(
        value,
        &[
            "/launcher/loaderVersion/type",
            "/launcher/loaderVersion/loaderType",
            "/loader/loaderType",
            "/modLoader",
        ],
    );
    let mut version = text(
        value,
        &["/launcher/loaderVersion/version", "/loader/loaderVersion"],
    );
    for (key, name) in [
        ("neoForged", "NeoForge"),
        ("forge", "Forge"),
        ("fabricLoader", "Fabric"),
        ("quiltLoader", "Quilt"),
    ] {
        if let Some(v) = text(value, &[&format!("/runtime/{key}")]) {
            loader = Some(name.into());
            version = Some(v);
            break;
        }
    }
    if let Some(items) = value
        .pointer("/game_configuration/version/modloaders")
        .and_then(Value::as_array)
    {
        if let Some(item) = items.first() {
            loader = text(item, &["/type"]);
            version = text(item, &["/version"]);
        }
    }
    if let Some(targets) = value.get("targets").and_then(Value::as_array) {
        for t in targets {
            let name = t["name"].as_str().unwrap_or("");
            let kind = t["type"].as_str().unwrap_or("");
            if name.eq_ignore_ascii_case("minecraft") || kind.eq_ignore_ascii_case("game") {
                if let Some(v) = text(t, &["/version"]).filter(|s| metadata::is_game_version(s)) {
                    d.minecraft = Some(v);
                }
            } else if LoaderKind::from_text(name) != LoaderKind::Unknown {
                loader = Some(name.into());
                version = text(t, &["/version"]);
            }
        }
    }
    if let Some(s) = loader {
        let family = LoaderKind::from_text(&s);
        if family != LoaderKind::Unknown {
            d.loader = family;
            d.loader_version =
                version.or_else(|| s.bytes().any(|b| b.is_ascii_digit()).then_some(s));
        }
    }
    // These schemas explicitly describe a plain runtime when no modloader exists.
    if d.loader == LoaderKind::Unknown
        && (value.get("runtime").is_some()
            || value
                .pointer("/game_configuration/version/release")
                .is_some()
            || value.pointer("/loader/mcVersion").is_some()
            || value.get("launcher").is_some()
            || value.get("targets").is_some()
            || value
                .get("modLoader")
                .is_some_and(|v| v.as_str() == Some("")))
    {
        d.loader = LoaderKind::Vanilla;
    }
    d.loader_version = d.loader_version.as_deref().and_then(|s| {
        metadata::normalize_loader_version(&d.loader, s, d.minecraft.as_deref().unwrap_or(""))
    });
    if value
        .pointer("/game_configuration/version/modloaders")
        .and_then(Value::as_array)
        .is_some_and(|a| a.len() > 1)
    {
        d.loader = LoaderKind::Unknown;
        d.loader_version = None;
    }
    d
}
fn instance(dir: &Path, label: &str, value: &Value, d: Detected, game_dir: PathBuf) -> Instance {
    let memory = number(
        value,
        &[
            "/game_configuration/memory/max_mb",
            "/launcher/maximumMemory",
            "/memory",
            "/maxMemory",
        ],
    )
    .unwrap_or(4096);
    let java = text(value, &["/launcher/javaPath", "/jrePath", "/java"])
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    Instance {
        id: uuid::Uuid::new_v4(),
        name: text(value, &["/launcher/name", "/name"])
            .unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into()),
        minecraft_version: d.minecraft.unwrap_or_else(|| "unknown".into()),
        loader: d.loader,
        loader_version: d.loader_version,
        game_dir,
        icon_path: [
            "icon.png",
            "icon.webp",
            "instance.png",
            "logo.png",
            ".ftbapp/logo.png",
        ]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file()),
        java_path: java.clone(),
        memory_mb: memory,
        launch: LaunchSettings::imported(memory, java),
        source: InstanceSource::Imported {
            launcher: label.into(),
            original_path: dir.into(),
        },
        mods: vec![],
    }
}
pub fn enumerate(kind: &LauncherKind, root: &Path) -> io::Result<Vec<Instance>> {
    let dirs = instance_dirs(root);
    let mut out = Vec::new();
    for dir in dirs {
        if direct_kind(&dir).as_ref() != Some(kind) {
            continue;
        }
        let label = match kind {
            LauncherKind::AtLauncher => "ATLauncher",
            LauncherKind::Ftb => "FTB App",
            LauncherKind::GdLauncher => "GDLauncher",
            LauncherKind::Technic => "Technic Launcher",
            LauncherKind::Xmcl => "XMCL",
            LauncherKind::Millida => "Millida Launcher",
            _ => continue,
        };
        let mut value = [
            "millida-settings.json",
            ".ftbapp/instance.json",
            "instance.json",
            "config.json",
            "bin/version.json",
        ]
        .iter()
        .find_map(|n| read_json(&dir.join(n)).ok())
        .unwrap_or(Value::Null);
        if value.get("edition").and_then(Value::as_str) == Some("bedrock") {
            continue;
        }
        let mut d = identity(&value);
        if *kind == LauncherKind::Millida {
            d.minecraft = text(&value, &["/version"]).filter(|s| metadata::is_game_version(s));
            d.loader_version = text(&value, &["/loaderVersion"]).as_deref().and_then(|v| {
                metadata::normalize_loader_version(
                    &d.loader,
                    v,
                    d.minecraft.as_deref().unwrap_or(""),
                )
            });
        }
        // New FTB moved version.json under .ftbapp; root version.json is only a marker.
        if *kind == LauncherKind::Ftb {
            for file in [".ftbapp/version.json", "version.json"] {
                if let Ok(v) = read_json(&dir.join(file)) {
                    let next = identity(&v);
                    if d.minecraft.is_none() {
                        d.minecraft = next.minecraft
                    }
                    if next.loader != LoaderKind::Unknown && next.loader != LoaderKind::Vanilla {
                        d.loader = next.loader;
                        d.loader_version = next.loader_version;
                    }
                }
            }
        }
        if *kind == LauncherKind::Technic {
            if let Ok(v) = read_json(&dir.join("modpack.json")) {
                if let Some(name) = v.get("name") {
                    value["name"] = name.clone();
                }
            }
        }
        let game = if *kind == LauncherKind::GdLauncher && dir.join("instance").is_dir() {
            dir.join("instance")
        } else {
            dir.clone()
        };
        out.push(instance(&dir, label, &value, d, game));
    }
    Ok(out)
}
pub fn instance_dirs(root: &Path) -> Vec<PathBuf> {
    if direct_kind(root).is_some() {
        return vec![root.into()];
    }
    let mut out = Vec::new();
    for name in ["instances", "Instances", "profiles", "modpacks"] {
        out.extend(child_dirs(&root.join(name)))
    }
    if out.is_empty() {
        out = child_dirs(root)
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(super::discovery::path_key(p)));
    out
}
pub fn minecraft(root: &Path) -> io::Result<Vec<Instance>> {
    let mut out = Vec::new();
    if let Ok(v) = read_json(&root.join("launcher_profiles.json")) {
        if let Some(profiles) = v["profiles"].as_object() {
            for p in profiles.values() {
                let Some(id) = p["lastVersionId"]
                    .as_str()
                    .filter(|s| !s.contains(['/', '\\', ':']))
                else {
                    continue;
                };
                let Ok(doc) = read_json(&root.join("versions").join(id).join(format!("{id}.json")))
                else {
                    continue;
                };
                let d = metadata::from_document(id, &doc);
                let game = text(p, &["/gameDir"])
                    .map(PathBuf::from)
                    .map(|p| if p.is_absolute() { p } else { root.join(p) })
                    .unwrap_or_else(|| root.into());
                if game.is_dir() {
                    out.push(instance(root, crate::locale::tr("Minecraft / совместимый"), p, d, game));
                }
            }
        }
    }
    let had_profiles = !out.is_empty();
    let direct = root
        .file_name()
        .map(|n| root.join(format!("{}.json", n.to_string_lossy())))
        .filter(|p| p.is_file());
    let dirs = if direct.is_some() {
        vec![root.to_path_buf()]
    } else {
        child_dirs(&root.join("versions"))
    };
    for dir in dirs {
        let id = dir.file_name().unwrap_or_default().to_string_lossy();
        let Ok(doc) = read_json(&dir.join(format!("{id}.json"))) else {
            continue;
        };
        let isolated = [
            "mods",
            "saves",
            "config",
            "resourcepacks",
            "shaderpacks",
            "screenshots",
        ]
        .iter()
        .any(|n| dir.join(n).is_dir());
        if !isolated && had_profiles {
            continue;
        }
        let d = metadata::from_document(&id, &doc);
        let mut item = instance(
            &dir,
            crate::locale::tr("Minecraft / совместимый"),
            &doc,
            d,
            if isolated || direct.is_some() {
                dir.clone()
            } else {
                root.into()
            },
        );
        item.name = id.into_owned();
        out.push(item);
    }
    Ok(out)
}
