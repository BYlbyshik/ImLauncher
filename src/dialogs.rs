//! Native pickers run on a worker so Windows shell extensions cannot block Slint.
use std::{path::PathBuf,sync::{Arc,Mutex},thread};
use slint::ComponentHandle;
use crate::{MainWindow,core::{config::AppConfig,paths::AppPaths}};

pub fn register_zapret(ui:&MainWindow,config:Arc<Mutex<AppConfig>>,paths:AppPaths) {
    register_zapret_with_picker(ui,config,paths,|initial| {
        let mut dialog=rfd::FileDialog::new().set_title(crate::locale::tr("Выберите папку zapret"));
        if initial.is_dir(){dialog=dialog.set_directory(initial);}
        else if let Some(desktop)=dirs::desktop_dir(){dialog=dialog.set_directory(desktop);}
        dialog.pick_folder()
    });
}

pub(crate) fn register_zapret_with_picker(ui:&MainWindow,config:Arc<Mutex<AppConfig>>,paths:AppPaths,
    picker:impl Fn(PathBuf)->Option<PathBuf>+Send+Sync+'static) {
    let picker=Arc::new(picker);let weak=ui.as_weak();
    ui.on_choose_zapret_folder(move || {
        let Some(ui)=weak.upgrade() else {return;};
        if ui.get_zapret_picker_busy(){return;}
        let initial=PathBuf::from(ui.get_setting_zapret_path().as_str());
        ui.set_zapret_picker_busy(true);
        ui.set_zapret_last_result(crate::locale::tr("Открываем выбор папки… Можно также вставить путь в поле.").into());
        let picker=picker.clone();let config=config.clone();let paths=paths.clone();let weak=weak.clone();
        thread::spawn(move || {
            let selected=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||picker(initial)));
            let result=match selected {
                Ok(Some(folder))=>{
                    let text=folder.to_string_lossy().to_string();
                    let result=config.lock().map_err(|_|crate::locale::tr("Настройки временно заняты").to_string()).and_then(|mut guard|{
                        let mut next=guard.clone();next.network.zapret_path=text.clone();
                        next.save(&paths).map_err(|e|e.to_string())?;*guard=next;Ok(())
                    });
                    Some((text,result))
                }
                Ok(None)=>None,
                Err(_)=>Some((String::new(),Err(crate::locale::tr("Окно Windows не открылось. Вставь путь вручную.").into()))),
            };
            let _=slint::invoke_from_event_loop(move || {
                if let Some(ui)=weak.upgrade(){
                    ui.set_zapret_picker_busy(false);
                    match result {
                        Some((path,Ok(())))=>{ui.set_setting_zapret_path(path.into());ui.set_zapret_last_result(crate::locale::tr("Папка сохранена. Нажми «Настроить списки», чтобы добавить адреса Minecraft.").into());}
                        Some((_,Err(error)))=>ui.set_zapret_last_result(error.into()),
                        None=>ui.set_zapret_last_result(crate::locale::tr("Выбор отменён. Путь можно вставить вручную.").into()),
                    }
                }
            });
        });
    });
}

pub fn register_background(ui:&MainWindow,paths:AppPaths) {
    let weak=ui.as_weak();
    ui.on_choose_background(move || {
        let Some(ui)=weak.upgrade() else{return;};
        if ui.get_background_picker_busy(){return;}
        ui.set_background_picker_busy(true);
        let weak=weak.clone();let paths=paths.clone();
        thread::spawn(move || {
            let result=(||->Result<Option<PathBuf>,String>{
                let Some(source)=rfd::FileDialog::new().set_title(crate::locale::tr("Выберите фон ImLauncher")).add_filter(crate::locale::tr("Изображения"),&["png","jpg","jpeg","webp"]).pick_file() else{return Ok(None);};
                let ext=source.extension().and_then(|v|v.to_str()).unwrap_or("png").to_ascii_lowercase();
                let dir=paths.root.join("backgrounds");std::fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
                let target=dir.join(format!("custom.{ext}"));
                if std::fs::canonicalize(&source).ok()!=std::fs::canonicalize(&target).ok() {std::fs::copy(source,&target).map_err(|e|e.to_string())?;}
                Ok(Some(target))
            })();
            let _=slint::invoke_from_event_loop(move || {
                if let Some(ui)=weak.upgrade(){
                    ui.set_background_picker_busy(false);
                    match result {
                        Ok(Some(path))=>{ui.set_setting_background_path(path.to_string_lossy().to_string().into());ui.set_custom_background_enabled(true);crate::gallery::load_background_async(&ui,path);ui.set_status_text(crate::locale::tr("Фон выбран. Нажми «Сохранить всё».").into());}
                        Ok(None)=>{},Err(error)=>ui.set_status_text(crate::locale::formatted("Не удалось выбрать фон: {error}", &[], &[("error", format!("{}", error))]).into())
                    }
                }
            });
        });
    });
}
