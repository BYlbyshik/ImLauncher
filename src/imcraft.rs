//! ImCraft launcher page and verified installation from the first-party release catalogue.
pub mod releases;
use std::{fs,io::Read,path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},thread};
use serde::Deserialize;
use slint::{ComponentHandle,ModelRc,VecModel};
use crate::{MainWindow,core::{models::{Instance,LoaderKind},paths::AppPaths,config::{load_instances,save_instance}},content::scanner::inspect_mod_jar};
const SERVER:&str="mc.im-craft.ru";
const MINECRAFT:&str="1.21.8";
static REQUEST:AtomicU64=AtomicU64::new(0);
#[derive(Clone,Debug,Deserialize)] pub struct Payload {pub file:String,pub sha512:String}
#[derive(Clone,Debug,Deserialize)] pub struct Release {pub version:String,pub minecraft:String,pub loader:LoaderKind,pub files:Vec<Payload>}
fn label(i:&Instance)->String{format!("{} · {} · {} [{}]",i.name,i.minecraft_version,i.loader.label(),i.id.simple().to_string().chars().take(8).collect::<String>())}
fn server_compatible(i:&Instance)->bool{i.minecraft_version==MINECRAFT}
fn refresh(ui:&MainWindow,paths:AppPaths){
 let ticket=REQUEST.fetch_add(1,Ordering::SeqCst)+1;let weak=ui.as_weak();let selected=ui.get_imcraft_selected_id().to_string();let active=ui.get_active_instance_id().to_string();
 ui.set_imcraft_checking(true);ui.set_imcraft_can_install(false);ui.set_imcraft_trust_info(crate::locale::tr("Проверяем опубликованные версии на imcraft.ru…").into());
 thread::spawn(move||{
  let result=(||->Result<_,String>{
   let mut instances=load_instances(&paths).map_err(|e|e.to_string())?;
   for i in &mut instances{if !crate::import::metadata::is_game_version(&i.minecraft_version)||i.loader==LoaderKind::Unknown{if let Ok(repaired)=crate::import::metadata::resolve_instance(&paths,&i.id.to_string()){*i=repaired;}}}
   let chosen=instances.iter().find(|i|i.id.to_string()==selected).or_else(||instances.iter().find(|i|i.id.to_string()==active&&server_compatible(i))).or_else(||instances.iter().find(|i|server_compatible(i))).or_else(||instances.first()).cloned();
   let installed=chosen.as_ref().and_then(|i|crate::content::scanner::scan_mod_directory_preview_cached(&i.game_dir.join("mods"),&paths.cache.join("mod-metadata").join(format!("{}-preview.json",i.id))).ok()).unwrap_or_default().into_iter().find(|m|m.mod_id.as_deref()==Some("imtrust"));
   Ok((instances,chosen,installed))
  })();
  let (instances,chosen,installed)=match result{Ok(v)=>v,Err(e)=>{let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){if ticket==REQUEST.load(Ordering::SeqCst){ui.set_imcraft_checking(false);ui.set_imcraft_status(e.into());}});return}};
  let state=installed.map(|m|crate::locale::formatted("Установлен ImTrust {}. ", &[format!("{}", m.display_version.unwrap_or_else(||"(версия не указана)".into()))], &[])).unwrap_or_default();
  let w=weak.clone();let choice=chosen.clone();let p=paths.clone();
  let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){if ticket!=REQUEST.load(Ordering::SeqCst){return}
   ui.set_imcraft_instance_choices(ModelRc::from(std::rc::Rc::new(VecModel::from(instances.iter().map(|i|label(i).into()).collect::<Vec<slint::SharedString>>()))));
   ui.set_imcraft_compatible(choice.as_ref().is_some_and(server_compatible));
   if let Some(i)=choice{ui.set_imcraft_selected_id(i.id.to_string().into());ui.set_imcraft_selected_label(label(&i).into());ui.set_imcraft_target(format!("{} · Minecraft {}",i.loader.label(),i.minecraft_version).into());ui.set_imcraft_cover(crate::gallery::load_cover(&p,&i.id.to_string()));ui.set_imcraft_build_info(if server_compatible(&i){format!("Minecraft {} · {} {}",i.minecraft_version,i.loader.label(),i.loader_version.as_deref().unwrap_or("авто"))}else{crate::locale::formatted("Для сервера нужен Minecraft {MINECRAFT}. У этой сборки — {}.", &[format!("{}", i.minecraft_version)], &[("MINECRAFT", format!("{}", MINECRAFT))])}.into());}
   else{ui.set_imcraft_selected_id("".into());ui.set_imcraft_selected_label("".into());ui.set_imcraft_target("Fabric · Forge · NeoForge".into());ui.set_imcraft_cover(slint::Image::default());ui.set_imcraft_build_info(crate::locale::tr("Создай сборку или выбери существующую в библиотеке.").into());}
  });
  let _download=crate::downloads::Scope::new(crate::locale::tr("Проверка версий ImTrust"));let catalogue=releases::catalogue(&paths,releases::MANIFEST_URL);
  let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){if ticket!=REQUEST.load(Ordering::SeqCst){return}ui.set_imcraft_checking(false);
   match catalogue{Ok(catalogue)=>{
    let published=chosen.as_ref().and_then(|i|catalogue.for_instance(i));
    ui.set_imcraft_can_install(published.is_some());
    ui.set_imcraft_trust_info(format!("{state}{}",if let Some(p)=published{format!("Доступен ImTrust {}. Файл подбирается автоматически.",p.release.version)}else if let Some(i)=chosen{format!("Версия для {} {} пока не опубликована.",i.loader.label(),i.minecraft_version)}else{"Выбери сборку — подберём версию мода.".into()}).into());
    if !catalogue.notice.is_empty(){ui.set_imcraft_status(catalogue.notice.into());}
   },Err(e)=>{ui.set_imcraft_can_install(false);ui.set_imcraft_trust_info(format!("{state}{e}").into());}}
  });
 });
}
pub fn register(ui:&MainWindow,paths:AppPaths,running:Arc<AtomicBool>,join:Arc<Mutex<Option<String>>>){
 let weak=ui.as_weak();let p=paths.clone();ui.on_refresh_imcraft(move||if let Some(ui)=weak.upgrade(){refresh(&ui,p.clone());});
 let weak=ui.as_weak();let p=paths.clone();ui.on_select_imcraft_instance(move|choice|if let Some(ui)=weak.upgrade(){if let Ok(instances)=load_instances(&p){if let Some(i)=instances.iter().find(|i|label(i)==choice.as_str()){ui.set_imcraft_selected_id(i.id.to_string().into());}}refresh(&ui,p.clone());});
 let weak=ui.as_weak();ui.on_copy_imcraft_address(move||if let Some(ui)=weak.upgrade(){let result=arboard::Clipboard::new().and_then(|mut c|c.set_text(SERVER));ui.set_imcraft_status(if result.is_ok(){crate::locale::tr("Адрес сервера скопирован.").into()}else{crate::locale::tr("Не удалось открыть буфер обмена.").into()});});
 let weak=ui.as_weak();let p=paths.clone();ui.on_play_imcraft(move||if let Some(ui)=weak.upgrade(){if ui.get_imcraft_busy()||!ui.get_imcraft_compatible(){return}let id=ui.get_imcraft_selected_id();if let Ok(instances)=load_instances(&p){if instances.iter().any(|i|i.id.to_string()==id.as_str()&&server_compatible(i)){*join.lock().unwrap()=Some(SERVER.into());ui.invoke_launch_instance(id);}}});
 let weak=ui.as_weak();let p=paths.clone();ui.on_create_imcraft_instance(move||{
  let Some(ui)=weak.upgrade()else{return};if ui.get_imcraft_busy(){return}ui.set_imcraft_busy(true);ui.set_imcraft_status(crate::locale::tr("Создаём отдельную сборку Fabric 1.21.8…").into());
  let weak=weak.clone();let p=p.clone();thread::spawn(move||{let result=crate::create_native_instance(&p,"ImCraft",MINECRAFT,"fabric","0.17.3");let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_imcraft_busy(false);match result{Ok(i)=>{ui.set_imcraft_selected_id(i.id.to_string().into());crate::populate_instances(&ui,&p);ui.invoke_refresh_imcraft();ui.set_imcraft_status(crate::locale::tr("Сборка создана. Можно установить ImTrust и подключиться.").into());},Err(e)=>ui.set_imcraft_status(e.into())}});});
 });
 for manual in [false,true]{
  let weak=ui.as_weak();let p=paths.clone();let running=running.clone();
  let callback=move||{
   let Some(ui)=weak.upgrade()else{return};if ui.get_imcraft_busy()||running.load(Ordering::SeqCst){return}let id=ui.get_imcraft_selected_id().to_string();if id.is_empty(){return}
   let selected=if manual{rfd::FileDialog::new().set_title(crate::locale::tr("Клиентский ImTrust для выбранной сборки")).add_filter(crate::locale::tr("Клиентский мод"),&["jar"]).pick_file()}else{None};if manual&&selected.is_none(){return}if running.swap(true,Ordering::SeqCst){return}
   ui.set_imcraft_busy(true);ui.set_imcraft_status(if manual{crate::locale::tr("Проверяем выбранный клиентский мод…")}else{crate::locale::tr("Подбираем ImTrust по Minecraft и загрузчику сборки…")}.into());
   let weak=weak.clone();let p=p.clone();let running=running.clone();thread::spawn(move||{
    let _download=crate::downloads::Scope::new(crate::locale::tr("Установка ImTrust"));
    let result=(||{let mut instance=crate::import::metadata::resolve_instance(&p,&id)?;
     let (base,release)=if let Some(file)=selected{let parent=file.parent().ok_or(crate::locale::tr("Нет папки файла"))?.to_path_buf();let hash=crate::content::modrinth::ModrinthProvider::sha512_path(&file)?;(parent,Release{version:inspect_mod_jar(&file).map_err(|e|e.to_string())?.display_version.unwrap_or_default(),minecraft:instance.minecraft_version.clone(),loader:instance.loader.clone(),files:vec![Payload{file:file.file_name().ok_or(crate::locale::tr(crate::locale::tr("Нет имени JAR")))?.to_string_lossy().into(),sha512:hash}]})}
     else{let catalog=releases::catalogue(&p,releases::MANIFEST_URL)?;let published=catalog.for_instance(&instance).ok_or(crate::locale::tr("Совместимый ImTrust ещё не опубликован на сайте"))?;
      let w=weak.clone();let mut last_update=None::<std::time::Instant>;let base=releases::download(&p,published,&mut|file,done,total|{let now=std::time::Instant::now();if done!=0&&total!=Some(done)&&last_update.is_some_and(|t|now.duration_since(t)<std::time::Duration::from_millis(100)){return}last_update=Some(now);let weak=w.clone();let status=crate::locale::formatted("Скачиваем {file}: {}{}", &[format!("{}", crate::format_bytes(done)), format!("{}", total.map(|n|format!(" / {}",crate::format_bytes(n))).unwrap_or_default())], &[("file", format!("{}", file))]);let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_imcraft_status(status.into());});})?;(base,published.release.clone())};
     crate::downloads::check()?;install_release(&p,&mut instance,&base,&release)?;Ok::<_,String>(())
    })();running.store(false,Ordering::SeqCst);
    let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_imcraft_busy(false);ui.set_imcraft_status(match result{Ok(())=>crate::locale::tr("ImTrust установлен. Прежний мод сохранён в резервной копии сборки.").into(),Err(e)=>e.into()});ui.invoke_refresh_imcraft();});
   });
  };
  if manual{ui.on_import_imtrust(callback)}else{ui.on_install_imtrust(callback)}
 }
}
fn safe_name(name:&str)->bool{!name.is_empty()&&name.to_ascii_lowercase().ends_with(".jar")&&Path::new(name).components().count()==1&&!name.contains(['/', '\\', ':'])&&!name.starts_with('.')}
fn client_metadata(path:&Path,instance:&Instance)->Result<Vec<String>,String>{
    let item=inspect_mod_jar(path).map_err(|e|e.to_string())?;
    if item.mod_id.as_deref()!=Some("imtrust"){return Err(crate::locale::tr("Это не клиентский мод ImTrust").into());}
    let mut archive=zip::ZipArchive::new(fs::File::open(path).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    if !archive.file_names().any(|n|n.starts_with("ru/imcraft/imbridge/client/")&&n.ends_with(".class")){return Err(crate::locale::tr("В JAR нет клиентской части ImTrust").into());}
    let metadata=match instance.loader{LoaderKind::Fabric=>"fabric.mod.json",LoaderKind::Forge=>"META-INF/mods.toml",LoaderKind::NeoForge=>"META-INF/neoforge.mods.toml",_=>return Err(crate::locale::tr("ImTrust поддерживает Fabric, Forge и NeoForge").into())};
    let entry=archive.by_name(metadata).map_err(|_|crate::locale::tr("JAR предназначен для другого загрузчика"))?;
    if entry.size()>1024*1024{return Err(crate::locale::tr("Слишком большие метаданные ImTrust").into());}
    let mut text=String::new();entry.take(1024*1024+1).read_to_string(&mut text).map_err(|e|e.to_string())?;
    let browser_ids = ["mcef", "rinku"];
    let (minecraft, required_browsers) = if instance.loader == LoaderKind::Fabric {
        let metadata: serde_json::Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        if let Some(required) = metadata.pointer("/depends/fabricloader").and_then(serde_json::Value::as_str).and_then(|s| s.strip_prefix(">=")) {
            let parts = |s: &str| s.split(['.', '-', '+']).take(3).map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
            if instance.loader_version.as_deref().is_none_or(|current| parts(current) < parts(required)) {
                return Err(crate::locale::formatted("Обнови Fabric Loader до {required} или новее в параметрах сборки", &[], &[("required", format!("{}", required))]));
            }
        }
        let required = browser_ids.into_iter()
            .filter(|id| metadata.get("depends").and_then(|depends| depends.get(*id)).is_some())
            .map(str::to_owned).collect::<Vec<_>>();
        (metadata.pointer("/depends/minecraft").and_then(serde_json::Value::as_str).unwrap_or("").to_owned(), required)
    } else {
        let metadata: toml::Value = toml::from_str(&text).map_err(|error| error.to_string())?;
        let dependencies = metadata.get("dependencies").and_then(|root| root.get("imtrust"))
            .and_then(toml::Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let minecraft = dependencies.iter().find(|entry| entry.get("modId").and_then(toml::Value::as_str) == Some("minecraft"))
            .and_then(|entry| entry.get("versionRange")).and_then(toml::Value::as_str).unwrap_or("").to_owned();
        let required = dependencies.iter()
            .filter(|entry| entry.get("type").and_then(toml::Value::as_str)
                .map_or_else(|| entry.get("mandatory").and_then(toml::Value::as_bool).unwrap_or(true), |kind| kind == "required"))
            .filter(|entry| entry.get("side").and_then(toml::Value::as_str) != Some("SERVER"))
            .filter_map(|entry| entry.get("modId").and_then(toml::Value::as_str))
            .filter(|id| browser_ids.contains(id)).map(str::to_owned).collect::<Vec<_>>();
        (minecraft, required)
    };
    let exact = regex::Regex::new(r"\b1\.\d{1,2}(?:\.\d{1,2})?\b").unwrap();
    if !exact.find_iter(&minecraft).any(|version| version.as_str() == instance.minecraft_version) {
        return Err(crate::locale::tr("Minecraft в метаданных ImTrust не совпадает со сборкой").into());
    }
    Ok(required_browsers)
}
/// All replacements are staged and verified first. Only affected mod IDs are backed up.
pub fn install_release(paths:&AppPaths,instance:&mut Instance,base:&Path,release:&Release)->Result<(),String>{
    if release.minecraft!=instance.minecraft_version||release.loader!=instance.loader{return Err(crate::locale::tr("Пакет ImTrust не подходит Minecraft или загрузчику").into());}
    if release.files.is_empty()||release.files.len()>16{return Err(crate::locale::tr("Некорректный состав пакета ImTrust").into());}
    let base=fs::canonicalize(base).map_err(|e|e.to_string())?;
    let stage=paths.cache.join(format!("imtrust-install-{}",uuid::Uuid::new_v4()));fs::create_dir_all(&stage).map_err(|e|e.to_string())?;
    let cleanup=Stage(stage.clone());
    let mut required_browsers = Vec::new();
    let mut files=vec![];let mut ids=std::collections::BTreeSet::new();let mut names=std::collections::BTreeSet::new();
    for payload in &release.files {
        if !safe_name(&payload.file)||!names.insert(payload.file.to_lowercase())||payload.sha512.len()!=128||!payload.sha512.bytes().all(|c|c.is_ascii_hexdigit()){return Err(crate::locale::tr("Некорректное имя или SHA-512 в пакете ImTrust").into());}
        let source=fs::canonicalize(base.join(&payload.file)).map_err(|e|e.to_string())?;
        if !source.starts_with(&base){return Err(crate::locale::tr("Файл пакета выходит за пределы его папки").into());}
        let target=stage.join(&payload.file);fs::copy(&source,&target).map_err(|e|e.to_string())?;
        if !crate::content::modrinth::ModrinthProvider::sha512_path(&target)?.eq_ignore_ascii_case(&payload.sha512){return Err(crate::locale::formatted("SHA-512 не совпала: {}", &[format!("{}", payload.file)], &[]));}
        let info=inspect_mod_jar(&target).map_err(|e|e.to_string())?;let id=info.mod_id.ok_or(crate::locale::tr("Не определён ID мода из пакета"))?;
        if !matches!(id.as_str(),"imtrust"|"fabric-api"|"mcef"|"rinku")||!ids.insert(id.clone()){return Err(crate::locale::tr("В пакете ImTrust найден посторонний или повторяющийся мод").into());}
        if id=="imtrust" {required_browsers = client_metadata(&target,instance)?;if info.display_version.as_deref()!=Some(&release.version){return Err(crate::locale::tr("Версия ImTrust не совпадает с manifest пакета").into());}}
        files.push(target);
    }
    if !ids.contains("imtrust"){return Err(crate::locale::tr("В пакете нет ImTrust").into());}
    let mods=instance.game_dir.join("mods");if mods.is_symlink(){return Err(crate::locale::tr("Замена в символической папке mods не поддерживается").into());}fs::create_dir_all(&mods).map_err(|e|e.to_string())?;
    let mut previous=vec![];
    for entry in fs::read_dir(&mods).map_err(|e|e.to_string())?{let path=entry.map_err(|e|e.to_string())?.path();
        if path.extension().is_some_and(|e|e.eq_ignore_ascii_case("jar"))&&inspect_mod_jar(&path).ok().and_then(|m|m.mod_id).is_some_and(|id|ids.contains(&id)){previous.push(path);}}
    let existing_ids=fs::read_dir(&mods).map_err(|e|e.to_string())?.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))).filter_map(|path|inspect_mod_jar(&path).ok()?.mod_id).collect::<std::collections::BTreeSet<_>>();
    let trust=files.iter().find(|p|inspect_mod_jar(p).ok().and_then(|m|m.mod_id).as_deref()==Some("imtrust")).ok_or(crate::locale::tr("Нет ImTrust"))?;
    let archive=zip::ZipArchive::new(fs::File::open(trust).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    let nested=archive.file_names().map(|s|s.to_ascii_lowercase()).collect::<Vec<_>>();
    for required in required_browsers {
        let bundled = nested.iter().any(|name| name.ends_with(".jar") && name.contains(&required));
        if !bundled && !ids.contains(&required) && !existing_ids.contains(&required) {
            return Err(crate::locale::formatted("Этот выпуск ImTrust требует {required}. Используй полный пакет ImTrust с зависимостями.", &[], &[("required", format!("{}", required))]));
        }
    }
    if instance.loader==LoaderKind::Fabric&&!ids.contains("fabric-api")&&!existing_ids.contains("fabric-api")&&!nested.iter().any(|s|s.ends_with(".jar")&&s.contains("fabric-api-")){
        return Err(crate::locale::tr("В сборке нет Fabric API. Выбери полный пакет ImTrust с библиотеками или установи Fabric API для Minecraft 1.21.8.").into());
    }
    for file in &files{let target=mods.join(file.file_name().unwrap());if target.exists()&&!previous.contains(&target){return Err(crate::locale::tr("Имя JAR занято другим модом; установка отменена").into());}}
    let backup=instance.game_dir.join("imtrust-backups").join(uuid::Uuid::new_v4().to_string());fs::create_dir_all(&backup).map_err(|e|e.to_string())?;
    crate::downloads::check()?;
    let mut moved=vec![];let mut installed=vec![];
    let result=(||{
        for path in &previous{let to=backup.join(path.file_name().unwrap());fs::rename(path,&to).map_err(|e|e.to_string())?;moved.push((path.clone(),to));}
        for file in &files{let to=mods.join(file.file_name().unwrap());fs::rename(file,&to).map_err(|e|e.to_string())?;installed.push(to);}
        instance.mods=crate::content::scanner::scan_mod_directory_preview_cached(&mods,&paths.cache.join("mod-metadata").join(format!("{}-preview.json",instance.id))).map_err(|e|e.to_string())?;
        save_instance(paths,instance).map_err(|e|e.to_string())?;Ok::<_,String>(())
    })();
    if result.is_err(){
        let mut failed=false;for path in installed{if fs::remove_file(path).is_err(){failed=true;}}
        for(from,to)in moved.into_iter().rev(){if fs::rename(to,from).is_err(){failed=true;}}
        if failed{return Err(crate::locale::formatted("Не удалось полностью восстановить прежние файлы. Резервная копия: {}", &[format!("{}", backup.display())], &[]));}
    }
    drop(cleanup);result
}
struct Stage(PathBuf);impl Drop for Stage{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
