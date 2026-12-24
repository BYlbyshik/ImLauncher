use std::{fs::File, io::Read, path::Path, sync::LazyLock};

use regex::Regex;

use crate::{
    core::{
        models::{Instance, LoaderKind},
        paths::AppPaths,
    },
    import::metadata::{self, Detected},
};

pub(super) fn exact_version(loader: &LoaderKind, minecraft: &str, value: &str) -> Option<String> {
    let value = metadata::normalize_loader_version(loader, value, minecraft)?;
    (value.len() <= 96
        && value.contains('.')
        && !value.contains("..")
        && !value.ends_with('.')
        && value != minecraft)
        .then_some(value)
}

pub(super) fn pin(
    paths: &AppPaths,
    instance: &Instance,
    progress: &impl Fn(&str),
) -> Result<Instance, String> {
    pin_using(paths, instance, progress, crate::fetch_loader_versions)
}

fn pin_using(
    paths: &AppPaths,
    instance: &Instance,
    progress: &impl Fn(&str),
    versions: impl FnOnce(&LoaderKind, &str) -> Result<Vec<String>, String>,
) -> Result<Instance, String> {
    crate::downloads::check()?;
    let mut resolved = instance.clone();
    if metadata::is_game_version(&resolved.minecraft_version) {
        if resolved.loader == LoaderKind::Vanilla {
            resolved.loader_version = None;
            return Ok(resolved);
        }
        if resolved.loader != LoaderKind::Unknown {
            resolved.loader_version = configured_version(&resolved);
            if resolved.loader_version.is_some() {
                return Ok(resolved);
            }
        }
    }

    progress(crate::locale::text(
        "Определяем точную версию загрузчика…",
        "Finding the exact loader version…",
    ));
    let game_log = resolved.game_dir.join("logs");
    let captured_log = paths.logs.join(format!("game-{}.log", resolved.id));
    if let Some(log) = [
        game_log.join("latest.log"),
        captured_log,
        game_log.join("debug.log"),
    ]
    .iter()
    .find_map(|path| log_identity(path, &resolved))
    {
        resolved.minecraft_version = log.minecraft.unwrap_or_default();
        resolved.loader = log.loader;
        resolved.loader_version = log.loader_version;
        return Ok(resolved);
    }

    metadata::refine(&mut resolved, false);
    if !metadata::is_game_version(&resolved.minecraft_version)
        || resolved.loader == LoaderKind::Unknown
    {
        return Err(unresolved());
    }
    if resolved.loader == LoaderKind::Vanilla {
        resolved.loader_version = None;
        return Ok(resolved);
    }

    resolved.loader_version = configured_version(&resolved)
        .or_else(|| profile_version(&resolved.game_dir.join("versions"), &resolved))
        .or_else(|| profile_version(&paths.runtime.join("minecraft").join("versions"), &resolved));
    if resolved.loader_version.is_some() {
        return Ok(resolved);
    }

    crate::downloads::check()?;
    let available = versions(&resolved.loader, &resolved.minecraft_version).map_err(|error| {
        if crate::downloads::is_cancelled_error(&error) {
            error
        } else {
            format!("{} · {error}", unresolved())
        }
    })?;
    crate::downloads::check()?;
    resolved.loader_version = available
        .iter()
        .find_map(|version| exact_version(&resolved.loader, &resolved.minecraft_version, version));
    if resolved.loader_version.is_none() {
        return Err(unresolved());
    }
    Ok(resolved)
}

fn configured_version(instance: &Instance) -> Option<String> {
    instance
        .loader_version
        .as_deref()
        .and_then(|value| exact_version(&instance.loader, &instance.minecraft_version, value))
}

fn unresolved() -> String {
    crate::locale::text(
        "Не удалось определить точную версию загрузчика. Запусти сборку или выбери версию загрузчика в её настройках.",
        "Could not determine the exact loader version. Launch the instance or choose a loader version in its settings.",
    ).into()
}

fn profile_version(root: &Path, instance: &Instance) -> Option<String> {
    let mut versions =
        metadata::matching_loader_profiles(root, &instance.loader, &instance.minecraft_version)
            .into_iter()
            .filter_map(|version| {
                exact_version(&instance.loader, &instance.minecraft_version, &version)
            });
    let first = versions.next()?;
    versions.all(|version| version == first).then_some(first)
}

