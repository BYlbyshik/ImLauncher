//! A local CustomSkinAPI provider consumed by the unmodified client-only
//! CustomSkinLoader runtime. No player's skin lookup needs a LAN HTTP server.
use std::{fs, path::{Path, PathBuf}};
use serde_json::{json, Value};
use crate::core::{config::{AppConfig, ContentSettings, load_instances}, models::{Instance, LoaderKind, OfflineProfile}, paths::AppPaths};

const RUNTIME_NAME: &str = "__imlauncher_runtime_skinloader.jar";
const FORGE_NAME:&str="__imlauncher_runtime_skinloader_forgev2.jar";
#[cfg(test)]const FORGE_FILE:&str="CustomSkinLoader_ForgeV2-14.28.jar";
const NEO_NAME:&str="__imlauncher_runtime_skinloader_neoforge.jar";
#[cfg(test)]const NEO_FILE:&str="CustomSkinLoader_Universal-14.28.jar";
const FABRIC_NAME:&str="__imlauncher_runtime_skinloader_fabric.jar";
const FORGE_V1_NAME:&str="__imlauncher_runtime_skinloader_forgev1.jar";
const MANAGED_NAMES:[&str;6]=[RUNTIME_NAME,FORGE_NAME,NEO_NAME,FABRIC_NAME,FORGE_V1_NAME,"__imlauncher_runtime_neoforge_1.21.1.jar"];
#[derive(Clone,serde::Deserialize)]struct Artifact{filename:String,url:String,hash:String,target:String}
#[derive(serde::Deserialize)]struct Compatibility{loaders:Vec<String>,minecraft:Vec<String>,#[serde(flatten)]spec:Artifact}
fn classic_forge(instance:&Instance)->bool{matches!(instance.loader,LoaderKind::Forge)&&super::parse_version(&instance.minecraft_version).is_some_and(|v|v>=(1,17,1)&&v<=(1,20,4))}
fn artifact(instance:&Instance)->Option<Artifact>{
    select_artifact(&instance.minecraft_version,&instance.loader)
}
fn select_artifact(version:&str,loader:&LoaderKind)->Option<Artifact>{
    if !super::supports_minecraft_version(version){return None}
    let loader=loader.modrinth_slug()?;
    let registry:Vec<Compatibility>=serde_json::from_str(include_str!("../../assets/skin-runtime-compatibility.json")).ok()?;
    registry.into_iter().find(|r|r.loaders.iter().any(|l|l==loader)&&r.minecraft.iter().any(|v|v==version)).map(|r|r.spec)
}
pub fn supports(version:&str,loader:&LoaderKind)->bool{select_artifact(version,loader).is_some()}

pub fn support_label(instance:&Instance)->String{
    if let Some(spec)=artifact(instance){crate::locale::formatted("Модуль скинов: {}. Если он вызовет подтверждённый вылет, ImLauncher отключит его для этой сборки и повторит запуск один раз.", &[format!("{}", spec.filename)], &[])}else{crate::locale::tr("Для этого сочетания Minecraft и загрузчика автоматический модуль скинов не проверен. Он не будет добавлен; игра запускается без него.").into()}
}
fn block_path(paths:&AppPaths,instance:&Instance)->PathBuf{paths.instances.join(instance.id.to_string()).join("runtime-backups/skins/disabled.json")}
fn blocked(paths:&AppPaths,instance:&Instance,spec:&Artifact)->bool{
    fs::read(block_path(paths,instance)).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok()).is_some_and(|v|v["minecraft"]==instance.minecraft_version&&v["loader"]==instance.loader.modrinth_slug().unwrap_or("")&&v["artifact_sha512"]==spec.hash)
}

