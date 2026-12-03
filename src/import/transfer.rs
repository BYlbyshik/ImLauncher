use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use walkdir::{DirEntry, WalkDir};

use crate::{
    content::scanner::scan_mod_directory,
    core::{config::save_instance, models::Instance, paths::AppPaths},
};

#[derive(Debug, Clone, Copy)]
pub enum ImportMode {
    Copy,
    AdoptInPlace,
}

pub fn import_instance(
    paths: &AppPaths,
    source: &Instance,
    mode: ImportMode,
) -> io::Result<Instance> {
    if !source.game_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            crate::locale::formatted("папка исходной сборки не найдена: {}", &[format!("{}", source.game_dir.display())], &[]),
        ));
    }

    let mut instance = source.clone();
    super::metadata::ensure_launchable(&mut instance)?;
    // Discovery IDs are temporary. Generate the permanent ID only when the
    // user actually imports, so every import has its own destination.
    if matches!(mode, ImportMode::Copy) {
        instance.id = uuid::Uuid::new_v4();
        instance.name = unique_import_name(paths, &instance.name);
    }

    match mode {
        ImportMode::AdoptInPlace => {
            instance.mods = scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
            save_instance(paths, &instance)?;
        }
        ImportMode::Copy => {
            let destination_root = paths.instances.join(instance.id.to_string());
            let destination_game = destination_root.join("game");

            let canonical_source = fs::canonicalize(&source.game_dir)?;
            fs::create_dir_all(&paths.instances)?;
            if fs::canonicalize(&paths.instances)?.starts_with(&canonical_source) {
                return Err(io::Error::other(
                    crate::locale::tr("Папка назначения находится внутри исходной папки. Выбери конкретную сборку."),
                ));
            }
            fs::create_dir(&destination_root)?;
            let mut cleanup = IncompleteImport(Some(destination_root.clone()));
            copy_game_data(&canonical_source, &destination_game)?;

            instance.game_dir = destination_game;
            instance.icon_path =
                copy_instance_icon(source.icon_path.as_deref(), &destination_root)?;
            instance.mods = scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
            save_instance(paths, &instance)?;
            cleanup.0 = None;
        }
    }

    // A successful import must be immediately discoverable by the same loader
    // that feeds the home library. This catches malformed metadata instead of
    // showing a misleading "готово" message.
    let persisted = crate::core::config::load_instances(paths)?
        .into_iter()
        .any(|item| item.id == instance.id);
    if !persisted {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            crate::locale::tr("instance.json сохранён, но ImLauncher не смог прочитать импортированную сборку"),
        ));
    }

    Ok(instance)
}

fn unique_import_name(paths: &AppPaths, requested: &str) -> String {
    let used: HashSet<String> = crate::core::config::load_instances(paths)
        .unwrap_or_default()
        .into_iter()
        .map(|item| item.name.to_lowercase())
        .collect();
    let base = requested.trim();
    let base = if base.is_empty() {
        crate::locale::tr("Импортированная сборка")
    } else {
        base
    };
    if !used.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    for index in 2..10_000 {
        let candidate = crate::locale::formatted("{base} (импорт {index})", &[], &[("base", format!("{}", base)), ("index", format!("{}", index))]);
        if !used.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    crate::locale::formatted("{base} (импорт)", &[], &[("base", format!("{}", base))])
}

fn copy_instance_icon(
    source: Option<&Path>,
    destination_root: &Path,
) -> io::Result<Option<PathBuf>> {
    let Some(source) = source.filter(|path| path.is_file()) else {
        return Ok(None);
    };
    let extension = source.extension().and_then(|v| v.to_str()).unwrap_or("png");
    let destination = destination_root.join(format!("icon.{extension}"));
    fs::create_dir_all(destination_root)?;
    fs::copy(source, &destination)?;
    Ok(Some(destination))
}

// This guard owns only the fresh UUID directory created above; failed imports
// never leave a half-copy and never remove the third-party source.
struct IncompleteImport(Option<PathBuf>);
impl Drop for IncompleteImport {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn copy_game_data(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;

    // Shared runtime payload can be many gigabytes and is not part of a user
    // profile. ImLauncher will provide its own game libraries/runtime later.
    const SKIP_DIRS: &[&str] = &[
        "assets",
        "libraries",
        "runtime",
        "versions",
        "webcache2",
        "logs",
        "crash-reports",
        ".imlauncher-update-backups",
        "java_versions",
        "jre",
        ".ftbapp",
        ".git",
        "webcache",
        "cache",
    ];

    let walker = WalkDir::new(source)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| !is_skipped_tlauncher_entry(source, entry, SKIP_DIRS));

    for entry in walker {
        let entry = entry.map_err(io::Error::other)?;
        let relative = entry
            .path()
            .strip_prefix(source)
            .map_err(io::Error::other)?;
        if relative.as_os_str().is_empty() {
            continue;
        }

        // The entire versions tree is shared payload. Per-version modpacks are
        // imported separately as their own instances by the TLauncher parser.
        if relative
            .components()
            .next()
            .is_some_and(|c| c.as_os_str() == "versions")
        {
            continue;
        }

        let target = destination.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if should_skip_sensitive_file(relative) {
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn is_skipped_tlauncher_entry(source: &Path, entry: &DirEntry, skip_dirs: &[&str]) -> bool {
    if entry.path() == source {
        return false;
    }
    let Ok(relative) = entry.path().strip_prefix(source) else {
        return false;
    };
    let Some(first) = relative.components().next() else {
        return false;
    };
    let first = first.as_os_str().to_string_lossy();
    skip_dirs
        .iter()
        .any(|name| first.eq_ignore_ascii_case(name))
}

fn should_skip_sensitive_file(relative: &Path) -> bool {
    let Some(name) = relative.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "tlauncherprofiles.json"
            | "launcher_accounts.json"
            | "launcher_accounts_microsoft_store.json"
            | "usercache.json"
            | "accounts.json"
            | "accounts.dat"
            | "auth.json"
            | "users.json"
            | "hmcl_accounts.json"
            | "launcher_profiles.json"
            | "launcher_profiles_microsoft_store.json"
            | "authentication.json"
            | "credentials.json"
            | "tokens.json"
    )
}
