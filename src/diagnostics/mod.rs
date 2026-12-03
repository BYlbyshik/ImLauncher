pub mod evidence;
pub mod repairs;
pub mod isolation;
use std::{
    collections::BTreeSet,
    fs,
    io::{self,Read,Seek,SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

use regex::Regex;

use crate::core::{models::Instance, paths::AppPaths};

#[derive(Debug, Clone,serde::Serialize)]
pub struct DiagnosticReport {
    pub title: String,
    pub detail: String,
    pub action: String,
    pub source: Option<PathBuf>,
    pub suspects: Vec<SuspectMod>,
    pub root_exception: Option<String>,
    pub evidence: Vec<evidence::Evidence>,
    pub preflight: Vec<evidence::Preflight>,
}

#[derive(Debug, Clone,serde::Serialize)]
pub struct SuspectMod { pub file_name: String, pub name: String, pub evidence: String }

pub fn probe(instance_json:&Path,game_dir:&Path,output:&Path)->Result<(),Box<dyn std::error::Error>>{
    let mut instance:Instance=serde_json::from_slice(&fs::read(instance_json)?)?;
    instance.game_dir=game_dir.to_path_buf();
    let paths=AppPaths{root:output.into(),instances:output.join("instances"),cache:output.join("cache"),objects:output.join("objects"),logs:output.join("logs"),servers:output.join("servers"),runtime:output.join("runtime"),cosmetics:output.join("cosmetics")};paths.ensure()?;
    let report=diagnose_instance(&paths,&instance)?;
    fs::write(output.join("diagnosis.json"),serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}

#[derive(Debug, Clone)]
struct Finding {
    severity: u8,
    title: &'static str,
    evidence: String,
    action: &'static str,
}

pub fn diagnose_instance(paths: &AppPaths, instance: &Instance) -> io::Result<DiagnosticReport> {
    diagnose_instance_since(paths, instance, None)
}

pub fn diagnose_instance_since(paths: &AppPaths, instance: &Instance, since: Option<SystemTime>) -> io::Result<DiagnosticReport> {
    let mut files = diagnostic_files(paths, instance)?;
    let launch_record=paths.logs.join("launch-last.txt");
    let session_start=since.or_else(||file_mentions_instance(&launch_record,instance).then(||modified(&launch_record)).flatten());
    if let Some(since) = session_start { files.retain(|p| modified(p).is_some_and(|t|t>=since)); }
    // A manual check must not mix last week's crash report into today's session.
    let newest_log=files.iter().filter(|p|!is_crash_file(p)).filter_map(|p|modified(p)).max();
    let primary=files.iter().find(|p|is_crash_file(p)&&(session_start.is_some()||newest_log.is_none_or(|time|modified(p).is_some_and(|t|t+std::time::Duration::from_secs(5)>=time)))).cloned();
    files.retain(|p|!is_crash_file(p)||primary.as_ref()==Some(p));
    if let Some(path)=primary.as_ref(){files.retain(|p|p!=path);files.insert(0,path.clone());}
    if files.is_empty() {
        return Ok(DiagnosticReport {
            title: crate::locale::tr("Логи пока не найдены").into(),
            detail: crate::locale::tr("В сборке нет latest.log, debug.log, crash-report, hs_err_pid или launcher/runtime-логов ImLauncher. Запусти сборку хотя бы один раз и повтори проверку.").into(),
            action: crate::locale::tr("После неудачного запуска снова открой Crash Doctor.").into(),
            source: None,
            suspects: vec![],
            root_exception: None,
            evidence: vec![],
            preflight: evidence::preflight(instance),
        });
    }

    let mut combined = String::new();
    let mut readable = 0usize;
    let mut newest_source = None;
    let mut crash_text=None;
    for path in files.iter().take(8) {
        // The exception is at the start of a crash report, before a potentially
        // enormous native-module/mod inventory. Ordinary logs need their tail.
        let bytes=if is_crash_file(path){read_head(path,2*1024*1024)}else{read_tail(path,2*1024*1024)};
        let Ok(bytes)=bytes else{continue};
        readable += 1;
        if newest_source.is_none() { newest_source = Some(path.clone()); }
        combined.push_str("\n\n===== ");
        combined.push_str(&path.to_string_lossy());
        combined.push_str(" =====\n");
        // Huge debug logs can otherwise turn diagnosis into a memory benchmark.
        let start = bytes.len().saturating_sub(6 * 1024 * 1024);
        let text = String::from_utf8_lossy(&bytes[start..]);
        if primary.as_ref()==Some(path){crash_text=Some(text.to_string());}
        combined.push_str(&text);
    }

    // A fresh crash report is authoritative. Startup WARNs and shader parser
    // messages from a secondary log are context, not proven crash causes.
    let causal=crash_text.as_deref().unwrap_or(&combined);
    let lower = causal.to_ascii_lowercase();
    let suspects = extract_suspects(causal);
    let exception_chain = extract_exception_chain(causal);
    let loader_solution = extract_loader_solution(causal);
    let mut findings = Vec::new();

    if let Some(line)=causal.lines().find(|line|{let l=line.to_ascii_lowercase();l.contains("transformation rule")&&l.contains("customskinloader:")&&l.contains("did not modify any bytecode")}){
        findings.push(Finding{severity:5,title:crate::locale::tr("Сбой патча CustomSkinLoader"),evidence:compact(line,600),action:crate::locale::tr("Служебный CustomSkinLoader 15.1 не смог изменить SkinManager. Для Forge/NeoForge 1.21.1 обнови ImLauncher: он установит официальный модуль 14.28 и сохранит прежние служебные файлы в резервной копии. Если мод установлен вручную, отключи его через список модов и поставь совместимую версию. Параметр ignorePatchFailure лишь скрывает ошибку патча; его добавлять не нужно. Эта ошибка сама по себе не указывает на драйвер, Iris или другие перечисленные моды.")});
    }

    if lower.contains("resolutionexception") && (lower.contains("export package") || lower.contains("contains package")) {
        let skin=lower.contains("customskinloader")&&lower.contains("minecraft");
        findings.push(Finding {
            severity:5,
            title:if skin{crate::locale::tr("Конфликт CustomSkinLoader с Minecraft")}else{crate::locale::tr("Конфликт модулей Java: повторяющиеся классы")},
            evidence:first_matching_line(causal,&["resolutionexception"]).map(|v|compact(&v,600)).unwrap_or_default(),
            action:if skin{crate::locale::tr("Обнови ImLauncher: для Forge 1.17.1–1.20.4 нужен отдельный CustomSkinLoader ForgeV2, а не универсальный bootstrap 15.1. Служебный модуль мигрирует с резервной копией. Пользовательский несовместимый CustomSkinLoader отключи переключателем. Reflect после «to module» — получатель конфликтующих экспортов, не доказанный виновник; остальные моды трогать не нужно.")}else{crate::locale::tr("Два модуля предоставляют одинаковый пакет классов. Проверь именно модули перед «export package», их дубли и соответствие загрузчику. Модуль после «to module» сам по себе не является причиной конфликта.")},
        });
    }

    if lower.contains("could not create the java virtual machine") || lower.contains("unrecognized vm option")
        || lower.contains("invalid maximum heap size") || lower.contains("initial heap size set to a larger value")
    {
        findings.push(Finding {
            severity: 5,
            title: crate::locale::tr("Ошибка запуска JVM"),
            evidence: first_matching_line(causal, &["could not create the java virtual machine", "unrecognized vm option", "invalid maximum heap size", "initial heap size"])
                .map(|v| compact(&v, 420)).unwrap_or_else(|| crate::locale::tr("Java завершилась ещё до старта Minecraft из-за параметров JVM/памяти.").into()),
            action: crate::locale::tr("Верни JVM-профиль на «Сбалансировано», проверь размер RAM и режим Java «Автоматически». ImLauncher не должен передавать несовместимые флаги между поколениями Java."),
        });
    }

    if lower.contains("outofmemoryerror") || lower.contains("java heap space") || lower.contains("gc overhead limit exceeded") {
        findings.push(Finding {
            severity: 5,
            title: crate::locale::tr("Недостаточно памяти JVM"),
            evidence: crate::locale::tr("Найден OutOfMemoryError / Java heap space / GC overhead limit.").into(),
            action: crate::locale::tr("Увеличь максимум RAM для сборки или снизь нагрузку модами/ресурспаками. Не выделяй Minecraft всю оперативную память компьютера."),
        });
    }

    if lower.contains("unsupportedclassversionerror") || lower.contains("class file version") || lower.contains("only recognizes class file versions") {
        let required = class_file_java_hint(causal).unwrap_or_else(|| crate::locale::tr("другая major-версия Java").into());
        findings.push(Finding {
            severity: 5,
            title: crate::locale::tr("Несовместимая Java"),
            evidence: crate::locale::formatted("Класс собран под {required}; текущий runtime не подходит.", &[], &[("required", format!("{}", required))]),
            action: crate::locale::tr("Переключи Java в режим Авто. ImLauncher подберёт и при необходимости установит отдельный runtime для этой версии Minecraft."),
        });
    }

    if lower.contains("incompatible mods found") || lower.contains("mod resolution encountered") || lower.contains("requires version")
        || lower.contains("missing mandatory dependencies") || lower.contains("missing or unsupported mandatory dependencies")
    {
        let dependency = first_matching_line(causal, &["requires version", "missing mandatory", "incompatible mods", "mod resolution"])
            .unwrap_or_else(|| crate::locale::tr("Loader сообщил о несовместимых или отсутствующих зависимостях.").into());
        findings.push(Finding {
            severity: 5,
            title: crate::locale::tr("Проблема зависимостей модов"),
            evidence: compact(&dependency, 420),
            action: crate::locale::tr("Проверь версии указанных модов и обязательных библиотек под текущие Minecraft и loader. Не обновляй всю сборку разом — обновляй конкретный конфликтующий мод."),
        });
    }

    if lower.contains("duplicatemodsfoundexception") || lower.contains("duplicate mods") || lower.contains("duplicate mod") {
        findings.push(Finding {
            severity: 4,
            title: crate::locale::tr("Дубликаты модов"),
            evidence: first_matching_line(causal, &["duplicate"]).map(|v| compact(&v, 420)).unwrap_or_else(|| crate::locale::tr("Loader обнаружил повторяющийся mod id или две версии одного мода.").into()),
            action: crate::locale::tr("Оставь одну совместимую версию каждого mod id. Отключи лишний файл переключателем мода; его можно включить обратно."),
        });
    }

    if lower.contains("mixin apply failed") || lower.contains("mixintransformererror") || lower.contains("invalidmixinexception")
        || lower.contains("mixin apply error") || (lower.contains("mixin") && lower.contains("injection error"))
    {
        let line = first_matching_line(causal, &["mixin apply failed", "invalidmixinexception", "mixintransformererror", "injection error"])
            .unwrap_or_else(|| crate::locale::tr("Ошибка применения Mixin.").into());
        findings.push(Finding {
            severity: 4,
            title: crate::locale::tr("Mixin-конфликт"),
            evidence: compact(&line, 420),
            action: crate::locale::tr("Проверь мод из строки Mixin и его зависимости. Часто виновата несовместимая версия аддона, loader или API-библиотеки."),
        });
    }

    if let Some(line)=causal.lines().find(|line|class_failure(line)) {
        findings.push(Finding {
            severity: 4,
            title: crate::locale::tr("Отсутствующий класс или несовместимый API"),
            evidence: compact(&line, 420),
            action: crate::locale::tr("Проверь обязательные зависимости и соответствие версии мода версии Minecraft/loader. Для NoSuchMethod/NoSuchField обычно нужно согласовать версии двух связанных модов."),
        });
    }

    if lower.contains("zip end header not found") || lower.contains("invalid or corrupt jarfile") || lower.contains("zipexception")
        || lower.contains("error in opening zip file")
    {
        findings.push(Finding {
            severity: 4,
            title: crate::locale::tr("Повреждён JAR/ZIP"),
            evidence: first_matching_line(causal, &["zip end header", "corrupt jar", "zipexception", "opening zip"])
                .map(|v| compact(&v, 420)).unwrap_or_else(|| crate::locale::tr("Один из архивов не читается как корректный ZIP/JAR.").into()),
            action: crate::locale::tr("Переустанови указанный мод/ресурспак/библиотеку. Для файлов из каталога ImLauncher повторно проверит контрольную сумму."),
        });
    }

    if let Some(line)=causal.lines().find(|line|native_failure(line)) {
        findings.push(Finding {
            severity: 5,
            title: crate::locale::tr("Нативный или графический сбой"),
            evidence: compact(line,420),
            action: crate::locale::tr("Проверь драйвер GPU, Java и графические моды/шейдеры. Для теста временно отключи Iris/Oculus/Sodium/Embeddium и шейдерпак."),
        });
    }

    if lower.contains("error sending request for url") || lower.contains("connection timed out") || lower.contains("connection reset")
        || lower.contains("failed to connect") || lower.contains("dns") && lower.contains("failed")
        || lower.contains("unknownhostexception") || lower.contains("pkix path building failed")
        || lower.contains("unable to find valid certification path") || lower.contains("http 429")
    {
        findings.push(Finding {
            severity: 3,
            title: crate::locale::tr("Сетевая ошибка runtime/loader"),
            evidence: first_matching_line(causal, &["error sending request", "timed out", "connection reset", "failed to connect", "dns", "unknownhost", "pkix", "certification path", "http 429"])
                .map(|v| compact(&v, 420)).unwrap_or_else(|| crate::locale::tr("Один из runtime-запросов завершился сетевой ошибкой.").into()),
            action: crate::locale::tr("Запусти «Диагностика сети» в Crash Doctor: она отдельно проверит DNS, TCP/443 и HTTPS. ImLauncher использует проверку сертификатов и совместимый режим HTTP/1.1. Если HTTPS сбрасывается, проверь zapret/VPN/прокси/фаервол и при необходимости настрой списки через Настройки → Сеть / zapret."),
        });
    }

    if lower.contains("modloadingexception") || lower.contains("loadingfailedexception")
        || lower.contains("failed to load mods") || lower.contains("error loading mods")
    {
        findings.push(Finding {
            severity: 4,
            title: crate::locale::tr("Сбой загрузки модов"),
            evidence: first_matching_line(causal, &["modloadingexception", "loadingfailedexception", "failed to load mods", "error loading mods", "failure message"])
                .map(|v| compact(&v, 420)).unwrap_or_else(|| crate::locale::tr("Loader остановился во время инициализации модов.").into()),
            action: crate::locale::tr("Смотри первую причину ниже в цепочке исключений и список подозреваемых JAR. Обычно нужно согласовать конкретный мод, его API/библиотеку и версию loader."),
        });
    }

    if lower.contains("access is denied") || lower.contains("permission denied") || lower.contains("used by another process") {
        findings.push(Finding {
            severity: 3,
            title: crate::locale::tr("Файл заблокирован или нет прав"),
            evidence: first_matching_line(causal, &["access is denied", "permission denied", "used by another process"])
                .map(|v| compact(&v, 420)).unwrap_or_else(|| crate::locale::tr("Windows не дал изменить один из файлов.").into()),
            action: crate::locale::tr("Закрой другой Minecraft/архиватор/антивирусную проверку этого файла и повтори запуск. Не запускай две операции над одной сборкой одновременно."),
        });
    }

    if findings.is_empty() {
        findings.push(Finding {
            severity: 2,
            title: crate::locale::tr("Неизвестная Java/модовая ошибка"),
            evidence: exception_chain.first().cloned().unwrap_or_else(|| crate::locale::tr("Явный шаблон ошибки не найден, но лог успешно прочитан.").into()),
            action: crate::locale::tr("Открой исходный лог и пришли его для добавления нового правила Crash Doctor. Автоматически ничего удалять не нужно."),
        });
    }

    findings.sort_by(|a, b| b.severity.cmp(&a.severity));
    findings.dedup_by(|a, b| a.title == b.title);

    let severity = findings.first().map(|v| v.severity).unwrap_or(1);
    let severity_label = match severity {
        5 => crate::locale::tr("критический"),
        4 => crate::locale::tr("высокий"),
        3 => crate::locale::tr("средний"),
        _ => crate::locale::tr("неопределённый"),
    };
    let title = if findings.len() == 1 {
        crate::locale::formatted("{} · приоритет {}", &[format!("{}", findings[0].title), format!("{}", severity_label)], &[])
    } else {
        crate::locale::formatted("Найдено {} вероятных проблем · приоритет {}", &[format!("{}", findings.len()), format!("{}", severity_label)], &[])
    };

    let mut detail = crate::locale::formatted("Сборка: Minecraft {} · {}. Проанализировано файлов: {}.\n\n", &[format!("{}", instance.minecraft_version), format!("{}", instance.loader.label()), format!("{}", readable)], &[]);
    for (index, finding) in findings.iter().take(5).enumerate() {
        detail.push_str(&format!("{}. {}\n{}\n\n", index + 1, finding.title, finding.evidence));
    }
    if let Some(solution) = loader_solution {
        detail.push_str(crate::locale::tr("Подсказка самого loader:\n"));
        detail.push_str(&solution);
        detail.push_str("\n\n");
    }
    if !suspects.is_empty() {
        detail.push_str(crate::locale::tr("Подозреваемые моды/файлы: "));
        detail.push_str(&suspects.iter().take(10).cloned().collect::<Vec<_>>().join(", "));
        detail.push_str("\n\n");
    }
    if !exception_chain.is_empty() {
        detail.push_str(crate::locale::tr("Цепочка исключений:\n"));
        for line in exception_chain.iter().take(6) {
            detail.push_str("• ");
            detail.push_str(&compact(line, 360));
            detail.push('\n');
        }
    }

    if crash_text.is_some(){detail.push_str(crate::locale::tr("\nОсновная причина определена по свежему crash-report. Предупреждения и обычный список загруженных модов не считаются доказательством сбоя.\n"));}

    let mut actions = BTreeSet::new();
    for finding in findings.iter().take(4) { actions.insert(finding.action); }
    let action = actions.into_iter().enumerate()
        .map(|(i, item)| format!("{}. {item}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");

    let suspects = find_actionable_mods(instance, causal);
    let evidence=evidence::collect(&files);
    let root_exception=evidence::root(&evidence);
    if let Some(root)=&root_exception {detail.push_str(&crate::locale::formatted("\nВложенная причина из основного журнала:\n{root}\nЭто место сбоя; связь с конкретным модом требует отдельного подтверждения.\n", &[], &[("root", format!("{}", root))]));}
    if !evidence.is_empty(){detail.push_str(crate::locale::tr("\nДоказательства:\n"));for item in evidence.iter().take(10){detail.push_str(&format!("{} · {}{}\n{}\n\n",item.confidence,item.file.file_name().unwrap_or_default().to_string_lossy(),if item.line>0{format!(":{}",item.line)}else{" · фрагмент конца файла".into()},item.excerpt));}}
    let preflight=evidence::preflight(instance);
    let report=DiagnosticReport { title, detail, action, source: newest_source, suspects,root_exception,evidence,preflight };
    let _=evidence::archive(paths,instance,&report);
    Ok(report)
}

pub fn diagnostic_files(paths: &AppPaths, instance: &Instance) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in [instance.game_dir.join("logs").join("latest.log"), instance.game_dir.join("logs").join("debug.log")] {
        if path.is_file() { files.push(path); }
    }
    collect_files(&instance.game_dir.join("crash-reports"), &mut files, |path| {
        path.extension().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("txt"))
    })?;
    collect_files(&instance.game_dir, &mut files, |path| {
        path.file_name().and_then(|v| v.to_str()).is_some_and(|name| name.starts_with("hs_err_pid") && name.ends_with(".log"))
    })?;

    for path in [
        paths.logs.join(format!("game-{}.log", instance.id)),
        paths.logs.join(format!("loader-installer-{}.log", instance.id)),
    ] {
        if path.is_file() { files.push(path); }
    }
    for path in [paths.logs.join("launch-error-last.txt"), paths.logs.join("launch-last.txt")] {
        if path.is_file() && file_mentions_instance(&path, instance) { files.push(path); }
    }
    files.sort_by_key(|path| fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH));
    files.reverse();
    files.dedup();
    Ok(files)
}

fn file_mentions_instance(path: &Path, instance: &Instance) -> bool {
    let Ok(bytes) = fs::read(path) else { return false; };
    let text = String::from_utf8_lossy(&bytes);
    text.contains(&format!("instance: {}", instance.name))
        || text.contains(&instance.id.to_string())
}

fn extract_loader_solution(text: &str) -> Option<String> {
    let lines = text.lines().collect::<Vec<_>>();
    for (index, line) in lines.iter().enumerate() {
        let lower = line.to_ascii_lowercase();
        let starts_solution = lower.contains("a potential solution has been determined")
            || lower.contains("a potential solution has been found")
            || lower.trim().starts_with("potential solution:");
        if !starts_solution { continue; }
        let mut out = Vec::new();
        for next in lines.iter().skip(index + 1).take(18) {
            let trimmed = next.trim();
            let next_lower = trimmed.to_ascii_lowercase();
            if next_lower.starts_with("more details") || next_lower.starts_with("caused by:") { break; }
            if trimmed.is_empty() {
                if !out.is_empty() { break; }
                continue;
            }
            out.push(compact(trimmed, 300));
            if out.len() >= 8 { break; }
        }
        if !out.is_empty() { return Some(out.join("\n")); }
    }
    None
}

fn extract_suspects(text: &str) -> Vec<String> {
    let jar_re = Regex::new(r"(?i)([A-Za-z0-9_+.,()' -]{2,160}\.jar)").expect("jar regex");
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("found mod file") || lower.contains("considering mod file") { continue; }
        if !((!nonfatal_log_line(&lower)&&lower.contains("suspect")) || lower.contains("mod file:") || lower.contains("failure message:")
            || (lower.contains("mixin")&&!nonfatal_log_line(&lower)&&(lower.contains("failed")||lower.contains("error"))) || lower.trim_start().starts_with("caused by:") || lower.contains("failed to load mod")) {
            continue;
        }
        for cap in jar_re.captures_iter(line) {
            if let Some(value) = cap.get(1) { out.insert(value.as_str().trim().to_string()); }
        }
        if lower.contains("suspected mods") {
            if let Some((_, rest)) = line.split_once(':') {
                let cleaned = rest.trim().trim_matches(|c| c == '[' || c == ']');
                if !cleaned.is_empty() { out.insert(compact(cleaned, 180)); }
            }
        }
    }
    out.into_iter().take(16).collect()
}

