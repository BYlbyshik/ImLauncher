use std::{
    collections::HashSet,
    fs,
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::Utc;
use uuid::Uuid;
use walkdir::WalkDir;

use crate::{
    core::{
        config::{load_instances, save_instance},
        models::{Instance, InstanceSource},
        paths::AppPaths,
    },
};
use super::{modrinth::ModrinthProvider, scanner::scan_mod_directory};

const ROLLBACK_TTL_SECS: u64 = 7 * 24 * 60 * 60;

#[derive(Debug, Clone)]
pub struct SingleModUpdate {
    pub mod_name: String,
    pub previous_version: String,
    pub new_version: String,
    pub updated: bool,
    pub backup_path: Option<PathBuf>,
    pub installed_files: usize,
    pub project_id: String,
    pub main_file_name: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BulkUpdateReport {
    pub scanned: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub unresolved: Vec<String>,
    pub failed: Vec<String>,
    pub backup_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct MigrationItem {
    pub name: String,
    pub project_id: Option<String>,
    pub target_version: Option<String>,
    pub compatible: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct MigrationAnalysis {
    pub items: Vec<MigrationItem>,
}

impl MigrationAnalysis {
    pub fn transferable(&self) -> usize { self.items.iter().filter(|item| item.compatible).count() }
    pub fn blocked(&self) -> usize { self.items.len().saturating_sub(self.transferable()) }
}

#[derive(Debug, Clone)]
pub struct MigrationResult {
    pub instance: Instance,
    pub installed_projects: usize,
    pub skipped_projects: usize,
}

/// Update exactly one user-selected mod.
pub fn update_single_mod(
    instance: &Instance,
    file_name: &str,
    provider: &ModrinthProvider,
) -> Result<SingleModUpdate, String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Обновление содержимого"));crate::downloads::check()?;
    let loader = instance.loader.modrinth_slug()
        .ok_or_else(|| crate::locale::tr("Для этой сборки не определён поддерживаемый mod loader").to_string())?;
    let mods_dir = instance.game_dir.join("mods");
    let installed = scan_mod_directory(&mods_dir).map_err(|e| e.to_string())?;
    let current = installed.into_iter()
        .find(|m| m.file_name == file_name)
        .ok_or_else(|| crate::locale::tr("Мод больше не найден в папке сборки").to_string())?;
    let old_path = mods_dir.join(&current.file_name);
    if !old_path.is_file() {
        return Err(crate::locale::tr("JAR выбранного мода отсутствует").into());
    }

    let remote_current = if let Some(hash) = current.sha512.as_deref() {
        provider.version_from_sha512(hash)?
    } else {
        None
    };

    let project_id = if let Some(version) = remote_current.as_ref() {
        version.project_id.clone()
    } else {
        resolve_project_id(provider, instance, &current.display_name)?
            .ok_or_else(|| crate::locale::tr("Не удалось однозначно сопоставить этот JAR с проектом Modrinth. Обновление отменено.").to_string())?
    };

    let newest = provider.newest_compatible_version(&project_id, &instance.minecraft_version, loader)?
        .ok_or_else(|| crate::locale::tr("Для этой версии Minecraft нет совместимого обновления").to_string())?;
    let previous_version = remote_current.as_ref()
        .map(|v| v.version_number.clone())
        .or_else(|| current.display_version.clone())
        .unwrap_or_else(|| crate::locale::tr("неизвестно").into());

    if remote_current.as_ref().is_some_and(|v| v.id == newest.id) {
        return Ok(SingleModUpdate {
            mod_name: current.display_name,
            previous_version: previous_version.clone(),
            new_version: previous_version,
            updated: false,
            backup_path: None,
            installed_files: 0,
            project_id,
            main_file_name: Some(current.file_name.clone()),
        });
    }

    let backup_dir = create_update_backup(instance, &mods_dir)?;
    let backup_path = backup_dir.join("mods").join(&current.file_name);

    let staging = instance.game_dir.join(".imlauncher-staging").join(Uuid::new_v4().to_string());
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let staged = match provider.install_project_with_dependencies(
        &project_id,
        &instance.minecraft_version,
        loader,
        &staging,
    ) {
        Ok(files) => files,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(err);
        }
    };

    super::modrinth::apply_downloaded_mods(&staged, &mods_dir)?;

    let newest_main_name = newest.files.iter().find(|f| f.primary).or_else(|| newest.files.first())
        .map(|f| f.filename.clone());
    if old_path.is_file() && newest_main_name.as_deref() != Some(current.file_name.as_str()) {
        fs::remove_file(&old_path).map_err(|e| crate::locale::formatted("Новая версия установлена, но старый JAR не удалось убрать: {e}", &[], &[("e", format!("{}", e))]))?;
    }
    let _ = fs::remove_dir_all(&staging);

    Ok(SingleModUpdate {
        mod_name: current.display_name,
        previous_version,
        new_version: newest.version_number,
        updated: true,
        backup_path: Some(backup_path),
        installed_files: staged.len(),
        project_id,
        main_file_name: newest_main_name,
    })
}

/// Transactional one-click update for all Modrinth-resolvable mods.
/// The original mods directory is copied into a dated rollback snapshot before
/// anything is swapped. Snapshots older than seven days are removed.
pub fn update_all_mods(
    instance: &Instance,
    provider: &ModrinthProvider,
    mut progress: impl FnMut(i32, String),
) -> Result<BulkUpdateReport, String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Обновление содержимого"));crate::downloads::check()?;
    let loader = instance.loader.modrinth_slug()
        .ok_or_else(|| crate::locale::tr("Массовое обновление доступно только для Fabric / Quilt / Forge / NeoForge").to_string())?;
    let mods_dir = instance.game_dir.join("mods");
    fs::create_dir_all(&mods_dir).map_err(|e| e.to_string())?;
    prune_expired_update_backups(instance)?;

    let installed = scan_mod_directory(&mods_dir).map_err(|e| e.to_string())?;
    let mut report = BulkUpdateReport { scanned: installed.len(), ..Default::default() };
    if installed.is_empty() {
        progress(100, crate::locale::tr("В сборке нет модов для обновления").into());
        return Ok(report);
    }

    let backup = create_update_backup(instance, &mods_dir)?;
    report.backup_path = Some(backup.clone());

    let staging_root = instance.game_dir.join(".imlauncher-staging").join(format!("bulk-{}", Uuid::new_v4()));
    let staging_mods = staging_root.join("mods");
    copy_dir_contents(&mods_dir, &staging_mods).map_err(|e| crate::locale::formatted("Не удалось подготовить staging: {e}", &[], &[("e", format!("{}", e))]))?;

    let registry = super::registry::ContentRegistry::load(&instance.game_dir);
    let total = installed.len().max(1);
    let mut planned_versions = std::collections::HashMap::<String,String>::new();
    for (index, current) in installed.iter().enumerate() {
        let percent = ((index * 90) / total) as i32;
        progress(percent, crate::locale::formatted("Проверяем {}", &[format!("{}", current.display_name)], &[]));

        if registry.curseforge_mod(&current.file_name).is_some() {
            report.unresolved.push(format!("{} · CurseForge", current.display_name));
            continue;
        }
        let remote_current = if let Some(hash) = current.sha512.as_deref() {
            match provider.version_from_sha512(hash) {
                Ok(value) => value,
                Err(err) => {
                    report.failed.push(format!("{}: {err}", current.display_name));
                    continue;
                }
            }
        } else {
            None
        };
        let project_id = if let Some(remote) = remote_current.as_ref() {
            Some(remote.project_id.clone())
        } else {
            match resolve_project_id(provider, instance, &current.display_name) {
                Ok(value) => value,
                Err(err) => {
                    report.failed.push(format!("{}: {err}", current.display_name));
                    continue;
                }
            }
        };
        let Some(project_id) = project_id else {
            report.unresolved.push(current.display_name.clone());
            continue;
        };

        let newest = match provider.newest_compatible_version(&project_id, &instance.minecraft_version, loader) {
            Ok(Some(version)) => version,
            Ok(None) => {
                report.unresolved.push(crate::locale::formatted("{} — нет совместимой версии", &[format!("{}", current.display_name)], &[]));
                continue;
            }
            Err(err) => {
                report.failed.push(format!("{}: {err}", current.display_name));
                continue;
            }
        };
        if remote_current.as_ref().is_some_and(|old| old.id == newest.id) {
            report.unchanged += 1;
            continue;
        }

        let dependency_plan=provider.dependency_plan(&newest,&instance.minecraft_version,loader)?;
        for version in &dependency_plan {
            if planned_versions.get(&version.project_id).is_some_and(|selected| selected != &version.id) {
                let _ = fs::remove_dir_all(&staging_root);
                return Err(crate::locale::formatted("Конфликт обязательных версий проекта {}. Сборка не изменена; обнови моды по отдельности или выбери совместимые версии.", &[format!("{}", version.project_id)], &[]));
            }
        }
        let one_stage = staging_root.join(format!("project-{}", index));
        let downloaded = match provider.install_project_with_dependencies(
            &project_id,
            &instance.minecraft_version,
            loader,
            &one_stage,
        ) {
            Ok(files) => files,
            Err(err) => {
                report.failed.push(format!("{}: {err}", current.display_name));
                let _ = fs::remove_dir_all(&one_stage);
                continue;
            }
        };

        for version in dependency_plan { planned_versions.insert(version.project_id,version.id); }
        let staged_old = staging_mods.join(&current.file_name);
        let _ = fs::remove_file(&staged_old);
        super::modrinth::apply_downloaded_mods(&downloaded, &staging_mods)?;
        let _ = fs::remove_dir_all(&one_stage);
        report.updated += 1;
    }

    progress(94, crate::locale::tr("Применяем обновлённый набор модов").into());
    if report.updated > 0 {
        let old_swap = staging_root.join("old-mods");
        fs::rename(&mods_dir, &old_swap).map_err(|e| crate::locale::formatted("Не удалось временно переместить старые моды: {e}", &[], &[("e", format!("{}", e))]))?;
        if let Err(err) = fs::rename(&staging_mods, &mods_dir) {
            let _ = fs::rename(&old_swap, &mods_dir);
            return Err(crate::locale::formatted("Не удалось применить обновления: {err}", &[], &[("err", format!("{}", err))]));
        }
        let _ = fs::remove_dir_all(&old_swap);
    } else {
        let _ = fs::remove_dir_all(&backup);
        report.backup_path = None;
    }
    let _ = fs::remove_dir_all(&staging_root);
    progress(100, crate::locale::tr("Обновление завершено").into());
    Ok(report)
}

pub fn rollback_latest_update(instance: &Instance) -> Result<PathBuf, String> {
    let Some(backup) = latest_valid_update_backup(instance)? else {
        return Err(crate::locale::tr("Откат не найден или срок хранения 7 дней уже истёк").into());
    };
    let backup_mods = backup.join("mods");
    if !backup_mods.is_dir() {
        return Err(crate::locale::tr("Backup модов повреждён").into());
    }
    let mods_dir = instance.game_dir.join("mods");
    let swap = instance.game_dir.join(".imlauncher-staging").join(format!("rollback-current-{}", Uuid::new_v4()));
    if mods_dir.exists() {
        if let Some(parent) = swap.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
        fs::rename(&mods_dir, &swap).map_err(|e| crate::locale::formatted("Не удалось подготовить откат: {e}", &[], &[("e", format!("{}", e))]))?;
    }
    if let Err(err) = fs::rename(&backup_mods, &mods_dir) {
        if swap.exists() { let _ = fs::rename(&swap, &mods_dir); }
        return Err(crate::locale::formatted("Не удалось восстановить backup: {err}", &[], &[("err", format!("{}", err))]));
    }
    let _ = fs::remove_dir_all(&swap);
    let _ = fs::remove_dir_all(&backup);
    Ok(mods_dir)
}

pub fn latest_rollback_description(instance: &Instance) -> Option<String> {
    let backup = latest_valid_update_backup(instance).ok().flatten()?;
    let created = read_backup_created(&backup).ok()?;
    let age = now_unix().saturating_sub(created);
    let hours = age / 3600;
    Some(if hours < 1 {
        crate::locale::tr("Откат доступен · создан менее часа назад").into()
    } else {
        crate::locale::formatted("Откат доступен · backup создан {hours} ч назад · хранится 7 дней", &[], &[("hours", format!("{}", hours))])
    })
}

pub fn analyze_migration(
    instance: &Instance,
    target_minecraft: &str,
    provider: &ModrinthProvider,
    mut progress: impl FnMut(i32, String),
) -> Result<MigrationAnalysis, String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Обновление содержимого"));crate::downloads::check()?;
    let loader = instance.loader.modrinth_slug();
    let mods = scan_mod_directory(&instance.game_dir.join("mods")).map_err(|e| e.to_string())?;
    if loader.is_none() && instance.loader != crate::core::models::LoaderKind::Vanilla {
        return Err(crate::locale::tr("Не удалось определить загрузчик сборки. Укажи его вручную перед переносом.").into());
    }
    if loader.is_none() && mods.is_empty() {
        progress(100, crate::locale::tr("Vanilla-сборка готова к переносу").into());
        return Ok(MigrationAnalysis::default());
    }
    let loader = loader.ok_or_else(|| crate::locale::tr("В Vanilla-сборке обнаружены моды без определённого загрузчика").to_string())?;
    let mut analysis = MigrationAnalysis::default();
    let total = mods.len().max(1);
    for (index, current) in mods.iter().enumerate() {
        progress(((index * 100) / total) as i32, crate::locale::formatted("Проверяем {}", &[format!("{}", current.display_name)], &[]));
        let by_hash = if let Some(hash) = current.sha512.as_deref() {
            match provider.version_from_sha512(hash) {
                Ok(value) => value.map(|version| version.project_id),
                Err(err) => {
                    analysis.items.push(MigrationItem {
                        name: current.display_name.clone(), project_id: None, target_version: None, compatible: false,
                        reason: crate::locale::formatted("ошибка Modrinth: {err}", &[], &[("err", format!("{}", err))]),
                    });
                    continue;
                }
            }
        } else {
            None
        };
        let project_id = if by_hash.is_some() {
            by_hash
        } else {
            match resolve_project_id(provider, instance, &current.display_name) {
                Ok(value) => value,
                Err(err) => {
                    analysis.items.push(MigrationItem {
                        name: current.display_name.clone(), project_id: None, target_version: None, compatible: false,
                        reason: crate::locale::formatted("ошибка поиска: {err}", &[], &[("err", format!("{}", err))]),
                    });
                    continue;
                }
            }
        };

        let Some(project_id) = project_id else {
            analysis.items.push(MigrationItem {
                name: current.display_name.clone(), project_id: None, target_version: None, compatible: false,
                reason: crate::locale::tr("не удалось однозначно найти проект на Modrinth").into(),
            });
            continue;
        };
        match provider.newest_compatible_version(&project_id, target_minecraft, loader) {
            Ok(Some(version)) => analysis.items.push(MigrationItem {
                name: current.display_name.clone(), project_id: Some(project_id),
                target_version: Some(version.version_number), compatible: true,
                reason: crate::locale::tr("совместим").into(),
            }),
            Ok(None) => analysis.items.push(MigrationItem {
                name: current.display_name.clone(), project_id: Some(project_id), target_version: None, compatible: false,
                reason: crate::locale::formatted("нет версии для Minecraft {target_minecraft} + {}", &[format!("{}", instance.loader.label())], &[("target_minecraft", format!("{}", target_minecraft))]),
            }),
            Err(err) => analysis.items.push(MigrationItem {
                name: current.display_name.clone(), project_id: Some(project_id), target_version: None, compatible: false,
                reason: crate::locale::formatted("ошибка проверки: {err}", &[], &[("err", format!("{}", err))]),
            }),
        }
    }
    progress(100, crate::locale::tr("Проверка совместимости завершена").into());
    Ok(analysis)
}

