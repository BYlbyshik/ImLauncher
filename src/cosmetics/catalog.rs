//! Laby catalog: one remote page per cursor; never re-downloads earlier pages.
use std::{fs,io::Read,path::PathBuf,thread,time::Duration};
use reqwest::{Url,blocking::Client};
use serde::Deserialize;
use image::{DynamicImage,ImageFormat,RgbaImage,imageops};
use crate::core::paths::AppPaths;
const USER_AGENT:&str="ImLauncher/0.2.0-beta.9 (skin catalog; local cache)";
pub const CATALOG_PAGE_SIZE:usize=24;
const MAX_REMOTE_IMAGE_BYTES:usize=4*1024*1024;
#[derive(Debug,Clone)]pub struct CatalogItem {pub id:String,pub name:String,pub detail:String,pub remote_url:String,pub model:String,pub preview_path:PathBuf}
#[derive(Debug,Clone)]pub struct CatalogPage {pub items:Vec<CatalogItem>,pub has_more:bool,pub next_offset:usize}
#[derive(Debug,Deserialize,Default)]struct Envelope {#[serde(default)]results:Vec<Skin>}
#[derive(Debug,Deserialize,Clone)]struct Skin {image_hash:String,#[serde(default)]use_count:u64,#[serde(default)]tags:Option<String>,#[serde(default)]top_tags:Vec<String>,#[serde(default)]slim:bool}
fn client() -> Result<Client,String> {
    Client::builder().use_rustls_tls().http1_only().user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(8)).timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(4).build().map_err(|e|crate::network::describe_reqwest_error(&e).replace(crate::network::transport_label(),"Rustls + Mozilla / Windows roots"))
}