fn extract_exception_chain(text: &str) -> Vec<String> {
    let exception=Regex::new(r"(?:[A-Za-z_$][A-Za-z0-9_$]*\.)+[A-Za-z0-9_$]*(?:Exception|Error)(?::|\s*$)").expect("exception regex");
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !nonfatal_log_line(&lower)&&(lower.starts_with("caused by:")||exception.is_match(trimmed))
        {
            if !trimmed.is_empty() && !out.iter().any(|v: &String| v == trimmed) {
                out.push(trimmed.to_string());
            }
        }
        if out.len() >= 10 { break; }
    }
    out
}

fn nonfatal_log_line(lower:&str)->bool{
    ["/warn]","/info]","/debug]","/trace]","[warn]","[info]","[debug]","[trace]"].iter().any(|s|lower.contains(s))
}
fn class_failure(line:&str)->bool{
    let lower=line.to_ascii_lowercase();!nonfatal_log_line(&lower)&&["noclassdeffounderror","classnotfoundexception","nosuchmethoderror","nosuchfielderror"].iter().any(|s|lower.contains(s))
}
fn native_failure(line:&str)->bool{
    let lower=line.to_ascii_lowercase();
    lower.contains("exception_access_violation")||lower.contains("problematic frame:")||lower.contains("pixel format not accelerated")||lower.contains("glfw error")||(lower.contains("opengl")&&["error","failed","failure"].iter().any(|s|lower.contains(s))&&!lower.contains("no error")&&!lower.contains("0 errors"))
}
fn is_crash_file(path:&Path)->bool{
    path.parent().is_some_and(|p|p.ends_with("crash-reports"))||path.file_name().is_some_and(|s|s.to_string_lossy().starts_with("hs_err_pid"))
}
fn modified(path:&Path)->Option<SystemTime>{fs::metadata(path).and_then(|m|m.modified()).ok()}