fn park(paths:&AppPaths,instance:&Instance,source:&Path)->Result<(),String>{
    if !source.is_file(){return Ok(())}
    let bytes=fs::read(source).map_err(|e|e.to_string())?;
    let hash=super::sha256_hex(&bytes);
    let backup=paths.instances.join(instance.id.to_string()).join("runtime-backups/skins").join(&hash).join(source.file_name().ok_or(crate::locale::tr("Нет имени файла"))?);
    if !backup.is_file(){write_if_changed(&backup,&bytes)?;}
    if fs::read(&backup).map_err(|e|e.to_string())?!=bytes{return Err(crate::locale::tr("Резервная копия модуля скинов не совпадает с исходником").into())}
    // This is a move to a verified backup, including across different drives.
    // Never delete or rewrite a user's ordinary mod here.
    fs::remove_file(source).map_err(|e|crate::locale::formatted("Не удалось отключить служебный модуль скинов: {e}", &[], &[("e", format!("{}", e))]))
}
fn minecraft_stubs(bytes:&[u8],depth:u8)->bool{
    use std::io::Read;
    let Ok(mut jar)=zip::ZipArchive::new(std::io::Cursor::new(bytes))else{return false};
    let names=jar.file_names().map(str::to_owned).collect::<Vec<_>>();
    if names.iter().any(|n|n.starts_with("net/minecraft/")&&n.ends_with(".class")){return true}
    if depth<2{for name in names.iter().filter(|n|n.ends_with(".jar")){if let Ok(f)=jar.by_name(name){if f.size()>16*1024*1024{continue}let mut data=vec![];if f.take(16*1024*1024+1).read_to_end(&mut data).is_ok()&&minecraft_stubs(&data,depth+1){return true}}}}
    false
}
fn active_skin_loader(path:&Path)->bool{
    if !path.is_file()||!path.extension().is_some_and(|x|x.eq_ignore_ascii_case("jar")){return false}
    path.file_name().is_some_and(|n|n.to_string_lossy().to_ascii_lowercase().contains("skinloader"))||crate::content::scanner::inspect_mod_jar(path).ok().is_some_and(|m|m.mod_id.as_deref().is_some_and(|id|id.eq_ignore_ascii_case("customskinloader")))
}
pub fn validate_modules(instance:&Instance)->Result<(),String>{
    if !classic_forge(instance){return Ok(())}
    if let Ok(entries)=fs::read_dir(instance.game_dir.join("mods")){for e in entries.flatten(){let p=e.path();if active_skin_loader(&p)&&minecraft_stubs(&fs::read(&p).map_err(|e|e.to_string())?,0){return Err(crate::locale::formatted("CustomSkinLoader {} содержит классы Minecraft и вызывает конфликт модулей Java на Forge {}. Отключи эту версию через список модов и используй ForgeV2 14.28. Reflect из текста ошибки не является причиной этого конфликта.", &[format!("{}", p.file_name().unwrap_or_default().to_string_lossy()), format!("{}", instance.minecraft_version)], &[]));}}}
    Ok(())
}

pub fn prepare(paths: &AppPaths, instance: &Instance, profile: &OfflineProfile) -> Result<Option<PathBuf>, String> {
    let Some(spec)=artifact(instance)else{
        retire_bootstrap(paths,instance)?;for name in MANAGED_NAMES{park(paths,instance,&instance.game_dir.join("mods").join(name))?;}return Ok(None)
    };
    prepare_using(paths,instance,profile,spec,|spec,cache|{
        let provider=crate::content::modrinth::ModrinthProvider::new(ContentSettings::default());
        provider.download_verified(&spec.url,Some(&spec.hash),None,cache)
    })
}
fn prepare_using(paths:&AppPaths,instance:&Instance,profile:&OfflineProfile,spec:Artifact,fetch:impl Fn(&Artifact,&Path)->Result<(),String>)->Result<Option<PathBuf>,String>{
    if !matches!(instance.loader, LoaderKind::Fabric | LoaderKind::Forge | LoaderKind::NeoForge | LoaderKind::Quilt) { return Ok(None); }
    let config = AppConfig::load_or_create(paths).map_err(|e| e.to_string())?;
    if !config.imlink.lan_skins {
        retire_bootstrap(paths,instance)?;
        for name in MANAGED_NAMES{park(paths,instance,&instance.game_dir.join("mods").join(name))?;}
        clear_profiles(&instance.game_dir)?;
        return Ok(None);
    }
    let mods = instance.game_dir.join("mods"); fs::create_dir_all(&mods).map_err(|e| e.to_string())?;
    if spec.target!=RUNTIME_NAME {retire_bootstrap(paths,instance)?;}
    for name in MANAGED_NAMES{if name!=spec.target{park(paths,instance,&mods.join(name))?;}}
    // Respect a user-managed installation instead of introducing duplicate mod IDs.
    let existing = fs::read_dir(&mods).map_err(|e| e.to_string())?.filter_map(Result::ok).find_map(|entry| {
        let path = entry.path();
        if path.file_name().is_some_and(|v|v.to_string_lossy().starts_with(super::INTERNAL_RUNTIME_MOD_PREFIX)){return None}
        active_skin_loader(&path).then_some(path)
    });
    let target = if let Some(existing) = existing {
        park(paths,instance,&mods.join(&spec.target))?;validate_modules(instance)?;existing
    } else {
        if blocked(paths,instance,&spec){
            for name in MANAGED_NAMES{park(paths,instance,&mods.join(name))?;}
            return Err(crate::locale::tr("Модуль скинов отключён для этой сборки после подтверждённого вылета. Игра продолжит запуск без него; причина сохранена в runtime-backups/skins/disabled.json.").into());
        }
        let cache = paths.cache.join("runtime-mods").join(&spec.filename);
        if !cache.is_file() || crate::content::modrinth::ModrinthProvider::sha512_path(&cache)? != spec.hash {
            fetch(&spec,&cache)?;
        }
        if crate::content::modrinth::ModrinthProvider::sha512_path(&cache)?!=spec.hash{return Err(crate::locale::tr("Контрольная сумма модуля скинов не совпадает").into())}
        let target = mods.join(&spec.target);
        write_if_changed(&target, &fs::read(cache).map_err(|e| e.to_string())?)?;
        target
    };
    // Remove the earlier local-player-only NeoForge bridge so it cannot
    // override the skin chosen by the shared provider.
    let previous = mods.join("__imlauncher_runtime_neoforge_1.21.1.jar");
    if previous.exists() { park(paths,instance,&previous)?; }
    validate_modules(instance)?;
    configure(&instance.game_dir)?;
    refresh_instance(paths, &instance.game_dir, profile, &config)?;
    Ok(Some(target))
}

