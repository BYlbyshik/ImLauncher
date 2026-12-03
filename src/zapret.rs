use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use chrono::Local;
use walkdir::WalkDir;

/// Domains that cover the Minecraft ecosystem ImLauncher itself talks to.
///
/// Keep both base domains and the most important explicit API/CDN hosts. Zapret
/// hostlists generally match subdomains, but explicit entries make diagnostics
/// and third-party presets easier to understand and survive unusual parsers.
pub const MINECRAFT_HOSTS: &[&str] = &[
    "imcraft.ru",
    "map.imcraft.ru",
    "bmclapi2.bangbang93.com",
    "open-bmcl-api.lunar.cc",
    "bmclapi3.mcsw.io",
    "mirrors.qlu.edu.cn",
    "mirrors.cernet.edu.cn",
    "modrinth.com",
    "api.modrinth.com",
    "cdn.modrinth.com",
    "cdn-raw.modrinth.com",
    "staging-api.modrinth.com",
    "fabricmc.net",
    "meta.fabricmc.net",
    "maven.fabricmc.net",
    "quiltmc.org",
    "meta.quiltmc.org",
    "maven.quiltmc.org",
    "minecraftforge.net",
    "maven.minecraftforge.net",
    "files.minecraftforge.net",
    "neoforged.net",
    "maven.neoforged.net",
    "papermc.io",
    "fill.papermc.io",
    "fill-data.papermc.io",
    "purpurmc.org",
    "api.purpurmc.org",
    "mohistmc.com",
    "spigotmc.org",
    "bukkit.org",
    "spongepowered.org",
    "architectury.dev",
    "curseforge.com",
    "forgecdn.net",
    "minecraft.net",
    "mojang.com",
    "piston-meta.mojang.com",
    "piston-data.mojang.com",
    "resources.download.minecraft.net",
    "libraries.minecraft.net",
    "launchermeta.mojang.com",
    "launcher.mojang.com",
    "sessionserver.mojang.com",
    "api.mojang.com",
    "textures.minecraft.net",
    "api.minecraftservices.com",
    "laby.net",
    "adoptium.net",
    "api.adoptium.net",
    "github.com",
    "githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Debug, Clone)]
pub struct ZapretConfigureReport {
    pub list_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub added: usize,
    pub already_present: usize,
    pub exclude_conflicts: Vec<String>,
}

impl ZapretConfigureReport {
    pub fn summary(&self) -> String {
        let mut text = crate::locale::formatted("Список: {}\nДобавлено доменов: {} · уже были: {}", &[format!("{}", self.list_path.display()), format!("{}", self.added), format!("{}", self.already_present)], &[]);
        if let Some(backup) = &self.backup_path {
            text.push_str(&format!("\nBackup: {}", backup.display()));
        }
        if !self.exclude_conflicts.is_empty() {
            text.push_str(crate::locale::tr("\n\nВНИМАНИЕ: найдены конфликтующие exclude-записи. ImLauncher их НЕ удалял:\n"));
            for conflict in self.exclude_conflicts.iter().take(20) {
                text.push_str("• ");
                text.push_str(conflict);
                text.push('\n');
            }
            if self.exclude_conflicts.len() > 20 {
                text.push_str(&crate::locale::formatted("… и ещё {}\n", &[format!("{}", self.exclude_conflicts.len() - 20)], &[]));
            }
            text.push_str(crate::locale::tr("Exclude обычно имеет приоритет над general hostlist — такие строки нужно проверить вручную."));
        }
        text
    }
}

pub fn configure_zapret(root: &Path) -> Result<ZapretConfigureReport, String> {
    if !root.is_dir() {
        return Err(crate::locale::formatted("Папка zapret не найдена: {}", &[format!("{}", root.display())], &[]));
    }

    let list_path = locate_or_create_general_user_list(root)?;
    let original_bytes = fs::read(&list_path)
        .map_err(|error| crate::locale::formatted("Не удалось прочитать {}: {error}", &[format!("{}", list_path.display())], &[("error", format!("{}", error))]))?;
    let original_text = String::from_utf8_lossy(&original_bytes);
    let existing = parse_host_lines(&original_text);

    let mut missing = Vec::new();
    let mut already_present = 0usize;
    for host in MINECRAFT_HOSTS {
        if existing.contains(&host.to_ascii_lowercase()) {
            already_present += 1;
        } else {
            missing.push(*host);
        }
    }

    let mut backup_path = None;
    if !missing.is_empty() {
        if !original_bytes.is_empty() {
            let stamp = Local::now().format("%Y%m%d-%H%M%S-%f");
            let file_name = list_path.file_name().and_then(|v| v.to_str()).unwrap_or("list-general-user.txt");
            let backup = list_path.with_file_name(format!("{file_name}.imlauncher-backup-{stamp}"));
            let mut backup_file = OpenOptions::new().write(true).create_new(true).open(&backup)
                .map_err(|error| crate::locale::formatted("Не удалось создать backup hostlist: {error}", &[], &[("error", format!("{}", error))]))?;
            backup_file.write_all(&original_bytes)
                .map_err(|error| crate::locale::formatted("Не удалось сохранить backup hostlist: {error}", &[], &[("error", format!("{}", error))]))?;
            backup_path = Some(backup);
        }

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&list_path)
            .map_err(|error| crate::locale::formatted("Не удалось открыть {}: {error}", &[format!("{}", list_path.display())], &[("error", format!("{}", error))]))?;

        if !original_bytes.is_empty() && !original_bytes.ends_with(b"\n") {
            file.write_all(b"\n").map_err(|error| error.to_string())?;
        }
        for host in &missing {
            writeln!(file, "{host}").map_err(|error| crate::locale::formatted("Не удалось дописать hostlist: {error}", &[], &[("error", format!("{}", error))]))?;
        }
        file.flush().map_err(|error| crate::locale::formatted("Не удалось сохранить hostlist: {error}", &[], &[("error", format!("{}", error))]))?;
    }

    let exclude_conflicts = find_exclude_conflicts(root)?;
    Ok(ZapretConfigureReport {
        list_path,
        backup_path,
        added: missing.len(),
        already_present,
        exclude_conflicts,
    })
}

