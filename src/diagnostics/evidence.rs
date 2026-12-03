//! Structured, bounded evidence; a warning is context rather than a fatal cause.
use serde::Serialize;
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
#[derive(Debug, Clone, Serialize)]
pub struct Evidence {
    pub file: PathBuf,
    pub line: usize,
    pub excerpt: String,
    pub confidence: String,
    pub kind: String,
}
fn kind(line: &str) -> Option<&'static str> {
    let lower = line.to_ascii_lowercase();
    if super::nonfatal_log_line(&lower) {
        return None;
    }
    if lower.contains("caused by:") || lower.contains("exception in thread") {
        Some(crate::locale::tr("Исключение"))
    } else if lower.contains("exception_access_violation") || lower.contains("problematic frame:") {
        Some(crate::locale::tr("Нативный сбой"))
    } else if lower.contains("failure message:")
        || lower.contains("missing mandatory dependencies")
        || lower.contains("incompatible mods found")
    {
        Some(crate::locale::tr("Загрузчик"))
    } else if lower.contains("outofmemoryerror") || lower.contains("unrecognized vm option") {
        Some("Java")
    } else {
        None
    }
}
pub fn collect(files: &[PathBuf]) -> Vec<Evidence> {
    let mut out = vec![];
    for path in files.iter().take(8) {
        let Ok(data) = (if super::is_crash_file(path) {
            super::read_head(path, 2 * 1024 * 1024)
        } else {
            super::read_tail(path, 2 * 1024 * 1024)
        }) else {
            continue;
        };
        let is_tail = fs::metadata(path)
            .map(|m| m.len() > data.len() as u64)
            .unwrap_or(false)
            && !super::is_crash_file(path);
        for (index, line) in String::from_utf8_lossy(&data).lines().enumerate() {
            if let Some(kind) = kind(line) {
                out.push(Evidence {
                    file: path.clone(),
                    line: if is_tail { 0 } else { index + 1 },
                    excerpt: super::compact(line, 700),
                    confidence: if super::is_crash_file(path) {
                        crate::locale::tr("Подтверждено журналом")
                    } else {
                        crate::locale::tr("Нужна проверка причины")
                    }
                    .into(),
                    kind: kind.into(),
                });
            }
        }
    }
    out.truncate(80);
    out
}
pub fn root(items: &[Evidence]) -> Option<String> {
    let primary = items.first()?.file.clone();
    let relevant = items
        .iter()
        .filter(|e| e.file == primary)
        .collect::<Vec<_>>();
    relevant
        .iter()
        .rev()
        .find(|e| e.excerpt.to_ascii_lowercase().contains("caused by:"))
        .or_else(|| relevant.first())
        .map(|e| e.excerpt.clone())
}
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(home) = dirs::home_dir() {
        let home = home.to_string_lossy();
        out = out
            .replace(home.as_ref(), "<USER>")
            .replace(&home.replace('\\', "/"), "<USER>");
    }
    let tokens=regex::Regex::new(r#"(?i)((?:access[_-]?token|client[_-]?token|authorization|--accessToken|password|secret)\s*[:=]?\s*\"?)[^\s\",;]+"#).unwrap();
    out = tokens.replace_all(&out, "${1}<REDACTED>").into_owned();
    let ips = regex::Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").unwrap();
    out = ips.replace_all(&out, "<IP>").into_owned();
    out
}
fn redact_value(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => *s = redact(s),
        serde_json::Value::Array(a) => {
            for v in a {
                redact_value(v)
            }
        }
        serde_json::Value::Object(o) => {
            for v in o.values_mut() {
                redact_value(v)
            }
        }
        _ => {}
    }
}
pub fn archive(
    paths: &crate::core::paths::AppPaths,
    instance: &crate::core::models::Instance,
    report: &super::DiagnosticReport,
) -> io::Result<PathBuf> {
    let dir = paths.logs.join("diagnostics").join(instance.id.to_string());
    let path = dir.join(format!(
        "{}-{}.json",
        chrono::Utc::now().format("%Y%m%d-%H%M%S"),
        uuid::Uuid::new_v4()
    ));
    let mut data = serde_json::to_value(report).map_err(io::Error::other)?;
    redact_value(&mut data);
    crate::core::files::atomic_write(
        &path,
        &serde_json::to_vec_pretty(&data).map_err(io::Error::other)?,
    )?;
    let mut files = fs::read_dir(&dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect::<Vec<_>>();
    files.sort();
    while files.len() > 30 {
        let old = files.remove(0);
        let _ = fs::remove_file(old);
    }
    Ok(path)
}

#[derive(Debug, Clone, Serialize)]
pub struct Preflight {
    pub severity: String,
    pub file: String,
    pub detail: String,
}
pub fn preflight(instance: &crate::core::models::Instance) -> Vec<Preflight> {
    let mut out = vec![];
    let mut ids = std::collections::BTreeMap::<String, String>::new();
    let mut dependencies = vec![];
    let Ok(entries) = fs::read_dir(instance.game_dir.join("mods")) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "jar") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(file) = fs::File::open(&path) else {
            out.push(Preflight {
                severity: crate::locale::tr("Ошибка").into(),
                file: name,
                detail: crate::locale::tr("Файл недоступен для чтения").into(),
            });
            continue;
        };
        let Ok(mut zip) = zip::ZipArchive::new(file) else {
            out.push(Preflight {
                severity: crate::locale::tr("Ошибка").into(),
                file: name,
                detail: crate::locale::tr("Повреждённый или неподдерживаемый JAR").into(),
            });
            continue;
        };
        let metadata = zip.by_name("fabric.mod.json").ok().and_then(|file| {
            if file.size() > 1024 * 1024 {
                return None;
            }
            let mut text = String::new();
            file.take(1024 * 1024 + 1).read_to_string(&mut text).ok()?;
            serde_json::from_str::<serde_json::Value>(&text).ok()
        });
        if let Some(meta) = metadata {
            if let Some(id) = meta["id"].as_str() {
                if let Some(other) = ids.insert(id.to_owned(), name.clone()) {
                    out.push(Preflight {
                        severity: crate::locale::tr("Ошибка").into(),
                        file: name.clone(),
                        detail: crate::locale::formatted("Дублируется mod ID {id}: {other}", &[], &[("id", format!("{}", id)), ("other", format!("{}", other))]),
                    });
                }
            }
            if let Some(deps) = meta["depends"].as_object() {
                for key in deps.keys() {
                    if !["minecraft", "java", "fabricloader"].contains(&key.as_str()) {
                        dependencies.push((name.clone(), key.clone()));
                    }
                }
            }
            if !matches!(
                instance.loader,
                crate::core::models::LoaderKind::Fabric | crate::core::models::LoaderKind::Quilt
            ) {
                out.push(Preflight{severity:crate::locale::tr("Проверить").into(),file:name.clone(),detail:crate::locale::tr("Есть Fabric metadata. Проверь, поддерживает ли мод этот загрузчик; возможен мост совместимости.").into()});
            }
        } else {
            for metadata in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
                if let Ok(file) = zip.by_name(metadata) {
                    if file.size() > 1024 * 1024 {
                        continue;
                    }
                    let mut text = String::new();
                    let _ = file.take(1024 * 1024 + 1).read_to_string(&mut text);
                    if let Ok(meta) = toml::from_str::<toml::Value>(&text) {
                        if let Some(mods) = meta.get("mods").and_then(|v| v.as_array()) {
                            for m in mods {
                                if let Some(id) = m.get("modId").and_then(|v| v.as_str()) {
                                    if let Some(other) = ids.insert(id.to_owned(), name.clone()) {
                                        if other != name {
                                            out.push(Preflight {
                                                severity: crate::locale::tr("Ошибка").into(),
                                                file: name.clone(),
                                                detail: crate::locale::formatted("Дублируется mod ID {id}: {other}", &[], &[("id", format!("{}", id)), ("other", format!("{}", other))]),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
    }
    // Nested JARs can supply dependencies. An absent top-level ID is a hint,
    // never sufficient reason to disable a file or block launch.
    for (file, id) in dependencies {
        if !ids.contains_key(&id) {
            out.push(Preflight{severity:crate::locale::tr("Проверить").into(),file,detail:crate::locale::formatted("Зависимость {id} не найдена среди основных JAR. Она может быть встроена внутрь другого мода.", &[], &[("id", format!("{}", id))])});
        }
    }
    out.truncate(100);
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warns_and_gl_info_are_not_fatal_evidence() {
        assert!(kind("[main/WARN] ClassNotFoundException: optional.Class").is_none());
        assert!(kind("[Render thread/INFO] OpenGL 4.5 detected").is_none());
        assert_eq!(
            kind("Caused by: java.lang.NoSuchMethodError: api.x"),
            Some("Исключение")
        );
    }
    #[test]
    fn nested_exception_has_priority() {
        let e = |s: &str| Evidence {
            file: "crash.txt".into(),
            line: 1,
            excerpt: s.into(),
            confidence: String::new(),
            kind: String::new(),
        };
        assert!(
            root(&[
                e("Exception in thread main"),
                e("Caused by: java.lang.NoSuchMethodError: api.x")
            ])
            .unwrap()
            .contains("NoSuchMethodError")
        );
    }
    #[test]
    fn export_redacts_credentials_and_addresses() {
        let s = redact("access_token=abc123 --accessToken secret-value 198.51.100.42");
        assert!(!s.contains("abc123"));
        assert!(!s.contains("secret-value"));
        assert!(!s.contains("198.51.100.42"));
    }
}
