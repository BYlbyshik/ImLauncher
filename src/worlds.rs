use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use walkdir::WalkDir;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[derive(Debug, Clone)]
pub struct WorldStats {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub file_count: u64,
    pub modified_unix: u64,
}

pub fn inspect_world(saves_dir: &Path, name: &str) -> io::Result<WorldStats> {
    let path = safe_world_path(saves_dir, name)?;
    if !path.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "world not found"));
    }
    let mut size_bytes = 0u64;
    let mut file_count = 0u64;
    let mut modified = fs::metadata(&path)?.modified().unwrap_or(UNIX_EPOCH);
    for entry in WalkDir::new(&path).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        if entry.file_type().is_symlink() { continue; }
        if entry.file_type().is_file() {
            let meta = entry.metadata().map_err(io::Error::other)?;
            size_bytes = size_bytes.saturating_add(meta.len());
            file_count += 1;
            if let Ok(time) = meta.modified() {
                if time > modified { modified = time; }
            }
        }
    }
    let modified_unix = modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    Ok(WorldStats { name: name.to_string(), path, size_bytes, file_count, modified_unix })
}

pub fn duplicate_world(
    saves_dir: &Path,
    name: &str,
    mut progress: impl FnMut(i32),
) -> io::Result<PathBuf> {
    let source = safe_world_path(saves_dir, name)?;
    if !source.is_dir() { return Err(io::Error::new(io::ErrorKind::NotFound, "world not found")); }
    let destination = next_copy_name(saves_dir, name);
    copy_tree_with_progress(&source, &destination, &mut progress)?;
    Ok(destination)
}

pub fn export_world_zip(
    saves_dir: &Path,
    name: &str,
    export_root: &Path,
    mut progress: impl FnMut(i32),
) -> io::Result<PathBuf> {
    let source = safe_world_path(saves_dir, name)?;
    if !source.is_dir() { return Err(io::Error::new(io::ErrorKind::NotFound, "world not found")); }
    fs::create_dir_all(export_root)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let safe_name = sanitize_file_name(name);
    let target = export_root.join(format!("{safe_name}-{stamp}.zip"));
    let file = File::create(&target)?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let entries = collect_file_entries(&source)?;
    let total = entries.len().max(1);
    for (index, path) in entries.iter().enumerate() {
        let rel = path.strip_prefix(&source).map_err(io::Error::other)?;
        let archive_name = format!("{}/{}", safe_name, rel.to_string_lossy().replace('\\', "/"));
        writer.start_file(archive_name, options).map_err(io::Error::other)?;
        let mut input = File::open(path)?;
        io::copy(&mut input, &mut writer)?;
        progress((((index + 1) * 100) / total) as i32);
    }
    writer.finish().map_err(io::Error::other)?;
    Ok(target)
}

pub fn delete_world(
    saves_dir: &Path,
    name: &str,
    mut progress: impl FnMut(i32),
) -> io::Result<()> {
    let path = safe_world_path(saves_dir, name)?;
    if !path.is_dir() { return Err(io::Error::new(io::ErrorKind::NotFound, "world not found")); }
    delete_tree_with_progress(&path, &mut progress)
}

pub fn delete_directory_with_progress(
    path: &Path,
    mut progress: impl FnMut(i32),
) -> io::Result<()> {
    if !path.exists() { return Ok(()); }
    if !path.is_dir() { return Err(io::Error::new(io::ErrorKind::InvalidInput, "path is not a directory")); }
    delete_tree_with_progress(path, &mut progress)
}

pub fn copy_world_from_directory(
    source: &Path,
    saves_dir: &Path,
    preferred_name: &str,
    mut progress: impl FnMut(i32),
) -> io::Result<PathBuf> {
    if !source.is_dir() { return Err(io::Error::new(io::ErrorKind::InvalidInput, "source world is not a directory")); }
    fs::create_dir_all(saves_dir)?;
    let base = sanitize_file_name(preferred_name);
    let destination = next_copy_name(saves_dir, &base);
    copy_tree_with_progress(source, &destination, &mut progress)?;
    Ok(destination)
}

fn safe_world_path(saves_dir: &Path, name: &str) -> io::Result<PathBuf> {
    if name.trim().is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "unsafe world name"));
    }
    let root = if saves_dir.exists() {
        fs::canonicalize(saves_dir)?
    } else {
        fs::create_dir_all(saves_dir)?;
        fs::canonicalize(saves_dir)?
    };
    let target = saves_dir.join(name);
    if target.exists() {
        let target_canon = fs::canonicalize(&target)?;
        if !target_canon.starts_with(&root) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "world escaped saves directory"));
        }
    }
    Ok(target)
}

fn next_copy_name(saves_dir: &Path, name: &str) -> PathBuf {
    let base = sanitize_file_name(name);
    let first = saves_dir.join(crate::locale::formatted("{base} - копия", &[], &[("base", format!("{}", base))]));
    if !first.exists() { return first; }
    for index in 2..10_000 {
        let candidate = saves_dir.join(crate::locale::formatted("{base} - копия {index}", &[], &[("base", format!("{}", base)), ("index", format!("{}", index))]));
        if !candidate.exists() { return candidate; }
    }
    saves_dir.join(crate::locale::formatted("{base} - копия {}", &[format!("{}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs())], &[("base", format!("{}", base))]))
}

fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name.chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() { "world".into() } else { cleaned.chars().take(80).collect() }
}

fn collect_file_entries(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        if entry.file_type().is_symlink() { continue; }
        if entry.file_type().is_file() { entries.push(entry.into_path()); }
    }
    Ok(entries)
}

fn copy_tree_with_progress(
    source: &Path,
    destination: &Path,
    progress: &mut impl FnMut(i32),
) -> io::Result<()> {
    let entries: Vec<_> = WalkDir::new(source).follow_links(false)
        .into_iter().collect::<Result<Vec<_>, _>>().map_err(io::Error::other)?;
    let total = entries.len().max(1);
    for (index, entry) in entries.iter().enumerate() {
        if entry.file_type().is_symlink() { continue; }
        let rel = entry.path().strip_prefix(source).map_err(io::Error::other)?;
        let target = destination.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            let mut input = File::open(entry.path())?;
            let mut output = File::create(&target)?;
            let mut buffer = [0u8; 128 * 1024];
            loop {
                let got = input.read(&mut buffer)?;
                if got == 0 { break; }
                output.write_all(&buffer[..got])?;
            }
        }
        progress((((index + 1) * 100) / total) as i32);
    }
    Ok(())
}

fn delete_tree_with_progress(path: &Path, progress: &mut impl FnMut(i32)) -> io::Result<()> {
    let mut entries: Vec<_> = WalkDir::new(path).follow_links(false)
        .into_iter().collect::<Result<Vec<_>, _>>().map_err(io::Error::other)?;
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.depth()));
    let total = entries.len().max(1);
    for (index, entry) in entries.iter().enumerate() {
        if entry.file_type().is_symlink() || entry.file_type().is_file() {
            fs::remove_file(entry.path())?;
        } else if entry.file_type().is_dir() {
            fs::remove_dir(entry.path())?;
        }
        progress((((index + 1) * 100) / total) as i32);
    }
    Ok(())
}