pub fn migrate_instance(
    paths: &AppPaths,
    source: &Instance,
    target_minecraft: &str,
    provider: &ModrinthProvider,
    mut progress: impl FnMut(i32, String),
) -> Result<MigrationResult, String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Обновление содержимого"));crate::downloads::check()?;
    let analysis = analyze_migration(source, target_minecraft, provider, |percent, stage| {
        progress((percent * 35) / 100, stage);
    })?;
    let id = Uuid::new_v4();
    let root = paths.instances.join(id.to_string());
    let game_dir = root.join("game");
    fs::create_dir_all(&game_dir).map_err(|e| e.to_string())?;

    for (index, name) in ["config", "defaultconfigs", "kubejs", "scripts", "global_packs", "openloader", "resourcepacks", "shaderpacks"].iter().enumerate() {
        let source_path = source.game_dir.join(name);
        let destination = game_dir.join(name);
        if source_path.is_dir() {
            progress(36 + index as i32 * 2, crate::locale::formatted("Копируем {name}", &[], &[("name", format!("{}", name))]));
            copy_dir_contents(&source_path, &destination).map_err(|e| format!("{name}: {e}"))?;
        }
    }
    for name in ["options.txt", "optionsof.txt", "optionsshaders.txt", "servers.dat"] {
        let source_file = source.game_dir.join(name);
        if source_file.is_file() {
            let _ = fs::copy(&source_file, game_dir.join(name));
        }
    }

    let loader = source.loader.modrinth_slug();
    let mods_dir = game_dir.join("mods");
    fs::create_dir_all(&mods_dir).map_err(|e| e.to_string())?;
    let mut installed_projects = 0usize;
    let mut seen = HashSet::new();
    let transferable: Vec<_> = analysis.items.iter().filter(|item| item.compatible).collect();
    let total = transferable.len().max(1);
    if let Some(loader) = loader {
        for (index, item) in transferable.iter().enumerate() {
            let Some(project_id) = item.project_id.as_deref() else { continue; };
            if !seen.insert(project_id.to_string()) { continue; }
            progress(54 + ((index * 42) / total) as i32, crate::locale::formatted("Устанавливаем {}", &[format!("{}", item.name)], &[]));
            provider.install_project_with_dependencies(project_id, target_minecraft, loader, &mods_dir)
                .map_err(|e| format!("{}: {e}", item.name))?;
            installed_projects += 1;
        }
    }

    let name = unique_migration_name(paths, &source.name, target_minecraft);
    let icon_path = copy_migration_icon(source.icon_path.as_deref(), &root).ok().flatten();
    let mods = scan_mod_directory(&mods_dir).unwrap_or_default();
    let instance = Instance {
        id,
        name,
        minecraft_version: target_minecraft.to_string(),
        loader: source.loader.clone(),
        loader_version: None,
        game_dir,
        icon_path,
        java_path: source.java_path.clone(),
        memory_mb: source.memory_mb,
        launch: source.launch.clone(),
        source: InstanceSource::Native,
        mods,
    };
    save_instance(paths, &instance).map_err(|e| e.to_string())?;
    progress(100, crate::locale::tr("Новая сборка создана").into());
    Ok(MigrationResult {
        instance,
        installed_projects,
        skipped_projects: analysis.blocked(),
    })
}

