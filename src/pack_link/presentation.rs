//! Public project presentation is embedded in the recipe for an offline preview.
use super::*;
use image::ImageReader;
use std::io::Cursor;
pub fn image_bytes(bytes:Vec<u8>,maximum:u32)->Option<image::DynamicImage>{
    let mut reader=ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits=image::Limits::default();limits.max_image_width=Some(maximum);limits.max_image_height=Some(maximum);limits.max_alloc=Some(64*1024*1024);reader.limits(limits);
    reader.decode().ok()
}
pub fn icon(value:&str)->slint::Image{
    let Some(image)=B64.decode(value).ok().filter(|v|v.len()<=16*1024).and_then(|b|image_bytes(b,64))else{return Default::default()};
    let rgba=image.to_rgba8();
    slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(rgba.as_raw(),rgba.width(),rgba.height()))
}
pub fn enrich(recipe:&mut Recipe,root:&Path,settings:&ContentSettings,cache:&Path)->Result<(),String>{
    let ids=recipe.files.iter().filter_map(|f|f.source.as_ref().map(|s|s.project.clone())).collect::<HashSet<_>>().into_iter().collect::<Vec<_>>();
    let client=crate::network::build_client(&settings.user_agent,std::time::Duration::from_secs(3),std::time::Duration::from_secs(8))?;
    let mut projects=HashMap::<String,crate::content::modrinth::ProjectInfo>::new();
    for batch in ids.chunks(100){
        crate::downloads::check()?;
        if let Ok(rows)=client.get(format!("{}/projects",settings.active_api_base().trim_end_matches('/'))).query(&[("ids",serde_json::to_string(batch).map_err(|e|e.to_string())?)]).send().and_then(|r|r.error_for_status()).and_then(|r|r.json::<Vec<crate::content::modrinth::ProjectInfo>>()){
            for project in rows {projects.insert(project.id.clone(),project);}
        }else{break;}
    }
    let mut icon_budget=2*1024*1024usize;let mut fetched=0;
    for file in &mut recipe.files{
        crate::downloads::check()?;
        let Some(source)=&mut file.source else{continue};
        let path=root.join(&file.path);
        let info=projects.get(&source.project);
        source.title=info.map(|p|p.title.clone()).or_else(||crate::content::scanner::inspect_mod_jar(&path).ok().map(|m|m.display_name)).unwrap_or_else(||source.project.clone()).chars().filter(|c|!c.is_control()).take(128).collect();
        let local=crate::content::local_icons::cached_project_icon(cache,&source.project).or_else(||
            if file.path.starts_with("mods/"){crate::content::local_icons::cache_mod_icon(&path,cache)}else{crate::content::local_icons::cache_pack_icon(&path,cache,"pack-share")});
        let mut bytes=local.and_then(|p|{let meta=fs::metadata(&p).ok()?;if meta.len()>8*1024*1024{return None}fs::read(p).ok()});
        // Most mods/packs already contain their public logo. Bound optional network artwork requests.
        if bytes.is_none()&&fetched<16{
            if let Some(url)=info.and_then(|p|p.icon_url.as_ref()).filter(|url|source_url(url)){
                fetched+=1;
                if let Ok(response)=client.get(url).timeout(std::time::Duration::from_secs(2)).send().and_then(|r|r.error_for_status()){
                    let mut data=Vec::new();if response.take(2*1024*1024+1).read_to_end(&mut data).is_ok()&&data.len()<=2*1024*1024{bytes=Some(data);}
                }
            }
        }
        if let Some(image)=bytes.and_then(|b|image_bytes(b,4096)){
            let image=image.thumbnail(48,48);let mut png=Cursor::new(Vec::new());
            if image.write_to(&mut png,image::ImageFormat::Png).is_ok()&&png.get_ref().len()<=16*1024&&png.get_ref().len()<=icon_budget {
                icon_budget-=png.get_ref().len();source.icon=B64.encode(png.get_ref());
            }
        }
    }
    Ok(())
}
