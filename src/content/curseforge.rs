use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use reqwest::{Url, blocking::Client, header::HeaderValue};
use serde::Deserialize;
use sha1::{Digest, Sha1};

use super::modrinth::{
    FileHashes, ProjectInfo, ProjectVersion, SearchHit, SearchResponse, VersionFile,
};

const API: &str = "https://api.curseforge.com/v1";
const PAGE: u32 = 50;
pub const PREFIX: &str = "curseforge:";
const FILE_LIMIT: u64 = 512 * 1024 * 1024;

pub fn project_id(value: &str) -> Option<u32> {
    value
        .strip_prefix(PREFIX)?
        .parse()
        .ok()
        .filter(|id| *id != 0)
}

#[derive(Deserialize)]
struct Reply<T> {
    data: T,
}

#[derive(Deserialize)]
struct Page<T> {
    data: Vec<T>,
    pagination: Pagination,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    total_count: u64,
}

#[derive(Deserialize)]
struct Author {
    name: String,
}

#[derive(Deserialize)]
struct Logo {
    #[serde(rename = "thumbnailUrl")]
    thumbnail: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    id: u32,
    name: String,
    slug: String,
    summary: String,
    download_count: u64,
    logo: Option<Logo>,
    #[serde(default)]
    authors: Vec<Author>,
    allow_mod_distribution: Option<bool>,
}

impl Project {
    fn website(&self) -> String {
        format!(
            "https://www.curseforge.com/minecraft/mc-mods/{}",
            urlencoding::encode(&self.slug)
        )
    }

    fn search_hit(self) -> SearchHit {
        let website = self.website();
        SearchHit {
            project_id: format!("{PREFIX}{}", self.id),
            title: self.name,
            description: self.summary,
            downloads: self.download_count,
            icon_url: self
                .logo
                .map(|logo| logo.thumbnail)
                .filter(|url| Url::parse(url).is_ok_and(|url| forge_cdn_origin(&url))),
            project_type: "mod".into(),
            slug: self.slug,
            author: self
                .authors
                .first()
                .map(|author| author.name.clone())
                .unwrap_or_default(),
            website,
            external_only: self.allow_mod_distribution == Some(false),
        }
    }
}

