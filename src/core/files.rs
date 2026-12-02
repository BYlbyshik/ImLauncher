use std::{fs, io::{self, Write}, path::{Path, PathBuf}};

/// Commit a complete file on the same volume. A failed write never truncates
/// the last good copy, and concurrent writers do not share a temporary file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| io::Error::other("missing parent"))?;
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(".{}.{}.tmp", path.file_name().unwrap_or_default().to_string_lossy(), uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(&temp); }
    result
}

pub fn preserve_damaged(path: &Path) -> io::Result<PathBuf> {
    let backup = path.with_extension(format!("damaged-{}.json", uuid::Uuid::new_v4()));
    fs::copy(path, &backup)?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replaces_existing_file_and_keeps_damaged_copy() {
        let root = std::env::temp_dir().join(format!("imlauncher-files-{}", uuid::Uuid::new_v4()));
        let path = root.join("settings.json");
        atomic_write(&path, b"old").unwrap();
        let backup = preserve_damaged(&path).unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read(backup).unwrap(), b"old");
        assert_eq!(fs::read(path).unwrap(), b"new");
        fs::remove_dir_all(root).unwrap();
    }
}
