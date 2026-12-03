use super::discovery::{self, DiscoveredLauncher};
use crate::{
    LauncherCard, MainWindow,
    core::{models::Instance, paths::AppPaths},
    instance_view::Requests,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{
    collections::HashSet,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    thread,
};

fn remembered(paths: &AppPaths) -> Vec<PathBuf> {
    std::fs::read(paths.root.join("import-roots.json"))
        .ok()
        .filter(|b| b.len() < 256 * 1024)
        .and_then(|b| serde_json::from_slice::<Vec<PathBuf>>(&b).ok())
        .unwrap_or_default()
        .into_iter()
        .take(64)
        .collect()
}
fn remember(paths: &AppPaths, path: PathBuf) {
    let mut roots = remembered(paths);
    let key = discovery::path_key(&path);
    roots.retain(|p| discovery::path_key(p) != key);
    roots.insert(0, path);
    roots.truncate(64);
    if let Ok(bytes) = serde_json::to_vec_pretty(&roots) {
        let _ = crate::core::files::atomic_write(&paths.root.join("import-roots.json"), &bytes);
    }
}
fn rows(items: Vec<DiscoveredLauncher>) -> Vec<LauncherCard> {
    items
        .into_iter()
        .map(|item| LauncherCard {
            name: item.display_name.into(),
            path: item.root.to_string_lossy().to_string().into(),
            detail: crate::locale::formatted("Папок со сборками: {}", &[format!("{}", item.instance_count)], &[]).into(),
            kind: item.kind.as_str().into(),
        })
        .collect()
}
fn scan(weak: slint::Weak<MainWindow>, paths: AppPaths, requests: Requests) {
    let ticket = requests.next();
    if let Some(ui) = weak.upgrade() {
        ui.set_import_scanning(true);
        ui.set_import_scan_status(crate::locale::tr("Ищем установленные и портативные лаунчеры…").into());
    }
    thread::spawn(move || {
        let result = discovery::discover_with_roots(&remembered(&paths));
        let _ = slint::invoke_from_event_loop(move || {
            if !requests.current(ticket) {
                return;
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_import_scanning(false);
                match result {
                    Ok(items) => {
                        ui.set_import_scan_status(crate::locale::formatted("Найдено источников: {}. Для другого диска выбери папку — формат определится автоматически.", &[format!("{}", items.len())], &[]).into());
                        ui.set_launchers(ModelRc::from(Rc::new(VecModel::from(rows(items)))));
                    }
                    Err(e) => {
                        ui.set_import_scan_status(crate::locale::formatted("Не удалось завершить поиск: {e}", &[], &[("e", format!("{}", e))]).into())
                    }
                }
            }
        });
    });
}
pub fn register(
    ui: &MainWindow,
    paths: AppPaths,
    candidates: Arc<Mutex<Vec<Instance>>>,
    selection: Arc<Mutex<HashSet<String>>>,
) {
    let scans = Requests::default();
    let weak = ui.as_weak();
    let p = paths.clone();
    let request = scans.clone();
    ui.on_scan_launchers(move || scan(weak.clone(), p.clone(), request.clone()));
    let sources = Requests::default();
    let folder_sources = sources.clone();
    let folder_candidates = candidates.clone();
    let folder_selection = selection.clone();
    let weak = ui.as_weak();
    ui.on_open_import_source(move|name,raw|{
        let path=PathBuf::from(raw.as_str());let name=name.to_string();let ticket=sources.next();
        candidates.lock().unwrap().clear();selection.lock().unwrap().clear();
        if let Some(ui)=weak.upgrade(){ui.set_import_reading(true);ui.set_import_read_status(crate::locale::formatted("Читаем сборки из {name}…", &[], &[("name", format!("{}", name))]).into());ui.set_import_selected_count(0);ui.set_import_items(ModelRc::default());}
        let w=weak.clone();let requests=sources.clone();let candidates=candidates.clone();let selection=selection.clone();
        thread::spawn(move||{
            let result=discovery::detect_source(&path).ok_or_else(||crate::locale::tr("В папке нет узнаваемых метаданных сборок. Выбери папку лаунчера или конкретной сборки.").to_string()).and_then(|d|super::parsers::enumerate_instances(&d.kind,&d.root).map_err(|e|e.to_string()));
            let _=slint::invoke_from_event_loop(move||{if !requests.current(ticket){return}if let Some(ui)=w.upgrade(){
                ui.set_import_reading(false);
                match result {Ok(items)=>{ui.set_import_read_status(crate::locale::formatted("{name}: {} сборок. Minecraft и версия загрузчика показаны перед копированием.", &[format!("{}", items.len())], &[("name", format!("{}", name))]).into());*candidates.lock().unwrap()=items.clone();crate::populate_import_items(&ui,&items,&selection.lock().unwrap());},Err(e)=>ui.set_import_read_status(e.into())}
            }});
        });
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    let folder_requests = scans.clone();
    ui.on_choose_import_folder(move||{
        let Some(folder)=rfd::FileDialog::new().set_title(crate::locale::tr("Папка лаунчера, instances, .minecraft или конкретной сборки")).pick_folder()else{return};
        let source_ticket=folder_sources.next();let source_requests=folder_sources.clone();
        folder_candidates.lock().unwrap().clear();folder_selection.lock().unwrap().clear();
        let ticket=folder_requests.next();let requests=folder_requests.clone();
        let p=p.clone();let w=weak.clone();
        if let Some(ui)=w.upgrade(){ui.set_import_reading(true);ui.set_import_selected_count(0);ui.set_import_items(ModelRc::default());ui.set_import_source_name("".into());ui.set_import_source_path("".into());ui.set_import_scanning(true);ui.set_import_scan_status(crate::locale::tr("Определяем формат выбранной папки…").into());}
        thread::spawn(move||{
            let found=discovery::scan_locations(std::slice::from_ref(&folder),std::slice::from_ref(&folder));
            if !found.is_empty(){remember(&p,folder);}
            let one=(found.len()==1).then(||found[0].clone());
            let _=slint::invoke_from_event_loop(move||{if !requests.current(ticket){return}if let Some(ui)=w.upgrade(){ui.set_import_scanning(false);
                ui.set_import_scan_status(if found.is_empty(){crate::locale::tr("Формат не найден. Выбери папку с versions, mmc-pack.json или метаданными экземпляра.").into()}else{crate::locale::formatted("Найдено источников: {}. Папка сохранена для следующего поиска.", &[format!("{}", found.len())], &[]).into()});
                if !found.is_empty(){ui.set_launchers(ModelRc::from(Rc::new(VecModel::from(rows(found)))));}
                if source_requests.current(source_ticket){ui.set_import_reading(false);ui.set_import_read_status(crate::locale::tr("Выбери найденный источник слева.").into());if let Some(d)=one{ui.set_import_source_name(d.display_name.clone().into());ui.set_import_source_path(d.root.to_string_lossy().to_string().into());ui.invoke_open_import_source(d.display_name.into(),d.root.to_string_lossy().to_string().into());}}
            }});
        });
    });
    scan(ui.as_weak(), paths, scans);
}
