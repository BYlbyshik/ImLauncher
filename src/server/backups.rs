use std::{fs, io, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct BackupInfo {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub created_unix: u64,
}

pub fn create_backup(server_dir: &Path) -> io::Result<BackupInfo> {
    let created_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let root = server_dir.join("backups");
    fs::create_dir_all(&root)?;
    let backup = root.join(format!("backup-{created_unix}-{}", uuid::Uuid::new_v4().simple()));
    let stage = root.join(format!(".preparing-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&stage)?;
    let result = (|| -> io::Result<u64> {
        let props = fs::read_to_string(server_dir.join("server.properties")).unwrap_or_default();
        let values = super::builder::properties(&props);
        let world = values.get("level-name").map(String::as_str).unwrap_or("world");
        if world.is_empty() || Path::new(world).components().any(|part| !matches!(part, std::path::Component::Normal(_))) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, crate::locale::tr("Небезопасное имя мира в level-name")));
        }
        if values.contains_key("level-name") && !server_dir.join(world).is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, crate::locale::formatted("Мир {world} не найден: backup не создан", &[], &[("world", format!("{}", world))])));
        }
        let mut size_bytes = 0;
        for name in [world.to_string(), format!("{world}_nether"), format!("{world}_the_end"), "config".into(), "defaultconfigs".into(), "kubejs".into()] {
            size_bytes += copy_tree_if_present(&server_dir.join(&name), &stage.join(&name))?;
        }
        for name in ["server.properties", "imlauncher-server.json", "eula.txt", "ops.json", "whitelist.json", "banned-players.json", "banned-ips.json", "usercache.json"] {
            let src = server_dir.join(name);
            if src.is_file() { size_bytes += fs::copy(&src, stage.join(name))?; }
        }
        let meta = serde_json::json!({"complete": true, "created_unix": created_unix, "world": world, "size_bytes": size_bytes});
        crate::core::files::atomic_write(&stage.join("backup.json"), &serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?)?;
        fs::rename(&stage, &backup)?;
        Ok(size_bytes)
    })();
    if result.is_err() { let _ = fs::remove_dir_all(&stage); }
    let size_bytes = result?;
    Ok(BackupInfo { path: backup, size_bytes, created_unix })
}


pub fn prune_backups(server_dir: &Path, keep: usize) -> io::Result<usize> {
    let root = server_dir.join("backups");
    if !root.is_dir() { return Ok(0); }
    let mut rows = fs::read_dir(&root)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("backup-"))
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    rows.sort();
    let remove_count = rows.len().saturating_sub(keep);
    for path in rows.into_iter().take(remove_count) { fs::remove_dir_all(path)?; }
    Ok(remove_count)
}

fn copy_tree_if_present(source: &Path, destination: &Path) -> io::Result<u64> {
    if !source.is_dir() { return Ok(0); }
    if fs::symlink_metadata(source)?.file_type().is_symlink() { return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Backup source is a symlink")); }
    let mut total = 0;
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        let rel = entry.path().strip_prefix(source).map_err(io::Error::other)?;
        let target = destination.join(rel);
        if entry.file_type().is_symlink() { continue; }
        if entry.file_type().is_dir() { fs::create_dir_all(&target)?; }
        if entry.file_type().is_file() {
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            fs::copy(entry.path(), &target)?;
            total += fs::metadata(&target)?.len();
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saves_custom_world_and_permissions() {
        let root=std::env::temp_dir().join(format!("imlauncher-backup-{}",uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("MyWorld")).unwrap();
        fs::write(root.join("server.properties"),"level-name=MyWorld\n").unwrap();
        fs::write(root.join("MyWorld/level.dat"),b"world").unwrap();
        fs::write(root.join("ops.json"),b"[]").unwrap();
        let backup=create_backup(&root).unwrap();
        assert_eq!(fs::read(backup.path.join("MyWorld/level.dat")).unwrap(),b"world");
        assert!(backup.path.join("ops.json").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
