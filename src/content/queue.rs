use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::core::models::Instance;

use super::{modrinth::ModrinthProvider, registry::ContentRegistry, scanner::scan_mod_directory};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PendingContentQueue {
    #[serde(default)]
    pub items: Vec<PendingContentItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingContentItem {
    pub project_id: String,
    pub project_type: String,
    pub title: String,
    #[serde(default)]
    pub added_unix: u64,
}

#[derive(Debug, Clone, Default)]
pub struct PendingApplyReport {
    pub installed_projects: usize,
    pub installed_files: usize,
}

static EDIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl PendingContentQueue {
    /// Read and commit the latest queue under a short lock. Installing files
    /// does not hold this lock, so newly queued projects survive that install.
    pub fn edit(game_dir: &Path, change: impl FnOnce(&mut Self) -> bool) -> Result<usize, String> {
        let _lock = EDIT_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut queue = match fs::read(queue_path(game_dir)) {
            Ok(bytes) => serde_json::from_slice::<Self>(&bytes).map_err(|error| error.to_string())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.to_string()),
        };
        if change(&mut queue) {
            queue.save(game_dir)?;
        }
        Ok(queue.items.len())
    }

    pub fn load(game_dir: &Path) -> Self {
        fs::read(queue_path(game_dir))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, game_dir: &Path) -> Result<(), String> {
        let path = queue_path(game_dir);
        let Some(parent) = path.parent() else {
            return Err(crate::locale::tr("Не удалось определить папку очереди контента").into());
        };
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::core::files::atomic_write(&path, &bytes).map_err(|e| e.to_string())
    }

    pub fn contains(&self, project_id: &str, project_type: &str) -> bool {
        self.items.iter().any(|item| {
            item.project_id == project_id && item.project_type == project_type
        })
    }

    pub fn enqueue(&mut self, project_id: &str, project_type: &str, title: &str) -> bool {
        if self.contains(project_id, project_type) {
            return false;
        }
        self.items.push(PendingContentItem {
            project_id: project_id.to_string(),
            project_type: project_type.to_string(),
            title: title.to_string(),
            added_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|value| value.as_secs())
                .unwrap_or_default(),
        });
        true
    }

    pub fn remove(&mut self, project_id: &str, project_type: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|item| {
            !(item.project_id == project_id && item.project_type == project_type)
        });
        self.items.len() != before
    }
}

pub fn apply_pending_content(
    instance: &mut Instance,
    provider: &ModrinthProvider,
    progress: &mut dyn FnMut(String),
) -> Result<PendingApplyReport, String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Установка очереди содержимого"));crate::downloads::check()?;
    let queue = PendingContentQueue::load(&instance.game_dir);
    if queue.items.is_empty() {
        return Ok(PendingApplyReport::default());
    }

    let total = queue.items.len();
    let snapshot = queue.items.clone();
    let mut report = PendingApplyReport::default();

    for (index, item) in snapshot.iter().enumerate() {
        crate::downloads::check()?;
        progress(crate::locale::formatted("Очередь контента {}/{} • {}", &[format!("{}", index + 1), format!("{}", total), format!("{}", item.title)], &[]));

        let files: Result<Vec<PathBuf>, String> = match item.project_type.as_str() {
            "mod" => {
                let loader = instance
                    .loader
                    .modrinth_slug()
                    .ok_or_else(|| crate::locale::tr("Для модов нужен Fabric/Quilt/Forge/NeoForge loader").to_string())?;
                let mods = instance.game_dir.join("mods");
                let update = &mut |file_name: String, done: u64, total_bytes: Option<u64>| {
                    let suffix = total_bytes.filter(|value| *value > 0)
                        .map(|value| format!(" • {}%", done.saturating_mul(100) / value))
                        .unwrap_or_default();
                    progress(crate::locale::formatted(
                        "Скачиваем {file_name}{suffix}", &[], &[("file_name", file_name), ("suffix", suffix)],
                    ));
                };
                if let Some(id) = super::curseforge::project_id(&item.project_id) {
                    super::curseforge::Provider::required()?.install(id, None, &instance.minecraft_version, loader, &mods, update)
                } else {
                    provider.install_project_with_dependencies_progress(&item.project_id, &instance.minecraft_version, loader, &mods, update)
                }
            }
            "resourcepack" => provider
                .install_project_primary_progress(
                    &item.project_id,
                    &instance.minecraft_version,
                    None,
                    &instance.game_dir.join("resourcepacks"),
                    &mut |file_name, done, total_bytes| {
                        let suffix = total_bytes
                            .filter(|value| *value > 0)
                            .map(|value| format!(" • {}%", done.saturating_mul(100) / value))
                            .unwrap_or_default();
                        progress(crate::locale::formatted("Скачиваем {file_name}{suffix}", &[], &[("file_name", format!("{}", file_name)), ("suffix", format!("{}", suffix))]));
                    },
                )
                .map(|file| vec![file]),
            "shader" => provider
                .install_project_primary_progress(
                    &item.project_id,
                    &instance.minecraft_version,
                    None,
                    &instance.game_dir.join("shaderpacks"),
                    &mut |file_name, done, total_bytes| {
                        let suffix = total_bytes
                            .filter(|value| *value > 0)
                            .map(|value| format!(" • {}%", done.saturating_mul(100) / value))
                            .unwrap_or_default();
                        progress(crate::locale::formatted("Скачиваем {file_name}{suffix}", &[], &[("file_name", format!("{}", file_name)), ("suffix", format!("{}", suffix))]));
                    },
                )
                .map(|file| vec![file]),
            other => Err(crate::locale::formatted("Неизвестный тип объекта в очереди: {other}", &[], &[("other", format!("{}", other))])),
        };

        let files = files.map_err(|err| {
            crate::locale::formatted("Не удалось установить «{}» из очереди: {err}. Элемент оставлен в очереди для повторной попытки.", &[format!("{}", item.title)], &[("err", format!("{}", err))])
        })?;

        let registry_files = if item.project_type == "mod" {
            files.first().cloned().into_iter().collect::<Vec<_>>()
        } else {
            files.clone()
        };
        ContentRegistry::record_saved(&instance.game_dir,&item.project_id,&item.project_type,&item.title,registry_files)?;

        PendingContentQueue::edit(&instance.game_dir, |queue| {
            queue.remove(&item.project_id, &item.project_type)
        })?;
        report.installed_projects += 1;
        report.installed_files += files.len();
    }

    instance.mods = scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
    progress(crate::locale::formatted("Очередь контента готова • {} объектов • {} файлов", &[format!("{}", report.installed_projects), format!("{}", report.installed_files)], &[]));
    Ok(report)
}

pub fn queue_path(game_dir: &Path) -> PathBuf {
    game_dir.join(".imlauncher").join("pending-content.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueue_is_idempotent_and_removable() {
        let mut queue = PendingContentQueue::default();
        assert!(queue.enqueue("sodium", "mod", "Sodium"));
        assert!(!queue.enqueue("sodium", "mod", "Sodium"));
        assert!(queue.contains("sodium", "mod"));
        assert!(queue.remove("sodium", "mod"));
        assert!(!queue.contains("sodium", "mod"));
    }
}
