use std::{path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicU64,Ordering}},thread};
use slint::ComponentHandle;
use crate::{MainWindow,core::{paths::AppPaths,config::{AppConfig,load_instances}}};
use super::*;

pub fn register(ui:&MainWindow,paths:AppPaths,config:Arc<Mutex<AppConfig>>){
    let state:Arc<Mutex<Option<(Export,PathBuf)>>>=Arc::new(Mutex::new(None));
    let generation=Arc::new(AtomicU64::new(0));
    let weak=ui.as_weak();let p=paths.clone();let cfg=config.clone();let saved=state.clone();let serial=generation.clone();
    ui.on_share_instance_link(move|id|{
        let ticket=serial.fetch_add(1,Ordering::SeqCst)+1;*saved.lock().unwrap()=None;
        if let Some(ui)=weak.upgrade(){ui.set_pack_dialog_open(true);ui.set_pack_dialog_mode("export".into());ui.set_pack_dialog_busy(true);ui.set_pack_dialog_ready(false);ui.set_pack_link_text("".into());ui.set_pack_dialog_summary("Фиксируем точные файлы и версии сборки…".into());ui.set_pack_dialog_status("".into());ui.set_pack_extra_count(0);}
        let id=id.to_string();let p=p.clone();let settings=cfg.lock().unwrap().content.clone();let saved=saved.clone();let serial=serial.clone();let w=weak.clone();
        thread::spawn(move||{
            let result=(||{let i=load_instances(&p).map_err(|e|e.to_string())?.into_iter().find(|i|i.id.to_string()==id).ok_or("Сборка не найдена")?;let root=i.game_dir.clone();let w=w.clone();let export=super::export(&i,&settings,&p.root.join("exports"),move|stage|{let w=w.clone();let stage=stage.to_string();let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_status(stage.into());});})?;Ok::<_,String>((export,root))})();
            let _=slint::invoke_from_event_loop(move||{if serial.load(Ordering::SeqCst)!=ticket{return}if let Some(ui)=w.upgrade(){ui.set_pack_dialog_busy(false);match result{Ok((e,root))=>{let count=extras(&e.recipe);ui.set_pack_dialog_summary(format!("{}\nИсключено личных/служебных файлов: {}",summary(&e.recipe),e.excluded.len()).into());ui.set_pack_link_text(e.link.clone().into());ui.set_pack_extra_count(count as i32);ui.set_pack_dialog_ready(true);ui.set_pack_dialog_status(e.lookup_warning.clone().unwrap_or_else(||if count>0{"Ссылка готова. Создай дополнительный архив и передай его вместе со ссылкой.".into()}else{"Ссылка готова: отдельный архив не требуется.".into()}).into());*saved.lock().unwrap()=Some((e,root));},Err(e)=>ui.set_pack_dialog_status(e.into())}}});
        });
    });
    let weak=ui.as_weak();ui.on_copy_pack_link(move||{if let Some(ui)=weak.upgrade(){let result=arboard::Clipboard::new().and_then(|mut c|c.set_text(ui.get_pack_link_text().to_string()));ui.set_pack_dialog_status(match result{Ok(())=>"Ссылка скопирована. Если она не помещается в сообщение, передай файл «Ссылка.impack».".into(),Err(e)=>format!("Не удалось скопировать: {e}. Выдели поле и скопируй его вручную.").into()});}});
    let weak=ui.as_weak();let saved=state.clone();ui.on_create_pack_extra_archive(move||{
        let Some((e,root))=saved.lock().unwrap().clone()else{return};let w=weak.clone();if let Some(ui)=w.upgrade(){if ui.get_pack_dialog_busy(){return}ui.set_pack_dialog_busy(true);ui.set_pack_dialog_status("Собираем дополнительный архив и проверяем файлы…".into());}
        thread::spawn(move||{let result=archive(&e,&root).and_then(|p|{crate::open_in_file_manager(&p).map_err(|e|e.to_string())?;Ok(p)});let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_busy(false);ui.set_pack_dialog_status(match result{Ok(p)=>format!("Архив готов и показан в проводнике: {}",p.display()).into(),Err(e)=>e.into()});});});
    });
    let weak=ui.as_weak();let saved=state;ui.on_show_pack_link_file(move||{if let Some((e,_))=saved.lock().unwrap().as_ref(){if let Err(err)=crate::open_in_file_manager(&e.directory.join("Ссылка.impack")){if let Some(ui)=weak.upgrade(){ui.set_pack_dialog_status(err.to_string().into());}}}});
    let weak=ui.as_weak();ui.on_preview_pack_link(move|text|{if let Some(ui)=weak.upgrade(){match decode(&text){Ok(r)=>{ui.set_pack_dialog_ready(true);ui.set_pack_extra_count(extras(&r) as i32);ui.set_pack_extra_path("".into());ui.set_pack_dialog_summary(summary(&r).into());ui.set_pack_dialog_status(if extras(&r)>0{"Выбери дополнительный ZIP отправителя. Без него точная копия не будет создана."}else{"Состав проверен. Можно импортировать точные файлы."}.into());},Err(e)=>{ui.set_pack_dialog_ready(false);ui.set_pack_dialog_status(e.into());}}}});
    let weak=ui.as_weak();ui.on_choose_pack_link_file(move||{if let Some(path)=rfd::FileDialog::new().add_filter("Ссылка ImLauncher",&["impack","txt"]).pick_file(){let result=std::fs::File::open(path).map_err(|e|e.to_string()).and_then(|f|{let mut s=String::new();f.take(2*1024*1024+1).read_to_string(&mut s).map_err(|e|e.to_string())?;if s.len()>2*1024*1024{return Err("Файл ссылки слишком большой".into())}Ok(s)});if let Some(ui)=weak.upgrade(){match result{Ok(s)=>{ui.set_pack_link_text(s.clone().into());ui.invoke_preview_pack_link(s.into());},Err(e)=>ui.set_pack_dialog_status(e.into())}}}});
    let weak=ui.as_weak();ui.on_choose_pack_extra_file(move||{if let Some(path)=rfd::FileDialog::new().add_filter("Дополнительные файлы сборки",&["zip"]).pick_file(){if let Some(ui)=weak.upgrade(){ui.set_pack_extra_path(path.to_string_lossy().to_string().into());ui.set_pack_dialog_status("Архив выбран. Перед импортом будут проверены его состав и все контрольные суммы.".into());}}});
    let weak=ui.as_weak();ui.on_import_pack_link(move|text,extra|{
        let recipe=match decode(&text){Ok(r)=>r,Err(e)=>{if let Some(ui)=weak.upgrade(){ui.set_pack_dialog_status(e.into());}return}};
        if let Some(ui)=weak.upgrade(){if ui.get_pack_dialog_busy(){return}ui.set_pack_dialog_busy(true);ui.set_pack_dialog_status("Проверяем полноту и контрольные суммы…".into());}
        let p=paths.clone();let settings=config.lock().unwrap().content.clone();let w=weak.clone();let extra=(!extra.is_empty()).then(||PathBuf::from(extra.as_str()));
        thread::spawn(move||{let status=w.clone();let result=super::import(&p,&recipe,extra.as_deref(),&settings,move|stage|{let w=status.clone();let stage=stage.to_string();let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_status(stage.into());});});let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_pack_dialog_busy(false);match result{Ok(i)=>{crate::populate_instances(&ui,&p);ui.set_pack_dialog_mode("done".into());ui.set_pack_dialog_summary(format!("Сборка «{}» создана. Все {} файлов проверены по SHA-512.\nMinecraft {} · {} {}",i.name,recipe.files.len(),i.minecraft_version,i.loader.label(),i.loader_version.as_deref().unwrap_or("")).into());ui.set_pack_dialog_status("Открой сборку в библиотеке. Игра автоматически не запускается.".into());},Err(e)=>ui.set_pack_dialog_status(e.into())}});});
    });
}

pub fn probe(instance_json:&Path,game:&Path,output:&Path)->Result<(),Box<dyn std::error::Error>>{
    let mut i:Instance=serde_json::from_slice(&fs::read(instance_json)?)?;i.game_dir=game.into();
    let e=super::export(&i,&ContentSettings::default(),output,|_|{})?;
    let r=decode(&e.link)?;let report=serde_json::json!({"name":r.name,"minecraft":r.minecraft,"loader":r.loader,"loader_version":r.loader_version,"files":r.files.len(),"catalog_files":r.files.iter().filter(|f|f.source.is_some()).count(),"inline_files":r.files.iter().filter(|f|f.inline.is_some()).count(),"extra_files":extras(&r),"link_bytes":e.link.len(),"excluded_files":e.excluded,"lookup_warning":e.lookup_warning,"directory":e.directory});
    fs::create_dir_all(output)?;fs::write(output.join("result.json"),serde_json::to_vec_pretty(&report)?)?;Ok(())
}
