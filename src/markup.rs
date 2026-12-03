//! Mixed Markdown / HTML rendered as native, bounded document blocks.
use std::{path::{Path,PathBuf},sync::{Arc,atomic::{AtomicU64,Ordering}},time::Duration};
use slint::{ComponentHandle,Model,ModelRc,VecModel};
use crate::{MainWindow,RichBlock,core::paths::AppPaths};

mod parser;
pub use parser::{Block,parse,safe_url};
pub fn model(blocks:&[Block])->ModelRc<RichBlock>{ModelRc::from(std::rc::Rc::new(VecModel::from(blocks.iter().map(|b|RichBlock{
    kind:b.kind,level:b.level,prefix:b.prefix.clone().into(),body:slint::StyledText::from_markdown(&b.markdown).unwrap_or_else(|_|slint::StyledText::from_plain_text(&b.plain)),
    code:b.plain.clone().into(),url:b.url.clone().into(),alt:b.alt.clone().into(),picture:slint::Image::default(),
    lines:b.plain.lines().count().max(1).min(200) as i32,columns:b.plain.lines().map(|l|l.chars().count()).max().unwrap_or(0).min(300) as i32,
}).collect::<Vec<_>>())))}

fn public(ip:std::net::IpAddr)->bool{match ip{std::net::IpAddr::V4(a)=>!a.is_private()&&!a.is_loopback()&&!a.is_link_local()&&!a.is_unspecified()&&!a.is_multicast()&&!a.is_broadcast()&&!a.is_documentation()&&a.octets()[0]!=0&&!(a.octets()[0]==100&&(64..=127).contains(&a.octets()[1])),std::net::IpAddr::V6(a)=>!a.is_loopback()&&!a.is_unspecified()&&!a.is_multicast()&&!a.is_unique_local()&&!a.is_unicast_link_local()&&a.to_ipv4_mapped().map(|v|public(v.into())).unwrap_or(true)}}
fn addresses(u:&url::Url)->Result<Vec<std::net::SocketAddr>,String>{use std::net::ToSocketAddrs;let host=u.host_str().ok_or(crate::locale::tr("Нет имени узла"))?;let addrs=(host,u.port_or_known_default().ok_or(crate::locale::tr("Нет порта"))?).to_socket_addrs().map_err(|e|e.to_string())?.collect::<Vec<_>>();if addrs.is_empty()||addrs.iter().any(|a|!public(a.ip())){return Err(crate::locale::tr("Изображения из локальной сети не загружаются").into())}Ok(addrs)}
fn download(raw:&str,cache:&Path)->Result<PathBuf,String>{
    use sha2::Digest;use std::io::Read;
    let target=cache.join(format!("{}.png",hex::encode(sha2::Sha256::digest(raw.as_bytes()))));
    if target.is_file()&&std::fs::metadata(&target).ok().and_then(|m|m.modified().ok()).and_then(|t|t.elapsed().ok()).is_some_and(|a|a.as_secs()<86400){return Ok(target)}
    let mut url=safe_url(raw).ok_or(crate::locale::tr("Некорректная ссылка"))?;
    for _ in 0..4 {
        let addrs=addresses(&url)?;
        let client=crate::network::client_builder().no_proxy().resolve_to_addrs(url.host_str().unwrap(),&addrs).redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(6)).timeout(Duration::from_secs(12)).build().map_err(|e|e.to_string())?;
        let response=client.get(url.clone()).send().map_err(|e|e.to_string())?;
        if response.status().is_redirection(){let next=response.headers().get(reqwest::header::LOCATION).and_then(|v|v.to_str().ok()).ok_or(crate::locale::tr("Нет адреса перенаправления"))?;url=safe_url(url.join(next).map_err(|e|e.to_string())?.as_str()).ok_or(crate::locale::tr("Некорректное перенаправление"))?;continue;}
        let response=response.error_for_status().map_err(|e|e.to_string())?;if response.content_length().is_some_and(|n|n>8*1024*1024){return Err(crate::locale::tr("Изображение слишком велико").into())}
        let mut bytes=Vec::new();crate::network::copy_download(&mut response.take(8*1024*1024+1),&mut bytes).map_err(|e|e.to_string())?;if bytes.len()>8*1024*1024{return Err(crate::locale::tr("Изображение слишком велико").into())}
        let png=if String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).contains("<svg") {
            if bytes.len()>512*1024{return Err(crate::locale::tr("SVG слишком велик").into())}
            let text=String::from_utf8_lossy(&bytes).to_ascii_lowercase();if ["href","<image","<!entity"].iter().any(|x|text.contains(x)){return Err(crate::locale::tr("SVG со внешними ресурсами пропущен").into())}
            let mut opt=resvg::usvg::Options::default();
            #[cfg(windows)]let font=PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(||"C:\\Windows".into())).join("Fonts/segoeui.ttf");
            #[cfg(not(windows))]let font=PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf");
            if let Ok(bytes)=std::fs::read(font){opt.fontdb_mut().load_font_data(bytes);}
            let tree=resvg::usvg::Tree::from_data(&bytes,&opt).map_err(|e|e.to_string())?;let size=tree.size();let scale=(1024.0/size.width()).min(700.0/size.height()).min(1.0);let w=(size.width()*scale).ceil().max(1.0) as u32;let h=(size.height()*scale).ceil().max(1.0) as u32;
            let mut pix=resvg::tiny_skia::Pixmap::new(w,h).ok_or(crate::locale::tr("Не удалось подготовить SVG"))?;resvg::render(&tree,resvg::tiny_skia::Transform::from_scale(scale,scale),&mut pix.as_mut());pix.encode_png().map_err(|e|e.to_string())?
        }else{
            let mut reader=image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().map_err(|e|e.to_string())?;let mut limits=image::Limits::default();limits.max_alloc=Some(64*1024*1024);limits.max_image_width=Some(8192);limits.max_image_height=Some(8192);reader.limits(limits);
            let img=reader.decode().map_err(|e|e.to_string())?.thumbnail(1600,1200);let mut out=std::io::Cursor::new(vec![]);img.write_to(&mut out,image::ImageFormat::Png).map_err(|e|e.to_string())?;out.into_inner()
        };
        std::fs::create_dir_all(cache).map_err(|e|e.to_string())?;crate::core::files::atomic_write(&target,&png).map_err(|e|e.to_string())?;return Ok(target)
    }Err(crate::locale::tr("Слишком много перенаправлений").into())
}
pub fn register(ui:&MainWindow,paths:&AppPaths){
    let weak=ui.as_weak();let cache=paths.cache.join("project-images");let generations=[Arc::new(AtomicU64::new(0)),Arc::new(AtomicU64::new(0))];
    ui.on_render_project_document(move|text,notes|{
        let counter=generations[notes as usize].clone();let ticket=counter.fetch_add(1,Ordering::SeqCst)+1;let raw=text.to_string();let weak=weak.clone();let cache=cache.clone();
        std::thread::spawn(move||{
            let blocks=parse(&raw);let first=blocks.clone();let w=weak.clone();let c=counter.clone();let expected=raw.clone();
            let _=slint::invoke_from_event_loop(move||{if c.load(Ordering::SeqCst)!=ticket{return}if let Some(ui)=w.upgrade(){if if notes{ui.get_project_version_notes().as_str()!=expected}else{ui.get_project_detail_description().as_str()!=expected}{return}if notes{ui.set_project_notes_blocks(model(&first));}else{ui.set_project_body_blocks(model(&first));}}});
            for (i,b) in blocks.iter().enumerate().filter(|(_,b)|b.kind==3&&!b.url.is_empty()).take(16){
                if counter.load(Ordering::SeqCst)!=ticket{break}
                let pixels=download(&b.url,&cache).ok().and_then(|p|crate::instance_view::Pixels::read(Some(&p),1600));let Some(pixels)=pixels else{continue};
                let w=weak.clone();let c=counter.clone();let expected=raw.clone();
                let _=slint::invoke_from_event_loop(move||{if c.load(Ordering::SeqCst)!=ticket{return}if let Some(ui)=w.upgrade(){if if notes{ui.get_project_version_notes().as_str()!=expected}else{ui.get_project_detail_description().as_str()!=expected}{return}let model=if notes{ui.get_project_notes_blocks()}else{ui.get_project_body_blocks()};let mut rows=model.iter().collect::<Vec<_>>();if let Some(row)=rows.get_mut(i){row.picture=pixels.into_image();}let model=ModelRc::from(std::rc::Rc::new(VecModel::from(rows)));if notes{ui.set_project_notes_blocks(model)}else{ui.set_project_body_blocks(model)}}});
            }
        });
    });
    ui.on_open_document_link(|raw|{let Some(url)=safe_url(raw.as_str())else{return};let mut cmd;
        #[cfg(windows)]{cmd=std::process::Command::new("rundll32.exe");cmd.arg("url.dll,FileProtocolHandler").arg(url.as_str());use std::os::windows::process::CommandExt;cmd.creation_flags(0x08000000);}
        #[cfg(not(windows))]{cmd=std::process::Command::new("xdg-open");cmd.arg(url.as_str());}
        let _=cmd.spawn();
    });
}