fn retire_bootstrap(paths:&AppPaths,instance:&Instance)->Result<(),String>{
    let bootstrap=instance.game_dir.join("mods").join(RUNTIME_NAME);
    if bootstrap.is_file(){
        // Only the launcher-owned bootstrap authorizes retiring its generated core.
        // Park the payload first, so a locked file cannot leave migration half done.
        park(paths,instance,&instance.game_dir.join("CustomSkinLoader/Core/CustomSkinLoader-Common.jar"))?;
        park(paths,instance,&bootstrap)?;
    }
    Ok(())
}

/// Retry only an explicitly identified failure of our own optional runtime.
/// A user-managed skin mod, generic renderer error or unrelated Mixin never
/// authorizes modifying the user's mod set or restarting their game.
pub fn recover_after_crash(paths:&AppPaths,instance:&Instance,since:std::time::SystemTime)->Result<Option<String>,String>{
    use std::io::{Read,Seek,SeekFrom};
    let mods=instance.game_dir.join("mods");
    let owned=MANAGED_NAMES.iter().map(|n|mods.join(n)).filter(|p|p.is_file()).collect::<Vec<_>>();
    if owned.is_empty(){return Ok(None)}
    if fs::read_dir(&mods).map_err(|e|e.to_string())?.flatten().any(|e|!e.file_name().to_string_lossy().starts_with(super::INTERNAL_RUNTIME_MOD_PREFIX)&&active_skin_loader(&e.path())){return Ok(None)}
    let mut sources=crate::diagnostics::diagnostic_files(paths,instance).map_err(|e|e.to_string())?;
    sources.retain(|p|fs::metadata(p).and_then(|m|m.modified()).is_ok_and(|t|t>=since));
    let is_report=|p:&Path|p.parent().is_some_and(|d|d.ends_with("crash-reports"))||p.file_name().is_some_and(|n|n.to_string_lossy().starts_with("hs_err_pid"));
    if let Some(primary)=sources.iter().find(|p|is_report(p)).cloned(){sources=vec![primary];}
    let mut reason=None;
    for source in sources{
        let mut bytes=Vec::new();let Ok(mut file)=fs::File::open(&source)else{continue};
        if !is_report(&source){let len=file.metadata().map(|m|m.len()).unwrap_or(0);if file.seek(SeekFrom::Start(len.saturating_sub(256*1024))).is_err(){continue}}
        if file.take(256*1024).read_to_end(&mut bytes).is_err(){continue}
        if let Some(line)=confirmed_skin_failure(&String::from_utf8_lossy(&bytes)){reason=Some(line);break}
    }
    let Some(reason)=reason else{return Ok(None)};
    let hashes=owned.iter().map(|p|crate::content::modrinth::ModrinthProvider::sha512_path(p)).collect::<Result<Vec<_>,_>>()?;
    let spec=artifact(instance);
    let failed_hash=spec.as_ref().filter(|s|hashes.contains(&s.hash)).map(|s|s.hash.clone()).unwrap_or_else(||hashes[0].clone());
    let data=json!({"minecraft":instance.minecraft_version,"loader":instance.loader.modrinth_slug().unwrap_or(""),"artifact_sha512":failed_hash,"reason":reason,"disabled_at":chrono::Utc::now().to_rfc3339()});
    // Save the confirmed cause before a retry overwrites latest.log/game log.
    write_if_changed(&block_path(paths,instance),&serde_json::to_vec_pretty(&data).map_err(|e|e.to_string())?)?;
    retire_bootstrap(paths,instance)?;
    for source in owned{park(paths,instance,&source)?;}
    Ok(Some(crate::locale::tr("Служебный модуль скинов вызвал вылет и отключён с резервной копией. Повторяем запуск без него; LAN-скины в этой сборке временно недоступны.").into()))
}

