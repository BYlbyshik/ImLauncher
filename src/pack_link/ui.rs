use std::{path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread};
use slint::{ComponentHandle,ModelRc,VecModel};
use crate::{MainWindow,core::{paths::AppPaths,config::{AppConfig,load_instances}}};
use super::*;
#[derive(Default)]
struct State { file:Option<PathBuf>, recipe:Option<Recipe>, extra:Option<PathBuf>, legacy:bool }
pub fn contents(ui:&MainWindow,recipe:&Recipe) {
    ui.set_pack_dialog_name(recipe.name.clone().into());
    ui.set_pack_dialog_version(format!("Minecraft {} · {} {}",recipe.minecraft,recipe.loader.label(),recipe.loader_version.as_deref().unwrap_or("")).into());
    let online=recipe.files.iter().filter(|f|f.source.is_some()).count();
    ui.set_pack_online_count(online as i32);ui.set_pack_offline_count((recipe.files.len()-online) as i32);
    ui.set_pack_content_rows(ModelRc::new(VecModel::from(portable::rows(recipe))));
}
fn progress(weak:slint::Weak<MainWindow>,stage:&str) {
    let stage=stage.to_string();let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_pack_dialog_status(stage.into());});
}
pub fn register(ui:&MainWindow,paths:AppPaths,config:Arc<Mutex<AppConfig>>){
    let state=Arc::new(Mutex::new(State::default()));
    let cancel=Arc::new(AtomicBool::new(false));
    let c=cancel.clone();ui.on_cancel_pack_operation(move||c.store(true,Ordering::Relaxed));
    let weak=ui.as_weak();let p=paths.clone();let cfg=config.clone();let saved=state.clone();let c=cancel.clone();
    ui.on_share_instance_link(move|id|{
        let Some(ui)=weak.upgrade()else{return};if ui.get_pack_dialog_busy(){return}
        c.store(false,Ordering::Relaxed);*saved.lock().unwrap()=State::default();
        ui.set_pack_dialog_open(true);ui.set_pack_dialog_mode("export".into());ui.set_pack_dialog_busy(true);ui.set_pack_dialog_ready(false);
        ui.set_pack_legacy_import(false);ui.set_pack_content_rows(Default::default());ui.set_pack_dialog_name("".into());ui.set_pack_dialog_version("".into());
        ui.set_pack_online_count(0);ui.set_pack_offline_count(0);ui.set_pack_extra_count(0);
        ui.set_pack_dialog_summary(crate::locale::text("Фиксируем версии и проверяем файлы…","Locking versions and checking files…").into());ui.set_pack_dialog_status("".into());
        let id=id.to_string();let p=p.clone();let settings=cfg.lock().unwrap().content.clone();let saved=saved.clone();let w=weak.clone();let c=c.clone();
        thread::spawn(move||{
            let _scope=crate::downloads::Scope::inherit(Some(c));
            let result=(||{let i=load_instances(&p).map_err(|e|e.to_string())?.into_iter().find(|i|i.id.to_string()==id).ok_or("Instance not found")?;
                let e=super::export(&p,&i,&settings,&p.root.join("exports"),|stage|progress(w.clone(),stage))?;
                let path=portable::create(&e,&i.game_dir)?;Ok::<_,String>((e,path))})();
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_busy(false);match result{
                Ok((e,file))=>{contents(&ui,&e.recipe);ui.set_pack_dialog_ready(true);ui.set_pack_dialog_summary(crate::locale::text("Точные версии и SHA-512. Личные данные исключены.","Exact versions and SHA-512. Personal data excluded.").into());
                    ui.set_pack_dialog_status(crate::locale::text("Готов один файл .impack. Передай его другу для предварительного просмотра и импорта.","Your .impack file is ready. Send it to a friend to preview and import.").into());
                    *saved.lock().unwrap()=State{file:Some(file),recipe:Some(e.recipe),..Default::default()};},
                Err(e)=>ui.set_pack_dialog_status(crate::locale::display(&e).into())}});
        });
    });
    let weak=ui.as_weak();let saved=state.clone();ui.on_show_pack_link_file(move||{
        if let Some(file)=saved.lock().unwrap().file.as_ref(){if let Err(err)=crate::open_in_file_manager(file){if let Some(ui)=weak.upgrade(){ui.set_pack_dialog_status(err.to_string().into());}}}
    });
    let weak=ui.as_weak();let saved=state.clone();let c=cancel.clone();
    ui.on_choose_pack_link_file(move||{
        let Some(ui)=weak.upgrade()else{return};if ui.get_pack_dialog_busy(){return}
        c.store(false,Ordering::Relaxed);ui.set_pack_dialog_busy(true);ui.set_pack_dialog_ready(false);ui.set_pack_dialog_status(crate::locale::text("Выбери файл сборки…","Choose a modpack file…").into());
        let w=weak.clone();let saved=saved.clone();let c=c.clone();
        thread::spawn(move||{
            let result=(||{
                let Some(path)=crate::dialogs::pick("impack","ImLauncher · .impack",&dirs::download_dir().unwrap_or_default(),&c)?else{return Ok(None)};
                let mut magic=[0u8;2];fs::File::open(&path).map_err(|e|e.to_string())?.read_exact(&mut magic).map_err(|e|e.to_string())?;
                let legacy=magic!=*b"PK";
                let recipe=if legacy{let mut bytes=Vec::new();fs::File::open(&path).map_err(|e|e.to_string())?.take(2*1024*1024+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;if bytes.len()>2*1024*1024{return Err("Legacy link is too large".into())}decode(std::str::from_utf8(&bytes).map_err(|e|e.to_string())?)?}else{portable::inspect(&path)?};
                Ok::<_,String>(Some((path,recipe,legacy)))})();
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_busy(false);match result{
                Ok(Some((path,recipe,legacy)))=>{contents(&ui,&recipe);ui.set_pack_extra_count(if legacy{extras(&recipe)as i32}else{0});ui.set_pack_legacy_import(legacy);
                    ui.set_pack_extra_path(if legacy{"".into()}else{path.to_string_lossy().to_string().into()});ui.set_pack_dialog_ready(true);
                    ui.set_pack_dialog_summary(crate::locale::text("Состав проверен. Каждый файл будет проверен перед установкой.","Contents checked. Every file will be verified before installation.").into());
                    ui.set_pack_dialog_status(if legacy&&extras(&recipe)>0{crate::locale::text("Это старая ссылка. Выбери ZIP отправителя с дополнительными файлами.","This is a legacy link. Choose the sender's ZIP with additional files.")}else{crate::locale::text("Будет создана новая сборка. Существующие сборки сохранятся.","A new instance will be created. Existing instances are preserved.")}.into());
                    *saved.lock().unwrap()=State{file:Some(path),recipe:Some(recipe),extra:None,legacy};},
                Ok(None)=>ui.set_pack_dialog_status(crate::locale::text("Выбор отменён.","Selection cancelled.").into()),Err(e)=>ui.set_pack_dialog_status(e.into())}});
        });
    });
    let weak=ui.as_weak();let saved=state.clone();let c=cancel.clone();ui.on_choose_pack_extra_file(move||{
        let Some(ui)=weak.upgrade()else{return};if ui.get_pack_dialog_busy(){return}ui.set_pack_dialog_busy(true);c.store(false,Ordering::Relaxed);
        let w=weak.clone();let saved=saved.clone();let c=c.clone();thread::spawn(move||{
            let result=crate::dialogs::pick("zip","ImLauncher · ZIP",&dirs::download_dir().unwrap_or_default(),&c);
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_busy(false);match result{Ok(Some(path))=>{ui.set_pack_extra_path(path.to_string_lossy().to_string().into());saved.lock().unwrap().extra=Some(path);},Err(e)=>ui.set_pack_dialog_status(e.into()),_=>{}}});
        });
    });
    let weak=ui.as_weak();let saved=state;let c=cancel;ui.on_import_pack_link(move|_,_|{
        let (file,recipe,extra,legacy)={let s=saved.lock().unwrap();let(Some(file),Some(recipe))=(s.file.clone(),s.recipe.clone())else{return};(file,recipe,s.extra.clone(),s.legacy)};
        let Some(ui)=weak.upgrade()else{return};if ui.get_pack_dialog_busy(){return}ui.set_pack_dialog_busy(true);c.store(false,Ordering::Relaxed);
        let p=paths.clone();let settings=config.lock().unwrap().content.clone();let w=weak.clone();let c=c.clone();
        thread::spawn(move||{
            let _scope=crate::downloads::Scope::inherit(Some(c));
            let result=if legacy{super::import(&p,&recipe,extra.as_deref(),&settings,|s|progress(w.clone(),s))}else{portable::import(&p,&file,&settings,|s|progress(w.clone(),s))};
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_busy(false);match result{Ok(i)=>{
                crate::populate_instances(&ui,&p);ui.set_pack_dialog_mode("done".into());ui.set_pack_dialog_ready(false);
                ui.set_pack_dialog_summary(crate::locale::text("Сборка создана. Все файлы проверены по SHA-512.","Instance created. All files verified with SHA-512.").into());
                ui.set_pack_dialog_status(format!("{} · Minecraft {} · {} {}",i.name,i.minecraft_version,i.loader.label(),i.loader_version.as_deref().unwrap_or("")).into());
            },Err(e)=>ui.set_pack_dialog_status(crate::locale::display(&e).into())}});
        });
    });
}

pub fn probe(instance_json:&Path,game:&Path,output:&Path)->Result<(),Box<dyn std::error::Error>>{
    let mut i:Instance=serde_json::from_slice(&fs::read(instance_json)?)?;i.game_dir=game.into();
    let paths=AppPaths::resolve()?;
    let e=super::export(&paths,&i,&ContentSettings::default(),output,|_|{})?;
    let file=portable::create(&e,&i.game_dir)?;let r=portable::inspect(&file)?;let report=serde_json::json!({"name":r.name,"minecraft":r.minecraft,"loader":r.loader,"loader_version":r.loader_version,"files":r.files.len(),"catalog_files":r.files.iter().filter(|f|f.source.is_some()).count(),"inline_files":r.files.iter().filter(|f|f.inline.is_some()).count(),"extra_files":extras(&r),"file":file,"file_bytes":fs::metadata(&file)?.len(),"excluded_files":e.excluded,"lookup_warning":e.lookup_warning,"directory":e.directory});
    fs::create_dir_all(output)?;fs::write(output.join("result.json"),serde_json::to_vec_pretty(&report)?)?;Ok(())
}