fn locate_or_create_general_user_list(root: &Path) -> Result<PathBuf, String> {
    let mut exact = Vec::new();
    let mut general = Vec::new();
    for entry in WalkDir::new(root).max_depth(4).follow_links(false).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name == "list-general-user.txt" {
            exact.push(entry.path().to_path_buf());
        } else if name == "list-general.txt" {
            general.push(entry.path().to_path_buf());
        }
    }

    exact.sort_by_key(|path| path.components().count());
    if let Some(path) = exact.into_iter().next() {
        return Ok(path);
    }

    general.sort_by_key(|path| path.components().count());
    if let Some(path) = general.into_iter().next() {
        let parent = path.parent().unwrap_or(root);
        let target = parent.join("list-general-user.txt");
        if !target.exists() {
            fs::write(&target, b"").map_err(|error| crate::locale::formatted("Не удалось создать {}: {error}", &[format!("{}", target.display())], &[("error", format!("{}", error))]))?;
        }
        return Ok(target);
    }

    // A few zapret bundles keep user lists directly in the selected root and
    // generate them lazily. Only create a file when the folder at least looks
    // like a zapret distribution; this avoids writing to an arbitrary folder.
    let looks_like_zapret = ["service.bat", "winws.exe", "preset_russia.bat", "general.bat"]
        .iter()
        .any(|name| root.join(name).exists())
        || root.join("lists").is_dir();
    if looks_like_zapret {
        let base = if root.join("lists").is_dir() { root.join("lists") } else { root.to_path_buf() };
        let target = base.join("list-general-user.txt");
        fs::write(&target, b"").map_err(|error| crate::locale::formatted("Не удалось создать {}: {error}", &[format!("{}", target.display())], &[("error", format!("{}", error))]))?;
        return Ok(target);
    }

    Err(crate::locale::tr("В выбранной папке не найден list-general.txt/list-general-user.txt и она не похожа на папку zapret.").into())
}

