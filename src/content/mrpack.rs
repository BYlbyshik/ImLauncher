use std::{collections::{BTreeMap,BTreeSet},fs::{self,File},io::{Read,Seek,Write},path::{Path,PathBuf}};
use serde::Deserialize;
use uuid::Uuid;
use zip::ZipArchive;
use sha2::{Digest,Sha256};
use crate::{content::{modrinth::{ModrinthProvider,ProjectVersion,VersionFile},scanner::scan_mod_directory},core::{config::save_instance,models::{Instance,InstanceSource,LaunchSettings,LoaderKind},paths::AppPaths}};
const INDEX_LIMIT:u64=2*1024*1024;
const FILE_LIMIT:usize=100_000;
const OVERRIDE_LIMIT:u64=8*1024*1024*1024;
#[derive(Debug,Deserialize)]
#[serde(rename_all="camelCase")]
struct MrpackIndex {
    #[serde(default)] format_version:u32,#[serde(default)] game:String,#[serde(default)] version_id:String,
    name:String,#[serde(default)] summary:Option<String>,#[serde(default)] files:Vec<MrpackFile>,dependencies:BTreeMap<String,String>,
}
#[derive(Debug,Deserialize)] struct MrpackFile {
    path:String,hashes:MrpackHashes,#[serde(default)] env:Option<MrpackEnvironment>,downloads:Vec<String>,
    #[serde(default,rename="fileSize")] size:u64,
}
#[derive(Debug,Deserialize)] struct MrpackHashes {#[serde(default)] sha1:Option<String>,#[serde(default)] sha512:Option<String>}
#[derive(Debug,Deserialize)] struct MrpackEnvironment {#[serde(default)] client:String}
#[derive(Debug,Clone)] pub struct ModpackInstallReport {pub instance:Instance,pub downloaded_files:usize,pub skipped_server_only:usize}
#[derive(Debug,Clone)] pub struct PackEntry {pub kind:String,pub title:String,pub path:String,pub detail:String,pub hash:Option<String>}
#[derive(Debug,Clone)] pub struct PackPreview {
    pub name:String,pub minecraft:String,pub loader:LoaderKind,pub loader_version:Option<String>,pub entries:Vec<PackEntry>,
    pub identified:usize,pub unresolved:usize,
}
impl PackPreview {
    pub fn summary(&self)->String {
        let count=|kind:&str|self.entries.iter().filter(|e|e.kind==kind).count();
        crate::locale::formatted("Minecraft {} · {} {}\n{} модов · {} ресурспаков · {} шейдеров · {} миров · {} прочих файлов\nТочные версии найдены для {} файлов; без каталожных метаданных: {}. Встроенные миры при предпросмотре не скачиваются.", &[format!("{}", self.minecraft), format!("{}", self.loader.label()), format!("{}", self.loader_version.as_deref().unwrap_or("")), format!("{}", count("mod")), format!("{}", count("resourcepack")), format!("{}", count("shader")), format!("{}", count("world")), format!("{}", count("other")), format!("{}", self.identified), format!("{}", self.unresolved)], &[])
    }
}
fn primary(version:&ProjectVersion)->Result<&VersionFile,String> {
    version.files.iter().find(|f|f.primary&&f.filename.to_ascii_lowercase().ends_with(".mrpack"))
        .or_else(||version.files.iter().find(|f|f.filename.to_ascii_lowercase().ends_with(".mrpack"))).ok_or(crate::locale::tr("У выбранной версии нет файла .mrpack").into())
}
fn read_index<R:Read+Seek>(archive:&mut ZipArchive<R>)->Result<MrpackIndex,String>{
    if archive.len()>FILE_LIMIT{return Err(crate::locale::tr("Слишком много файлов в .mrpack").into());}
    let entry=archive.by_name("modrinth.index.json").map_err(|_|crate::locale::tr("В архиве нет modrinth.index.json"))?;
    if entry.size()>INDEX_LIMIT{return Err(crate::locale::tr("Слишком большой modrinth.index.json").into());}
    let mut bytes=Vec::new();entry.take(INDEX_LIMIT+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
    if bytes.len() as u64>INDEX_LIMIT{return Err(crate::locale::tr("Превышен размер modrinth.index.json").into());}
    let index:MrpackIndex=serde_json::from_slice(&bytes).map_err(|e|crate::locale::formatted("Некорректный modrinth.index.json: {e}", &[], &[("e", format!("{}", e))]))?;
    if index.game!="minecraft"||index.format_version!=1{return Err(crate::locale::tr("Неподдерживаемая игра или версия формата .mrpack").into());}
    let mc=index.dependencies.get("minecraft").ok_or(crate::locale::tr("Модпак не указывает Minecraft"))?;
    if !crate::import::metadata::is_game_version(mc){return Err(crate::locale::tr("Модпак указывает некорректную версию Minecraft").into());}
    if index.files.len()>FILE_LIMIT{return Err(crate::locale::tr("Слишком много файлов в manifest").into());}
    if ["fabric-loader","quilt-loader","forge","neoforge"].iter().filter(|k|index.dependencies.contains_key(**k)).count()>1{return Err(crate::locale::tr("Модпак одновременно требует несколько разных загрузчиков").into());}
    let (loader,version)=loader_from_dependencies(&index.dependencies);
    if loader!=LoaderKind::Vanilla&&version.is_none(){return Err(crate::locale::tr("Некорректная версия загрузчика в manifest").into());}
    let mut seen=BTreeSet::new();
    for entry in &index.files {
        safe_relative_path(&entry.path)?;
        if !seen.insert(entry.path.replace('\\',"/").to_lowercase()){return Err(crate::locale::formatted("Повторяющийся путь: {}", &[format!("{}", entry.path)], &[]));}
        let valid=entry.hashes.sha512.as_deref().is_some_and(|h|h.len()==128&&h.bytes().all(|c|c.is_ascii_hexdigit()))
            ||entry.hashes.sha1.as_deref().is_some_and(|h|h.len()==40&&h.bytes().all(|c|c.is_ascii_hexdigit()));
        if !valid{return Err(crate::locale::formatted("Нет корректной контрольной суммы: {}", &[format!("{}", entry.path)], &[]));}
    }
    Ok(index)
}
fn version_matches_index(version:&ProjectVersion,index:&MrpackIndex)->Result<(),String>{
    let mc=&index.dependencies["minecraft"];
    let (loader,_)=loader_from_dependencies(&index.dependencies);
    if !version.game_versions.is_empty()&&!version.game_versions.contains(mc){return Err(crate::locale::tr("Minecraft внутри .mrpack не совпадает с данными выбранного выпуска").into());}
    if let Some(slug)=loader.modrinth_slug(){if !version.loaders.is_empty()&&!version.loaders.iter().any(|s|s==slug){return Err(crate::locale::tr("Загрузчик внутри .mrpack не совпадает с выбранным выпуском").into());}}
    Ok(())
}
fn kind(path:&str)->&'static str {
    match path.split('/').next().unwrap_or("") {"mods"=>"mod","resourcepacks"=>"resourcepack","shaderpacks"=>"shader","saves"=>"world",_=>"other"}
}
fn preview_archive<R:Read+Seek>(archive:&mut ZipArchive<R>,version:&ProjectVersion)->Result<PackPreview,String>{
    let index=read_index(archive)?;version_matches_index(version,&index)?;
    let (loader,loader_version)=loader_from_dependencies(&index.dependencies);
    let mut entries=BTreeMap::new();let mut worlds=BTreeSet::new();
    for file in &index.files {
        let path=file.path.replace('\\',"/");let k=kind(&path);
        if k=="world" {if let Some(world)=path.split('/').nth(1){worlds.insert(world.to_string());}continue;}
        let detail=if file.env.as_ref().is_some_and(|e|e.client=="unsupported"){crate::locale::tr("Только сервер · не устанавливается на клиент").into()}else{crate::locale::tr("Точная версия определяется по контрольной сумме").into()};
        entries.insert(path.clone(),PackEntry{kind:k.into(),title:path.rsplit('/').next().unwrap_or(&path).into(),path,detail,hash:file.hashes.sha512.clone()});
    }
    // Central directory only: do not read every embedded region file or custom JAR.
    for name in archive.file_names() {
        let normalized=name.replace('\\',"/");let Some(path)=normalized.strip_prefix("overrides/").or_else(||normalized.strip_prefix("client-overrides/"))else{continue};
        if path.is_empty()||path.ends_with('/'){continue}
        safe_relative_path(path)?;let k=kind(path);
        if k=="world" {if let Some(world)=path.split('/').nth(1){worlds.insert(world.to_string());}continue;}
        entries.insert(path.into(),PackEntry{kind:k.into(),title:path.rsplit('/').next().unwrap_or(path).into(),path:path.into(),detail:crate::locale::tr("Встроенный файл · версия не указана в manifest").into(),hash:None});
    }
    for world in worlds {let path=format!("saves/{world}");entries.insert(path.clone(),PackEntry{kind:"world".into(),title:world,path,detail:crate::locale::tr("Встроенный мир · будет установлен вместе со сборкой").into(),hash:None});}
    let entries=entries.into_values().collect::<Vec<_>>();let unresolved=entries.iter().filter(|e|matches!(e.kind.as_str(),"mod"|"resourcepack"|"shader")).count();
    Ok(PackPreview{name:index.name,minecraft:index.dependencies["minecraft"].clone(),loader,loader_version,entries,identified:0,unresolved})
}
pub fn preview_modrinth_pack(provider:&ModrinthProvider,project:&str,version:&ProjectVersion)->Result<PackPreview,String>{
    if version.project_id!=project{return Err(crate::locale::tr("Версия принадлежит другому проекту").into());}
    let file=primary(version)?;
    let remote=crate::content::archive::RemoteArchive::open(provider.archive_client(),&file.url,file.size)?;
    let mut archive=ZipArchive::new(remote).map_err(|e|crate::locale::formatted("Повреждён .mrpack: {e}", &[], &[("e", format!("{}", e))]))?;
    let mut preview=preview_archive(&mut archive,version)?;
    let hashes=preview.entries.iter().filter_map(|e|e.hash.clone()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    // Catalog lookup is optional; the manifest's file list remains useful during an API outage.
    if let Ok(found)=provider.versions_from_sha512(&hashes) {
        for row in &mut preview.entries {
            if let Some(version)=row.hash.as_ref().and_then(|h|found.get(h)).filter(|v|v.files.iter().any(|f|Some(&f.hashes.sha512)==row.hash.as_ref())) {
                let suffix=if crate::locale::classification_text(&row.detail).starts_with("Только сервер"){ crate::locale::tr(" · только сервер") }else{""};
                row.detail=crate::locale::formatted("Версия {} · {}{}", &[format!("{}", version.version_number), format!("{}", version.loaders.join(" / ")), format!("{}", suffix)], &[]);
                if !version.name.is_empty(){row.title=version.name.clone();}
                preview.identified+=1;preview.unresolved=preview.unresolved.saturating_sub(1);
            }
        }
    }
    Ok(preview)
}
pub fn install_modrinth_pack(paths:&AppPaths,provider:&ModrinthProvider,project:&str,progress:&mut dyn FnMut(String,i32))->Result<ModpackInstallReport,String>{
    let version=provider.latest_project_version(project)?.ok_or(crate::locale::tr("У модпака нет доступных версий"))?;
    install_modrinth_pack_version(paths,provider,project,&version,progress)
}
pub fn install_modrinth_pack_version(paths:&AppPaths,provider:&ModrinthProvider,project:&str,version:&ProjectVersion,progress:&mut dyn FnMut(String,i32))->Result<ModpackInstallReport,String>{
    let _download=crate::downloads::Scope::new(crate::locale::tr("Установка онлайн-сборки"));crate::downloads::check()?;
    if version.project_id!=project{return Err(crate::locale::tr("Версия принадлежит другому проекту").into());}
    let file=primary(version)?;
    if file.hashes.sha512.len()!=128||!file.hashes.sha512.bytes().all(|c|c.is_ascii_hexdigit()){return Err(crate::locale::tr("У .mrpack нет корректной SHA-512").into());}
    let key=hex::encode(Sha256::digest(format!("{}:{}",version.id,file.hashes.sha512).as_bytes()));
    let archive_path=paths.cache.join("mrpack").join(key).join("pack.mrpack");
    let cached=archive_path.is_file()&&ModrinthProvider::sha512_path(&archive_path).is_ok_and(|h|h.eq_ignore_ascii_case(&file.hashes.sha512));
    if !cached {
        progress(crate::locale::formatted("Загружаем выпуск {}…", &[format!("{}", version.version_number)], &[]),3);
        provider.download_verified_progress(&file.url,Some(&file.hashes.sha512),None,&archive_path,&mut|done,total|{
            let percent=total.filter(|n|*n>0).map(|n|3+(done.saturating_mul(17)/n).min(17) as i32).unwrap_or(8);progress(crate::locale::tr("Скачиваем выбранный .mrpack…").into(),percent);
        })?;
    }
    let mut archive=ZipArchive::new(File::open(&archive_path).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    let index=read_index(&mut archive)?;version_matches_index(version,&index)?;
    let minecraft=index.dependencies["minecraft"].clone();let(loader,loader_version)=loader_from_dependencies(&index.dependencies);
    let id=Uuid::new_v4();fs::create_dir_all(&paths.instances).map_err(|e|e.to_string())?;
    let instance_root=paths.instances.join(id.to_string());fs::create_dir(&instance_root).map_err(|e|e.to_string())?;
    let mut rollback=NewInstance{path:instance_root.clone(),committed:false};let game_dir=instance_root.join("game");fs::create_dir(&game_dir).map_err(|e|e.to_string())?;
    let mut downloaded_files=0;let mut skipped_server_only=0;
    for (position,entry) in index.files.iter().enumerate(){
        crate::downloads::check()?;
        if entry.env.as_ref().is_some_and(|e|e.client.eq_ignore_ascii_case("unsupported")){skipped_server_only+=1;continue}
        let relative=safe_relative_path(&entry.path)?;let url=entry.downloads.first().ok_or_else(||crate::locale::formatted("Нет URL: {}", &[format!("{}", entry.path)], &[]))?;
        provider.download_verified_progress(url,entry.hashes.sha512.as_deref(),entry.hashes.sha1.as_deref(),&game_dir.join(relative),&mut|done,total|{
            let fraction=total.filter(|n|*n>0).map(|n|done.saturating_mul(1000)/n).unwrap_or(0);
            let percent=25+(((position as u64*1000+fraction)*65)/(index.files.len().max(1) as u64*1000)).min(65) as i32;
            progress(crate::locale::formatted("Файл {}/{} · {}", &[format!("{}", position+1), format!("{}", index.files.len()), format!("{}", entry.path)], &[]),percent);
        })?;downloaded_files+=1;
    }
    progress(crate::locale::tr("Устанавливаем встроенные файлы и миры…").into(),94);
    let mut extracted=0u64;extract_override_tree(&mut archive,"overrides/",&game_dir,&mut extracted)?;
    extract_override_tree(&mut archive,"client-overrides/",&game_dir,&mut extracted)?;
    let mut instance=Instance{id,name:index.name,minecraft_version:minecraft,loader,loader_version,game_dir,icon_path:None,java_path:None,memory_mb:4096,launch:LaunchSettings::imported(4096,None),source:InstanceSource::Native,mods:vec![]};
    instance.mods=scan_mod_directory(&instance.game_dir.join("mods")).map_err(|e|e.to_string())?;
    let metadata=serde_json::json!({"project_id":project,"version_id":version.id,"version_number":version.version_number,"mrpack_version_id":index.version_id,"summary":index.summary,"downloaded_files":downloaded_files,"skipped_server_only":skipped_server_only,"minecraft_version":instance.minecraft_version,"loader":instance.loader,"loader_version":instance.loader_version});
    fs::write(instance_root.join("modrinth-pack.json"),serde_json::to_vec_pretty(&metadata).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    crate::downloads::check()?;
    save_instance(paths,&instance).map_err(|e|e.to_string())?;rollback.committed=true;
    progress(crate::locale::tr("Выбранная версия сборки установлена").into(),100);Ok(ModpackInstallReport{instance,downloaded_files,skipped_server_only})
}
struct NewInstance{path:PathBuf,committed:bool}
impl Drop for NewInstance{fn drop(&mut self){if !self.committed {let _=fs::remove_dir_all(&self.path);}}}
fn loader_from_dependencies(dependencies:&BTreeMap<String,String>)->(LoaderKind,Option<String>){
    for(key,kind)in[("fabric-loader",LoaderKind::Fabric),("quilt-loader",LoaderKind::Quilt),("forge",LoaderKind::Forge),("neoforge",LoaderKind::NeoForge)]{if let Some(version)=dependencies.get(key){let normalized=crate::import::metadata::normalize_loader_version(&kind,version,dependencies.get("minecraft").map(String::as_str).unwrap_or(""));return(kind,normalized)}}
    (LoaderKind::Vanilla,None)
}
fn safe_relative_path(value:&str)->Result<PathBuf,String>{
    let normalized=value.replace('\\',"/");let path=Path::new(&normalized);
    if normalized.is_empty()||normalized.contains(':')||path.is_absolute()||normalized.split('/').any(|s|s==".."||s=="."||s.is_empty()||s.ends_with(['.',' '])){
        return Err(crate::locale::formatted("Небезопасный путь внутри modpack: {value}", &[], &[("value", format!("{}", value))]));
    }
    for segment in normalized.split('/') {
        let stem=segment.split('.').next().unwrap_or("").to_ascii_uppercase();
        if matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL") || ((stem.starts_with("COM")||stem.starts_with("LPT"))&&stem.len()==4&&matches!(stem.as_bytes()[3],b'1'..=b'9')) {return Err(crate::locale::tr("Зарезервированное имя Windows внутри сборки").into());}
    }
    Ok(path.to_path_buf())
}
fn extract_override_tree<R:Read+Seek>(archive:&mut ZipArchive<R>,prefix:&str,destination:&Path,extracted:&mut u64)->Result<(),String>{
    for index in 0..archive.len(){
        crate::downloads::check()?;
        let mut entry=archive.by_index(index).map_err(|e|e.to_string())?;let name=entry.name().replace('\\',"/");
        let Some(relative)=name.strip_prefix(prefix).filter(|p|!p.is_empty())else{continue};
        if entry.unix_mode().is_some_and(|m|m&0o170000==0o120000){return Err(crate::locale::tr("Символическая ссылка в overrides запрещена").into());}
        let path=safe_relative_path(relative.trim_end_matches('/'))?;let target=destination.join(path);
        if entry.is_dir(){fs::create_dir_all(target).map_err(|e|e.to_string())?;continue}
        *extracted=extracted.checked_add(entry.size()).ok_or(crate::locale::tr("Размер overrides переполнен"))?;
        if *extracted>OVERRIDE_LIMIT||entry.size()>2*1024*1024*1024{return Err(crate::locale::tr("Превышен лимит распаковки overrides").into());}
        if let Some(parent)=target.parent(){fs::create_dir_all(parent).map_err(|e|e.to_string())?;}
        let expected=entry.size();let mut output=File::create(target).map_err(|e|e.to_string())?;
        let actual=std::io::copy(&mut entry.by_ref().take(expected+1),&mut output).map_err(|e|e.to_string())?;
        if actual!=expected{return Err(crate::locale::tr("Повреждён встроенный файл сборки").into());}output.flush().map_err(|e|e.to_string())?;
    }
    Ok(())
}
