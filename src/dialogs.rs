//! Isolate Windows shell extensions in a short-lived picker process.
use std::{io, path::{Path, PathBuf}, process::Command, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, Instant}};
use slint::ComponentHandle;
use crate::{MainWindow, core::{config::AppConfig, paths::AppPaths}};

pub fn run_helper(arguments: &[String]) -> io::Result<bool> {
    let Some(index) = arguments.iter().position(|arg| arg == "--native-picker") else { return Ok(false) };
    let kind = arguments.get(index + 1).ok_or_else(|| io::Error::other("Missing picker kind"))?;
    let result = arguments.get(index + 2).ok_or_else(|| io::Error::other("Missing picker result path"))?;
    let initial = arguments.get(index + 3).map(PathBuf::from).unwrap_or_default();
    let title = arguments.get(index + 4).map(String::as_str).unwrap_or("ImLauncher");
    let mut picker = rfd::FileDialog::new().set_title(title);
    if initial.is_dir() { picker = picker.set_directory(initial); }
    let selected = match kind.as_str() {
        "folder" => picker.pick_folder(),
        "impack" => picker.add_filter("ImLauncher pack", &["impack", "txt"]).pick_file(),
        "zip" => picker.add_filter("ZIP archive", &["zip"]).pick_file(),
        "image" => picker.add_filter("PNG / JPG / WebP", &["png", "jpg", "jpeg", "webp"]).pick_file(),
        _ => return Err(io::Error::other("Unknown picker kind")),
    };
    crate::core::files::atomic_write(Path::new(result), &serde_json::to_vec(&selected)?)?;
    Ok(true)
}

pub fn pick(kind: &str, title: &str, initial: &Path, cancelled: &AtomicBool) -> Result<Option<PathBuf>, String> {
    let temporary = tempfile::tempdir().map_err(|e| e.to_string())?;
    let result = temporary.path().join("choice.json");
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command.arg("--native-picker").arg(kind).arg(&result).arg(initial).arg(title);
    crate::core::process::hide_console_window(&mut command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let started = Instant::now();
    loop {
        if cancelled.load(Ordering::Relaxed) || started.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            return if cancelled.load(Ordering::Relaxed) { Ok(None) } else { Err("The Windows picker did not respond. Paste the path into the field or try again.".into()) };
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if !status.success() { return Err("The Windows picker could not open. You can paste the path into the field.".into()); }
            let bytes = std::fs::read(&result).map_err(|e| e.to_string())?;
            if bytes.len() > 128 * 1024 { return Err("Invalid picker response".into()); }
            return serde_json::from_slice(&bytes).map_err(|e| e.to_string());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

pub fn register_zapret(ui: &MainWindow, config: Arc<Mutex<AppConfig>>, paths: AppPaths) {
    register_picker(ui, config, paths, |initial, cancelled| {
        let start = if initial.as_os_str().is_empty() { dirs::desktop_dir().unwrap_or_default() } else { initial };
        pick("folder", crate::locale::tr("Выберите папку zapret"), &start, &cancelled)
    });
}

pub(crate) fn register_zapret_with_picker(ui: &MainWindow, config: Arc<Mutex<AppConfig>>, paths: AppPaths, picker: impl Fn(PathBuf) -> Option<PathBuf> + Send + Sync + 'static) {
    register_picker(ui, config, paths, move |path, _| Ok(picker(path)));
}

fn register_picker(ui: &MainWindow, config: Arc<Mutex<AppConfig>>, paths: AppPaths, picker: impl Fn(PathBuf, Arc<AtomicBool>) -> Result<Option<PathBuf>, String> + Send + Sync + 'static) {
    let picker = Arc::new(picker);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancelled = cancel.clone();
    ui.on_cancel_zapret_picker(move || cancelled.store(true, Ordering::Relaxed));
    let weak = ui.as_weak();
    ui.on_choose_zapret_folder(move || {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_zapret_picker_busy() { return; }
        cancel.store(false, Ordering::Relaxed);
        let initial = PathBuf::from(ui.get_setting_zapret_path().as_str());
        ui.set_zapret_picker_busy(true);
        ui.set_zapret_last_result(crate::locale::tr("Открываем выбор папки… Можно также вставить путь в поле.").into());
        let picker = picker.clone();
        let config = config.clone();
        let paths = paths.clone();
        let weak = weak.clone();
        let cancel = cancel.clone();
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| picker(initial, cancel)))
                .map_err(|_| "The Windows picker failed".to_string())
                .and_then(|result| result)
                .and_then(|selected| {
                    let Some(folder) = selected else { return Ok(None) };
                    let text = folder.to_string_lossy().to_string();
                    let mut guard = config.lock().map_err(|_| "Settings are busy".to_string())?;
                    let mut next = guard.clone();
                    next.network.zapret_path = text.clone();
                    next.save(&paths).map_err(|e| e.to_string())?;
                    *guard = next;
                    Ok(Some(text))
                });
            let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak.upgrade() {
                ui.set_zapret_picker_busy(false);
                ui.set_zapret_last_result(match result {
                    Ok(Some(path)) => { ui.set_setting_zapret_path(path.into()); crate::locale::tr("Папка сохранена. Нажми «Настроить списки», чтобы добавить адреса Minecraft.").into() }
                    Ok(None) => crate::locale::tr("Выбор отменён. Путь можно вставить вручную.").into(),
                    Err(error) => error.into(),
                });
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
                let Some(source)=pick("image",crate::locale::tr("Выберите фон ImLauncher"),&dirs::picture_dir().unwrap_or_default(),&AtomicBool::new(false))? else{return Ok(None);};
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