fn class_file_java_hint(text: &str) -> Option<String> {
    let re = Regex::new(r"(?i)class file version\s+(\d+)").ok()?;
    let cap = re.captures(text)?;
    let value = cap.get(1)?.as_str().parse::<u32>().ok()?;
    let java = match value {
        52 => 8,
        53 => 9,
        54 => 10,
        55 => 11,
        56 => 12,
        57 => 13,
        58 => 14,
        59 => 15,
        60 => 16,
        61 => 17,
        62 => 18,
        63 => 19,
        64 => 20,
        65 => 21,
        66 => 22,
        67 => 23,
        _ => return Some(format!("class file version {value}")),
    };
    Some(format!("Java {java} (class file {value})"))
}

fn first_matching_line(text: &str, needles: &[&str]) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        needles.iter().any(|needle| lower.contains(needle)).then(|| line.trim().to_string())
    })
}

fn compact(text: &str, max_chars: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let short = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() { format!("{short}…") } else { short }
}

fn collect_files<F>(root: &Path, out: &mut Vec<PathBuf>, predicate: F) -> io::Result<()>
where
    F: Fn(&Path) -> bool,
{
    if !root.is_dir() { return Ok(()); }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() && predicate(&path) { out.push(path); }
    }
    Ok(())
}


fn read_tail(path: &Path, maximum: u64) -> io::Result<Vec<u8>> {
    let mut file=fs::File::open(path)?;let len=file.metadata()?.len();file.seek(SeekFrom::Start(len.saturating_sub(maximum)))?;
    let mut bytes=Vec::new();file.take(maximum).read_to_end(&mut bytes)?;Ok(bytes)
}
fn read_head(path:&Path,maximum:u64)->io::Result<Vec<u8>>{let file=fs::File::open(path)?;let mut bytes=Vec::new();file.take(maximum).read_to_end(&mut bytes)?;Ok(bytes)}

