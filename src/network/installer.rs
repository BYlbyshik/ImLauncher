//! NeoForge's official SHA-1 is preferred. When its host is unreachable,
//! the configured BMCL provider is accepted only after full ZIP/identity checks.
use std::{fs::File,io::{Read,Write},path::Path};
pub fn version(url:&str)->Option<String> {
    let url=url::Url::parse(url).ok()?;
    if url.scheme()!="https"||url.host_str()!=Some("maven.neoforged.net")||!url.username().is_empty()||url.password().is_some()||url.query().is_some(){return None;}
    let tail=url.path().strip_prefix("/releases/net/neoforged/neoforge/")?;
    let (version,file)=tail.split_once('/')?;
    if version.is_empty()||!version.bytes().all(|v|v.is_ascii_alphanumeric()||matches!(v,b'.'|b'-'))||file!=format!("neoforge-{version}-installer.jar"){return None;}
    Some(version.to_string())
}
// Remember a working NeoForge mirror briefly, so every dependency does not
// repeat a failing primary connection. The primary remains a fallback.
static MIRROR_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
fn official(url:&str)->bool {
    url::Url::parse(url).is_ok_and(|url| url.scheme()=="https" && url.host_str()==Some("maven.neoforged.net"))
}
fn ordered(mut sources:Vec<String>,prefer_mirror:bool)->Vec<String> {
    if prefer_mirror {sources.sort_by_key(|url| official(url));}
    sources.dedup();sources
}
pub fn ordered_sources(sources:Vec<String>)->Vec<String> {
    let prefer=MIRROR_UNTIL.lock().ok().and_then(|value| *value).is_some_and(|until|until>std::time::Instant::now());
    ordered(sources,prefer)
}
pub fn record_success(source:&str) {
    let Ok(url)=url::Url::parse(source) else {return;};
    if official(source) {if let Ok(mut until)=MIRROR_UNTIL.lock(){*until=None;}}
    else if url.scheme()=="https" && url.host_str()==Some("bmclapi2.bangbang93.com")
        && (url.path().starts_with("/maven/net/neoforged/") || url.path().starts_with("/neoforge/version/")) {
        if let Ok(mut until)=MIRROR_UNTIL.lock(){*until=Some(std::time::Instant::now()+std::time::Duration::from_secs(300));}
    }
}
pub fn sources(url:&str,checksum:bool)->Vec<String> {
    let mut sources=super::verified_download_sources(url,checksum);
    if let Some(version)=version(url){
        if let Some(mirror)=super::neoforge_mirror(url){if !sources.contains(&mirror){sources.push(mirror);}}
        let api=format!("https://bmclapi2.bangbang93.com/neoforge/version/{version}/download/installer.jar");
        if !sources.contains(&api){sources.push(api);}
    }
    ordered_sources(sources)
}
pub fn verify(path:&Path,version:&str)->Result<(),String> {
    let mut archive=zip::ZipArchive::new(File::open(path).map_err(|e|e.to_string())?).map_err(|e|crate::locale::formatted("Установщик NeoForge повреждён: {e}", &[], &[("e", format!("{}", e))]))?;
    let expected=format!("neoforge-{version}");
    for (name,field) in [("install_profile.json","version"),("version.json","id")] {
        let entry=archive.by_name(name).map_err(|_|crate::locale::formatted("В установщике отсутствует {name}", &[], &[("name", format!("{}", name))]))?;
        if entry.size()>8*1024*1024{return Err(crate::locale::tr("Слишком большой профиль установщика").into());}
        let profile:serde_json::Value=serde_json::from_reader(entry.take(8*1024*1024+1)).map_err(|e|e.to_string())?;
        if profile.get(field).and_then(|v|v.as_str())!=Some(expected.as_str()){return Err(crate::locale::tr("Зеркало вернуло установщик другой версии NeoForge").into());}
    }
    let mut remaining=256*1024*1024u64;
    for index in 0..archive.len(){
        let entry=archive.by_index(index).map_err(|e|e.to_string())?;
        if entry.is_dir(){continue;}
        if entry.size()>remaining{return Err(crate::locale::tr("Превышен размер распакованного установщика").into());}
        let bytes=std::io::copy(&mut entry.take(remaining+1),&mut std::io::sink()).map_err(|e|crate::locale::formatted("Контрольная сумма записи JAR не совпала: {e}", &[], &[("e", format!("{}", e))]))?;
        remaining=remaining.checked_sub(bytes).ok_or(crate::locale::tr("Превышен размер установщика"))?;
    }
    Ok(())
}
#[cfg(test)]mod tests {
    use super::*;
    #[test]fn goal_neoforge_mirror_rejects_wrong_version(){
        let file=std::env::temp_dir().join(format!("imlauncher-installer-{}.jar",uuid::Uuid::new_v4()));
        let mut zip=zip::ZipWriter::new(File::create(&file).unwrap());
        for(name,key)in[("install_profile.json","version"),("version.json","id")] {
            zip.start_file(name,zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(serde_json::to_vec(&serde_json::json!({(key):"neoforge-21.1.267"})).unwrap().as_slice()).unwrap();
        }
        zip.finish().unwrap();assert!(verify(&file,"21.1.267").is_ok());assert!(verify(&file,"21.1.248").is_err());let _=std::fs::remove_file(file);
    }
    #[test]fn goal_working_mirror_keeps_primary_as_last_fallback(){
        let primary="https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml".to_string();
        let mirror="https://bmclapi2.bangbang93.com/maven/net/neoforged/neoforge/maven-metadata.xml".to_string();
        assert_eq!(ordered(vec![primary.clone(),mirror.clone()],false),vec![primary.clone(),mirror.clone()]);
        assert_eq!(ordered(vec![primary.clone(),mirror.clone()],true),vec![mirror,primary]);
    }
    #[test]fn goal_neoforge_mirror_keeps_unknown_hosts_out(){
        assert_eq!(sources("https://example.org/a.jar",false).len(),1);
        let url="https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.267/neoforge-21.1.267-installer.jar";
        assert_eq!(sources(url,false).len(),3);assert_eq!(version(url).as_deref(),Some("21.1.267"));
        assert!(version("https://maven.neoforged.net.evil.org/releases/net/neoforged/neoforge/21.1.267/neoforge-21.1.267-installer.jar").is_none());
    }
}
