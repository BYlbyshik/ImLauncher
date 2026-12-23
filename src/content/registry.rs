use std::{fs, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContentRegistry {
    #[serde(default)]
    pub items: Vec<ContentRegistryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentRegistryItem {
    pub project_id: String,
    pub project_type: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub files: Vec<String>,
}

static RECORD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
impl ContentRegistry {
    pub fn record_saved(game_dir:&Path,project:&str,kind:&str,title:&str,files:Vec<PathBuf>)->Result<(),String>{
        let _lock=RECORD_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        let mut current=match fs::read(registry_path(game_dir)) {
            Ok(bytes)=>serde_json::from_slice::<Self>(&bytes).map_err(|e|crate::locale::formatted("Список установленного контента повреждён; исходный файл сохранён: {e}", &[], &[("e", format!("{}", e))]))?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Self::default(),Err(e)=>return Err(e.to_string())
        };current.record(project,kind,title,files,game_dir);current.save(game_dir)
    }

    pub fn load(game_dir: &Path) -> Self {
        let path = registry_path(game_dir);
        fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, game_dir: &Path) -> Result<(), String> {
        let path = registry_path(game_dir);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::core::files::atomic_write(&path, &bytes).map_err(|e| e.to_string())
    }

    pub fn contains(&self, project_id: &str, project_type: &str) -> bool {
        self.items.iter().any(|item| {
            item.project_id == project_id && item.project_type == project_type
        })
    }

    pub fn curseforge_mod(&self, name: &str) -> Option<&ContentRegistryItem> {
        let relative = format!("mods/{name}");
        self.items.iter().find(|item| item.project_type == "mod"
            && super::curseforge::project_id(&item.project_id).is_some()
            && item.files.iter().any(|file| file.eq_ignore_ascii_case(&relative)))
    }

    pub fn record(
        &mut self,
        project_id: &str,
        project_type: &str,
        title: &str,
        files: Vec<PathBuf>,
        game_dir: &Path,
    ) {
        let relative_files = files.into_iter().filter_map(|path| {
            path.strip_prefix(game_dir).ok().map(|relative| relative.to_string_lossy().replace('\\', "/"))
        }).collect::<Vec<_>>();
        self.items.retain(|item| !(item.project_id == project_id && item.project_type == project_type));
        self.items.push(ContentRegistryItem {
            project_id: project_id.to_string(),
            project_type: project_type.to_string(),
            title: title.to_string(),
            files: relative_files,
        });
    }

    pub fn remove_project(&mut self, project_id: &str, project_type: &str, game_dir: &Path) -> Result<usize, String> {
        let mut removed = 0usize;
        let mut retained = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if item.project_id == project_id && item.project_type == project_type {
                for relative in &item.files {
                    let candidate = safe_join(game_dir, relative)?;
                    if candidate.is_file() {
                        fs::remove_file(&candidate).map_err(|e| format!("{}: {e}", candidate.display()))?;
                        removed += 1;
                    } else if candidate.is_dir() {
                        fs::remove_dir_all(&candidate).map_err(|e| format!("{}: {e}", candidate.display()))?;
                        removed += 1;
                    }
                }
            } else {
                retained.push(item);
            }
        }
        self.items = retained;
        Ok(removed)
    }
}

fn registry_path(game_dir: &Path) -> PathBuf {
    game_dir.join(".imlauncher").join("content.json")
}

fn safe_join(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative = Path::new(relative);
    if relative.is_absolute() || relative.components().any(|part| matches!(part,
        std::path::Component::ParentDir |
        std::path::Component::Prefix(_) |
        std::path::Component::RootDir
    )) {
        return Err(crate::locale::formatted("Небезопасный путь в content registry: {}", &[format!("{}", relative.display())], &[]));
    }
    Ok(root.join(relative))
}