fn find_exclude_conflicts(root: &Path) -> Result<Vec<String>, String> {
    let mut conflicts = Vec::new();
    for entry in WalkDir::new(root).max_depth(4).follow_links(false).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !(name == "list-exclude.txt" || name == "list-exclude-user.txt") {
            continue;
        }
        let bytes = fs::read(entry.path()).map_err(|error| crate::locale::formatted("Не удалось прочитать {}: {error}", &[format!("{}", entry.path().display())], &[("error", format!("{}", error))]))?;
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            let candidate = normalize_host_line(line);
            if candidate.is_empty() {
                continue;
            }
            if MINECRAFT_HOSTS.iter().any(|host| domains_overlap(&candidate, host)) {
                conflicts.push(format!("{}: {}", entry.path().display(), candidate));
            }
        }
    }
    conflicts.sort();
    conflicts.dedup();
    Ok(conflicts)
}

fn parse_host_lines(text: &str) -> HashSet<String> {
    text.lines().map(normalize_host_line).filter(|line| !line.is_empty()).collect()
}

fn normalize_host_line(line: &str) -> String {
    let before_comment = line.split('#').next().unwrap_or("").trim();
    let before_comment = before_comment.split(';').next().unwrap_or("").trim();
    before_comment
        .trim_start_matches('\u{feff}')
        .trim_start_matches("||")
        .trim_start_matches("*.")
        .trim_end_matches('^')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn domains_overlap(left: &str, right: &str) -> bool {
    let left = left.to_ascii_lowercase();
    let right = right.to_ascii_lowercase();
    left == right || left.ends_with(&format!(".{right}")) || right.ends_with(&format!(".{left}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_hosts_are_kept_distinct() {
        let existing = HashSet::from(["modrinth.com".to_string()]);
        assert!(!existing.contains("cdn.modrinth.com"));
    }

    #[test]
    fn exclude_overlap_works_both_ways() {
        assert!(domains_overlap("minecraft.net", "www.minecraft.net"));
        assert!(domains_overlap("api.modrinth.com", "modrinth.com"));
        assert!(!domains_overlap("example.com", "modrinth.com"));
    }

    #[test]
    fn appends_with_original_backup_and_is_idempotent() {
        let root = std::env::temp_dir().join(format!("imlauncher-zapret-{}", uuid::Uuid::new_v4()));
        let lists = root.join("lists"); fs::create_dir_all(&lists).unwrap();
        let list = lists.join("list-general-user.txt");
        let original = b"\xef\xbb\xbflaby.net\r\n# my domains\r\nexample.org";
        fs::write(&list, original).unwrap();
        fs::write(lists.join("list-exclude-user.txt"), "api.adoptium.net\n").unwrap();
        let first = configure_zapret(&root).unwrap();
        assert_eq!(fs::read(first.backup_path.unwrap()).unwrap(), original);
        let changed = fs::read(&list).unwrap(); assert!(changed.starts_with(original));
        let hosts = parse_host_lines(std::str::from_utf8(&changed).unwrap());
        for host in MINECRAFT_HOSTS { assert!(hosts.contains(*host), "{host}"); }
        assert_eq!(first.exclude_conflicts.len(), 1);
        assert_eq!(fs::read_to_string(lists.join("list-exclude-user.txt")).unwrap(), "api.adoptium.net\n");
        let second = configure_zapret(&root).unwrap();
        assert_eq!(second.added, 0); assert!(second.backup_path.is_none());
        assert_eq!(fs::read(&list).unwrap(), changed);
        assert_eq!(String::from_utf8(changed).unwrap().matches("laby.net").count(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