fn resolve_project_id(provider: &ModrinthProvider, instance: &Instance, name: &str) -> Result<Option<String>, String> {
    let loader = instance.loader.modrinth_slug().unwrap_or("");
    let mut hits = provider.search_mods(name, &instance.minecraft_version, loader, 8)?;
    if hits.is_empty() {
        hits = provider.search_mods(name, "", loader, 8)?;
    }
    let exact: Vec<_> = hits.into_iter().filter(|hit| hit.title.eq_ignore_ascii_case(name)).collect();
    Ok((exact.len() == 1).then(|| exact[0].project_id.clone()))
}

pub(crate) fn create_update_backup(instance: &Instance, mods_dir: &Path) -> Result<PathBuf, String> {
    let root = instance.game_dir.join(".imlauncher-update-backups");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let stamp = format!("{}-{}", Utc::now().format("%Y%m%d-%H%M%S"), Uuid::new_v4().simple());
    let backup = root.join(stamp);
    copy_dir_contents(mods_dir, &backup.join("mods")).map_err(|e| e.to_string())?;
    let manifest = serde_json::json!({
        "created_unix": now_unix(),
        "minecraft": instance.minecraft_version.clone(),
        "loader": instance.loader.label(),
        "expires_after_seconds": ROLLBACK_TTL_SECS,
    });
    fs::write(backup.join("manifest.json"), serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    Ok(backup)
}

pub fn prune_expired_update_backups(instance: &Instance) -> Result<(), String> {
    let root = instance.game_dir.join(".imlauncher-update-backups");
    let Ok(entries) = fs::read_dir(&root) else { return Ok(()); };
    let now = now_unix();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() { continue; }
        let expired = read_backup_created(&path).map(|created| now.saturating_sub(created) > ROLLBACK_TTL_SECS).unwrap_or(false);
        if expired { let _ = fs::remove_dir_all(path); }
    }
    Ok(())
}

