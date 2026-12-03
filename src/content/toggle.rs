//! Reversible mod switches. Disabled JARs remain next to their enabled peers.
use crate::core::models::InstalledMod;
use std::{fs, io, path::Path};

pub fn is_disabled(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".jar.disabled")
}

pub fn scan_disabled(dir: &Path) -> io::Result<Vec<InstalledMod>> {
    let mut rows = Vec::new();
    if !dir.is_dir() {
        return Ok(rows);
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if !path.is_file() || !is_disabled(&path.file_name().unwrap_or_default().to_string_lossy())
        {
            continue;
        }
        let info = super::scanner::inspect_mod_jar(&path).unwrap_or_else(|_| InstalledMod {
            file_name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            display_name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            mod_id: None,
            display_version: None,
            project_id: None,
            version_id: None,
            sha512: None,
            environment: crate::core::models::ModEnvironment::Unknown,
        });
        rows.push(info);
    }
    rows.sort_by_key(|m| m.display_name.to_lowercase());
    Ok(rows)
}

pub fn set_enabled(dir: &Path, names: &[String], enabled: bool) -> io::Result<()> {
    let mut plan = Vec::new();
    for name in names {
        if name.contains(['/', '\\', ':'])
            || name.starts_with('.')
            || name
                .to_ascii_lowercase()
                .starts_with(crate::cosmetics::INTERNAL_RUNTIME_MOD_PREFIX)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::locale::tr("Некорректное имя мода"),
            ));
        }
        let target = if enabled && is_disabled(name) {
            name[..name.len() - 9].to_string()
        } else if !enabled && name.to_ascii_lowercase().ends_with(".jar") {
            format!("{name}.disabled")
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::locale::tr("Состояние мода уже изменилось. Обнови список."),
            ));
        };
        let from = dir.join(name);
        let to = dir.join(target);
        if fs::symlink_metadata(&from)?.file_type().is_symlink() || !from.is_file() || to.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                crate::locale::tr("Файл недоступен либо другая версия уже занимает его имя"),
            ));
        }
        if !plan.iter().any(|(f, _)| f == &from) {
            plan.push((from, to));
        }
    }
    for (done, (from, to)) in plan.iter().enumerate() {
        if let Err(error) = fs::rename(from, to) {
            for (original, renamed) in plan[..done].iter().rev() {
                let _ = fs::rename(renamed, original);
            }
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switches_preserve_bytes_and_reject_collisions() {
        let dir = std::env::temp_dir().join(format!("imlauncher-toggle-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("example.jar"), b"original").unwrap();
        set_enabled(&dir, &["example.jar".into()], false).unwrap();
        assert!(!dir.join("example.jar").exists());
        assert_eq!(
            fs::read(dir.join("example.jar.disabled")).unwrap(),
            b"original"
        );
        set_enabled(&dir, &["example.jar.disabled".into()], true).unwrap();
        fs::write(dir.join("example.jar.disabled"), b"other").unwrap();
        assert!(set_enabled(&dir, &["example.jar".into()], false).is_err());
        assert_eq!(fs::read(dir.join("example.jar")).unwrap(), b"original");
        assert!(set_enabled(&dir, &["../example.jar".into()], false).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