pub fn has_fresh_crash(instance: &Instance, since: SystemTime) -> bool {
    [instance.game_dir.join("crash-reports"), instance.game_dir.clone()].iter().any(|dir| {
        fs::read_dir(dir).ok().into_iter().flatten().flatten().any(|entry| {
            let name=entry.file_name().to_string_lossy().to_ascii_lowercase();
            let crash=(dir.ends_with("crash-reports")&&name.ends_with(".txt"))||(name.starts_with("hs_err_pid")&&name.ends_with(".log"));
            crash&&entry.metadata().and_then(|m|m.modified()).is_ok_and(|time|time>=since)
        })
    })
}

pub fn find_actionable_mods(instance: &Instance, text: &str) -> Vec<SuspectMod> {
    let mods = if !instance.mods.is_empty() {instance.mods.clone()} else {
        fs::read_dir(instance.game_dir.join("mods")).ok().into_iter().flatten().flatten().filter_map(|e|{
            let path=e.path();let name=e.file_name().to_string_lossy().to_string();
            if !name.to_ascii_lowercase().ends_with(".jar") || name.to_ascii_lowercase().starts_with(crate::cosmetics::INTERNAL_RUNTIME_MOD_PREFIX){return None;}
            Some(crate::content::scanner::inspect_mod_jar(&path).unwrap_or_else(|_|crate::core::models::InstalledMod{file_name:name.clone(),display_name:name,mod_id:None,display_version:None,project_id:None,version_id:None,sha512:None,environment:crate::core::models::ModEnvironment::Unknown}))
        }).collect()
    };
    let mut rows=Vec::new();
    for item in mods {
        let name=item.file_name.to_ascii_lowercase();
        let id=item.mod_id.as_deref().unwrap_or("").to_ascii_lowercase();
        let id_pattern=if id.is_empty(){None}else{Regex::new(&format!(r"\b{}\b",regex::escape(&id))).ok()};
        let evidence=text.lines().find(|line| {
            let lower=line.to_ascii_lowercase();
            if lower.contains("found mod file") || lower.contains("considering mod file") {return false;}
            let skin_split=lower.contains("resolutionexception")&&lower.contains("minecraft")&&lower.contains("customskinloader")&&(lower.contains("export package")||lower.contains("contains package"));
            if skin_split{return id=="customskinloader"||name.contains("customskinloader");}
            let skin_patch=lower.contains("transformation rule")&&lower.contains("customskinloader:")&&lower.contains("did not modify any bytecode");
            if skin_patch{return id=="customskinloader"||name.contains("customskinloader");}
            if nonfatal_log_line(&lower){return false;}
            let direct=lower.contains("mod file:")||lower.contains("suspected mods:")||lower.contains("provided by")||lower.contains("from mod ")||lower.contains("duplicate mod") || lower.contains("failure message:") || (lower.contains("requires version") && lower.contains("mod "));
            let failed_mixin=lower.contains("mixin")&&(lower.contains("failed")||lower.contains("error")||lower.contains("exception"));
            (direct||failed_mixin) && (lower.contains(&name)||id_pattern.as_ref().is_some_and(|p|p.is_match(&lower)))
        });
        if let Some(line)=evidence {rows.push(SuspectMod{file_name:item.file_name,name:item.display_name,evidence:compact(line,240)});}
    }
    rows.truncate(12);rows
}