fn latest_valid_update_backup(instance: &Instance) -> Result<Option<PathBuf>, String> {
    prune_expired_update_backups(instance)?;
    let root = instance.game_dir.join(".imlauncher-update-backups");
    let Ok(entries) = fs::read_dir(&root) else { return Ok(None); };
    let mut candidates = entries.flatten().filter_map(|entry| {
        let path = entry.path();
        if !path.is_dir() { return None; }
        let created = read_backup_created(&path).ok()?;
        Some((created, path))
    }).collect::<Vec<_>>();
    candidates.sort_by_key(|item| item.0);
    Ok(candidates.pop().map(|item| item.1))
}

fn read_backup_created(path: &Path) -> Result<u64, String> {
    let bytes = fs::read(path.join("manifest.json")).map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    value.get("created_unix").and_then(serde_json::Value::as_u64).ok_or_else(|| crate::locale::tr("manifest без created_unix").into())
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn copy_dir_contents(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        let relative = entry.path().strip_prefix(source).map_err(io::Error::other)?;
        if relative.as_os_str().is_empty() { continue; }
        let target = destination.join(relative);
        if entry.file_type().is_symlink() { continue; }
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn unique_migration_name(paths: &AppPaths, base: &str, target: &str) -> String {
    let used: HashSet<String> = load_instances(paths).unwrap_or_default().into_iter().map(|i| i.name.to_ascii_lowercase()).collect();
    let first = format!("{} {}", base.trim(), target.trim());
    if !used.contains(&first.to_ascii_lowercase()) { return first; }
    for index in 2..10_000 {
        let candidate = format!("{} {} ({index})", base.trim(), target.trim());
        if !used.contains(&candidate.to_ascii_lowercase()) { return candidate; }
    }
    crate::locale::formatted("{} {} (копия)", &[format!("{}", base.trim()), format!("{}", target.trim())], &[])
}

fn copy_migration_icon(source: Option<&Path>, root: &Path) -> io::Result<Option<PathBuf>> {
    let Some(source) = source.filter(|p| p.is_file()) else { return Ok(None); };
    fs::create_dir_all(root)?;
    let ext = source.extension().and_then(|v| v.to_str()).unwrap_or("png");
    let target = root.join(format!("icon.{ext}"));
    fs::copy(source, &target)?;
    Ok(Some(target))
}