fn valid_hash(hash:&str)->bool{hash.len()==32&&hash.bytes().all(|c|c.is_ascii_hexdigit())}
fn catalog_url(query:&str,sort:&str,offset:usize,limit:usize)->Result<Url,String>{
 let mut url=Url::parse("https://laby.net/api/v3/search/textures/skin").map_err(|e|e.to_string())?;
 let order=match sort{"new"=>"latest","week"=>"trending_7d","month"=>"trending_30d","trending"=>"trending_24h",_=>"most_used"};
 let q=match query.trim().to_lowercase().as_str(){"кот"|"кошка"|"коты"|"кошки"=>"Cat","девушка"|"девочка"=>"Girl","парень"|"мальчик"=>"Boy","аниме"=>"Anime","крипер"=>"Creeper","зомби"=>"Zombie",_=>query.trim()};
 url.query_pairs_mut().append_pair("size",&limit.to_string()).append_pair("offset",&offset.to_string()).append_pair("order",order).append_pair("input",q);Ok(url)
}
pub fn fetch_skin_catalog_page(paths:&AppPaths,query:&str,sort:&str,offset:usize,limit:usize,model:&str)->Result<CatalogPage,String>{
 let http=client()?;let cache=paths.cosmetics.join("catalog-cache").join("laby");fs::create_dir_all(&cache).map_err(|e|e.to_string())?;
 let limit=limit.clamp(1,48);let url=catalog_url(query,sort,offset,limit)?;
 let response=http.get(url).send().map_err(|e|crate::locale::formatted("Каталог Laby недоступен: {}. Можно повторить загрузку.", &[format!("{}", crate::network::describe_reqwest_error(&e).replace(crate::network::transport_label(),"Rustls + Mozilla / Windows roots"))], &[]))?;
 if !response.status().is_success(){return Err(crate::locale::formatted("Каталог Laby: HTTP {}. Повтори позже.", &[format!("{}", response.status())], &[]));}
 let mut bytes=Vec::new();response.take(2*1024*1024+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;if bytes.len()>2*1024*1024{return Err(crate::locale::tr("Слишком большой ответ каталога").into());}
 let page:Envelope=serde_json::from_slice(&bytes).map_err(|e|crate::locale::formatted("Формат каталога изменился: {e}", &[], &[("e", format!("{}", e))]))?;
 let count=page.results.len();let next_offset=offset.saturating_add(count);
 let selected=page.results.into_iter().filter(|s|valid_hash(&s.image_hash)&&(model=="all"||(model=="slim")==s.slim)).collect::<Vec<_>>();
 let mut items=Vec::new();
 for chunk in selected.chunks(4){
  let handles=chunk.iter().cloned().map(|skin|{let http=http.clone();let cache=cache.clone();thread::spawn(move||materialize(&http,&cache,skin))}).collect::<Vec<_>>();
  for handle in handles{if let Ok(item)=handle.join(){items.push(item);}}
 }
 Ok(CatalogPage{items,has_more:count>=limit,next_offset})
}
fn materialize(http:&Client,cache:&PathBuf,skin:Skin)->CatalogItem{
 let hash=skin.image_hash;let png_path=cache.join(format!("{hash}.png"));let preview_path=cache.join(format!("{hash}-front.png"));let url=format!("https://laby.net/texture/{hash}.png");
 if !preview_path.is_file(){
  let bytes=fs::read(&png_path).ok().filter(|b|skin_front_preview_bytes(b,skin.slim).is_ok()).or_else(||download_image(http,&url).ok());
  if let Some(bytes)=bytes{if let Ok(preview)=skin_front_preview_bytes(&bytes,skin.slim){let _=crate::core::files::atomic_write(&png_path,&bytes);let _=crate::core::files::atomic_write(&preview_path,&preview);}}
 }
 let title=if !skin.top_tags.is_empty(){skin.top_tags.join(" · ")}else{skin.tags.filter(|s|!s.trim().is_empty()).unwrap_or_else(||crate::locale::formatted("Скин {}", &[format!("{}", &hash[..8])], &[]))};
 CatalogItem{id:format!("laby:{hash}"),name:title.chars().take(64).collect(),detail:crate::locale::formatted("{} · {} игроков", &[format!("{}", if skin.slim{"Alex"}else{"Steve"}), format!("{}", skin.use_count)], &[]),remote_url:url,model:if skin.slim{"slim"}else{"wide"}.into(),preview_path}
}
pub fn apply_skin_catalog_item(paths:&AppPaths,remote_url:&str,model:&str)->Result<(String,String),String>{let bytes=download_image(&client()?,remote_url)?;let hash=super::import_skin_bytes(paths,&bytes)?;Ok((hash,if model=="slim"{"slim"}else{"wide"}.into()))}
fn validate_remote_url(raw:&str)->Result<(),String>{let url=Url::parse(raw).map_err(|e|e.to_string())?;let name=url.path().strip_prefix("/texture/").and_then(|p|p.strip_suffix(".png")).unwrap_or("");if url.scheme()!="https"||url.host_str()!=Some("laby.net")||!valid_hash(name){return Err(crate::locale::tr("Некорректная ссылка текстуры Laby").into());}Ok(())}
fn download_image(http:&Client,url:&str)->Result<Vec<u8>,String>{
 validate_remote_url(url)?;let response=http.get(url).send().map_err(|e|e.to_string())?;if !response.status().is_success(){return Err(format!("PNG: HTTP {}",response.status()));}
 let mut bytes=Vec::new();response.take(MAX_REMOTE_IMAGE_BYTES as u64+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;if bytes.len()>MAX_REMOTE_IMAGE_BYTES{return Err(crate::locale::tr("PNG больше 4 МБ").into());}Ok(bytes)
}
fn skin_front_preview_bytes(bytes: &[u8], slim: bool) -> Result<Vec<u8>, String> {
    let mut skin = image::load_from_memory_with_format(bytes, ImageFormat::Png).map_err(|_| crate::locale::tr("Некорректный PNG скина").to_string())?.to_rgba8();
    if skin.dimensions() == (64, 32) {
        let mut modern = RgbaImage::new(64, 64);
        imageops::overlay(&mut modern, &skin, 0, 0);
        skin = modern;
    }
    if skin.dimensions() != (64, 64) { return Err(crate::locale::tr("Каталог вернул скин не 64x64").into()); }
    let mut tiny = RgbaImage::new(16, 32);
    blit(&skin, &mut tiny, 8, 8, 8, 8, 4, 0, false);
    blit(&skin, &mut tiny, 40, 8, 8, 8, 4, 0, true);
    blit(&skin, &mut tiny, 20, 20, 8, 12, 4, 8, false);
    blit(&skin, &mut tiny, 20, 36, 8, 12, 4, 8, true);
    let arm_w = if slim { 3 } else { 4 };
    blit(&skin, &mut tiny, 44, 20, arm_w, 12, 4 - arm_w, 8, false);
    blit(&skin, &mut tiny, 44, 36, arm_w, 12, 4 - arm_w, 8, true);
    blit(&skin, &mut tiny, 36, 52, arm_w, 12, 12, 8, false);
    blit(&skin, &mut tiny, 52, 52, arm_w, 12, 12, 8, true);
    blit(&skin, &mut tiny, 4, 20, 4, 12, 4, 20, false);
    blit(&skin, &mut tiny, 4, 36, 4, 12, 4, 20, true);
    blit(&skin, &mut tiny, 20, 52, 4, 12, 8, 20, false);
    blit(&skin, &mut tiny, 4, 52, 4, 12, 8, 20, true);
    let preview = imageops::resize(&tiny, 128, 256, imageops::FilterType::Nearest);
    let mut encoded = Vec::new();
    DynamicImage::ImageRgba8(preview).write_to(&mut std::io::Cursor::new(&mut encoded), ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(encoded)
}

fn blit(src: &RgbaImage, dst: &mut RgbaImage, sx: u32, sy: u32, w: u32, h: u32, dx: u32, dy: u32, alpha: bool) {
    for y in 0..h { for x in 0..w {
        if dx + x >= dst.width() || dy + y >= dst.height() { continue; }
        let top = *src.get_pixel(sx + x, sy + y);
        if alpha && top[3] == 0 { continue; }
        if !alpha || top[3] == 255 { dst.put_pixel(dx + x, dy + y, top); continue; }
        let mut base = *dst.get_pixel(dx + x, dy + y);
        let a = top[3] as u16;
        let ia = 255 - a;
        for i in 0..3 { base[i] = ((top[i] as u16 * a + base[i] as u16 * ia) / 255) as u8; }
        base[3] = 255;
        dst.put_pixel(dx + x, dy + y, base);
    }}
}

#[cfg(test)]mod tests{use super::*;
 #[test]fn cursor_search_and_sort_are_sent_to_provider(){let u=catalog_url("кот","new",720,24).unwrap();let p=u.query_pairs().collect::<std::collections::HashMap<_,_>>();assert_eq!(p.get("offset").unwrap(),"720");assert_eq!(p.get("input").unwrap(),"Cat");assert_eq!(p.get("order").unwrap(),"latest");}
 #[test]fn textures_cannot_point_to_arbitrary_websites(){assert!(validate_remote_url("https://laby.net/texture/a8aea241c027cadba97a3ecbeafe7ccd.png").is_ok());assert!(validate_remote_url("https://example.com/texture/a8aea241c027cadba97a3ecbeafe7ccd.png").is_err());}
}