#[derive(Deserialize)]
struct Hash {
    algo: u32,
    value: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    mod_id: u32,
    relation_type: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Category {
    id: u32,
    slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModFile {
    id: u32,
    mod_id: u32,
    display_name: String,
    file_name: String,
    file_date: String,
    release_type: u32,
    is_available: bool,
    download_url: Option<String>,
    file_length: u64,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    hashes: Vec<Hash>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}

impl ModFile {
    fn sha1(&self) -> Option<&str> {
        self.hashes
            .iter()
            .find(|hash| {
                hash.algo == 1
                    && hash.value.len() == 40
                    && hash.value.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .map(|hash| hash.value.as_str())
    }

    fn url(&self) -> Option<Url> {
        let url = Url::parse(self.download_url.as_deref()?).ok()?;
        (self.is_available
            && trusted_cdn(&url)
            && self.sha1().is_some()
            && (1..=FILE_LIMIT).contains(&self.file_length)
            && valid_jar_name(&self.file_name))
        .then_some(url)
    }

    fn game_versions(&self) -> Vec<String> {
        self.game_versions
            .iter()
            .filter(|version| crate::import::metadata::is_game_version(version))
            .cloned()
            .collect()
    }

    fn loaders(&self) -> Vec<String> {
        self.game_versions
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .filter(|name| loader_code(name).is_some())
            .collect()
    }

    fn compatible(&self, minecraft: &str, loader: &str) -> bool {
        self.game_versions
            .iter()
            .any(|version| version == minecraft)
            && self
                .game_versions
                .iter()
                .any(|name| name.eq_ignore_ascii_case(loader))
    }

    fn version(self, allowed: bool) -> ProjectVersion {
        let files = if allowed && self.url().is_some() {
            vec![VersionFile {
                size: self.file_length,
                filename: self.file_name.clone(),
                primary: true,
                url: String::new(),
                hashes: FileHashes {
                    sha512: String::new(),
                },
            }]
        } else {
            Vec::new()
        };
        ProjectVersion {
            id: self.id.to_string(),
            project_id: format!("{PREFIX}{}", self.mod_id),
            version_number: self.file_name.clone(),
            name: self.display_name.clone(),
            version_type: match self.release_type {
                1 => "release",
                2 => "beta",
                _ => "alpha",
            }
            .into(),
            date_published: self.file_date.clone(),
            game_versions: self.game_versions(),
            loaders: self.loaders(),
            changelog: String::new(),
            environment: String::new(),
            files,
            dependencies: Vec::new(),
        }
    }
}

pub struct Provider {
    client: Client,
    key: HeaderValue,
}

impl Provider {
    pub fn configured() -> Result<Option<Self>, String> {
        let Some(key) = credential::get() else {
            return Ok(None);
        };
        Self::with_key(&key).map(Some)
    }

    pub fn with_key(key: &str) -> Result<Self, String> {
        let key = key.trim();
        let invalid = || {
            crate::locale::text(
                "Неверный формат ключа CurseForge Core API.",
                "Invalid CurseForge Core API key format.",
            )
            .to_owned()
        };
        if key.is_empty() || key.len() > 1024 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(invalid());
        }
        let mut key = HeaderValue::from_str(key).map_err(|_| invalid())?;
        key.set_sensitive(true);
        let client = Client::builder()
            .user_agent(concat!("ImLauncher/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 5
                    && attempt.previous().iter().all(trusted_cdn)
                    && trusted_cdn(attempt.url())
                {
                    attempt.follow()
                } else {
                    attempt.error("Unexpected CurseForge redirect")
                }
            }))
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { client, key })
    }

    pub fn required() -> Result<Self, String> {
        Self::configured()?.ok_or_else(|| {
            crate::locale::text(
                "Добавь ключ CurseForge Core API в разделе «Загрузки и сеть».",
                "Add a CurseForge Core API key in Downloads & network.",
            )
            .into()
        })
    }

    pub fn check_access(&self) -> Result<(), String> {
        // Check the same endpoint used by the launcher against the Minecraft mod catalog.
        self.search("", "", "", "", "downloads", 0, 1).map(|_| ())
    }

    fn get<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        params: &[(&str, String)],
    ) -> Result<T, String> {
        crate::downloads::check()?;
        let response = self
            .client
            .get(format!("{API}/{endpoint}"))
            .header("x-api-key", &self.key)
            .query(params)
            .send()
            .map_err(|error| format!("CurseForge: {error}"))?;
        if let Some(message) = access_error(response.status().as_u16()) {
            return Err(message.into());
        }
        let mut body = Vec::new();
        response
            .error_for_status()
            .map_err(|error| format!("CurseForge: {error}"))?
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut body)
            .map_err(|error| format!("CurseForge: {error}"))?;
        crate::downloads::check()?;
        if body.len() > 8 * 1024 * 1024 {
            return Err("CurseForge: response too large.".into());
        }
        serde_json::from_slice(&body).map_err(|error| format!("CurseForge: {error}"))
    }

    pub fn search(
        &self,
        query: &str,
        minecraft: &str,
        loader: &str,
        category: &str,
        sort: &str,
        offset: u32,
        limit: u32,
    ) -> Result<SearchResponse, String> {
        if offset >= 10_000 {
            return Ok(SearchResponse {
                hits: Vec::new(),
                total_hits: 0,
                offset,
                limit,
            });
        }
        let mut query_params = vec![
            ("gameId", "432".into()),
            ("classId", "6".into()),
            ("searchFilter", query.into()),
            ("index", offset.to_string()),
            ("pageSize", limit.to_string()),
            (
                "sortField",
                match super::modrinth::normalize_sort(sort) {
                    "newest" => "11",
                    "updated" => "3",
                    "downloads" => "6",
                    "relevance" if !query.is_empty() => "",
                    _ => "2",
                }
                .into(),
            ),
        ];
        if query_params
            .last()
            .is_some_and(|(_, value)| value.is_empty())
        {
            query_params.pop();
        } else {
            query_params.push(("sortOrder", "desc".into()));
        }
        filter_params(&mut query_params, minecraft, loader);
        if let Some(slug) = category_slug(category) {
            let categories: Reply<Vec<Category>> = self.get(
                "categories",
                &[("gameId", "432".into()), ("classId", "6".into())],
            )?;
            let Some(category) = categories
                .data
                .iter()
                .find(|category| category.slug == slug)
            else {
                return Ok(SearchResponse {
                    hits: Vec::new(),
                    total_hits: 0,
                    offset,
                    limit,
                });
            };
            query_params.push(("categoryId", category.id.to_string()));
        }
        let page: Page<Project> = self.get("mods/search", &query_params)?;
        Ok(SearchResponse {
            hits: page.data.into_iter().map(Project::search_hit).collect(),
            total_hits: page.pagination.total_count.min(10_000),
            offset,
            limit,
        })
    }

    fn project(&self, id: u32) -> Result<Project, String> {
        let item: Reply<Project> = self.get(&format!("mods/{id}"), &[])?;
        if item.data.id != id {
            return Err("CurseForge: project ID mismatch.".into());
        }
        Ok(item.data)
    }

    pub fn project_title(&self, id: u32) -> Result<String, String> {
        Ok(self.project(id)?.name)
    }

    fn file(&self, project: u32, id: u32) -> Result<ModFile, String> {
        let file: Reply<ModFile> = self.get(&format!("mods/{project}/files/{id}"), &[])?;
        if file.data.mod_id != project || file.data.id != id {
            return Err("CurseForge: file ID mismatch.".into());
        }
        Ok(file.data)
    }

    fn files(
        &self,
        project: u32,
        minecraft: &str,
        loader: &str,
        index: u32,
    ) -> Result<Page<ModFile>, String> {
        let mut params = vec![("index", index.to_string()), ("pageSize", PAGE.to_string())];
        filter_params(&mut params, minecraft, loader);
        self.get(&format!("mods/{project}/files"), &params)
    }

    pub fn details(
        &self,
        id: u32,
        minecraft: &str,
        loader: &str,
    ) -> Result<(ProjectInfo, Vec<ProjectVersion>, String), String> {
        let project = self.project(id)?;
        let website = project.website();
        let body = self
            .get::<Reply<String>>(&format!("mods/{id}/description"), &[])
            .ok()
            .map(|reply| reply.data)
            .unwrap_or_default();
        let mut files = Vec::new();
        for index in (0..500).step_by(PAGE as usize) {
            let page = self.files(id, minecraft, loader, index)?;
            let end = page.data.is_empty()
                || u64::from(index) + page.data.len() as u64 >= page.pagination.total_count;
            files.extend(
                page.data
                    .into_iter()
                    .filter(|file| file.mod_id == id)
                    .map(|file| file.version(project.allow_mod_distribution != Some(false))),
            );
            if end {
                break;
            }
        }
        let info = ProjectInfo {
            id: format!("{PREFIX}{id}"),
            title: project.name,
            icon_url: project.logo.map(|logo| logo.thumbnail),
            project_type: "mod".into(),
            description: project.summary,
            body,
        };
        Ok((info, files, website))
    }

    fn newest(&self, project: u32, minecraft: &str, loader: &str) -> Result<ModFile, String> {
        let mut files = self.files(project, minecraft, loader, 0)?.data;
        files.sort_by(|a, b| {
            (a.release_type != 1)
                .cmp(&(b.release_type != 1))
                .then_with(|| b.file_date.cmp(&a.file_date))
        });
        files.into_iter().find(|file| file.mod_id == project && file.compatible(minecraft, loader) && file.url().is_some())
            .ok_or_else(|| format!("CurseForge: no downloadable file compatible with Minecraft {minecraft} / {loader}."))
    }

    pub fn check_installable(&self, id: u32, minecraft: &str, loader: &str) -> Result<(), String> {
        let project = self.project(id)?;
        if project.allow_mod_distribution == Some(false) {
            return Err(format!(
                "CurseForge: download unavailable for «{}». {}",
                project.name,
                project.website()
            ));
        }
        self.newest(id, minecraft, loader).map(|_| ())
    }

    pub fn install(
        &self,
        project: u32,
        file: Option<u32>,
        minecraft: &str,
        loader: &str,
        mods: &Path,
        progress: &mut dyn FnMut(String, u64, Option<u64>),
    ) -> Result<Vec<PathBuf>, String> {
        let stage = tempfile::tempdir().map_err(|error| error.to_string())?;
        let mut stack = vec![(project, file, 0)];
        let mut seen = HashSet::new();
        let mut names = HashSet::new();
        let mut staged = Vec::new();
        let registry =
            super::registry::ContentRegistry::load(mods.parent().ok_or("Missing game directory")?);
        while let Some((id, exact, depth)) = stack.pop() {
            crate::downloads::check()?;
            if !seen.insert(id) {
                continue;
            }
            if depth > 12 || seen.len() > 64 {
                return Err("CurseForge: too many required dependencies.".into());
            }
            if depth > 0
                && registry.items.iter().any(|entry| {
                    entry.project_id == format!("{PREFIX}{id}")
                        && entry.project_type == "mod"
                        && entry.files.iter().any(|file| {
                            file.strip_prefix("mods/").is_some_and(|name| {
                                valid_jar_name(name) && mods.join(name).is_file()
                            })
                        })
                })
            {
                continue;
            }
            let info = self.project(id)?;
            if info.allow_mod_distribution == Some(false) {
                return Err(format!(
                    "CurseForge: download unavailable for «{}». {}",
                    info.name,
                    info.website()
                ));
            }
            let file = match exact {
                Some(file) => self.file(id, file)?,
                None => self.newest(id, minecraft, loader)?,
            };
            if !file.compatible(minecraft, loader) {
                return Err(format!(
                    "CurseForge: «{}» is incompatible with {minecraft} / {loader}.",
                    file.display_name
                ));
            }
            if !names.insert(file.file_name.to_ascii_lowercase()) {
                return Err("CurseForge: duplicate dependency filename.".into());
            }
            let path = stage.path().join(&file.file_name);
            self.download(&file, &path, progress)?;
            staged.push(path);
            for dep in file
                .dependencies
                .into_iter()
                .filter(|dep| dep.relation_type == 3)
            {
                stack.push((dep.mod_id, None, depth + 1));
            }
        }
        crate::downloads::check()?;
        let project_id = format!("{PREFIX}{project}");
        let replaced_names = registry
            .items
            .iter()
            .filter(|entry| entry.project_id == project_id && entry.project_type == "mod")
            .flat_map(|entry| &entry.files)
            .filter_map(|file| {
                file.strip_prefix("mods/")
                    .filter(|name| valid_jar_name(name))
            })
            .collect::<Vec<_>>();
        super::modrinth::apply_downloaded_mods_replacing(&staged, mods, &replaced_names)
    }

    fn download(
        &self,
        file: &ModFile,
        target: &Path,
        progress: &mut dyn FnMut(String, u64, Option<u64>),
    ) -> Result<(), String> {
        let url = file
            .url()
            .ok_or("CurseForge: the file is unavailable for third-party download.")?;
        let expected = file.sha1().ok_or("CurseForge: missing SHA-1.")?;
        let mut response = self
            .client
            .get(url)
            .header("x-api-key", &self.key)
            .timeout(Duration::from_secs(180))
            .send()
            .and_then(|response| response.error_for_status())
            .map_err(|error| format!("CurseForge: {error}"))?;
        let mut output = File::create(target).map_err(|error| error.to_string())?;
        let mut checksum = Sha1::new();
        let mut buf = [0; 64 * 1024];
        let mut done = 0;
        loop {
            crate::downloads::check()?;
            let count = response
                .read(&mut buf)
                .map_err(|error| format!("CurseForge: {error}"))?;
            if count == 0 {
                break;
            }
            done += count as u64;
            if done > file.file_length {
                return Err("CurseForge: downloaded file is too large.".into());
            }
            checksum.update(&buf[..count]);
            output
                .write_all(&buf[..count])
                .map_err(|error| error.to_string())?;
            crate::network::throttle_download(count);
            progress(file.file_name.clone(), done, Some(file.file_length));
        }
        if done != file.file_length
            || !hex::encode(checksum.finalize()).eq_ignore_ascii_case(expected)
        {
            return Err("CurseForge: file size or SHA-1 mismatch.".into());
        }
        output.sync_all().map_err(|error| error.to_string())?;
        Ok(())
    }
}