pub fn probe(output:&Path)->Result<(),Box<dyn std::error::Error>>{
    std::fs::create_dir_all(output)?;
    let provider=crate::content::modrinth::ModrinthProvider::new(crate::core::config::AppConfig::default().content);
    let info=provider.project_info("xaeros-minimap")?;let raw=format!("{}\n\n{}",info.description,info.body);let blocks=parse(&raw);
    std::fs::write(output.join("public-description.md"),&raw)?;
    let mut images=vec![];
    for b in blocks.iter().filter(|b|b.kind==3).take(4){let result=download(&b.url,&output.join("images"));images.push(serde_json::json!({"url":b.url,"downloaded":result.is_ok(),"detail":result.as_ref().err(),"path":result.as_ref().ok()}));}
    let result=serde_json::json!({"title":info.title,"blocks":blocks.len(),"headings":blocks.iter().filter(|b|b.kind==1).count(),"list_items":blocks.iter().filter(|b|!b.prefix.is_empty()).count(),"images":images,"raw_html_in_rendered_paragraphs":blocks.iter().filter(|b|b.kind==0).any(|b|b.plain.contains("<p>")||b.plain.contains("<strong>"))});
    std::fs::write(output.join("result.json"),serde_json::to_vec_pretty(&result)?)?;Ok(())
}

#[cfg(test)]mod tests {
    #[test]fn images_cannot_fetch_loopback_private_or_link_local_addresses(){
        for raw in ["http://127.0.0.1/a.png","http://2130706433/a.png","http://10.0.0.1/a.png","http://192.168.1.1/a.png","http://169.254.169.254/a.png","http://[::1]/a.png","http://[::ffff:127.0.0.1]/a.png"]{
            let u=super::safe_url(raw).unwrap();assert!(super::addresses(&u).is_err(),"{raw}");
        }
    }
}
