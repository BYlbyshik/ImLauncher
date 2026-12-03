use std::{fs, io, path::PathBuf};
use crate::core::{config::{INSTANCE_WRITE_LOCK, removed_instance_marker}, models::Instance, paths::AppPaths};

/// Resolve the actual library folders by metadata ID, including older layouts.
/// External game folders from AdoptInPlace are never deletion targets.
pub fn delete(paths: &AppPaths, raw_id: &str, mut progress: impl FnMut(i32)) -> io::Result<()> {
    let id = uuid::Uuid::parse_str(raw_id).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, crate::locale::tr("Некорректный ID сборки")))?;
    let mut targets: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let marker = removed_instance_marker(paths, id);
    {
        let _guard = INSTANCE_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = fs::canonicalize(&paths.instances)?;
        for entry in fs::read_dir(&paths.instances)? {
            let entry = entry?;
            let metadata = entry.path().join("instance.json");
            if !metadata.is_file() { continue; }
            let bytes = fs::read(&metadata)?;
            let Ok(instance) = serde_json::from_slice::<Instance>(&bytes) else { continue; };
            if instance.id != id { continue; }
            let resolved = fs::canonicalize(entry.path())?;
            if resolved.parent() != Some(root.as_path()) || entry.file_type()?.is_symlink() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, crate::locale::tr("Папка сборки находится за пределами библиотеки")));
            }
            targets.push((resolved, bytes));
        }
        if targets.is_empty() {
            return Err(io::Error::new(io::ErrorKind::NotFound, crate::locale::tr("Сборка не найдена в библиотеке")));
        }
        fs::create_dir_all(marker.parent().unwrap())?;
        crate::core::files::atomic_write(&marker, b"Removed by user\n")?;
    }
    let result = (|| {
        for (index, (target, _)) in targets.iter().enumerate() {
            crate::worlds::delete_directory_with_progress(target, |percent| {
                progress(((index * 100 + percent as usize) / targets.len()) as i32);
            })?;
            if target.exists() { return Err(io::Error::other(crate::locale::tr("Папка сборки осталась на диске"))); }
        }
        Ok(())
    })();
    if result.is_err() {
        // Keep remaining files visible and retryable after e.g. a locked JAR.
        let _guard = INSTANCE_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (target, bytes) in &targets {
            if target.is_dir() { crate::core::files::atomic_write(&target.join("instance.json"), bytes)?; }
        }
        fs::remove_file(marker)?;
    }
    result
}
