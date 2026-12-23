//! Sendable view data: all archive reads, hashing, icon decoding and world
//! traversal happen before the result reaches the UI thread.
use std::{fs, path::{Path,PathBuf}};
use crate::{core::{models::{Instance,LaunchSettings,InstalledMod},paths::AppPaths}, content::{queue::PendingContentQueue,registry::ContentRegistry}, server::builder::ServerSettings};

pub struct Pixels { width:u32,height:u32,bytes:Vec<u8> }
impl Pixels {
    pub fn read(path:Option<&Path>, size:u32)->Option<Self> {
        let image=crate::gallery::bounded_image(path?).ok()?.thumbnail(size,size).to_rgba8();
        Some(Self{width:image.width(),height:image.height(),bytes:image.into_raw()})
    }
    pub fn into_image(self)->slint::Image {
        slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&self.bytes,self.width,self.height))
    }
}
pub fn image(value:Option<Pixels>)->slint::Image {value.map(Pixels::into_image).unwrap_or_default()}
pub struct FileRow {pub name:String,pub detail:String,pub icon:Option<Pixels>}
pub struct ModRow {pub item:InstalledMod,pub icon:Option<Pixels>}
pub struct Detail {
    pub instance:Instance,pub launch:LaunchSettings,pub pending:PendingContentQueue,
    pub mods:Vec<ModRow>,pub resources:Vec<FileRow>,pub shaders:Vec<FileRow>,pub worlds:Vec<FileRow>,
    pub cover:Option<Pixels>,pub profile_name:String,pub server:Option<(PathBuf,bool,ServerSettings)>,
}
pub fn prepare(paths:&AppPaths,id:&str,mut stage:impl FnMut(&str)->bool)->Result<Detail,String> {
    macro_rules! stage {($text:expr)=>{if !stage($text){return Err("Загрузка отменена".into());}}}
    stage!(crate::locale::tr(crate::locale::tr("Читаем параметры сборки…")));
    let mut instance=crate::import::metadata::resolve_instance(paths,id)?;
    stage!(crate::locale::tr(crate::locale::tr("Проверяем моды и их версии…")));
    instance.mods=crate::content::scanner::scan_mod_directory_preview_cached(&instance.game_dir.join("mods"),&paths.cache.join("mod-metadata").join(format!("{}-preview.json",instance.id))).map_err(|e|e.to_string())?;
    let launch=crate::performance::effective(paths,&instance);
    let pending=PendingContentQueue::load(&instance.game_dir);
    stage!(crate::locale::tr(crate::locale::tr("Готовим иконки и обложку…")));
    let mods = mods(&instance, &paths.cache);
    let resources=files(&instance.game_dir,&instance.game_dir.join("resourcepacks"),crate::locale::tr("Ресурспак"),&paths.cache,"resourcepack");
    let shaders=files(&instance.game_dir,&instance.game_dir.join("shaderpacks"),crate::locale::tr("Шейдер"),&paths.cache,"shader");
    stage!(crate::locale::tr(crate::locale::tr("Читаем сохранённые миры…")));
    let worlds=worlds(&instance.game_dir.join("saves"),&paths.cache);
    let profile_name=crate::cosmetics::ensure_primary_profile(paths,"Player").map_err(|e|e.to_string())?.name;
    let dir=paths.servers.join(instance.id.to_string());
    let server=dir.is_dir().then(||{let eula=crate::server::builder::eula_is_accepted(&dir);let settings=crate::server::builder::load_server_settings(&dir);(dir,eula,settings)});
    let cover=Pixels::read(Some(&crate::gallery::cover_path(paths,id)),1600);
    Ok(Detail{instance,launch,pending,mods,resources,shaders,worlds,cover,profile_name,server})
}
pub fn mods(instance: &Instance, cache: &Path) -> Vec<ModRow> {
    let mut all=instance.mods.clone();all.extend(crate::content::toggle::scan_disabled(&instance.game_dir.join("mods")).unwrap_or_default());
    crate::content::recognition::enrich(&instance.game_dir,&mut all);
    all.into_iter().map(|item| {
        let path=crate::cache_mod_icon(&instance.game_dir.join("mods").join(&item.file_name),cache);
        ModRow{item,icon:Pixels::read(path.as_deref(),64)}
    }).collect()
}

pub fn files(game_dir:&Path,dir:&Path,kind:&str,cache:&Path,namespace:&str)->Vec<FileRow> {
    let registry=ContentRegistry::load(game_dir);let mut rows=vec![];
    let Ok(entries)=fs::read_dir(dir) else{return rows};
    for entry in entries.flatten() {
        let path=entry.path();let name=entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')||(namespace=="resourcepack"&&name==crate::cosmetics::VANILLA_SKIN_PACK_DIR){continue}
        let detail=if path.is_file(){format!("{kind} • {}",crate::format_bytes(entry.metadata().map(|m|m.len()).unwrap_or(0)))}else{crate::locale::formatted("{kind} • папка", &[], &[("kind", format!("{}", kind))])};
        let icon=crate::cache_pack_icon(&path,cache,namespace).or_else(||crate::registry_project_icon_for_path(&registry,game_dir,&path,cache));
        rows.push(FileRow{name,detail,icon:Pixels::read(icon.as_deref(),64)});
    }
    rows.sort_by_key(|r|r.name.to_lowercase());rows
}
pub fn worlds(dir:&Path,cache:&Path)->Vec<FileRow> {
    let mut rows=vec![];let Ok(entries)=fs::read_dir(dir)else{return rows};
    for entry in entries.flatten() {
        if !entry.path().is_dir(){continue}
        let name=entry.file_name().to_string_lossy().to_string();
        // Listing worlds must not walk every region/backup file. Operations
        // such as transfer and backup calculate exact sizes when needed.
        let detail=if entry.path().join("level.dat").is_file(){crate::locale::tr("Локальный мир")}else{crate::locale::tr("Папка мира • level.dat не найден")}.to_string();
        let icon=crate::cache_world_icon(&entry.path(),cache);rows.push(FileRow{name,detail,icon:Pixels::read(icon.as_deref(),64)});
    }
    rows.sort_by_key(|r|r.name.to_lowercase());rows
}
pub fn file_cards(rows:Vec<FileRow>)->Vec<crate::FileCard> {
    rows.into_iter().map(|r|crate::FileCard{name:r.name.into(),detail:r.detail.into(),project_id:"".into(),pending:false,icon:image(r.icon)}).collect()
}

/// A newer selection/cancellation invalidates all work from older requests.
#[derive(Clone,Default)]
pub struct Requests(std::sync::Arc<std::sync::atomic::AtomicU64>);
impl Requests {
    pub fn next(&self)->u64{self.0.fetch_add(1,std::sync::atomic::Ordering::SeqCst)+1}
    pub fn current(&self,ticket:u64)->bool{self.0.load(std::sync::atomic::Ordering::SeqCst)==ticket}
}
