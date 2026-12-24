//! Self-contained, version-locked pack recipes. No hosting or personal account data.
pub mod ui;
pub mod portable;
mod presentation;
mod loader;
use std::{collections::{HashMap,HashSet},fs,io::{Read,Write},path::{Path,PathBuf}};
use base64::{Engine as _,engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::{Serialize,Deserialize};
use sha2::{Digest,Sha512};
use crate::core::{models::{Instance,LoaderKind,InstanceSource},paths::AppPaths,config::{ContentSettings,save_instance}};
use crate::content::modrinth::{ModrinthProvider,ProjectVersion};
const PREFIX:&str="imlauncher://pack/v1/";
const MAX_JSON:u64=8*1024*1024;
const MAX_FILE:u64=1024*1024*1024;
const MAX_TOTAL:u64=16*1024*1024*1024;
const MAX_FILES:usize=20000;

#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Recipe{pub format:u32,pub name:String,pub minecraft:String,pub loader:LoaderKind,pub loader_version:Option<String>,#[serde(default)]pub resource_pack_order:Vec<String>,#[serde(default)]pub legacy_shader_pack:Option<String>,pub files:Vec<RecipeFile>}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct RecipeFile{pub path:String,pub size:u64,pub sha512:String,#[serde(default,skip_serializing_if="Option::is_none")]pub source:Option<Source>,#[serde(default,skip_serializing_if="Option::is_none")]pub inline:Option<String>}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Source{pub project:String,pub version:String,pub url:String,#[serde(default)] pub version_name:String,#[serde(default)] pub title:String,#[serde(default,skip_serializing_if="String::is_empty")] pub icon:String}
#[derive(Clone)]pub struct Export{pub recipe:Recipe,pub link:String,pub directory:PathBuf,pub excluded:Vec<String>,pub lookup_warning:Option<String>}

fn hash(bytes:&[u8])->String{hex::encode(Sha512::digest(bytes))}
fn file_hash(path:&Path)->Result<String,String>{ModrinthProvider::sha512_path(path)}
fn private_path(raw:&str)->bool{
    let p=raw.to_ascii_lowercase();
    let parts=p.split('/').collect::<Vec<_>>();
    let settings=["config/","defaultconfigs/","scripts/","kubejs/"].iter().any(|prefix|p.starts_with(prefix));
    if settings&&[".pem",".key",".p12",".pfx",".jks",".keystore",".sqlite",".db"].iter().any(|ext|p.ends_with(ext)){return true}
    if settings&&parts.iter().any(|s|s.starts_with("id_rsa")||s.starts_with("id_ed25519")){return true}
    parts.iter().any(|s|s.starts_with('.')||s.ends_with(".log")||s.ends_with(".bak")||(settings&&(s.contains("account")||s.contains("credential")||s.contains("password")||s.contains("token")||s.contains("session")||s.contains("profile")||s.contains("chat_history")||s.contains("chat-history")||s.contains("waypoint")||s.contains("recentservers")||s.contains("knownservers"))))
        || p.starts_with("config/xaero")||p.starts_with("config/voicechat")||p.starts_with("config/customskinloader")||p.contains(crate::cosmetics::INTERNAL_RUNTIME_MOD_PREFIX)||p.contains(crate::cosmetics::VANILLA_SKIN_PACK_DIR.to_ascii_lowercase().as_str())
}
fn private_text(bytes:&[u8])->bool{
    let Ok(text)=std::str::from_utf8(bytes)else{return false};
    if text.contains("-----BEGIN ")&&text.contains("PRIVATE KEY-----"){return true}
    let re=regex::Regex::new(r#"(?im)(?:^\s*|["'])(?:access[_-]?token|refresh[_-]?token|api[_-]?key|token|password|secret|authorization|username|playeruuid|last[_-]?server|server[_-]?(?:ip|address)|email|private[_-]?key|client[_-]?secret)["']?\s*[:=]\s*[^\s\r\n#]+"#).unwrap();
    re.is_match(text)
}
fn valid_path(path:&str)->bool{
    let lower=path.to_ascii_lowercase();
    crate::imlink::sanitize_pack_path(path).is_some()&&!private_path(path)&&path==path.replace('\\',"/")&&!path.split('/').any(|p|p.ends_with('.')||p.ends_with(' ')||p.contains(':')||["con","prn","aux","nul","com1","lpt1"].contains(&p.split('.').next().unwrap_or("").to_ascii_lowercase().as_str()))
        &&!lower.ends_with(".lnk")&&!lower.ends_with(".url")
}
fn source_url(url:&str)->bool{url::Url::parse(url).is_ok_and(|u|u.scheme()=="https"&&u.host_str()==Some("cdn.modrinth.com")&&u.username().is_empty()&&u.password().is_none()&&u.port().is_none()&&u.path().starts_with("/data/"))}
fn pack_exists(r:&Recipe,folder:&str,name:&str)->bool{!name.is_empty()&&name.len()<=255&&!name.contains(['/', '\\', ':'])&&!name.chars().any(char::is_control)&&r.files.iter().any(|f|{let p=format!("{folder}/{name}");f.path==p||f.path.starts_with(&(p+"/"))})}
fn resource_selection(r:&Recipe,value:&str)->bool{value=="vanilla"||value=="mod_resources"||value.strip_prefix("mod/").is_some_and(|s|!s.is_empty()&&s.chars().all(|c|c.is_ascii_alphanumeric()||"_-".contains(c)))||value.strip_prefix("file/").is_some_and(|s|pack_exists(r,"resourcepacks",s))}
pub fn validate(r:&Recipe)->Result<(),String>{
    if r.format!=1||r.name.trim().is_empty()||r.name.chars().count()>128||r.name.chars().any(char::is_control)||r.minecraft.is_empty()||r.minecraft.len()>64||r.minecraft.contains("..")||r.minecraft.ends_with('.')||!r.minecraft.chars().any(|c|c.is_ascii_digit())||!r.minecraft.chars().all(|c|c.is_ascii_alphanumeric()||"._-".contains(c))||r.files.len()>MAX_FILES{return Err(crate::locale::tr("Некорректная ссылка сборки").into())}
    let pinned_loader = r.loader_version.as_deref().is_some_and(|version| {
        version.len() <= 96
            && version.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-+".contains(&byte))
            && loader::exact_version(&r.loader, &r.minecraft, version).is_some()
    });
    if r.loader == LoaderKind::Unknown || (r.loader != LoaderKind::Vanilla && !pinned_loader) {
        return Err(crate::locale::tr("В ссылке не закреплена точная версия загрузчика").into());
    }
    let mut seen=HashSet::new();let mut total=0u64;
    if r.resource_pack_order.len()>1000||r.resource_pack_order.iter().any(|v|!resource_selection(r,v))||r.legacy_shader_pack.as_deref().is_some_and(|v|v!="OFF"&&!pack_exists(r,"shaderpacks",v)){return Err(crate::locale::tr("Недопустимый выбранный пак или шейдер").into())}
    for f in &r.files{
        total=total.checked_add(f.size).ok_or(crate::locale::tr("Слишком большой состав сборки"))?;
        if !valid_path(&f.path)||!seen.insert(f.path.to_ascii_lowercase())||f.size>MAX_FILE||total>MAX_TOTAL||f.sha512.len()!=128||!f.sha512.chars().all(|c|c.is_ascii_hexdigit())||f.source.is_some()&&f.inline.is_some(){return Err(crate::locale::formatted("Некорректный файл: {}", &[format!("{}", f.path)], &[]))}
        if let Some(s)=&f.source{if !source_url(&s.url)||s.project.is_empty()||s.project.len()>64||s.version.is_empty()||s.version.len()>64||s.version_name.chars().count()>256||s.version_name.chars().any(char::is_control)||s.title.chars().count()>128||s.title.chars().any(char::is_control)||s.icon.len()>24*1024{return Err(crate::locale::tr("Недопустимый источник файла").into())}}
        if let Some(value)=&f.inline{
            if value.len()>512*1024||!f.path.starts_with("config/")&&!f.path.starts_with("defaultconfigs/")&&!f.path.starts_with("kubejs/")&&!f.path.starts_with("scripts/"){return Err(crate::locale::tr("Недопустимое встроенное содержимое").into())}
            let b=B64.decode(value).map_err(|_|crate::locale::tr("Повреждён встроенный файл"))?;if b.len() as u64!=f.size||hash(&b)!=f.sha512||private_text(&b){return Err(crate::locale::tr("Не совпадает встроенный файл или обнаружены личные настройки").into())}
        }
    }
    Ok(())
}
pub fn encode(r:&Recipe)->Result<String,String>{
    validate(r)?;let bytes=serde_json::to_vec(r).map_err(|e|e.to_string())?;if bytes.len() as u64>MAX_JSON{return Err(crate::locale::tr("Состав сборки слишком велик для ссылки").into())}
    let mut z=flate2::write::ZlibEncoder::new(Vec::new(),flate2::Compression::best());z.write_all(&bytes).map_err(|e|e.to_string())?;
    Ok(format!("{PREFIX}{}",B64.encode(z.finish().map_err(|e|e.to_string())?)))
}
pub fn decode(link:&str)->Result<Recipe,String>{
    let raw=link.trim().strip_prefix(PREFIX).ok_or(crate::locale::tr("Нужна ссылка imlauncher://pack/v1/…"))?;if raw.len()>2*1024*1024{return Err(crate::locale::tr("Ссылка слишком длинная").into())}
    let bytes=B64.decode(raw).map_err(|_|crate::locale::tr("Повреждённая ссылка"))?;let mut json=Vec::new();flate2::read::ZlibDecoder::new(bytes.as_slice()).take(MAX_JSON+1).read_to_end(&mut json).map_err(|e|e.to_string())?;
    if json.len() as u64>MAX_JSON{return Err(crate::locale::tr("Ссылка превышает допустимый размер").into())}
    let r:Recipe=serde_json::from_slice(&json).map_err(|e|crate::locale::formatted("Не читается состав сборки: {e}", &[], &[("e", format!("{}", e))]))?;validate(&r)?;Ok(r)
}
pub fn extras(r:&Recipe)->usize{r.files.iter().filter(|f|f.source.is_none()&&f.inline.is_none()).count()}

pub fn export(paths:&AppPaths,instance:&Instance,settings:&ContentSettings,output:&Path,progress:impl Fn(&str))->Result<Export,String>{
    let instance=loader::pin(paths,instance,&progress)?;
    let mut exported=export_using(&instance,output,&progress,|hashes|{
        let mut result=HashMap::new();let mut last_error=None;
        for chunk in hashes.chunks(100){
            crate::downloads::check()?;
            let response=crate::network::stream::json::<HashMap<String,ProjectVersion>>(
                &format!("{}/version_files",settings.active_api_base().trim_end_matches('/')),&settings.user_agent,&[],
                Some(&serde_json::json!({"hashes":chunk,"algorithm":"sha512"})));
            match response {Ok(rows)=>result.extend(rows),Err(error)=>{crate::downloads::check()?;last_error=Some(error);}}
        }
        if result.is_empty(){if let Some(error)=last_error{return Err(error)}}
        Ok(result)
    })?;
    presentation::enrich(&mut exported.recipe,&instance.game_dir,settings,&output.parent().unwrap_or(output).join("cache"))?;
    exported.link=encode(&exported.recipe)?;
    fs::write(exported.directory.join("manifest.json"),serde_json::to_vec_pretty(&exported.recipe).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    Ok(exported)
}
pub(crate) fn export_using(instance:&Instance,output:&Path,progress:impl Fn(&str),lookup:impl Fn(&[String])->Result<HashMap<String,ProjectVersion>,String>)->Result<Export,String>{
    let mut recipe=Recipe{format:1,name:instance.name.clone(),minecraft:instance.minecraft_version.clone(),loader:instance.loader.clone(),loader_version:instance.loader_version.clone(),resource_pack_order:vec![],legacy_shader_pack:None,files:vec![]};validate(&recipe)?;
    let root=instance.game_dir.canonicalize().map_err(|e|e.to_string())?;let mut excluded=Vec::new();let mut inline_total=0usize;
    progress(crate::locale::tr("Читаем файлы и фиксируем контрольные суммы…"));
    for folder in ["mods","resourcepacks","shaderpacks","config","defaultconfigs","kubejs","scripts"]{
        for e in walkdir::WalkDir::new(root.join(folder)).follow_links(false).sort_by_file_name(){crate::downloads::check()?;let e=match e{Ok(e)=>e,Err(e)if e.io_error().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound)=>continue,Err(e)=>return Err(e.to_string())};
            if !e.file_type().is_file()||e.path_is_symlink(){continue}
            let path=e.path().strip_prefix(&root).map_err(|e|e.to_string())?.to_string_lossy().replace('\\',"/");
            if !valid_path(&path){excluded.push(path);continue}
            if !e.path().canonicalize().map_err(|e|e.to_string())?.starts_with(&root){return Err(crate::locale::tr("Файл выходит за пределы сборки").into())}
            let before=e.metadata().map_err(|e|e.to_string())?;let size=before.len();if size>MAX_FILE||recipe.files.len()>=MAX_FILES{return Err(crate::locale::tr("Слишком большой состав сборки").into())}
            let config=matches!(folder,"config"|"defaultconfigs"|"kubejs"|"scripts");
            if config&&size>8*1024*1024{excluded.push(path);continue}
            let bytes=if config{Some(fs::read(e.path()).map_err(|e|e.to_string())?)}else{None};
            if bytes.as_deref().is_some_and(private_text){excluded.push(path);continue}
            let inline=bytes.as_ref().filter(|b|b.len()<=32*1024&&inline_total+b.len()<=128*1024).map(|b|{inline_total+=b.len();B64.encode(b)});
            let sha512=file_hash(e.path())?;let after=fs::metadata(e.path()).map_err(|e|e.to_string())?;
            if before.len()!=after.len()||before.modified().ok()!=after.modified().ok(){return Err(crate::locale::formatted("Файл изменился во время создания ссылки: {path}. Повтори после сохранения настроек игры.", &[], &[("path", format!("{}", path))]))}
            recipe.files.push(RecipeFile{path,size,sha512,source:None,inline});
        }
    }
    if let Ok(options)=fs::read_to_string(root.join("options.txt")){if let Some(value)=options.lines().find_map(|s|s.strip_prefix("resourcePacks:")){if let Ok(order)=serde_json::from_str::<Vec<String>>(value){recipe.resource_pack_order=order.into_iter().filter(|s|resource_selection(&recipe,s)).collect();}}}
    if let Ok(options)=fs::read_to_string(root.join("optionsshaders.txt")){recipe.legacy_shader_pack=options.lines().find_map(|s|s.strip_prefix("shaderPack=").or_else(||s.strip_prefix("ofShaderPack="))).filter(|v|*v=="OFF"||pack_exists(&recipe,"shaderpacks",v)).map(str::to_owned);}
    progress(crate::locale::tr("Определяем точные версии модов, паков и шейдеров…"));
    let hashes=recipe.files.iter().filter(|f|["mods/","resourcepacks/","shaderpacks/"].iter().any(|p|f.path.starts_with(p))).map(|f|f.sha512.clone()).collect::<Vec<_>>();
    let (versions,warning)=match lookup(&hashes){Ok(v)=>(v,None),Err(e)=>(HashMap::new(),Some(crate::locale::formatted("Каталог недоступен: {e}. Файлы можно передать в дополнительном архиве.", &[], &[("e", format!("{}", e))])))};
    for f in &mut recipe.files{if let Some(v)=versions.get(&f.sha512){if let Some(file)=v.files.iter().find(|s|s.hashes.sha512.eq_ignore_ascii_case(&f.sha512)&&source_url(&s.url)){f.source=Some(Source{project:v.project_id.clone(),version:v.id.clone(),url:file.url.clone(),version_name:v.version_number.clone(),title:String::new(),icon:String::new()});}}}
    let link=encode(&recipe)?;let directory=output.join(format!("pack-{}",uuid::Uuid::new_v4()));fs::create_dir_all(&directory).map_err(|e|e.to_string())?;
    fs::write(directory.join(crate::locale::tr("Ссылка.impack")),&link).map_err(|e|e.to_string())?;
    fs::write(directory.join("manifest.json"),serde_json::to_vec_pretty(&recipe).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    Ok(Export{recipe,link,directory,excluded,lookup_warning:warning})
}

pub fn archive(export:&Export,root:&Path)->Result<PathBuf,String>{
    validate(&export.recipe)?;let path=export.directory.join(crate::locale::tr("Дополнительные файлы.zip"));let temp=export.directory.join("extras.partial");
    let result=(||{
        let mut z=zip::ZipWriter::new(fs::File::create(&temp).map_err(|e|e.to_string())?);
        let manifest=serde_json::to_vec(&export.recipe).map_err(|e|e.to_string())?;
        z.start_file("imlauncher-pack.json",zip::write::SimpleFileOptions::default()).map_err(|e|e.to_string())?;z.write_all(&manifest).map_err(|e|e.to_string())?;
        let canonical=root.canonicalize().map_err(|e|e.to_string())?;
        for f in export.recipe.files.iter().filter(|f|f.source.is_none()&&f.inline.is_none()){
            let source=root.join(&f.path).canonicalize().map_err(|e|e.to_string())?;if !source.starts_with(&canonical)||file_hash(&source)?!=f.sha512{return Err(crate::locale::formatted("Файл изменился после создания ссылки: {}. Создай ссылку заново.", &[format!("{}", f.path)], &[]))}
            z.start_file(&f.path,zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).map_err(|e|e.to_string())?;std::io::copy(&mut fs::File::open(source).map_err(|e|e.to_string())?,&mut z).map_err(|e|e.to_string())?;
        }
        z.finish().map_err(|e|e.to_string())?;fs::rename(&temp,&path).map_err(|e|e.to_string())?;Ok(path.clone())
    })();if result.is_err(){let _=fs::remove_file(temp);}result
}

pub(crate) fn archive_entries(path:Option<&Path>,r:&Recipe)->Result<HashMap<String,usize>,String>{
    let mut entries=HashMap::new();if extras(r)==0{return Ok(entries)}
    let path=path.ok_or(crate::locale::tr("Для точной копии выбери дополнительный архив отправителя"))?;
    let mut z=zip::ZipArchive::new(fs::File::open(path).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    if z.len()>MAX_FILES+1{return Err(crate::locale::tr("Слишком много файлов в архиве").into())}
    let mut header=Vec::new();z.by_name("imlauncher-pack.json").map_err(|_|crate::locale::tr("Это не дополнительный архив ImLauncher"))?.take(MAX_JSON+1).read_to_end(&mut header).map_err(|e|e.to_string())?;
    if header.len() as u64>MAX_JSON||serde_json::from_slice::<Recipe>(&header).ok().and_then(|v|encode(&v).ok()).as_deref()!=Some(encode(r)?.as_str()){return Err(crate::locale::tr("Архив относится к другой ссылке или составу сборки").into())}
    let expected=r.files.iter().filter(|f|f.source.is_none()&&f.inline.is_none()).map(|f|(f.path.as_str(),f)).collect::<HashMap<_,_>>();
    let mut seen=HashSet::new();
    let mut headers=0;
    for i in 0..z.len(){let mut f=z.by_index(i).map_err(|e|e.to_string())?;if f.name()=="imlauncher-pack.json"{headers+=1;if headers>1{return Err(crate::locale::tr("Дубликат описания в архиве").into())}continue}let spec=expected.get(f.name()).ok_or(crate::locale::tr("В архиве есть посторонний файл"))?;
        if !seen.insert(spec.path.clone())||f.is_dir()||f.unix_mode().is_some_and(|m|m&0o170000==0o120000)||f.size()!=spec.size{return Err(crate::locale::tr("Неверный файл в архиве").into())}
        let mut h=Sha512::new();let mut count=0u64;let mut buffer=[0u8;65536];let mut reader=f.by_ref().take(spec.size+1);
        loop{crate::downloads::check()?;let n=reader.read(&mut buffer).map_err(|e|e.to_string())?;if n==0{break}count+=n as u64;h.update(&buffer[..n]);}
        if count!=spec.size||hex::encode(h.finalize())!=spec.sha512{return Err(crate::locale::formatted("Повреждён дополнительный файл: {}", &[format!("{}", spec.path)], &[]))}entries.insert(spec.path.clone(),i);
    }
    if entries.len()!=expected.len(){return Err(crate::locale::tr("В архиве не хватает файлов для точной копии").into())}Ok(entries)
}

pub fn import(paths:&AppPaths,recipe:&Recipe,extra:Option<&Path>,settings:&ContentSettings,progress:impl Fn(&str))->Result<Instance,String>{
    import_using(paths,recipe,extra,progress,|file,path|{
        let source=file.source.as_ref().ok_or(crate::locale::tr("Нет источника"))?;
        let count=crate::network::stream::download_to_path(&source.url,&settings.user_agent,path,file.size,&mut |_,_|{})?;
        if count!=file.size{return Err(crate::locale::formatted("Неполный файл: {}",&[file.path.clone()],&[]))}
        Ok(())
    })
}
pub(crate) fn import_using(paths:&AppPaths,recipe:&Recipe,extra:Option<&Path>,progress:impl Fn(&str),fetch:impl Fn(&RecipeFile,&Path)->Result<(),String>)->Result<Instance,String>{
    validate(recipe)?;let entries=archive_entries(extra,recipe)?;
    let mut archive=if entries.is_empty(){None}else{Some(zip::ZipArchive::new(fs::File::open(extra.ok_or(crate::locale::tr("Нет архива"))?).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?)};
    let id=uuid::Uuid::new_v4();let base=paths.instances.join(id.to_string());let game=base.join("game");fs::create_dir_all(&game).map_err(|e|e.to_string())?;
    let result=(||{
        for (index,f) in recipe.files.iter().enumerate(){crate::downloads::check()?;progress(&crate::locale::formatted("Файл {}/{}: {}", &[format!("{}", index+1), format!("{}", recipe.files.len()), format!("{}", f.path)], &[]));let dest=game.join(&f.path);fs::create_dir_all(dest.parent().ok_or(crate::locale::tr("Нет папки файла"))?).map_err(|e|e.to_string())?;
            if let Some(b)=&f.inline{fs::write(&dest,B64.decode(b).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?}else if f.source.is_some(){fetch(f,&dest)?}else{let mut source=archive.as_mut().ok_or(crate::locale::tr("Нет архива"))?.by_index(*entries.get(&f.path).ok_or(crate::locale::tr("Нет дополнительного файла"))?).map_err(|e|e.to_string())?;crate::network::copy_download(&mut source.by_ref().take(f.size+1),&mut fs::File::create(&dest).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;}
            if fs::metadata(&dest).map_err(|e|e.to_string())?.len()!=f.size||file_hash(&dest)?!=f.sha512{return Err(crate::locale::formatted("Контрольная сумма не совпала: {}", &[format!("{}", f.path)], &[]))}
        }
        let mut instance=Instance{id,name:recipe.name.clone(),minecraft_version:recipe.minecraft.clone(),loader:recipe.loader.clone(),loader_version:recipe.loader_version.clone(),game_dir:game,icon_path:None,java_path:None,memory_mb:4096,launch:Default::default(),source:InstanceSource::Native,mods:vec![]};
        instance.mods=crate::content::scanner::scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
        if !recipe.resource_pack_order.is_empty(){fs::write(instance.game_dir.join("options.txt"),format!("resourcePacks:{}\n",serde_json::to_string(&recipe.resource_pack_order).map_err(|e|e.to_string())?)).map_err(|e|e.to_string())?;}
        if let Some(shader)=recipe.legacy_shader_pack.as_ref(){fs::write(instance.game_dir.join("optionsshaders.txt"),format!("shaderPack={shader}\n")).map_err(|e|e.to_string())?;}
        fs::write(base.join("pack-lock.json"),serde_json::to_vec_pretty(recipe).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;save_instance(paths,&instance).map_err(|e|e.to_string())?;Ok(instance)
    })();
    if result.is_err(){let root=paths.instances.canonicalize().map_err(|e|e.to_string())?;if base.canonicalize().map_err(|e|e.to_string())?.parent()==Some(root.as_path()){let _=fs::remove_dir_all(base);}}
    result
}
pub fn summary(r:&Recipe)->String{crate::locale::formatted("{}\nMinecraft {} · {} {}\nФайлов: {} · из каталога: {} · в ссылке: {} · нужен архив: {}\nВерсии и SHA-512 закреплены. Миры, скриншоты, аккаунты и личные настройки не передаются.", &[format!("{}", r.name), format!("{}", r.minecraft), format!("{}", r.loader.label()), format!("{}", r.loader_version.as_deref().unwrap_or("")), format!("{}", r.files.len()), format!("{}", r.files.iter().filter(|f|f.source.is_some()).count()), format!("{}", r.files.iter().filter(|f|f.inline.is_some()).count()), format!("{}", extras(r))], &[])}

#[cfg(test)]mod tests{
    use super::*;
    fn paths()->AppPaths{let root=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(uuid::Uuid::new_v4().to_string());let p=AppPaths{instances:root.join("instances"),cache:root.join("cache"),objects:root.join("objects"),logs:root.join("logs"),servers:root.join("servers"),runtime:root.join("runtime"),cosmetics:root.join("cosmetics"),root};p.ensure().unwrap();p}
    fn instance(p:&AppPaths)->Instance{let id=uuid::Uuid::new_v4();let game=p.instances.join(id.to_string()).join("game");fs::create_dir_all(game.join("mods")).unwrap();Instance{id,name:"Exact test".into(),minecraft_version:"1.21.1".into(),loader:LoaderKind::NeoForge,loader_version:Some("21.1.248".into()),game_dir:game,icon_path:None,java_path:None,memory_mb:8192,launch:Default::default(),source:InstanceSource::Native,mods:vec![]}}
    fn put(i:&Instance,path:&str,b:&[u8]){let p=i.game_dir.join(path);fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(p,b).unwrap();}
    fn fixture()->(AppPaths,Instance){let p=paths();let i=instance(&p);put(&i,"mods/catalog-renamed.jar",b"exact catalogue version 1");put(&i,"mods/custom.jar",b"third party");put(&i,"mods/off.jar.disabled",b"disabled mod");put(&i,"resourcepacks/custom.zip",b"custom resource pack");put(&i,"shaderpacks/custom.zip",b"custom shader");put(&i,"config/gameplay.toml",b"difficulty=3\n");(p,i)}
    fn lookup(hashes:&[String])->Result<HashMap<String,ProjectVersion>,String>{let sha=hash(b"exact catalogue version 1");assert!(hashes.contains(&sha));let value=serde_json::json!({"id":"fixed-version","project_id":"fixed-project","version_number":"old-exact","files":[{"filename":"original-name.jar","url":"https://cdn.modrinth.com/data/fixed-project/versions/fixed-version/original-name.jar","primary":true,"size":25,"hashes":{"sha512":sha}}]});Ok(HashMap::from([(sha,serde_json::from_value(value).unwrap())]))}
    #[test]fn link_preserves_loader_versions_all_bytes_paths_and_disabled_state(){
        let (p,i)=fixture();let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();let decoded=decode(&e.link).unwrap();assert_eq!(decoded.loader_version.as_deref(),Some("21.1.248"));assert_eq!(decoded.minecraft,"1.21.1");assert_eq!(extras(&decoded),4);
        let source=decoded.files.iter().find(|f|f.path=="mods/catalog-renamed.jar").unwrap().source.as_ref().unwrap();assert_eq!(source.version,"fixed-version");assert!(!source.url.contains("latest"));
        let zip=archive(&e,&i.game_dir).unwrap();let dest=paths();let created=import_using(&dest,&decoded,Some(&zip),|_|{},|f,p|{assert_eq!(f.source.as_ref().unwrap().version,"fixed-version");fs::write(p,b"exact catalogue version 1").map_err(|e|e.to_string())}).unwrap();
        for f in &decoded.files{assert_eq!(fs::read(i.game_dir.join(&f.path)).unwrap(),fs::read(created.game_dir.join(&f.path)).unwrap());}assert!(created.game_dir.join("mods/off.jar.disabled").exists());assert!(dest.instances.join(created.id.to_string()).join("pack-lock.json").is_file());assert_ne!(i.id,created.id);assert!(i.game_dir.join("mods/custom.jar").exists());
    }
    #[test]fn export_omits_personal_data_runtime_hooks_and_secrets_in_single_line_json(){
        let (p,i)=fixture();for (path,data) in [("saves/World/level.dat",b"world".as_slice()),("screenshots/private.png",b"photo"),("options.txt",b"personal"),("servers.dat",b"servers"),("mods/__imlauncher_runtime_test.jar",b"managed"),("config/accounts.json",b"secret"),("config/example.json",br#"{"apiKey":"secret-value","difficulty":3}"#),("config/xaero/waypoints.txt",b"private world locations")]{put(&i,path,data)}
        let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();assert_eq!(e.recipe.files.len(),6);assert!(!e.link.contains("secret-value"));assert!(!serde_json::to_string(&e.recipe).unwrap().contains("accounts"));assert!(e.excluded.iter().any(|v|v=="config/example.json"));
    }
    #[test]fn missing_wrong_or_modified_extra_archive_never_creates_partial_instance(){
        let (p,i)=fixture();let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();let dest=paths();assert!(import_using(&dest,&e.recipe,None,|_|{},|_,_|panic!()).is_err());assert_eq!(fs::read_dir(&dest.instances).unwrap().count(),0);
        let zip=archive(&e,&i.game_dir).unwrap();let mut other=e.recipe.clone();other.loader_version=Some("21.1.1".into());assert!(import_using(&dest,&other,Some(&zip),|_|{},|_,_|panic!()).unwrap_err().contains("другой ссылке"));
        put(&i,"mods/custom.jar",b"changed");assert!(archive(&e,&i.game_dir).unwrap_err().contains("изменился"));
    }
    #[test]fn corrupt_download_rolls_back_only_new_instance(){
        let (p,i)=fixture();let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();let zip=archive(&e,&i.game_dir).unwrap();let result=import_using(&p,&e.recipe,Some(&zip),|_|{},|_,p|fs::write(p,b"wrong newer version").map_err(|e|e.to_string()));assert!(result.unwrap_err().contains("Контрольная сумма"));assert!(i.game_dir.is_dir());assert_eq!(fs::read_dir(&p.instances).unwrap().count(),1);
    }
    #[test]fn corrupt_extra_bytes_are_rejected_before_creating_any_instance(){
        let (p,i)=fixture();let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();let path=e.directory.join("corrupt.zip");let mut z=zip::ZipWriter::new(fs::File::create(&path).unwrap());
        z.start_file("imlauncher-pack.json",zip::write::SimpleFileOptions::default()).unwrap();z.write_all(&serde_json::to_vec(&e.recipe).unwrap()).unwrap();
        for f in e.recipe.files.iter().filter(|f|f.source.is_none()&&f.inline.is_none()){z.start_file(&f.path,zip::write::SimpleFileOptions::default()).unwrap();let mut b=fs::read(i.game_dir.join(&f.path)).unwrap();if f.path=="mods/custom.jar"{b[0]^=1;}z.write_all(&b).unwrap();}z.finish().unwrap();
        let dest=paths();assert!(import_using(&dest,&e.recipe,Some(&path),|_|{},|_,_|panic!()).unwrap_err().contains("Повреждён"));assert_eq!(fs::read_dir(dest.instances).unwrap().count(),0);
    }
    #[test]fn bad_paths_duplicates_unpinned_loader_and_private_urls_are_rejected(){
        let (p,i)=fixture();let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();for path in ["../outside.jar","mods/../outside.jar","mods/a.exe","mods/a.lnk","mods/a:stream.jar","mods/CON.jar","config/accounts.json"]{let mut r=e.recipe.clone();r.files[0].path=path.into();assert!(encode(&r).is_err(),"{path}");}
        let mut r=e.recipe.clone();r.files.push(r.files[0].clone());assert!(encode(&r).is_err());r=e.recipe.clone();r.loader_version=None;assert!(encode(&r).is_err());r.loader_version=Some("auto".into());assert!(encode(&r).is_err());r=e.recipe.clone();r.minecraft="..".into();assert!(encode(&r).is_err());r=e.recipe;r.files[0].source.as_mut().unwrap().url="http://127.0.0.1/private".into();assert!(encode(&r).is_err());
    }
    #[test]fn offline_export_keeps_exact_files_instead_of_guessing_a_new_version(){
        let (p,i)=fixture();let e=export_using(&i,&p.root.join("exports"),|_|{},|_|Err("offline".into())).unwrap();assert!(e.lookup_warning.is_some());assert_eq!(extras(&e.recipe),5);assert!(e.recipe.files.iter().all(|f|f.source.is_none()));let zip=archive(&e,&i.game_dir).unwrap();let dest=paths();assert!(import_using(&dest,&e.recipe,Some(&zip),|_|{},|_,_|panic!("no download needed")).is_ok());
    }
    #[test]fn selected_resource_pack_order_and_shader_survive_without_personal_options(){
        let (p,i)=fixture();put(&i,"options.txt",b"resourcePacks:[\"vanilla\",\"file/custom.zip\",\"file/ImLauncher_LocalSkin\"]\nlastServer:private.example\nkey_key.forward:key.keyboard.w\n");put(&i,"optionsshaders.txt",b"shaderPack=custom.zip\nrenderResMul=2\n");
        let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();assert_eq!(e.recipe.resource_pack_order,vec!["vanilla","file/custom.zip"]);assert_eq!(e.recipe.legacy_shader_pack.as_deref(),Some("custom.zip"));let z=archive(&e,&i.game_dir).unwrap();let dest=paths();let created=import_using(&dest,&e.recipe,Some(&z),|_|{},|_,p|fs::write(p,b"exact catalogue version 1").map_err(|e|e.to_string())).unwrap();let options=fs::read_to_string(created.game_dir.join("options.txt")).unwrap();assert!(options.contains("file/custom.zip"));assert!(!options.contains("private.example"));assert!(!options.contains("key_key"));assert_eq!(fs::read_to_string(created.game_dir.join("optionsshaders.txt")).unwrap(),"shaderPack=custom.zip\n");
    }
    #[test]fn invalid_or_expanding_links_are_bounded(){assert!(decode("imlauncher://pack/v1/not valid!").is_err());let mut z=flate2::write::ZlibEncoder::new(Vec::new(),flate2::Compression::best());z.write_all(&vec![b' ';MAX_JSON as usize+1]).unwrap();assert!(decode(&format!("{PREFIX}{}",B64.encode(z.finish().unwrap()))).unwrap_err().contains("размер"));}
    #[test]fn private_keys_and_account_databases_never_enter_a_link_or_extra_archive(){
        let (p,i)=fixture();put(&i,"config/service.key",b"private bytes");put(&i,"config/state.db",b"private database");put(&i,"config/example.txt",b"-----BEGIN OPENSSH PRIVATE KEY-----\nsecret\n-----END OPENSSH PRIVATE KEY-----");let e=export_using(&i,&p.root.join("exports"),|_|{},lookup).unwrap();assert_eq!(e.recipe.files.len(),6);assert_eq!(e.excluded.len(),3);assert!(!serde_json::to_string(&e.recipe).unwrap().contains("PRIVATE KEY"));
    }
}
