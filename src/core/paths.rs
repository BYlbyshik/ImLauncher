use std::{fs, io, path::PathBuf};

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub instances: PathBuf,
    pub cache: PathBuf,
    pub objects: PathBuf,
    pub logs: PathBuf,
    pub servers: PathBuf,
    pub runtime: PathBuf,
    pub cosmetics: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> io::Result<Self> {
        let preview_root = std::env::current_exe().ok().filter(|p| p.file_name().is_some_and(|n| n == "imlauncher-ui-preview.exe")).and_then(|p|p.parent().map(|d|d.join("preview-data")));
        let root = std::env::var_os("IMLAUNCHER_DATA_DIR").map(PathBuf::from).or(preview_root).unwrap_or_else(|| dirs::data_local_dir()
            .or_else(dirs::data_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("ImLauncher"));
        Ok(Self::at(root))
    }

    pub fn at(root:PathBuf)->Self {
        Self {
            instances: root.join("instances"),
            cache: root.join("cache"),
            objects: root.join("objects"),
            logs: root.join("logs"),
            servers: root.join("servers"),
            runtime: root.join("runtime"),
            cosmetics: root.join("cosmetics"),
            root,
        }
    }

    pub fn ensure(&self) -> io::Result<()> {
        for dir in [
            &self.root,
            &self.instances,
            &self.cache,
            &self.objects,
            &self.logs,
            &self.servers,
            &self.runtime,
            &self.cosmetics,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn profiles_file(&self) -> PathBuf {
        self.root.join("profiles.json")
    }
}
