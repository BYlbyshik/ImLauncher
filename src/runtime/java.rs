use std::{
    collections::HashSet,
    env,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

use reqwest::blocking::Client;
use walkdir::WalkDir;
use zip::ZipArchive;

use crate::core::{
    models::{Instance, LaunchSettings},
    paths::AppPaths,
    process::hide_console_window,
};

/// Pick the Java generation Mojang expects for the common release branches.
/// The exact `javaVersion.majorVersion` from the official version JSON still
/// takes precedence during a real launch.
pub fn recommended_major_for_minecraft(version: &str) -> u32 {
    let mut parts = version.split('.').filter_map(|v| v.parse::<u32>().ok());
    let major = parts.next().unwrap_or(1);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    if major > 1 || minor >= 21 || (minor == 20 && patch >= 5) {
        21
    } else if minor >= 18 {
        17
    } else if minor == 17 {
        16
    } else {
        8
    }
}

pub fn resolve_or_install_java(
    paths: &AppPaths,
    instance: &Instance,
    settings: &LaunchSettings,
    required_major: Option<u32>,
    progress: &mut dyn FnMut(String),
) -> Result<PathBuf, String> {
    let recommended = required_major
        .map(normalize_managed_major)
        .unwrap_or_else(|| recommended_major_for_minecraft(&instance.minecraft_version));
    let compatibility_requirement = required_major.or(Some(recommended));

    let mut candidates = Vec::new();
    if settings.java_mode == "custom" {
        if let Some(path) = settings.java_path.clone() { candidates.push(path); }
    } else {
        if let Some(path) = settings.java_path.clone() { candidates.push(path); }
        if let Some(path) = instance.java_path.clone() { candidates.push(path); }
        candidates.extend(java_executables(paths.runtime.join("java").join(recommended.to_string()).join("bin")));
        candidates.extend(find_java_under(&paths.runtime.join("java").join(recommended.to_string())));
        if let Ok(home) = env::var("JAVA_HOME") {
            candidates.extend(java_executables(Path::new(&home).join("bin")));
        }
        if let Some(path) = find_on_path(if cfg!(windows) { "javaw.exe" } else { "java" }) { candidates.push(path); }
        if let Some(path) = find_on_path(if cfg!(windows) { "java.exe" } else { "java" }) { candidates.push(path); }
        candidates.extend(find_common_java_installations());
    }

    let mut seen = HashSet::new();
    candidates.retain(|path| seen.insert(path.to_string_lossy().to_ascii_lowercase()));
    let detected = candidates.into_iter()
        .filter(|path| path.is_file())
        .filter_map(|path| java_major(&path).map(|major| (path, major)))
        .collect::<Vec<_>>();

    if let Some((path, major)) = detected.iter().find(|(_, major)| java_is_compatible(compatibility_requirement, *major)) {
        progress(crate::locale::formatted("Java {major} найдена: {}", &[format!("{}", path.display())], &[("major", format!("{}", major))]));
        return Ok(path.clone());
    }

    if settings.java_mode == "custom" {
        let detected_text = detected.iter().map(|(_, major)| major.to_string()).collect::<Vec<_>>().join(", ");
        return Err(crate::locale::formatted("Для Minecraft {} нужна Java {}, а выбранная Java несовместима. Обнаружено: {}.", &[format!("{}", instance.minecraft_version), format!("{}", recommended), format!("{}", if detected_text.is_empty() { "версию определить не удалось" } else { detected_text.as_str() })], &[]));
    }

    progress(crate::locale::formatted("Java {recommended} не найдена. Устанавливаем управляемый runtime ImLauncher…", &[], &[("recommended", format!("{}", recommended))]));
    let installed = install_managed_java(paths, recommended, progress)?;
    let actual = java_major(&installed).ok_or_else(|| crate::locale::formatted("Не удалось определить версию установленной Java: {}", &[format!("{}", installed.display())], &[]))?;
    if !java_is_compatible(compatibility_requirement, actual) {
        return Err(crate::locale::formatted("Установлена Java {actual}, но сборке требуется Java {recommended}.", &[], &[("actual", format!("{}", actual)), ("recommended", format!("{}", recommended))]));
    }
    Ok(installed)
}

fn normalize_managed_major(required: u32) -> u32 {
    required.max(8)
}

fn java_is_compatible(required: Option<u32>, actual: u32) -> bool {
    match required {
        None => true,
        Some(required) => actual == normalize_managed_major(required),
    }
}

fn install_managed_java(
    paths: &AppPaths,
    major: u32,
    progress: &mut dyn FnMut(String),
) -> Result<PathBuf, String> {
    if !cfg!(windows) {
        return Err(crate::locale::tr("Автоустановка Java пока реализована для Windows. На этой системе выбери Java вручную.").into());
    }

    let root = paths.runtime.join("java").join(major.to_string());
    if let Some(existing) = find_java_under(&root).into_iter().find(|path| java_major(path) == Some(major)) {
        return Ok(existing);
    }

    let arch = match env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        other => return Err(crate::locale::formatted("Автоустановка Java пока не поддерживает архитектуру {other}.", &[], &[("other", format!("{}", other))])),
    };
    let downloads = paths.cache.join("java");
    fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    let archive = downloads.join(format!("temurin-{major}-{arch}.zip"));
    let urls = [
        format!("https://api.adoptium.net/v3/binary/latest/{major}/ga/windows/{arch}/jre/hotspot/normal/eclipse?project=jdk"),
        format!("https://api.adoptium.net/v3/binary/latest/{major}/ga/windows/{arch}/jdk/hotspot/normal/eclipse?project=jdk"),
    ];
    let client = crate::network::build_client(
        "ImLauncher/0.2.0-beta.1 ",
        Duration::from_secs(20),
        Duration::from_secs(300),
    )?;

    let mut errors = Vec::new();
    let mut downloaded = false;
    for url in &urls {
        for attempt in 1..=4u64 {
            progress(crate::locale::formatted("Java {major}: загрузка runtime, попытка {attempt}/4…", &[], &[("major", format!("{}", major)), ("attempt", format!("{}", attempt))]));
            match download_archive(&client, url, &archive) {
                Ok(()) => { downloaded = true; break; }
                Err(err) => errors.push(crate::locale::formatted("попытка {attempt}: {err}", &[], &[("attempt", format!("{}", attempt)), ("err", format!("{}", err))])),
            }
            thread::sleep(Duration::from_millis(500 * attempt));
        }
        if downloaded { break; }
    }
    if !downloaded {
        return Err(crate::locale::formatted("Не удалось автоматически скачать Java {major}. {}", &[format!("{}", errors.join(" | "))], &[("major", format!("{}", major))]));
    }

    progress(crate::locale::formatted("Java {major}: распаковываем runtime…", &[], &[("major", format!("{}", major))]));
    let temp = paths.runtime.join("java").join(format!(".{major}-installing"));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(&temp).map_err(|e| e.to_string())?;
    extract_zip(&archive, &temp)?;
    let java = find_java_under(&temp).into_iter()
        .find(|path| java_major(path) == Some(major))
        .ok_or_else(|| crate::locale::formatted("В архиве Java {major} не найден java.exe/javaw.exe", &[], &[("major", format!("{}", major))]))?;

    let relative = java.strip_prefix(&temp).map_err(|e| e.to_string())?.to_path_buf();
    let _ = fs::remove_dir_all(&root);
    fs::rename(&temp, &root).map_err(|e| crate::locale::formatted("Не удалось активировать Java {major}: {e}", &[], &[("major", format!("{}", major)), ("e", format!("{}", e))]))?;
    let final_java = root.join(relative);
    progress(crate::locale::formatted("Java {major} установлена и закреплена за совместимыми сборками.", &[], &[("major", format!("{}", major))]));
    Ok(final_java)
}