fn log_identity(path: &Path, instance: &Instance) -> Option<Detected> {
    static LIGHTWEIGHT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\bLoading Minecraft ([a-z0-9._+-]+) with (Fabric|Quilt) Loader ([a-z0-9._+-]+)",
        )
        .unwrap()
    });
    static FML_GAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)--fml\.mcVersion(?:=|,\s*|\s+)([a-z0-9._+-]+)").unwrap());
    static FML_LOADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)--fml\.(neoForgeVersion|forgeVersion)(?:=|,\s*|\s+)([a-z0-9._+-]+)")
            .unwrap()
    });

    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(512 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    let log = String::from_utf8_lossy(&bytes);
    log.lines().find_map(|line| {
        let (minecraft, loader, version) = if let Some(values) = LIGHTWEIGHT.captures(line) {
            (
                values.get(1)?.as_str(),
                LoaderKind::from_text(values.get(2)?.as_str()),
                values.get(3)?.as_str(),
            )
        } else {
            let minecraft = FML_GAME.captures(line)?.get(1)?.as_str();
            let values = FML_LOADER.captures(line)?;
            let loader = if values
                .get(1)?
                .as_str()
                .eq_ignore_ascii_case("neoForgeVersion")
            {
                LoaderKind::NeoForge
            } else {
                LoaderKind::Forge
            };
            (minecraft, loader, values.get(2)?.as_str())
        };
        if !metadata::is_game_version(minecraft)
            || (metadata::is_game_version(&instance.minecraft_version)
                && instance.minecraft_version != minecraft)
            || (instance.loader != LoaderKind::Unknown && instance.loader != loader)
        {
            return None;
        }
        let loader_version = exact_version(&loader, minecraft, version)?;
        Some(Detected {
            minecraft: Some(minecraft.into()),
            loader,
            loader_version: Some(loader_version),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(root: &Path) -> (AppPaths, Instance) {
        let paths = AppPaths::at(root.to_path_buf());
        let id = uuid::Uuid::new_v4();
        let game_dir = paths.instances.join(id.to_string()).join("game");
        fs::create_dir_all(game_dir.join("logs")).unwrap();
        let instance = Instance {
            id,
            game_dir,
            name: "Auto Fabric".into(),
            minecraft_version: "1.21.8".into(),
            loader: LoaderKind::Fabric,
            loader_version: None,
            icon_path: None,
            java_path: None,
            launch: Default::default(),
            memory_mb: 4096,
            source: crate::core::models::InstanceSource::Native,
            mods: Vec::new(),
        };
        (paths, instance)
    }

    fn fabric_profile(root: &Path, minecraft: &str, version: &str) {
        let id = format!("fabric-loader-{version}-{minecraft}");
        let directory = root.join(&id);
        fs::create_dir_all(&directory).unwrap();
        let doc = serde_json::json!({
            "id": id, "inheritsFrom": minecraft,
            "libraries": [{"name": format!("net.fabricmc:fabric-loader:{version}")}],
        });
        fs::write(directory.join(format!("{id}.json")), doc.to_string()).unwrap();
    }

    #[test]
    fn loader_export_prefers_explicit_then_last_run_over_shared_cache() {
        let root = tempfile::tempdir().unwrap();
        let (paths, mut instance) = fixture(root.path());
        fabric_profile(
            &paths.runtime.join("minecraft/versions"),
            "1.21.8",
            "0.20.1",
        );
        fs::write(
            instance.game_dir.join("logs/latest.log"),
            "[main/INFO]: Loading Minecraft 1.21.8 with Fabric Loader 0.21.1\n",
        )
        .unwrap();
        let no_network =
            |_: &LoaderKind, _: &str| panic!("the instance has an exact local version");
        let pinned = pin_using(&paths, &instance, &|_| {}, no_network).unwrap();
        assert_eq!(pinned.loader_version.as_deref(), Some("0.21.1"));
        assert!(instance.loader_version.is_none());
        instance.loader_version = Some("0.20.2".into());
        let pinned = pin_using(&paths, &instance, &|_| {}, no_network).unwrap();
        assert_eq!(pinned.loader_version.as_deref(), Some("0.20.2"));
    }

    #[test]
    fn loader_export_ignores_wrong_minecraft_and_ambiguous_profiles() {
        let root = tempfile::tempdir().unwrap();
        let (paths, instance) = fixture(root.path());
        fs::write(
            instance.game_dir.join("logs/latest.log"),
            "Loading Minecraft 1.20.1 with Fabric Loader 0.15.0\n",
        )
        .unwrap();
        let versions = paths.runtime.join("minecraft/versions");
        fabric_profile(&versions, "1.21.8", "0.20.1");
        fabric_profile(&versions, "1.21.8", "0.21.1");
        fabric_profile(&versions, "1.21.1", "0.22.1");
        let pinned = pin_using(&paths, &instance, &|_| {}, |loader, minecraft| {
            assert_eq!(loader, &LoaderKind::Fabric);
            assert_eq!(minecraft, "1.21.8");
            Ok(vec!["auto".into(), "0.21.2".into()])
        })
        .unwrap();
        assert_eq!(pinned.loader_version.as_deref(), Some("0.21.2"));
    }

    #[test]
    fn loader_export_recovers_fml_arguments_without_mixing_forge_and_neoforge() {
        let root = tempfile::tempdir().unwrap();
        let (_, mut instance) = fixture(root.path());
        instance.minecraft_version = "1.21.1".into();
        instance.loader = LoaderKind::NeoForge;
        let path = instance.game_dir.join("logs/latest.log");
        fs::write(&path, "ModLauncher running: args [--fml.forgeVersion, 47.4.0, --fml.mcVersion, 1.20.1]\nModLauncher running: args [--fml.neoForgeVersion, 21.1.267, --fml.mcVersion, 1.21.1]\n").unwrap();
        assert_eq!(
            log_identity(&path, &instance)
                .unwrap()
                .loader_version
                .as_deref(),
            Some("21.1.267")
        );
        instance.minecraft_version = "1.20.1".into();
        instance.loader = LoaderKind::Forge;
        assert_eq!(
            log_identity(&path, &instance)
                .unwrap()
                .loader_version
                .as_deref(),
            Some("47.4.0")
        );
    }
}
