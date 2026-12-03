use crate::{
    MainWindow,
    core::{config::load_instances, models::Instance, paths::AppPaths},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use slint::ComponentHandle;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
#[derive(Serialize, Deserialize)]
struct ModFile {
    name: String,
    hash: String,
}
#[derive(Serialize, Deserialize)]
struct Repair {
    instance: uuid::Uuid,
    files: Vec<ModFile>,
}
fn fingerprint(path: &Path) -> io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut sha = Sha256::new();
    io::copy(&mut f, &mut sha)?;
    Ok(hex::encode(sha.finalize()))
}
fn folder(paths: &AppPaths, instance: &Instance) -> PathBuf {
    paths
        .root
        .join("repair-history")
        .join(instance.id.to_string())
}
pub fn disable(paths: &AppPaths, instance: &Instance, names: &[String]) -> io::Result<()> {
    let dir = instance.game_dir.join("mods");
    let mut files = vec![];
    for name in names {
        if name.contains(['/', '\\', ':']) || !name.to_ascii_lowercase().ends_with(".jar") {
            return Err(io::Error::other(crate::locale::tr("Некорректный путь мода")));
        }
        files.push(ModFile {
            name: name.clone(),
            hash: fingerprint(&dir.join(name))?,
        });
    }
    let file = folder(paths, instance).join(format!(
        "{}-{}.json",
        chrono::Utc::now().format("%Y%m%d-%H%M%S"),
        uuid::Uuid::new_v4()
    ));
    crate::core::files::atomic_write(
        &file,
        &serde_json::to_vec(&Repair {
            instance: instance.id,
            files,
        })
        .map_err(io::Error::other)?,
    )?;
    if let Err(e) = crate::content::toggle::set_enabled(&dir, names, false) {
        let _ = fs::remove_file(file);
        return Err(e);
    }
    Ok(())
}
pub fn restore(paths: &AppPaths, instance: &Instance) -> io::Result<usize> {
    let mut history = fs::read_dir(folder(paths, instance))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect::<Vec<_>>();
    history.sort();
    let file = history
        .last()
        .ok_or_else(|| io::Error::other(crate::locale::tr("Нет действий для отката")))?;
    let repair: Repair = serde_json::from_slice(&fs::read(file)?).map_err(io::Error::other)?;
    if repair.instance != instance.id {
        return Err(io::Error::other(crate::locale::tr("Журнал относится к другой сборке")));
    }
    let dir = instance.game_dir.join("mods");
    let mut names = vec![];
    for item in &repair.files {
        if item.name.contains(['/', '\\', ':']) || !item.name.to_ascii_lowercase().ends_with(".jar")
        {
            return Err(io::Error::other(crate::locale::tr("Повреждён журнал восстановления")));
        }
        let disabled = format!("{}.disabled", item.name);
        let source = dir.join(&disabled);
        if source.exists() {
            if fingerprint(&source)? != item.hash {
                return Err(io::Error::other(crate::locale::formatted("{} изменён после диагностики. Автооткат отменён.", &[format!("{}", item.name)], &[])));
            }
            names.push(disabled);
        } else if !dir.join(&item.name).is_file()
            || fingerprint(&dir.join(&item.name))? != item.hash
        {
            return Err(io::Error::other(crate::locale::formatted("{} отсутствует или изменён. Автооткат отменён.", &[format!("{}", item.name)], &[])));
        }
    }
    crate::content::toggle::set_enabled(&dir, &names, true)?;
    fs::rename(file, file.with_extension("restored"))?;
    Ok(names.len())
}
pub fn register(ui: &MainWindow, paths: AppPaths, running: Arc<AtomicBool>) {
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_inspect_installation(move||{let Some(ui)=weak.upgrade()else{return};let id=ui.get_active_instance_id().to_string();let Some(i)=load_instances(&p).ok().and_then(|a|a.into_iter().find(|i|i.id.to_string()==id))else{return};ui.set_status_text(crate::locale::tr("Проверяем метаданные установленных JAR…").into());let weak=ui.as_weak();let p=p.clone();std::thread::spawn(move||{let findings=super::evidence::preflight(&i);let report=super::DiagnosticReport{title:crate::locale::tr("Проверка установленных файлов").into(),detail:if findings.is_empty(){crate::locale::tr("Явных повреждений и дубликатов в проверенных метаданных не обнаружено. Это не гарантирует совместимость всех модов.").into()}else{findings.iter().map(|f|format!("{} · {}\n{}",f.severity,f.file,f.detail)).collect::<Vec<_>>().join("\n\n")},action:crate::locale::tr("Подсказки о зависимостях могут относиться к вложенным JAR. Не отключай мод только из-за такой подсказки. После вылета выполни отдельный анализ логов.").into(),source:None,suspects:vec![],root_exception:None,evidence:vec![],preflight:findings};let _=super::evidence::archive(&p,&i,&report);let _=slint::invoke_from_event_loop(move||{if let Some(ui)=weak.upgrade(){if ui.get_active_instance_id()!=id{return}ui.set_diagnostic_instance_id(id.into());ui.set_diagnostic_title(report.title.into());ui.set_diagnostic_detail(report.detail.into());ui.set_diagnostic_action(report.action.into());crate::enhancements::set_diagnostic_suspects(&ui,&super::DiagnosticReport{title:String::new(),detail:String::new(),action:String::new(),source:None,suspects:vec![],root_exception:None,evidence:vec![],preflight:vec![]});ui.set_crash_open(true);ui.set_status_text(crate::locale::tr("Проверка файлов завершена").into());}});});});
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_restore_diagnostic_changes(move || {
        let Some(ui) = weak.upgrade() else { return };
        let Some(guard) = crate::core::operation::MutationGuard::acquire(&running) else {
            ui.set_status_text(crate::locale::tr("Сначала закрой игру и дождись завершения операций").into());
            return;
        };
        let id = ui.get_diagnostic_instance_id().to_string();
        let Some(i) = load_instances(&p)
            .ok()
            .and_then(|a| a.into_iter().find(|i| i.id.to_string() == id))
        else {
            return;
        };
        let result = restore(&p, &i);
        drop(guard);
        ui.set_status_text(
            match result {
                Ok(n) => {
                    crate::populate_instance_detail(&ui, &p, &id);
                    crate::locale::formatted("Восстановлено модов: {n}. Ранее отключённые вручную файлы не менялись.", &[], &[("n", format!("{}", n))])
                }
                Err(e) => e.to_string(),
            }
            .into(),
        );
    });
    let weak = ui.as_weak();
    ui.on_export_diagnostic_report(move||{let Some(ui)=weak.upgrade()else{return};let id=ui.get_diagnostic_instance_id().to_string();let Ok(id)=uuid::Uuid::parse_str(&id)else{return};let dir=paths.logs.join("diagnostics").join(id.to_string());let mut files=fs::read_dir(dir).ok().into_iter().flatten().flatten().map(|e|e.path()).filter(|p|p.extension().is_some_and(|e|e=="json")).collect::<Vec<_>>();files.sort();let Some(last)=files.last()else{ui.set_status_text(crate::locale::tr("Сначала выполни анализ сборки").into());return};if let Some(target)=rfd::FileDialog::new().set_file_name("ImLauncher-diagnosis.json").add_filter("JSON",&["json"]).save_file(){let result=fs::read(last).and_then(|bytes|crate::core::files::atomic_write(&target,&bytes));ui.set_status_text(match result{Ok(_)=>crate::locale::tr("Отчёт экспортирован. Известные ключи доступа, домашний путь и IPv4 скрыты; проверь текст перед публикацией.").into(),Err(e)=>e.to_string()}.into());}});
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_checks_identity_and_leaves_previously_disabled_mods() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let p = AppPaths {
            root: root.clone(),
            instances: root.clone(),
            cache: root.clone(),
            objects: root.clone(),
            logs: root.clone(),
            servers: root.clone(),
            runtime: root.clone(),
            cosmetics: root.clone(),
        };
        let i = Instance {
            id: uuid::Uuid::new_v4(),
            game_dir: root.join("game"),
            name: "Test".into(),
            minecraft_version: "1.20.1".into(),
            loader: crate::core::models::LoaderKind::Fabric,
            loader_version: None,
            icon_path: None,
            java_path: None,
            memory_mb: 4096,
            launch: Default::default(),
            source: crate::core::models::InstanceSource::Native,
            mods: vec![],
        };
        fs::create_dir_all(i.game_dir.join("mods")).unwrap();
        fs::write(i.game_dir.join("mods/a.jar"), b"original").unwrap();
        fs::write(
            i.game_dir.join("mods/old.jar.disabled"),
            b"already disabled",
        )
        .unwrap();
        disable(&p, &i, &["a.jar".into()]).unwrap();
        fs::write(i.game_dir.join("mods/a.jar.disabled"), b"changed").unwrap();
        assert!(restore(&p, &i).is_err());
        fs::write(i.game_dir.join("mods/a.jar.disabled"), b"original").unwrap();
        assert_eq!(restore(&p, &i).unwrap(), 1);
        assert!(i.game_dir.join("mods/old.jar.disabled").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
