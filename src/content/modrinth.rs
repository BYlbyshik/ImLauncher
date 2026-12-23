use std::{collections::HashSet, fs, io::{self, Read}, path::{Path, PathBuf}, thread, time::Duration};

use reqwest::blocking::Client;
use serde::Deserialize;
use sha1::Sha1;
use sha2::{Digest, Sha512};

use crate::core::config::ContentSettings;

#[derive(Debug, Clone)]
pub struct ModrinthProvider {
    client: Client,
    settings: ContentSettings,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchResponse {
    pub hits: Vec<SearchHit>,
    #[serde(default)]
    pub total_hits: u64,
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub limit: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchHit {
    pub project_id: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub downloads: u64,
    pub icon_url: Option<String>,
    #[serde(default = "default_project_type")]
    pub project_type: String,
    #[serde(default)] pub slug: String,
    #[serde(default)] pub author: String,
    #[serde(skip)] pub website: String,
    #[serde(skip)] pub external_only: bool,
}

fn default_project_type() -> String { "mod".into() }

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectInfo {
    pub id: String,
    pub title: String,
    pub icon_url: Option<String>,
    #[serde(default = "default_project_type")]
    pub project_type: String,
    #[serde(default)] pub description: String,
    #[serde(default)] pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectVersion {
    pub id: String,
    pub project_id: String,
    pub version_number: String,
    #[serde(default)] pub name: String,
    #[serde(default)] pub version_type: String,
    #[serde(default)] pub date_published: String,
    #[serde(default)] pub game_versions: Vec<String>,
    #[serde(default)] pub loaders: Vec<String>,
    #[serde(default)] pub changelog: String,
    #[serde(default)]
    pub environment: String,
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Dependency {
    pub version_id: Option<String>,
    pub project_id: Option<String>,
    pub dependency_type: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VersionFile {
    #[serde(default)] pub size:u64,
    pub hashes: FileHashes,
    pub url: String,
    pub filename: String,
    pub primary: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FileHashes {
    pub sha512: String,
}

impl ModrinthProvider {
    pub fn new(settings: ContentSettings) -> Self {
        let client = crate::network::client_builder()
            .user_agent(&settings.user_agent)
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(120))
            .build()
            .expect("reqwest client");
        Self { client, settings }
    }


    pub(crate) fn archive_client(&self)->reqwest::blocking::Client {self.client.clone()}
    pub fn versions_from_sha512(&self,hashes:&[String])->Result<std::collections::HashMap<String,ProjectVersion>,String> {
        let mut found=std::collections::HashMap::new();
        for batch in hashes.chunks(200) {
            let rows:std::collections::HashMap<String,ProjectVersion>=crate::network::stream::json(&format!("{}/version_files",self.settings.active_api_base().trim_end_matches('/')),&self.settings.user_agent,&[],Some(&serde_json::json!({"hashes":batch,"algorithm":"sha512"})))?;
            found.extend(rows);
        }
        Ok(found)
    }

    pub fn project_info(&self,project:&str)->Result<ProjectInfo,String>{
        let url=format!("{}/project/{}",self.settings.active_api_base().trim_end_matches('/'),urlencoding::encode(project));let mut errors=vec![];
        for attempt in 1..=3u64 {crate::downloads::check()?;match crate::network::stream::json(&url,&self.settings.user_agent,&[],None){Ok(info)=>return Ok(info),Err(e)=>{if crate::downloads::is_cancelled_error(&e){return Err(e)}errors.push(e);}}
            if attempt<3{thread::sleep(Duration::from_millis(350*attempt));}}
        Err(crate::locale::formatted("Не удалось получить проект: {}", &[format!("{}", errors.join(" | "))], &[]))
    }

    pub fn sha512_path(path: &Path) -> Result<String, String> {
        sha512_file(path)
    }

    pub fn latest_project_version(&self,project:&str)->Result<Option<ProjectVersion>,String>{Ok(self.project_versions(project,"",None)?.into_iter().next())}

    pub fn download_verified(
        &self,
        url: &str,
        sha512: Option<&str>,
        sha1: Option<&str>,
        destination: &Path,
    ) -> Result<(), String> {
        self.download_verified_progress(url, sha512, sha1, destination, &mut |_, _| {})
    }

    pub fn download_verified_progress(
        &self,
        url: &str,
        sha512: Option<&str>,
        sha1: Option<&str>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), String> {
        let _download = crate::downloads::Scope::new(crate::locale::tr("Загрузка файлов"));
        crate::downloads::check()?;
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let temp = destination.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
        let result = (|| {
            for attempt in 1..=3 {
                // The transport already retries interrupted transfers and resumes validated partial files.
                crate::network::stream::download_to_path(
                    url, &self.settings.user_agent, &temp, 2 * 1024 * 1024 * 1024, progress,
                )?;
                crate::downloads::check()?;
                let mismatch = if let Some(expected) = sha512 {
                    (!sha512_file(&temp)?.eq_ignore_ascii_case(expected))
                        .then(|| crate::locale::tr("SHA-512 загруженного файла не совпала"))
                } else if let Some(expected) = sha1 {
                    (!sha1_file(&temp)?.eq_ignore_ascii_case(expected))
                        .then(|| crate::locale::tr("SHA-1 загруженного файла не совпала"))
                } else {
                    None
                };
                if let Some(error) = mismatch {
                    if attempt == 3 {
                        return Err(error.to_owned());
                    }
                    thread::sleep(Duration::from_millis(300 * attempt));
                    continue;
                }
                crate::downloads::check()?;
                return fs::rename(&temp, destination).map_err(|error| error.to_string());
            }
            unreachable!("the last verification attempt always returns");
        })();
        result.map_err(|error| {
            let _ = fs::remove_file(&temp);
            if crate::downloads::is_cancelled_error(&error) {
                return error;
            }
            crate::locale::formatted(
                "Не удалось скачать {}: {}",
                &[destination.display().to_string(), error],
                &[],
            )
        })
    }

    pub fn version_by_id(&self,id:&str)->Result<ProjectVersion,String>{
        crate::network::stream::json(&format!("{}/version/{}",self.settings.active_api_base().trim_end_matches('/'),urlencoding::encode(id)),&self.settings.user_agent,&[],None)
    }
    pub fn project_versions(&self,project:&str,minecraft:&str,loader:Option<&str>)->Result<Vec<ProjectVersion>,String>{
        let mut query=vec![];
        if !minecraft.is_empty(){query.push(("game_versions".into(),serde_json::to_string(&[minecraft]).map_err(|e|e.to_string())?));}
        if let Some(loader)=loader.filter(|s|!s.is_empty()){query.push(("loaders".into(),serde_json::to_string(&[loader]).map_err(|e|e.to_string())?));}
        crate::network::stream::json(&format!("{}/project/{}/version",self.settings.active_api_base().trim_end_matches('/'),urlencoding::encode(project)),&self.settings.user_agent,&query,None)
    }

    pub fn install_selected_version_progress(&self, version: &ProjectVersion, minecraft: &str, loader: &str, mods_dir: &Path, progress: &mut dyn FnMut(String, u64, Option<u64>)) -> Result<Vec<PathBuf>, String> {
        let _download=crate::downloads::Scope::new(crate::locale::tr("Установка содержимого"));crate::downloads::check()?;
        let plan = self.dependency_plan(version, minecraft, loader)?;
        for version in &plan {
            for conflict in version.dependencies.iter().filter(|d| d.dependency_type == "incompatible") {
                if plan.iter().any(|v| conflict.version_id.as_deref().is_some_and(|id| v.id == id) || (conflict.version_id.is_none() && conflict.project_id.as_deref() == Some(v.project_id.as_str()))) {
                    return Err(crate::locale::formatted("Несовместимые зависимости у {}", &[format!("{}", version.version_number)], &[]));
                }
            }
        }
        let mut filenames=std::collections::HashMap::new();
        for version in &plan {
            let file=version.files.iter().find(|f|f.primary).or_else(||version.files.first()).ok_or(crate::locale::tr("У обязательной версии нет файла"))?;
            let key=file.filename.to_ascii_lowercase();
            if let Some(hash)=filenames.insert(key,file.hashes.sha512.clone()) { if hash!=file.hashes.sha512 {return Err(crate::locale::tr("Зависимости используют одинаковое имя для разных JAR. Установка отменена").into());} }
        }
        let stage = mods_dir.with_file_name(format!(".download-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
        let result = (|| {
            let mut downloaded = Vec::new();
            for v in &plan {
                crate::downloads::check()?;
                let label = v.files.iter().find(|f| f.primary).or_else(|| v.files.first()).map(|f| f.filename.clone()).unwrap_or_default();
                downloaded.push(self.install_primary_file_progress(v, &stage, &mut |a,b| progress(label.clone(),a,b))?);
            }
            crate::downloads::check()?;
            apply_downloaded_mods(&downloaded, mods_dir)
        })();
        let _ = fs::remove_dir_all(&stage); result
    }

    pub fn dependency_plan(&self, version: &ProjectVersion, minecraft: &str, loader: &str) -> Result<Vec<ProjectVersion>, String> {
        let mut plan=Vec::new();
        self.resolve_tree(version,minecraft,loader,&mut std::collections::HashMap::new(),&mut plan,0)?;
        Ok(plan)
    }

    fn resolve_tree(&self, version: &ProjectVersion, minecraft: &str, loader: &str, selected: &mut std::collections::HashMap<String, String>, plan: &mut Vec<ProjectVersion>, depth: usize) -> Result<(), String> {
        if depth > 64 || selected.len() > 512 { return Err(crate::locale::tr("Слишком большой или циклический граф зависимостей").into()); }
        if let Some(id) = selected.get(&version.project_id) {
            return if id == &version.id { Ok(()) } else { Err(crate::locale::formatted("Конфликт зависимостей: проект {} требует версии {} и {}", &[format!("{}", version.project_id), format!("{}", id), format!("{}", version.id)], &[])) };
        }
        if !version.game_versions.is_empty() && !version.game_versions.iter().any(|v| v == minecraft) { return Err(crate::locale::formatted("Версия {} не поддерживает Minecraft {minecraft}", &[format!("{}", version.version_number)], &[("minecraft", format!("{}", minecraft))])); }
        if !version.loaders.is_empty() && !version.loaders.iter().any(|v| v == loader) { return Err(crate::locale::formatted("Версия {} не поддерживает {loader}", &[format!("{}", version.version_number)], &[("loader", format!("{}", loader))])); }
        selected.insert(version.project_id.clone(), version.id.clone()); plan.push(version.clone());
        for dependency in version.dependencies.iter().filter(|d| d.dependency_type == "required") {
            let child = if let Some(id) = dependency.version_id.as_deref() {
                self.version_by_id(id)?
            } else if let Some(project) = dependency.project_id.as_deref() {
                // A previously selected exact version takes priority over a floating dependency.
                if selected.contains_key(project) { continue; }
                self.newest_compatible_version(project, minecraft, loader)?.ok_or_else(|| crate::locale::formatted("Обязательная зависимость {project} недоступна для Minecraft {minecraft} / {loader}", &[], &[("project", format!("{}", project)), ("minecraft", format!("{}", minecraft)), ("loader", format!("{}", loader))]))?
            } else { return Err(crate::locale::tr("Обязательная зависимость не содержит project_id или version_id").into()); };
            if dependency.project_id.as_deref().is_some_and(|id| id != child.project_id) { return Err(crate::locale::tr("Версия обязательной зависимости принадлежит другому проекту").into()); }
            self.resolve_tree(&child, minecraft, loader, selected, plan, depth + 1)?;
        }
        Ok(())
    }

    pub fn search_projects(
        &self,
        query: &str,
        minecraft: &str,
        loader: &str,
        project_type: &str,
        limit: u32,
    ) -> Result<Vec<SearchHit>, String> {
        Ok(self.search_projects_page(query, minecraft, loader, project_type, "", "relevance", "any", 0, limit)?.hits)
    }

    pub fn search_projects_page(
        &self,
        query: &str,
        minecraft: &str,
        loader: &str,
        project_type: &str,
        category: &str,
        sort: &str,
        environment: &str,
        offset: u32,
        limit: u32,
    ) -> Result<SearchResponse, String> {
        let project_type = normalize_project_type(project_type);
        let mut clauses = vec![vec![format!("project_type:{project_type}")]];
        if !minecraft.trim().is_empty() {
            clauses.push(vec![format!("versions:{}", minecraft.trim())]);
        }
        if matches!(project_type, "mod" | "modpack") && !loader.trim().is_empty() && loader != "Любой" {
            clauses.push(vec![format!("categories:{}", loader.trim().to_ascii_lowercase())]);
        }
        let category = normalize_filter_value(category);
        if !category.is_empty() && category != "all" {
            clauses.push(vec![format!("categories:{category}")]);
        }
        let environment = normalize_filter_value(environment);
        if project_type == "mod" {
            match environment.as_str() {
                "client" => clauses.push(vec![
                    "environment:client_and_server".into(),
                    "environment:client_only".into(),
                    "environment:client_only_server_optional".into(),
                    "environment:singleplayer_only".into(),
                    "environment:client_or_server".into(),
                    "environment:client_or_server_prefers_both".into(),
                ]),
                "server" => clauses.push(vec![
                    "environment:client_and_server".into(),
                    "environment:server_only".into(),
                    "environment:server_only_client_optional".into(),
                    "environment:dedicated_server_only".into(),
                    "environment:client_or_server".into(),
                    "environment:client_or_server_prefers_both".into(),
                ]),
                _ => {}
            }
        }
        let facets = serde_json::to_string(&clauses).map_err(|e| e.to_string())?;
        let url = format!("{}/search", self.settings.active_api_base().trim_end_matches('/'));
        let index = normalize_sort(sort);
        let params = vec![
            ("query", query.to_string()),
            ("facets", facets),
            ("limit", limit.clamp(1, 100).to_string()),
            ("offset", offset.to_string()),
            ("index", index.to_string()),
        ];
        self.client.get(url)
            .query(&params)
            .send().map_err(|e| e.to_string())?
            .error_for_status().map_err(|e| e.to_string())?
            .json::<SearchResponse>().map_err(|e| e.to_string())
    }

    pub fn search_mods(&self, query: &str, minecraft: &str, loader: &str, limit: u32) -> Result<Vec<SearchHit>, String> {
        self.search_projects(query, minecraft, loader, "mod", limit)
    }

    pub fn newest_compatible_version(
        &self,
        project: &str,
        minecraft: &str,
        loader: &str,
    ) -> Result<Option<ProjectVersion>, String> {
        self.newest_compatible_version_for(project, minecraft, Some(loader))
    }

    pub fn newest_compatible_version_for(&self,project:&str,minecraft:&str,loader:Option<&str>)->Result<Option<ProjectVersion>,String>{
        Ok(self.project_versions(project,minecraft,loader)?.into_iter().next())
    }

    pub fn version_from_sha512(&self,hash:&str)->Result<Option<ProjectVersion>,String>{
        let url=format!("{}/version_file/{}",self.settings.active_api_base().trim_end_matches('/'),urlencoding::encode(hash));let mut errors=vec![];
        for attempt in 1..=3u64{
            crate::downloads::check()?;
            let result=crate::network::stream::bytes(&url,&self.settings.user_agent,&[("algorithm".into(),"sha512".into())],&[],None,32*1024*1024);
            match result{Ok(reply)if reply.status==404=>return Ok(None),Ok(reply)if (200..300).contains(&reply.status)=>return serde_json::from_slice(&reply.body).map(Some).map_err(|e|e.to_string()),Ok(reply)=>errors.push(format!("HTTP {}",reply.status)),Err(e)=>{if crate::downloads::is_cancelled_error(&e){return Err(e)}errors.push(e);}}
            if attempt<3{thread::sleep(Duration::from_millis(300*attempt));}
        }Err(crate::locale::formatted("Не удалось определить версию файла: {}", &[format!("{}", errors.join(" | "))], &[]))
    }

    pub fn install_primary_file(&self, version: &ProjectVersion, destination_dir: &Path) -> Result<PathBuf, String> {
        self.install_primary_file_progress(version, destination_dir, &mut |_, _| {})
    }

    pub fn install_primary_file_progress(
        &self,
        version: &ProjectVersion,
        destination_dir: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<PathBuf, String> {
        let file = version.files.iter().find(|f| f.primary).or_else(|| version.files.first())
            .ok_or_else(|| crate::locale::tr("У версии нет файлов").to_string())?;
        fs::create_dir_all(destination_dir).map_err(|e| e.to_string())?;
        if file.filename.is_empty() || Path::new(&file.filename).components().count() != 1
            || !matches!(Path::new(&file.filename).components().next(), Some(std::path::Component::Normal(_)))
            || file.filename.contains(['/', '\\', ':']) { return Err(crate::locale::tr("Небезопасное имя загружаемого файла").into()); }
        let destination = destination_dir.join(&file.filename);
        self.download_verified_progress(&file.url, Some(&file.hashes.sha512), None, &destination, progress)?;
        Ok(destination)
    }

    pub fn import_mod_by_name(&self, name: &str, minecraft: &str, loader: &str, mods_dir: &Path) -> Result<Option<PathBuf>, String> {
        let hits = self.search_mods(name, minecraft, loader, 8)?;
        let exact: Vec<_> = hits.into_iter().filter(|h| h.title.eq_ignore_ascii_case(name)).collect();
        if exact.len() != 1 {
            return Ok(None);
        }
        let installed = self.install_project_with_dependencies(&exact[0].project_id, minecraft, loader, mods_dir)?;
        Ok(installed.into_iter().next())
    }

    pub fn install_project_with_dependencies(&self, project_id: &str, minecraft: &str, loader: &str, mods_dir: &Path) -> Result<Vec<PathBuf>, String> {
        let Some(version) = self.newest_compatible_version(project_id, minecraft, loader)? else {
            return Err(crate::locale::tr("Нет совместимой версии проекта для этой сборки").into());
        };
        let mut seen = HashSet::new();
        let mut installed = Vec::new();
        self.install_version_tree(&version, minecraft, loader, mods_dir, &mut seen, &mut installed)?;
        Ok(installed)
    }

    pub fn install_project_with_dependencies_progress(
        &self,
        project_id: &str,
        minecraft: &str,
        loader: &str,
        mods_dir: &Path,
        progress: &mut dyn FnMut(String, u64, Option<u64>),
    ) -> Result<Vec<PathBuf>, String> {
        let Some(version) = self.newest_compatible_version(project_id, minecraft, loader)? else {
            return Err(crate::locale::tr("Нет совместимой версии проекта для этой сборки").into());
        };
        let mut seen = HashSet::new();
        let mut installed = Vec::new();
        self.install_version_tree_progress(&version, minecraft, loader, mods_dir, &mut seen, &mut installed, progress)?;
        Ok(installed)
    }

    pub fn install_project_primary(
        &self,
        project_id: &str,
        minecraft: &str,
        loader: Option<&str>,
        destination_dir: &Path,
    ) -> Result<PathBuf, String> {
        let Some(version) = self.newest_compatible_version_for(project_id, minecraft, loader)? else {
            return Err(crate::locale::tr("Нет совместимой версии проекта для этой сборки").into());
        };
        self.install_primary_file(&version, destination_dir)
    }

    pub fn install_project_primary_progress(
        &self,
        project_id: &str,
        minecraft: &str,
        loader: Option<&str>,
        destination_dir: &Path,
        progress: &mut dyn FnMut(String, u64, Option<u64>),
    ) -> Result<PathBuf, String> {
        let _download=crate::downloads::Scope::new(crate::locale::tr("Установка содержимого"));crate::downloads::check()?;
        let Some(version) = self.newest_compatible_version_for(project_id, minecraft, loader)? else {
            return Err(crate::locale::tr("Нет совместимой версии проекта для этой сборки").into());
        };
        let label = version.files.iter().find(|f| f.primary).or_else(|| version.files.first())
            .map(|f| f.filename.clone()).unwrap_or_else(|| project_id.to_string());
        self.install_primary_file_progress(&version, destination_dir, &mut |done, total| {
            progress(label.clone(), done, total);
        })
    }

    fn install_version_tree_progress(&self, version: &ProjectVersion, minecraft: &str, loader: &str, mods_dir: &Path, _seen: &mut HashSet<String>, installed: &mut Vec<PathBuf>, progress: &mut dyn FnMut(String,u64,Option<u64>)) -> Result<(), String> {
        installed.extend(self.install_selected_version_progress(version,minecraft,loader,mods_dir,progress)?); Ok(())
    }
    fn install_version_tree(&self, version: &ProjectVersion, minecraft: &str, loader: &str, mods_dir: &Path, _seen: &mut HashSet<String>, installed: &mut Vec<PathBuf>) -> Result<(), String> {
        installed.extend(self.install_selected_version_progress(version,minecraft,loader,mods_dir,&mut |_,_,_|{})?); Ok(())
    }

}

fn sha512_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha512::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 { break; }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn sha1_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 { break; }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn normalize_project_type(value: &str) -> &str {
    match value {
        "resourcepack" | "shader" | "modpack" | "plugin" | "datapack" => value,
        _ => "mod",
    }
}

pub(super) fn normalize_filter_value(value: &str) -> String {
    let normalized = value.trim().to_lowercase().replace('ё', "е");
    match normalized.as_str() {
        "" | "all" | "any" | "все" | "все категории" | "любое" | "любой" => "all".into(),
        "оптимизация" => "optimization".into(),
        "технологии" => "technology".into(),
        "магия" => "magic".into(),
        "приключения" => "adventure".into(),
        "утилиты" => "utility".into(),
        "декор" => "decoration".into(),
        "генерация мира" => "worldgen".into(),
        "хранилища" => "storage".into(),
        "экипировка" => "equipment".into(),
        "мобы" => "mobs".into(),
        "клиент" => "client".into(),
        "сервер" => "server".into(),
        "ванильный стиль" => "vanilla-like".into(),
        "реализм" => "realistic".into(),
        "полуреализм" => "semi-realistic".into(),
        "простой стиль" => "simplistic".into(),
        "тематические" => "themed".into(),
        "анимации" => "animated".into(),
        "звуки" => "audio".into(),
        "блоки" => "blocks".into(),
        "интерфейс" => "gui".into(),
        "предметы" => "items".into(),
        "модели" => "models".into(),
        "фэнтези" => "fantasy".into(),
        "мультяшные" => "cartoon".into(),
        "странные" => "cursed".into(),
        "квесты" => "quests".into(),
        "мультиплеер" => "multiplayer".into(),
        "все-в-одном" => "kitchen-sink".into(),
        "легкие" | "лёгкие" => "lightweight".into(),
        _ => normalized.replace(' ', "-"),
    }
}

pub(super) fn normalize_sort(value: &str) -> &'static str {
    match value.trim().to_lowercase().as_str() {
        "downloads" | "загрузки" | "популярные" => "downloads",
        "follows" | "подписки" => "follows",
        "newest" | "новые" => "newest",
        "updated" | "обновленные" | "обновлённые" => "updated",
        _ => "relevance",
    }
}

fn network_error(err: &reqwest::Error) -> String {
    crate::network::describe_reqwest_error(err)
}

pub fn _io_to_string(err: io::Error) -> String { err.to_string() }

/// Prepare a complete replacement directory before touching the live mod set.
/// Old dependencies are identified by mod ID, rather than guessed filenames.
pub fn apply_downloaded_mods(files: &[PathBuf], destination: &Path) -> Result<Vec<PathBuf>, String> {
    apply_downloaded_mods_replacing(files, destination, &[])
}

pub(super) fn apply_downloaded_mods_replacing(
    files: &[PathBuf], destination: &Path, replaced_names: &[&str],
) -> Result<Vec<PathBuf>, String> {
    let parent = destination.parent().ok_or(crate::locale::tr("Папка модов без родительского каталога"))?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let stage = parent.join(format!(".mods-{}", uuid::Uuid::new_v4()));
    let previous = parent.join(format!(".previous-mods-{}", uuid::Uuid::new_v4()));
    let result = (|| -> Result<Vec<PathBuf>, String> {
        fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
        if destination.exists() {
            for entry in walkdir::WalkDir::new(destination).follow_links(false) {
                let entry = entry.map_err(|e| e.to_string())?;
                if entry.file_type().is_symlink() { return Err(crate::locale::tr("Символическая ссылка в папке модов: замена отменена").into()); }
                let relative = entry.path().strip_prefix(destination).map_err(|e| e.to_string())?;
                let target = stage.join(relative);
                if entry.file_type().is_dir() { fs::create_dir_all(&target).map_err(|e| e.to_string())?; }
                else { fs::copy(entry.path(), target).map_err(|e| e.to_string())?; }
            }
        }
        let replacement_ids: HashSet<_> = files.iter().filter_map(|f| super::scanner::inspect_mod_jar(f).ok()?.mod_id).collect();
        for entry in fs::read_dir(&stage).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            let replaces_known_name = path.file_name().and_then(|name| name.to_str())
                .is_some_and(|name| replaced_names.iter().any(|old| old.eq_ignore_ascii_case(name)));
            if path.is_file() && (replaces_known_name || (path.extension().is_some_and(|v| v == "jar")
                && super::scanner::inspect_mod_jar(&path).ok().and_then(|v| v.mod_id)
                    .is_some_and(|id| replacement_ids.contains(&id)))) {
                fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
        let mut installed = Vec::new();
        for file in files {
            let name = file.file_name().ok_or(crate::locale::tr("Нет имени JAR"))?;
            fs::copy(file, stage.join(name)).map_err(|e| e.to_string())?;
            installed.push(destination.join(name));
        }
        if destination.exists() { fs::rename(destination, &previous).map_err(|e| e.to_string())?; }
        if let Err(e) = fs::rename(&stage, destination) {
            if previous.exists() { let _ = fs::rename(&previous, destination); }
            return Err(crate::locale::formatted("Не удалось применить моды, восстановлен предыдущий набор: {e}", &[], &[("e", format!("{}", e))]));
        }
        let _ = fs::remove_dir_all(&previous);
        Ok(installed)
    })();
    if result.is_err() { let _ = fs::remove_dir_all(&stage); }
    result
}