fn access_error(status: u16) -> Option<&'static str> {
    Some(match status {
        401 => crate::locale::text(
            "CurseForge ответил HTTP 401. Проверь ключ Core API.",
            "CurseForge returned HTTP 401. Check the Core API key.",
        ),
        403 => crate::locale::text(
            "CurseForge отказал в доступе (HTTP 403). Проверь, что Overwolf одобрил доступ к Core API для этого ключа.",
            "CurseForge denied access (HTTP 403). Check whether Overwolf approved Core API access for this key.",
        ),
        429 => crate::locale::text(
            "CurseForge ограничил число запросов (HTTP 429). Повтори проверку позже.",
            "CurseForge rate limit reached (HTTP 429). Try again later.",
        ),
        _ => return None,
    })
}

fn trusted_cdn(url: &Url) -> bool {
    forge_cdn_origin(url) && url.path().starts_with("/files/")
}

fn forge_cdn_origin(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url
            .host_str()
            .is_some_and(|host| host.ends_with(".forgecdn.net"))
}

fn valid_jar_name(name: &str) -> bool {
    !name.starts_with('.')
        && name.to_ascii_lowercase().ends_with(".jar")
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:<>|?*""#.contains(c))
        && name.len() <= 255
}

fn filter_params(params: &mut Vec<(&str, String)>, minecraft: &str, loader: &str) {
    if !minecraft.is_empty() {
        params.push(("gameVersion", minecraft.into()));
    }
    if let Some(code) = loader_code(loader) {
        params.push(("modLoaderType", code.to_string()));
    }
}