fn confirmed_skin_failure(text:&str)->Option<String>{
    let lines=text.lines().collect::<Vec<_>>();
    lines.iter().enumerate().find_map(|(index,line)|{
        let l=line.to_ascii_lowercase();
        if ["/warn]","/info]","/debug]","[warn]","[info]","[debug]"].iter().any(|s|l.contains(s)){return None}
        let patch=l.contains("transformation rule")&&l.contains("customskinloader:")&&l.contains("did not modify any bytecode")&&l.contains("exception");
        let split=l.contains("resolutionexception")&&l.contains("customskinloader")&&l.contains("minecraft")&&(l.contains("export package")||l.contains("contains package"));
        let mixin=(l.contains("mixin apply failed")||l.contains("mixin apply error"))&&l.contains("customskinloader");
        let root=(l.starts_with("java.")||l.starts_with("caused by:")||l.starts_with("exception in thread"))&&(l.contains("exception:")||l.contains("error:"));
        let caller=root&&lines.iter().skip(index+1).find(|s|!s.trim().is_empty()).is_some_and(|s|{let s=s.trim().to_ascii_lowercase();s.starts_with("at ")&&s.contains("customskinloader.")});
        (patch||split||mixin||caller).then(||line.chars().take(1000).collect())
    })
}

fn configure(game_dir: &Path) -> Result<(), String> {
    let path = game_dir.join("CustomSkinLoader/CustomSkinLoader.json");
    let mut config: Value = if path.exists() {
        serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?).map_err(|e| crate::locale::formatted("Некорректная конфигурация CustomSkinLoader: {e}", &[], &[("e", format!("{}", e))]))?
    } else { json!({"loadlist":[{"name":"Mojang","type":"MojangAPI","apiRoot":"https://api.mojang.com/","sessionRoot":"https://sessionserver.mojang.com/"}],"enableLocalProfileCache":true,"cacheExpiry":15}) };
    if !config.is_object() { return Err(crate::locale::tr("CustomSkinLoader.json должен содержать объект").into()); }
    let list = config.as_object_mut().unwrap().entry("loadlist").or_insert_with(|| json!([]));
    let list = list.as_array_mut().ok_or(crate::locale::tr("loadlist должен быть массивом"))?;
    list.retain(|entry| entry.get("name").and_then(Value::as_str) != Some("ImLauncher LAN"));
    list.insert(0, json!({"name":"ImLauncher LAN","type":"CustomSkinAPI","root":"ImLauncher/"}));
    write_if_changed(&path, &serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?)
}

pub fn refresh_all(paths: &AppPaths, profile: &OfflineProfile, config: &AppConfig) -> Result<(), String> {
    for instance in load_instances(paths).map_err(|e| e.to_string())? {
        if instance.game_dir.join("CustomSkinLoader").is_dir() { if config.imlink.lan_skins { refresh_instance(paths, &instance.game_dir, profile, config)?; } else { clear_profiles(&instance.game_dir)?; } }
    }
    Ok(())
}

fn refresh_instance(paths: &AppPaths, game_dir: &Path, profile: &OfflineProfile, config: &AppConfig) -> Result<(), String> {
    let root = game_dir.join("CustomSkinLoader/ImLauncher");
    fs::create_dir_all(root.join("textures")).map_err(|e| e.to_string())?;
    let mut profiles = vec![(profile.name.clone(), profile.cosmetics.model.clone(), profile.cosmetics.skin_hash.clone(), super::selected_skin_path(paths, profile))];
    if config.imlink.enabled {
        for friend in &config.imlink.friends {
            if uuid::Uuid::parse_str(&friend.profile_id).is_err() { continue; }
            let manifest = paths.cosmetics.join("peers").join(&friend.profile_id).join("manifest.json");
            if let Ok(bytes) = fs::read(manifest) {
                if let Ok(peer) = serde_json::from_slice::<crate::imlink::cosmetics::CosmeticsManifest>(&bytes) {
                    profiles.push((peer.nickname, peer.model, peer.skin_hash.clone(), Some(paths.cosmetics.join("peer_objects").join(peer.skin_hash))));
                }
            }
        }
    }
    let mut allowed = std::collections::HashSet::new();
    for (name, model, hash, source) in profiles {
        if !crate::is_valid_minecraft_username(&name) || hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) { continue; }
        let Some(source) = source.filter(|p| p.is_file()) else { continue; };
        let bytes = fs::read(source).map_err(|e| e.to_string())?;
        if super::sha256_hex(&bytes) != hash { continue; }
        write_if_changed(&root.join("textures").join(format!("{hash}.png")), &bytes)?;
        let model = if model == "slim" { "slim" } else { "default" };
        let data = json!({"username":name,"skins":{model:format!("{hash}.png")}});
        // CSL resolves profiles by the in-game name, including offline servers
        // whose UUID is recalculated from the current name.
        allowed.insert(format!("{name}.json"));
        write_if_changed(&root.join(format!("{name}.json")), &serde_json::to_vec(&data).map_err(|e| e.to_string())?)?;
    }
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())?.filter_map(Result::ok) {
        if entry.path().extension().is_some_and(|v| v == "json") && !allowed.contains(&entry.file_name().to_string_lossy().to_string()) { fs::remove_file(entry.path()).map_err(|e| e.to_string())?; }
    }
    Ok(())
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if fs::read(path).ok().as_deref() == Some(bytes) { return Ok(()); }
    crate::core::files::atomic_write(path, bytes).map_err(|e| e.to_string())
}

