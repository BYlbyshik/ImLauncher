//! First-party release catalogue. File identity comes from the manifest and is rechecked before install.
use std::{fs,io::Write,path::{Path,PathBuf}};
use serde::Deserialize;
use sha2::{Digest,Sha256};
use crate::core::{models::LoaderKind,paths::AppPaths};
use super::{Release,Payload};
pub const MANIFEST_URL:&str="https://imcraft.ru/files/imtrust/manifest-v1.json";
const MAX_FILE:u64=512*1024*1024;
#[derive(Clone,Debug,Deserialize)]pub struct File {pub file:String,pub path:String,pub sha512:String,pub bytes:u64}
fn available()->bool{true}
#[derive(Deserialize)]struct Entry{#[serde(default)]version:String,minecraft:String,loader:String,#[serde(default)]files:Vec<File>,#[serde(default="available")]available:bool}
#[derive(Deserialize)]struct Manifest{format:u32,releases:Vec<Entry>}
#[derive(Clone,Debug)]pub struct Published{pub release:Release,pub files:Vec<File>,base:url::Url}
pub struct Catalogue{pub releases:Vec<Published>,pub notice:String}
impl Catalogue{pub fn for_instance(&self,i:&crate::core::models::Instance)->Option<&Published>{self.releases.iter().find(|p|p.release.minecraft==i.minecraft_version&&p.release.loader==i.loader)}}
fn base_url(manifest:&str)->Result<url::Url,String>{
 let url=url::Url::parse(manifest).map_err(|_|crate::locale::tr("Некорректный адрес списка ImTrust"))?;
 let host=url.host_str().unwrap_or("");
 if !((url.scheme()=="https"&&host=="imcraft.ru")||(url.scheme()=="http"&&matches!(host,"127.0.0.1"|"localhost"|"[::1]")))||url.username()!=""||url.password().is_some()||url.query().is_some()||url.fragment().is_some(){return Err(crate::locale::tr("Список ImTrust должен находиться на imcraft.ru").into());}
 url.join(".").map_err(|e|e.to_string())
}
pub fn parse(bytes:&[u8],manifest_url:&str)->Result<Vec<Published>,String>{
 if bytes.len()>1024*1024{return Err(crate::locale::tr("Список ImTrust слишком большой").into())}
 let base=base_url(manifest_url)?;let manifest:Manifest=serde_json::from_slice(bytes.strip_prefix(&[239,187,191]).unwrap_or(bytes)).map_err(|e|crate::locale::formatted("Некорректный список ImTrust: {e}", &[], &[("e", format!("{}", e))]))?;
 if manifest.format!=1||manifest.releases.len()>128{return Err(crate::locale::tr("Неподдерживаемый формат списка ImTrust").into())}
 let mut seen=std::collections::BTreeSet::new();let mut releases=vec![];
 for entry in manifest.releases{
  let loader=match entry.loader.to_ascii_lowercase().as_str(){"fabric"=>LoaderKind::Fabric,"forge"=>LoaderKind::Forge,"neoforge"|"neo_forge"=>LoaderKind::NeoForge,_=>return Err(crate::locale::tr("Неизвестный загрузчик в списке ImTrust").into())};let slug=loader.modrinth_slug().filter(|s|matches!(*s,"fabric"|"forge"|"neoforge")).ok_or(crate::locale::tr("Неизвестный загрузчик в списке ImTrust"))?;
  if !crate::import::metadata::is_game_version(&entry.minecraft)||!seen.insert((entry.minecraft.clone(),slug.to_string())){return Err(crate::locale::tr("Некорректный или повторяющийся выпуск ImTrust").into())}
  if !entry.available{continue}
  if entry.version.trim().is_empty()||entry.version.len()>96||entry.files.is_empty()||entry.files.len()>16{return Err(crate::locale::tr("Некорректный состав выпуска ImTrust").into())}
  let mut names=std::collections::BTreeSet::new();
  for file in &entry.files{
   let expected=format!("clients/{}/{slug}/{}",entry.minecraft,file.file);
   if !super::safe_name(&file.file)||!names.insert(file.file.to_lowercase())||file.path!=expected||file.bytes==0||file.bytes>MAX_FILE||file.sha512.len()!=128||!file.sha512.bytes().all(|c|c.is_ascii_hexdigit()){return Err(crate::locale::tr("Некорректный путь, размер или SHA-512 файла ImTrust").into())}
  }
  let release=Release{version:entry.version,minecraft:entry.minecraft,loader,files:entry.files.iter().map(|f|Payload{file:f.file.clone(),sha512:f.sha512.clone()}).collect()};
  releases.push(Published{release,files:entry.files,base:base.clone()});
 }
 Ok(releases)
}
pub fn catalogue(paths:&AppPaths,manifest_url:&str)->Result<Catalogue,String>{
 base_url(manifest_url)?;
 let key=hex::encode(Sha256::digest(manifest_url.as_bytes()));let cache=paths.cache.join("imtrust-releases").join(format!("{key}.json"));
 let response=crate::network::stream::bytes(manifest_url,"ImLauncher ImTrust Installer",&[],&[("Cache-Control".into(),"no-cache".into())],None,1024*1024).and_then(|reply|{
  if reply.status==404{return Err(crate::locale::tr("Список ImTrust ещё не опубликован на сайте. После загрузки файлов нажми «Обновить».").into())}
  if reply.status!=200{return Err(crate::locale::formatted("Сайт ImCraft вернул HTTP {}", &[format!("{}", reply.status)], &[]))}
  let releases=parse(&reply.body,manifest_url)?;
  crate::core::files::atomic_write(&cache,&reply.body).map_err(|e|crate::locale::formatted("Не удалось сохранить список ImTrust: {e}", &[], &[("e", format!("{}", e))]))?;Ok(releases)
 });
 match response{
  Ok(releases)=>Ok(Catalogue{releases,notice:String::new()}),
  Err(error)=>{
   if crate::downloads::is_cancelled_error(&error){return Err(error)}
   let cached=fs::metadata(&cache).ok().filter(|m|m.len()<=1024*1024).and_then(|_|fs::read(&cache).ok()).and_then(|b|parse(&b,manifest_url).ok());
   if let Some(releases)=cached{Ok(Catalogue{releases,notice:crate::locale::formatted("Сайт недоступен; используется последний проверенный список. {error}", &[], &[("error", format!("{}", error))])})}else{Err(error)}
  }
 }
}
fn verified(path:&Path,file:&File)->bool{fs::metadata(path).ok().is_some_and(|m|m.len()==file.bytes)&&crate::content::modrinth::ModrinthProvider::sha512_path(path).ok().is_some_and(|v|v.eq_ignore_ascii_case(&file.sha512))}
pub fn download(paths:&AppPaths,published:&Published,progress:&mut dyn FnMut(String,u64,Option<u64>))->Result<PathBuf,String>{
 let _scope=crate::downloads::Scope::new(crate::locale::tr("Загрузка ImTrust с imcraft.ru"));crate::downloads::check()?;
 let identity=format!("{}|{}|{}|{}",published.release.minecraft,published.release.loader.label(),published.release.version,published.files.iter().map(|f|format!("{}:{}:{}",f.file,f.sha512,f.bytes)).collect::<Vec<_>>().join("|"));
 let base=paths.cache.join("imtrust-downloads").join(hex::encode(Sha256::digest(identity.as_bytes())));fs::create_dir_all(&base).map_err(|e|e.to_string())?;
 for file in &published.files{
  crate::downloads::check()?;let destination=base.join(&file.file);
  if verified(&destination,file){continue}
  let url=published.base.join(&file.path).map_err(|e|e.to_string())?;let temp=base.join(format!("{}.part",uuid::Uuid::new_v4()));
  let result=(||{
   let mut out=fs::File::create(&temp).map_err(|e|e.to_string())?;
   crate::network::stream::download_limited(url.as_str(),"ImLauncher ImTrust Installer",&mut out,file.bytes,&mut|done,total|progress(file.file.clone(),done,total))?;
   out.flush().map_err(|e|e.to_string())?;out.sync_all().map_err(|e|e.to_string())?;drop(out);crate::downloads::check()?;
   if !verified(&temp,file){return Err(crate::locale::formatted("Размер или SHA-512 не совпали: {}. Установка отменена.", &[format!("{}", file.file)], &[]))}
   fs::rename(&temp,&destination).map_err(|e|e.to_string())?;Ok::<_,String>(())
  })();
  if result.is_err(){let _=fs::remove_file(&temp);}result?;
 }
 crate::downloads::check()?;Ok(base)
}