fn download_archive(_client:&Client,url:&str,destination:&Path)->Result<(),String>{
    let _download=crate::downloads::Scope::new(crate::locale::tr("Загрузка Java"));crate::downloads::check()?;
    let temp=destination.with_extension(format!("{}.zip.part",uuid::Uuid::new_v4()));
    let result=(||->Result<(),String>{
        let mut file=File::create(&temp).map_err(|e|e.to_string())?;
        crate::network::stream::download_limited(url,"ImLauncher",&mut file,2*1024*1024*1024,&mut|_,_|{})?;
        file.sync_all().map_err(|e|e.to_string())?;drop(file);crate::downloads::check()?;
        fs::rename(&temp,destination).map_err(|e|e.to_string())
    })();if result.is_err(){let _=fs::remove_file(&temp);}result
}

fn extract_zip(archive: &Path, destination: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = ZipArchive::new(file).map_err(|e| e.to_string())?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
        let Some(safe) = entry.enclosed_name() else { continue; };
        let output = destination.join(safe);
        if entry.is_dir() {
            fs::create_dir_all(&output).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = output.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
        let mut out = File::create(&output).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn java_executables(bin: PathBuf) -> Vec<PathBuf> {
    if cfg!(windows) { vec![bin.join("javaw.exe"), bin.join("java.exe")] } else { vec![bin.join("java")] }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    env::var_os("PATH").and_then(|paths| env::split_paths(&paths).map(|dir| dir.join(name)).find(|path| path.is_file()))
}

fn find_java_under(root: &Path) -> Vec<PathBuf> {
    if !root.is_dir() { return Vec::new(); }
    let wanted: &[&str] = if cfg!(windows) { &["javaw.exe", "java.exe"] } else { &["java"] };
    WalkDir::new(root).max_depth(8).follow_links(false).into_iter().filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter(|entry| wanted.iter().any(|wanted| entry.file_name().to_string_lossy().eq_ignore_ascii_case(*wanted)))
        .map(|entry| entry.into_path())
        .collect()
}

fn find_common_java_installations() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if cfg!(windows) {
        for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(value) = env::var_os(key) {
                let base = PathBuf::from(value);
                roots.extend([
                    base.join("Java"),
                    base.join("Eclipse Adoptium"),
                    base.join("Microsoft"),
                    base.join("Programs").join("Eclipse Adoptium"),
                ]);
            }
        }
        if let Some(appdata) = env::var_os("APPDATA") {
            let base = PathBuf::from(appdata);
            roots.extend([
                base.join(".minecraft").join("runtime"),
                base.join("PrismLauncher").join("java"),
                base.join("PrismLauncher").join("runtime"),
                base.join("MultiMC").join("java"),
                base.join(".tlauncher"),
            ]);
        }
    } else {
        roots.extend([PathBuf::from("/usr/lib/jvm"), PathBuf::from("/opt/java")]);
    }
    roots.into_iter().flat_map(|root| find_java_under(&root)).collect()
}

pub(crate) fn java_major(path: &Path) -> Option<u32> {
    let console = console_java_path(path);
    let mut command = Command::new(console);
    command.arg("-version");
    hide_console_window(&mut command);
    let output = command.output().ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let first_quote = text.find('"')?;
    let rest = &text[first_quote + 1..];
    let end_quote = rest.find('"')?;
    let version = &rest[..end_quote];
    let first = version.split('.').next()?.parse::<u32>().ok()?;
    if first == 1 { version.split('.').nth(1)?.parse().ok() } else { Some(first) }
}

pub(crate) fn console_java_path(java: &Path) -> PathBuf {
    if cfg!(windows) && java.file_name().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("javaw.exe")) {
        let sibling = java.with_file_name("java.exe");
        if sibling.is_file() { return sibling; }
    }
    java.to_path_buf()
}