fn clear_profiles(game_dir: &Path) -> Result<(),String> {
    let root=game_dir.join("CustomSkinLoader/ImLauncher");
    if let Ok(entries)=fs::read_dir(root){for entry in entries.filter_map(Result::ok){if entry.path().extension().is_some_and(|v|v=="json"){fs::remove_file(entry.path()).map_err(|e|e.to_string())?;}}}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn jar(entries:&[(&str,&[u8])])->Vec<u8>{
        use std::io::Write;let mut z=zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for (name,bytes) in entries{z.start_file(*name,zip::write::SimpleFileOptions::default()).unwrap();z.write_all(bytes).unwrap();}z.finish().unwrap().into_inner()
    }
    fn fixture()->(AppPaths,Instance,OfflineProfile){
        let root=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(uuid::Uuid::new_v4().to_string());
        let paths=AppPaths{instances:root.join("instances"),cache:root.join("cache"),objects:root.join("objects"),logs:root.join("logs"),servers:root.join("servers"),runtime:root.join("runtime"),cosmetics:root.join("cosmetics"),root};paths.ensure().unwrap();
        let id=uuid::Uuid::new_v4();let game_dir=paths.instances.join(id.to_string()).join("game");fs::create_dir_all(game_dir.join("mods")).unwrap();
        let instance=Instance{id,name:"Skin test".into(),minecraft_version:"1.20.1".into(),loader:LoaderKind::Forge,loader_version:Some("47.4.0".into()),game_dir,icon_path:None,java_path:None,memory_mb:4096,launch:Default::default(),source:crate::core::models::InstanceSource::Native,mods:vec![]};
        let mut config=AppConfig::default();config.imlink.lan_skins=true;config.save(&paths).unwrap();(paths,instance,OfflineProfile::new("Alice"))
    }
    fn fake_spec(bytes:&[u8])->Artifact{use sha2::Digest;Artifact{filename:"test-forgev2.jar".into(),url:"unused".into(),hash:hex::encode(sha2::Sha512::digest(bytes)),target:FORGE_NAME.into()}}
    #[test]fn forge_and_neoforge_use_version_specific_artifacts(){
        let (_,mut i,_)=fixture();assert_eq!(artifact(&i).unwrap().filename,FORGE_FILE);
        i.minecraft_version="1.20.4".into();assert_eq!(artifact(&i).unwrap().filename,FORGE_FILE);
        i.loader=LoaderKind::NeoForge;i.minecraft_version="1.21.1".into();assert_eq!(artifact(&i).unwrap().target,NEO_NAME);assert_eq!(artifact(&i).unwrap().filename,NEO_FILE);
        i.loader=LoaderKind::Forge;assert_eq!(artifact(&i).unwrap().target,NEO_NAME);
        i.loader=LoaderKind::Fabric;i.minecraft_version="1.21.8".into();assert_eq!(artifact(&i).unwrap().target,FABRIC_NAME);
    }
    #[test]fn neoforge_retires_bootstrap_and_non_stub_generated_core(){
        let (p,mut i,profile)=fixture();i.loader=LoaderKind::NeoForge;i.minecraft_version="1.21.1".into();
        let old=jar(&[("bootstrap/Marker.class",b"old")]);let core_bytes=jar(&[("customskinloader/Marker.class",b"generated")]);
        fs::write(i.game_dir.join("mods").join(RUNTIME_NAME),&old).unwrap();let core=i.game_dir.join("CustomSkinLoader/Core/CustomSkinLoader-Common.jar");fs::create_dir_all(core.parent().unwrap()).unwrap();fs::write(&core,&core_bytes).unwrap();
        let valid=jar(&[("customskinloader/Marker.class",b"14.28")]);let mut spec=fake_spec(&valid);spec.target=NEO_NAME.into();spec.filename=NEO_FILE.into();
        let target=prepare_using(&p,&i,&profile,spec.clone(),|_,path|write_if_changed(path,&valid)).unwrap().unwrap();assert_eq!(target.file_name().unwrap(),NEO_NAME);assert!(!core.exists());assert!(!i.game_dir.join("mods").join(RUNTIME_NAME).exists());
        let saved=walkdir::WalkDir::new(p.instances.join(i.id.to_string()).join("runtime-backups")).into_iter().flatten().filter(|e|e.file_type().is_file()).map(|e|fs::read(e.path()).unwrap()).collect::<Vec<_>>();assert!(saved.contains(&old));assert!(saved.contains(&core_bytes));
        prepare_using(&p,&i,&profile,spec,|_,_|panic!("must reuse cache")).unwrap();
    }
    #[test]fn neoforge_preserves_user_install_and_unowned_core(){
        let (p,mut i,profile)=fixture();i.loader=LoaderKind::NeoForge;i.minecraft_version="1.21.1".into();
        let valid=jar(&[("customskinloader/Marker.class",b"14.28")]);let user=i.game_dir.join("mods").join(NEO_FILE);fs::write(&user,&valid).unwrap();
        let core=i.game_dir.join("CustomSkinLoader/Core/CustomSkinLoader-Common.jar");fs::create_dir_all(core.parent().unwrap()).unwrap();fs::write(&core,b"unowned").unwrap();
        let mut spec=fake_spec(&valid);spec.target=NEO_NAME.into();let actual=prepare_using(&p,&i,&profile,spec,|_,_|panic!("user installation preserved")).unwrap().unwrap();assert_eq!(actual,user);assert_eq!(fs::read(core).unwrap(),b"unowned");
    }
    #[test]fn compatibility_registry_has_exact_releases_and_never_uses_15_bootstrap(){
        let (_,mut i,_)=fixture();let registry:Vec<Compatibility>=serde_json::from_str(include_str!("../../assets/skin-runtime-compatibility.json")).unwrap();
        for r in registry{for loader in &r.loaders{for version in &r.minecraft{
            i.loader=LoaderKind::from_text(loader);i.minecraft_version=version.clone();if !super::super::supports_minecraft_version(version){continue}
            let selected=artifact(&i).unwrap();assert!(selected.filename.contains("14.28"));assert_ne!(selected.target,RUNTIME_NAME);assert_eq!(selected.hash.len(),128);
        }}}
        for version in ["1.21.1-pre1","1.20.1-forge","24w14a","1.22","1.17","1.16.4","99.1.2"]{i.loader=LoaderKind::Forge;i.minecraft_version=version.into();assert!(artifact(&i).is_none(),"{version}");}
        i.loader=LoaderKind::Vanilla;i.minecraft_version="1.21.1".into();assert!(artifact(&i).is_none());
    }
    #[test]fn unknown_version_retires_owned_runtime_without_downloading(){
        let (p,mut i,profile)=fixture();i.minecraft_version="1.22".into();fs::write(i.game_dir.join("mods").join(RUNTIME_NAME),b"old").unwrap();fs::write(i.game_dir.join("mods/user.jar"),b"user").unwrap();
        assert!(prepare(&p,&i,&profile).unwrap().is_none());assert!(!i.game_dir.join("mods").join(RUNTIME_NAME).exists());assert_eq!(fs::read(i.game_dir.join("mods/user.jar")).unwrap(),b"user");
    }
    const PATCH_ERROR:&str="java.lang.IllegalStateException: Transformation rule 'customskinloader:skin-manager-patch/skin-manager.constructor.v1' selected net/minecraft/client/resources/SkinManager for protocol=0, world=0 but did not modify any bytecode.";
    #[test]fn confirmed_owned_failure_is_backed_up_and_blocked_for_the_same_artifact(){
        let (p,i,profile)=fixture();let valid=jar(&[("customskinloader/Marker.class",b"simulated")]);let spec=fake_spec(&valid);fs::write(i.game_dir.join("mods").join(FORGE_NAME),&valid).unwrap();fs::write(i.game_dir.join("mods/user.jar"),b"unchanged").unwrap();
        let since=std::time::SystemTime::now();std::thread::sleep(std::time::Duration::from_millis(20));let reports=i.game_dir.join("crash-reports");fs::create_dir_all(&reports).unwrap();fs::write(reports.join("current.txt"),PATCH_ERROR).unwrap();
        assert!(recover_after_crash(&p,&i,since).unwrap().is_some());assert!(blocked(&p,&i,&spec));assert!(!i.game_dir.join("mods").join(FORGE_NAME).exists());assert_eq!(fs::read(i.game_dir.join("mods/user.jar")).unwrap(),b"unchanged");
        assert!(prepare_using(&p,&i,&profile,spec.clone(),|_,_|panic!("must not reinstall a failed artifact")).unwrap_err().contains("отключён"));
        assert!(recover_after_crash(&p,&i,since).unwrap().is_none());let mut changed=spec;changed.hash="different".into();assert!(!blocked(&p,&i,&changed));
    }
    #[test]fn recovery_never_touches_user_loader_old_crash_or_unrelated_error(){
        let (p,i,_)=fixture();let mods=i.game_dir.join("mods");fs::write(mods.join(FORGE_NAME),b"owned").unwrap();let reports=i.game_dir.join("crash-reports");fs::create_dir_all(&reports).unwrap();let log=reports.join("current.txt");
        fs::write(&log,PATCH_ERROR).unwrap();std::thread::sleep(std::time::Duration::from_millis(20));let since=std::time::SystemTime::now();assert!(recover_after_crash(&p,&i,since).unwrap().is_none());
        fs::write(&log,"java.lang.IllegalStateException: unrelated renderer\n[Render thread/INFO] OpenGL 4.5 detected\n[main/WARN] Mixin apply failed customskinloader").unwrap();assert!(recover_after_crash(&p,&i,since).unwrap().is_none());
        fs::write(&log,PATCH_ERROR).unwrap();let user=mods.join("CustomSkinLoader-manual.jar");fs::write(&user,b"user").unwrap();assert!(recover_after_crash(&p,&i,since).unwrap().is_none());assert_eq!(fs::read(user).unwrap(),b"user");assert!(mods.join(FORGE_NAME).is_file());
    }
    #[test]fn recovery_checks_the_direct_java_caller_not_arbitrary_stack_mentions(){
        assert!(confirmed_skin_failure("java.lang.NoSuchMethodError: game.Method\n\tat TRANSFORMER/customskinloader@14.28/customskinloader.SkinLoader.load(SkinLoader.java:12)\n").is_some());
        assert!(confirmed_skin_failure("java.lang.IllegalStateException: unrelated\n\tat another.mod.Renderer.draw(Renderer.java:12)\n\tat customskinloader.SkinLoader.load(SkinLoader.java:20)\n").is_none());
    }
    #[test]fn recovery_does_not_blame_a_startup_error_when_the_crash_report_has_another_cause(){
        let (p,i,_)=fixture();fs::write(i.game_dir.join("mods").join(FORGE_NAME),b"owned").unwrap();let since=std::time::SystemTime::now();std::thread::sleep(std::time::Duration::from_millis(20));
        fs::create_dir_all(i.game_dir.join("crash-reports")).unwrap();fs::write(i.game_dir.join("crash-reports/current.txt"),"java.lang.IllegalStateException: another.mod caused this crash").unwrap();
        fs::write(p.logs.join(format!("game-{}.log",i.id)),PATCH_ERROR).unwrap();assert!(recover_after_crash(&p,&i,since).unwrap().is_none());assert!(i.game_dir.join("mods").join(FORGE_NAME).is_file());
    }
    #[test]fn owned_bootstrap_and_generated_stub_move_to_backup_once(){
        let (p,i,profile)=fixture();let mods=i.game_dir.join("mods");let old=jar(&[("bootstrap/Marker.class",b"marker")]);let common=jar(&[("net/minecraft/client/renderer/IImageBuffer.class",b"stub")]);
        fs::write(mods.join(RUNTIME_NAME),&old).unwrap();let core=i.game_dir.join("CustomSkinLoader/Core/CustomSkinLoader-Common.jar");fs::create_dir_all(core.parent().unwrap()).unwrap();fs::write(&core,&common).unwrap();
        fs::write(mods.join("other.jar"),b"unchanged").unwrap();fs::write(mods.join("CustomSkinLoader-disabled.jar.disabled"),&common).unwrap();
        let valid=jar(&[("customskinloader/Marker.class",b"valid")]);let spec=fake_spec(&valid);let calls=std::cell::Cell::new(0);
        let target=prepare_using(&p,&i,&profile,spec.clone(),|_,path|{calls.set(calls.get()+1);write_if_changed(path,&valid)}).unwrap().unwrap();assert_eq!(fs::read(&target).unwrap(),valid);assert_eq!(calls.get(),1);assert!(!mods.join(RUNTIME_NAME).exists());assert!(!core.exists());
        let backup=p.instances.join(i.id.to_string()).join("runtime-backups/skins");let saved=walkdir::WalkDir::new(backup).into_iter().flatten().filter(|e|e.file_type().is_file()).map(|e|fs::read(e.path()).unwrap()).collect::<Vec<_>>();assert!(saved.contains(&old));assert!(saved.contains(&common));
        assert_eq!(fs::read(mods.join("other.jar")).unwrap(),b"unchanged");assert!(mods.join("CustomSkinLoader-disabled.jar.disabled").is_file());
        prepare_using(&p,&i,&profile,spec,|_,_|panic!("must reuse verified cache")).unwrap();assert!(validate_modules(&i).is_ok());
        let cfg:Value=serde_json::from_slice(&fs::read(i.game_dir.join("CustomSkinLoader/CustomSkinLoader.json")).unwrap()).unwrap();assert_eq!(cfg["loadlist"].as_array().unwrap().iter().filter(|v|v["name"]=="ImLauncher LAN").count(),1);
    }
    #[test]fn user_loader_is_preserved_and_disabled_archives_are_not_installed(){
        let (p,i,profile)=fixture();let valid=jar(&[("customskinloader/Marker.class",b"ok")]);let user=i.game_dir.join("mods/CustomSkinLoader_ForgeV2-14.28.jar");fs::write(&user,&valid).unwrap();fs::write(i.game_dir.join("mods/CustomSkinLoader-unused.jar.disabled"),b"disabled").unwrap();
        let target=prepare_using(&p,&i,&profile,fake_spec(&valid),|_,_|panic!("do not download over a user's loader")).unwrap().unwrap();assert_eq!(target,user);assert_eq!(fs::read(user).unwrap(),valid);assert!(!i.game_dir.join("mods").join(FORGE_NAME).exists());
    }
    #[test]fn unsafe_user_bootstrap_is_reported_without_removing_it(){
        let (p,i,profile)=fixture();let nested=jar(&[("net/minecraft/client/renderer/IImageBuffer.class",b"stub")]);let bytes=jar(&[("META-INF/jar-jar/CustomSkinLoader-Common.jar",&nested)]);let user=i.game_dir.join("mods/CustomSkinLoader_Universal.jar");fs::write(&user,&bytes).unwrap();
        let error=prepare_using(&p,&i,&profile,fake_spec(&[]),|_,_|panic!("respect user file")).unwrap_err();assert!(error.contains("ForgeV2"));assert_eq!(fs::read(user).unwrap(),bytes);assert!(validate_modules(&i).is_err());
    }
    #[test]fn disabling_lan_skins_backs_up_only_managed_files(){
        let (p,i,profile)=fixture();let mods=i.game_dir.join("mods");fs::write(mods.join(FORGE_NAME),b"managed").unwrap();fs::write(mods.join("user.jar"),b"user").unwrap();let mut cfg=AppConfig::load_or_create(&p).unwrap();cfg.imlink.lan_skins=false;cfg.save(&p).unwrap();
        assert!(prepare_using(&p,&i,&profile,fake_spec(&[]),|_,_|panic!("disabled")).unwrap().is_none());assert!(!mods.join(FORGE_NAME).exists());assert_eq!(fs::read(mods.join("user.jar")).unwrap(),b"user");
        assert!(walkdir::WalkDir::new(p.instances.join(i.id.to_string()).join("runtime-backups")).into_iter().flatten().any(|e|e.file_type().is_file()&&fs::read(e.path()).unwrap()==b"managed"));
    }
    #[test]
    fn local_provider_keeps_arm_model_and_falls_back_for_unknown_players() {
        let root=std::env::temp_dir().join(format!("imlauncher-skin-{}",uuid::Uuid::new_v4()));
        let paths=AppPaths{root:root.clone(),instances:root.join("instances"),cache:root.join("cache"),objects:root.join("objects"),logs:root.join("logs"),servers:root.join("servers"),runtime:root.join("runtime"),cosmetics:root.join("cosmetics")};paths.ensure().unwrap();
        let skin=image::RgbaImage::from_pixel(64,64,image::Rgba([120,180,140,255]));
        let png=root.join("skin.png");skin.save(&png).unwrap();
        let mut profile=OfflineProfile::new("Alice");profile.cosmetics.model="slim".into();profile.cosmetics.skin_hash=crate::cosmetics::import_skin(&paths,&png).unwrap();
        let game=root.join("game");configure(&game).unwrap();refresh_instance(&paths,&game,&profile,&AppConfig::default()).unwrap();
        let data:Value=serde_json::from_slice(&fs::read(game.join("CustomSkinLoader/ImLauncher/Alice.json")).unwrap()).unwrap();
        assert!(data["skins"]["slim"].as_str().unwrap().ends_with(".png"));
        assert!(!game.join("CustomSkinLoader/ImLauncher/Unknown.json").exists());
        let config:Value=serde_json::from_slice(&fs::read(game.join("CustomSkinLoader/CustomSkinLoader.json")).unwrap()).unwrap();
        assert_eq!(config["loadlist"][0]["type"],"CustomSkinAPI");assert!(config["loadlist"].as_array().unwrap().iter().any(|v|v["type"]=="MojangAPI"));
        fs::remove_dir_all(root).unwrap();
    }
}
