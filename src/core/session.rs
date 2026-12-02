//! Hold an exclusive Windows file handle for the lifetime of the application.
//! A crash releases the handle; no stale PID or manual lock-file removal needed.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};
pub struct SessionLock {
    _file: File,
}
impl SessionLock {
    pub fn acquire(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(0);
        }
        Ok(Self {
            _file: opts.open(root.join("launcher-session.lock"))?,
        })
    }
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn exclusive_handle_releases_after_exit() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let first = SessionLock::acquire(&dir).unwrap();
        assert!(SessionLock::acquire(&dir).is_err());
        drop(first);
        let second = SessionLock::acquire(&dir).unwrap();
        drop(second);
        fs::remove_dir_all(dir).unwrap();
    }
}