fn loader_code(loader: &str) -> Option<u32> {
    Some(match loader {
        "forge" => 1,
        "fabric" => 4,
        "quilt" => 5,
        "neoforge" => 6,
        _ => return None,
    })
}

pub fn supports_filters(category: &str, environment: &str) -> bool {
    let category = super::modrinth::normalize_filter_value(category);
    !matches!(
        super::modrinth::normalize_filter_value(environment).as_str(),
        "client" | "server"
    ) && (category.is_empty() || category == "all" || category_slug(&category).is_some())
}

fn category_slug(category: &str) -> Option<&'static str> {
    Some(
        match super::modrinth::normalize_filter_value(category).as_str() {
            "optimization" => "performance",
            "technology" => "technology",
            "magic" => "magic",
            "adventure" => "adventure-rpg",
            "utility" => "utility-qol",
            "decoration" => "cosmetic",
            "worldgen" => "world-gen",
            "storage" => "storage",
            "equipment" => "armor-weapons-tools",
            "mobs" => "mobs",
            _ => return None,
        },
    )
}

pub mod credential {
    pub fn get() -> Option<String> {
        read().or_else(|| {
            std::env::var("CURSEFORGE_API_KEY")
                .ok()
                .filter(|key| !key.trim().is_empty())
        })
    }

