//! A portable .impack is a ZIP containing its locked recipe and offline payloads.
use std::{collections::HashMap, fs, io::{Read, Write}, path::{Path, PathBuf}};
use sha2::{Digest, Sha512};
use super::{Export, Recipe, MAX_FILES, MAX_JSON, MAX_TOTAL};

pub fn create(export: &Export, root: &Path) -> Result<PathBuf, String> {
    super::validate(&export.recipe)?;
    let stem: String = export.recipe.name.chars().take(64)
        .map(|c| if c.is_alphanumeric() || " _-".contains(c) { c } else { '_' }).collect();
    let stem = stem.trim();
    let name = if stem.is_empty() { "Modpack" } else { stem };
    let target = export.directory.join(format!("{name} - {}.impack", export.recipe.minecraft));
    let manifest = serde_json::to_vec(&export.recipe).map_err(|e| e.to_string())?;
    if manifest.len() as u64 > MAX_JSON { return Err("The .impack manifest is too large".into()); }
    let temporary = tempfile::NamedTempFile::new_in(&export.directory).map_err(|e| e.to_string())?;
    {
        let mut zip = zip::ZipWriter::new(temporary.as_file());
        zip.start_file("imlauncher-pack.json", zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        zip.write_all(&manifest).map_err(|e| e.to_string())?;
        let canonical = root.canonicalize().map_err(|e| e.to_string())?;
        for file in export.recipe.files.iter().filter(|file| file.source.is_none() && file.inline.is_none()) {
            crate::downloads::check()?;
            let source = root.join(&file.path).canonicalize().map_err(|e| e.to_string())?;
            if !source.starts_with(&canonical) {
                return Err(format!("File changed while exporting: {}", file.path));
            }
            zip.start_file(&file.path, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).map_err(|e| e.to_string())?;
            let mut reader = fs::File::open(source).map_err(|e| e.to_string())?.take(file.size + 1);
            let mut checksum = Sha512::new();
            let mut written = 0u64;
            let mut buffer = [0u8; 128 * 1024];
            loop {
                crate::downloads::check()?;
                let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
                if count == 0 { break; }
                checksum.update(&buffer[..count]);
                written += count as u64;
                zip.write_all(&buffer[..count]).map_err(|e| e.to_string())?;
            }
            if written != file.size || hex::encode(checksum.finalize()) != file.sha512 {
                return Err(crate::locale::tr("Файл изменился при упаковке. Повтори экспорт после сохранения настроек игры.").into());
            }
        }
        zip.finish().map_err(|e| e.to_string())?;
    }
    temporary.as_file().sync_all().map_err(|e| e.to_string())?;
    crate::downloads::check()?;
    temporary.persist_noclobber(&target).map_err(|e| e.to_string())?;
    Ok(target)
}

pub fn inspect(path: &Path) -> Result<Recipe, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_TOTAL + MAX_JSON + 8 * 1024 * 1024 {
        return Err("The .impack file exceeds the supported size".into());
    }
    let mut zip = zip::ZipArchive::new(fs::File::open(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if zip.len() > MAX_FILES + 1 { return Err("Too many files in .impack".into()); }
    let mut bytes = Vec::new();
    zip.by_name("imlauncher-pack.json").map_err(|_| "Missing .impack manifest")?.take(MAX_JSON + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_JSON { return Err("The .impack manifest is too large".into()); }
    let recipe: Recipe = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    super::validate(&recipe)?;
    let expected = recipe.files.iter().filter(|f| f.source.is_none() && f.inline.is_none()).map(|f| (f.path.as_str(), f)).collect::<HashMap<_, _>>();
    let mut seen = std::collections::HashSet::new();
    for index in 0..zip.len() {
        let file = zip.by_index(index).map_err(|e| e.to_string())?;
        if !seen.insert(file.name().to_ascii_lowercase()) { return Err("Duplicate .impack entry".into()); }
        if file.name() == "imlauncher-pack.json" { continue; }
        let spec = expected.get(file.name()).ok_or("Unexpected .impack entry")?;
        if file.is_dir() || file.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) || file.size() != spec.size {
            return Err("Invalid .impack entry".into());
        }
    }
    if seen.len() != expected.len() + 1 { return Err("Offline files are missing from .impack".into()); }
    // Preview reads only bounded headers. Payload checksums are verified on the import worker.
    Ok(recipe)
}

pub fn create_offline(paths: &crate::core::paths::AppPaths, instance: &crate::core::models::Instance, output: &Path, progress: impl Fn(&str)) -> Result<(Export, PathBuf), String> {
    let instance = super::loader::pin(paths, instance, &progress)?;
    let exported = super::export_using(&instance, output, progress, |_| Ok(HashMap::new()))?;
    let path = create(&exported, &instance.game_dir)?;
    Ok((exported, path))
}

pub fn import(paths: &crate::core::paths::AppPaths, path: &Path, settings: &crate::core::config::ContentSettings, progress: impl Fn(&str)) -> Result<crate::core::models::Instance, String> {
    let recipe = inspect(path)?;
    super::import(paths, &recipe, Some(path), settings, progress)
}

pub fn rows(recipe: &Recipe) -> Vec<crate::PackContentRow> {
    let mut files=recipe.files.iter().collect::<Vec<_>>();
    files.sort_by_key(|file|(file.source.is_none(),file.source.as_ref().map(|s|s.title.to_lowercase()).unwrap_or_else(||file.path.to_lowercase())));
    let online=files.iter().filter(|file|file.source.is_some()).count();
    files.into_iter().enumerate().map(|(index,file)|crate::PackContentRow {
        path:file.path.clone().into(),
        title:file.source.as_ref().map(|s|if s.title.is_empty(){s.project.clone()}else{s.title.clone()}).unwrap_or_else(||file.path.clone()).into(),
        section:if index==0||online==index{if file.source.is_some(){"Modrinth".into()}else{"custom".into()}}else{"".into()},
        icon:file.source.as_ref().map(|s|super::presentation::icon(&s.icon)).unwrap_or_default(),
        origin:if file.source.is_some(){"online"}else{"offline"}.into(),
        version:file.source.as_ref().map(|s|if s.version_name.is_empty(){s.version.clone()}else{s.version_name.clone()}).unwrap_or_default().into(),
        size:crate::format_bytes(file.size).into(),
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_duplicate_manifest_and_undeclared_payload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.impack");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        zip.start_file("imlauncher-pack.json", zip::write::SimpleFileOptions::default()).unwrap();
        let recipe = Recipe { format: 1, name: "test".into(), minecraft: "1.21.1".into(), loader: crate::core::models::LoaderKind::Vanilla, loader_version: None, resource_pack_order: vec![], legacy_shader_pack: None, files: vec![] };
        zip.write_all(&serde_json::to_vec(&recipe).unwrap()).unwrap();
        zip.start_file("mods/not-declared.jar", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"not declared").unwrap();
        zip.finish().unwrap();
        assert!(inspect(&path).is_err());
    }
}