    #[cfg(windows)]
    fn target() -> Vec<u16> {
        "ImLauncher/CurseForge".encode_utf16().chain([0]).collect()
    }

    #[cfg(windows)]
    fn read() -> Option<String> {
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredFree, CredReadW};
        let mut credential = std::ptr::null_mut();
        let name = target();
        // Windows allocates the returned credential and its blob as one allocation.
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            return None;
        }
        unsafe {
            let blob = &*credential;
            let key = if blob.CredentialBlobSize > 0 {
                std::str::from_utf8(std::slice::from_raw_parts(
                    blob.CredentialBlob,
                    blob.CredentialBlobSize as usize,
                ))
                .ok()
                .map(str::to_owned)
            } else {
                None
            };
            CredFree(credential.cast());
            key
        }
    }

    #[cfg(not(windows))]
    fn read() -> Option<String> {
        None
    }

    #[cfg(windows)]
    pub fn save(key: &str) -> std::io::Result<()> {
        use windows_sys::Win32::{
            Foundation::ERROR_NOT_FOUND,
            Security::Credentials::{
                CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredWriteW,
            },
        };
        let mut name = target();
        let key = key.trim();
        if key.is_empty() {
            if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                Ok(())
            } else {
                Err(error)
            };
        }
        if key.len() > 1024 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid CurseForge API key",
            ));
        }
        let mut blob = key.as_bytes().to_vec();
        let mut username = "ImLauncher".encode_utf16().chain([0]).collect::<Vec<_>>();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: username.as_mut_ptr(),
            ..Default::default()
        };
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn save(_: &str) -> std::io::Result<()> {
        Err(std::io::Error::other(
            "Set CURSEFORGE_API_KEY in the launcher environment.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn curseforge_separates_access_errors_and_rejects_malformed_keys() {
        for status in [401, 403, 429] {
            assert!(access_error(status).unwrap().contains(&status.to_string()));
        }
        assert!(access_error(500).is_none());
        for key in ["", "  ", "not a key", "value\r\nX-Invalid: header"] {
            assert!(Provider::with_key(key).is_err());
        }
    }

    #[test]
    fn curseforge_accepts_only_available_verified_files_for_the_exact_build() {
        let mut response = json!({
            "id": 27, "modId": 15, "displayName": "Example 1.0", "fileName": "example.jar",
            "fileDate": "2026-09-10T00:00:00Z", "releaseType": 1, "isAvailable": true,
            "downloadUrl": "https://edge.forgecdn.net/files/1234/56/example.jar", "fileLength": 8000,
            "gameVersions": ["1.21.1", "NeoForge"],
            "hashes": [{"algo": 1, "value": "a".repeat(40)}],
            "dependencies": [{"modId": 30, "relationType": 3}]
        });
        let file: ModFile = serde_json::from_value(response.clone()).unwrap();
        assert!(file.compatible("1.21.1", "neoforge"));
        assert!(!file.compatible("1.21.1", "forge"));
        assert!(!file.compatible("1.21.8", "neoforge"));
        assert!(file.url().is_some());
        assert_eq!(file.dependencies[0].relation_type, 3);
        assert!(file.version(false).files.is_empty());
        response["downloadUrl"] = json!("https://example.com/files/1234/56/example.jar");
        let redirected: ModFile = serde_json::from_value(response.clone()).unwrap();
        assert!(redirected.url().is_none());
        response["downloadUrl"] = json!(null);
        let restricted: ModFile = serde_json::from_value(response).unwrap();
        assert!(restricted.url().is_none());
        assert!(!valid_jar_name("../example.jar"));
        assert!(!valid_jar_name("example.jar:stream.jar"));
    }

    #[test]
    fn curseforge_search_response_uses_provider_specific_ids_and_site_links() {
        let result: Page<Project> = serde_json::from_value(json!({
            "data": [{"id": 192, "name": "Example", "slug": "example", "summary": "",
                "downloadCount": 13, "authors": [{"name": "Author"}], "allowModDistribution": false}],
            "pagination": {"index": 30, "resultCount": 1, "pageSize": 30, "totalCount": 31},
        })).unwrap();
        assert_eq!(result.pagination.total_count, 31);
        let card = result.data.into_iter().next().unwrap().search_hit();
        assert_eq!(project_id(&card.project_id), Some(192));
        assert_eq!(
            card.website,
            "https://www.curseforge.com/minecraft/mc-mods/example"
        );
        assert!(card.external_only);
    }
}
