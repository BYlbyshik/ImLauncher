use slint::Model;
use std::{collections::HashMap, fs, io::{Read, Write}, net::TcpListener, path::PathBuf, sync::{Arc, Mutex, atomic::AtomicBool}, thread, time::Duration};
use serde_json::{json, Value};
use slint::ComponentHandle;
use sha2::{Digest, Sha512};
use crate::{core::{config::{AppConfig, ContentSettings}, models::{Instance, InstanceSource, LaunchSettings, LoaderKind}, paths::AppPaths}, content::{modrinth::ModrinthProvider, repair::update_single_mod}, server::{builder, backups}, imlink::sync};

/// Slint installs one process-wide event loop proxy. A lock cannot unset it
/// between tests, so each UI harness runs once in its own copy of this binary.
pub(crate) fn isolated_slint_test<T: Fn()>(_: T) -> bool {
    const CHILD: &str = "IMLAUNCHER_ISOLATED_SLINT_TEST";
    let (_, name) = std::any::type_name::<T>().split_once("::").expect("test name");
    if std::env::var(CHILD).as_deref() == Ok(name) {
        println!("Starting Slint test {name}");
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .output()
        .expect("run isolated Slint test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // libtest reports success for zero matches. Verify that the child actually ran.
    assert!(
        output.status.success() && stdout.contains(&format!("Starting Slint test {name}")),
        "Isolated test {name} returned {}\n{stdout}\n{}",
        output.status, String::from_utf8_lossy(&output.stderr)
    );
    false
}

fn paths() -> AppPaths {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(uuid::Uuid::new_v4().to_string());
    let paths = AppPaths { instances: root.join("instances"), cache: root.join("cache"), objects: root.join("objects"), logs: root.join("logs"), servers: root.join("servers"), runtime: root.join("runtime"), cosmetics: root.join("cosmetics"), root };
    paths.ensure().unwrap(); paths
}

#[test]fn corrupted_profile_is_never_replaced_by_a_new_skin_or_import(){let p=paths();let bytes=b"{broken-profile";fs::write(p.profiles_file(),bytes).unwrap();assert!(crate::cosmetics::ensure_primary_profile(&p,"Player").is_err());assert!(crate::cosmetics::save_primary_profile(&p,&crate::core::models::OfflineProfile::new("Player")).is_err());assert!(crate::core::config::merge_offline_profile_names(&p,["Imported".into()]).is_err());assert_eq!(fs::read(p.profiles_file()).unwrap(),bytes);}

#[test]fn diagnostic_archive_stays_valid_json_when_redacting_paths_and_tokens(){let p=paths();let i=instance(&p);let report=crate::diagnostics::DiagnosticReport{title:"test".into(),detail:"access_token=abc123\nAddress 198.51.100.42\nQuoted \"path\"".into(),action:"Review".into(),source:Some(p.root.join("log.txt")),suspects:vec![],root_exception:None,evidence:vec![],preflight:vec![]};let file=crate::diagnostics::evidence::archive(&p,&i,&report).unwrap();let bytes=fs::read(file).unwrap();let json:Value=serde_json::from_slice(&bytes).unwrap();let text=json["detail"].as_str().unwrap();assert!(!text.contains("abc123"));assert!(!text.contains("198.51.100.42"));assert!(text.contains("Quoted \"path\""));}

fn instance(paths: &AppPaths) -> Instance {
    let id = uuid::Uuid::new_v4();
    let game_dir = paths.instances.join(id.to_string()).join("game");
    fs::create_dir_all(game_dir.join("mods")).unwrap();
    Instance { id, name: "Audit".into(), minecraft_version: "1.20.1".into(), loader: LoaderKind::Fabric, loader_version: Some("0.16.0".into()), game_dir, icon_path: None, java_path: None, memory_mb: 4096, launch: LaunchSettings::default(), source: InstanceSource::Native, mods: vec![] }
}

struct MockHttp { base: String, routes: Arc<Mutex<HashMap<String, Vec<u8>>>>, hits: Arc<Mutex<Vec<String>>> }
impl MockHttp {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let r = routes.clone(); let h = hits.clone();
        thread::spawn(move || { for stream in listener.incoming() { let Ok(mut stream) = stream else { break };
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new(); let mut byte = [0u8; 1];
            while stream.read(&mut byte).unwrap_or(0) != 0 { request.push(byte[0]); if request.ends_with(b"\r\n\r\n") { break; } }
            let text = String::from_utf8_lossy(&request);
            let length=text.lines().filter_map(|line|line.split_once(':')).find(|(key,_)|key.eq_ignore_ascii_case("content-length")).and_then(|(_,value)|value.trim().parse::<usize>().ok()).unwrap_or(0);
            if length>2*1024*1024{continue}
            let mut request_body=vec![0;length];if stream.read_exact(&mut request_body).is_err(){continue}
            let path = text.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap().to_string();
            h.lock().unwrap().push(path.clone());
            if path == "/partial" { let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort"); continue; }
            let body = r.lock().unwrap().get(&path).cloned();
            let status = if body.is_some() { "200 OK" } else { "404 Not Found" };
            let body = body.unwrap_or_default();
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(&body);
        }});
        Self { base, routes, hits }
    }
    fn bytes(&self, path: &str, bytes: Vec<u8>) { self.routes.lock().unwrap().insert(path.into(), bytes); }
    fn json(&self, path: &str, value: Value) { self.bytes(path, serde_json::to_vec(&value).unwrap()); }
    fn provider(&self) -> ModrinthProvider { let mut settings = ContentSettings::default(); settings.active_provider = "modrinth".into(); settings.modrinth_api_base = self.base.clone(); ModrinthProvider::new(settings) }
    fn version(&self, project: &str, id: &str, filename: &str, bytes: Vec<u8>, dependencies: Value) -> Value {
        let hash = hex::encode(Sha512::digest(&bytes)); self.bytes(&format!("/files/{filename}"), bytes);
        json!({"id":id,"project_id":project,"version_number":id,"files":[{"url":format!("{}/files/{filename}",self.base),"filename":filename,"primary":true,"hashes":{"sha512":hash}}],"dependencies":dependencies})
    }
}

fn jar(id: &str, version: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
    writer.write_all(serde_json::to_string(&json!({"schemaVersion":1,"id":id,"name":id,"version":version,"environment":"*"})).unwrap().as_bytes()).unwrap();
    writer.finish().unwrap().into_inner()
}

#[test]
fn regression_pinned_dependency_version_is_respected() {
    let p=paths(); let http=MockHttp::new();
    let parent = http.version("parent", "p1", "parent.jar", b"parent".to_vec(), json!([{"dependency_type":"required","project_id":"library","version_id":"lib-pinned"}]));
    let wrong = http.version("library", "lib-newest", "library-newest.jar", b"newest".to_vec(), json!([]));
    let pinned = http.version("library", "lib-pinned", "library-pinned.jar", b"pinned".to_vec(), json!([]));
    http.json("/version/lib-pinned", pinned);
    http.json("/project/parent/version", json!([parent])); http.json("/project/library/version", json!([wrong]));
    let files = http.provider().install_project_with_dependencies_progress("parent", "1.20.1", "fabric", &p.root.join("mods"), &mut |_,_,_|{}).unwrap();
    assert!(files.iter().any(|f| f.ends_with("library-pinned.jar")));
    assert!(http.hits.lock().unwrap().iter().any(|u| u == "/version/lib-pinned"));
}

#[test]
fn regression_dependency_with_only_version_id_is_installed() {
    let p=paths(); let http=MockHttp::new();
    let parent = http.version("parent", "p1", "parent.jar", b"parent".to_vec(), json!([{"dependency_type":"required","project_id":null,"version_id":"lib-pinned"}]));
    let pinned = http.version("library", "lib-pinned", "library-pinned.jar", b"pinned".to_vec(), json!([]));
    http.json("/version/lib-pinned", pinned);
    http.json("/project/parent/version", json!([parent]));
    let files = http.provider().install_project_with_dependencies_progress("parent", "1.20.1", "fabric", &p.root.join("mods"), &mut |_,_,_|{}).unwrap();
    assert_eq!(files.len(), 2);
}

#[test]
fn regression_single_update_replaces_dependency_without_duplicate() {
    let p=paths(); let i=instance(&p); let http=MockHttp::new();
    let old=jar("parent", "1");
    fs::write(i.game_dir.join("mods/parent-1.jar"), &old).unwrap();
    fs::write(i.game_dir.join("mods/library-1.jar"), jar("library","1")).unwrap();
    let old_remote=http.version("parent","parent-1","parent-1.jar",old.clone(),json!([]));
    http.json(&format!("/version_file/{}",hex::encode(Sha512::digest(&old))), old_remote);
    let new_remote=http.version("parent","parent-2","parent-2.jar",jar("parent","2"),json!([{"dependency_type":"required","project_id":"library","version_id":"library-2"}]));
    let dep=http.version("library","library-2","library-2.jar",jar("library","2"),json!([]));
    http.json("/project/parent/version",json!([new_remote])); http.json("/version/library-2",dep.clone()); http.json("/project/library/version",json!([dep]));
    update_single_mod(&i,"parent-1.jar",&http.provider()).unwrap();
    assert!(!i.game_dir.join("mods/library-1.jar").exists());
    assert!(i.game_dir.join("mods/library-2.jar").is_file());
}

#[test]
fn regression_saving_ram_keeps_custom_server_properties() {
    let p=paths(); let dir=p.servers.join("test"); fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("server.properties"),"level-name=MyWorld\nlevel-seed=123\nallow-flight=true\nserver-port=25565\n").unwrap();
    let mut settings=builder::load_server_settings(&dir); settings.memory_mb=6144;
    builder::save_server_settings(&dir,&settings).unwrap();
    let after=fs::read_to_string(dir.join("server.properties")).unwrap();
    assert!(after.contains("level-name=MyWorld")); assert!(after.contains("level-seed=123")); assert!(after.contains("allow-flight=true"));
}

#[test]
fn regression_backup_includes_custom_world() {
    let p=paths(); let dir=p.servers.join("test"); fs::create_dir_all(dir.join("MyWorld")).unwrap();
    fs::write(dir.join("server.properties"),"level-name=MyWorld\n").unwrap(); fs::write(dir.join("MyWorld/level.dat"),b"valuable-world").unwrap();
    let backup=backups::create_backup(&dir).unwrap();
    assert!(backup.path.join("MyWorld/level.dat").is_file()); assert!(backup.path.join("server.properties").is_file());
}

#[test]
fn regression_corrupt_settings_are_preserved() {
    let p=paths(); let original=b"{\"imlink\":{\"friends\":[\"important\"]},";
    fs::write(p.settings_file(),original).unwrap();
    let _=AppConfig::load_or_create(&p).unwrap();
    let after=fs::read(p.settings_file()).unwrap(); assert_ne!(&after, original);
    assert!(serde_json::from_slice::<Value>(&after).is_ok());
    assert!(fs::read_dir(&p.root).unwrap().filter_map(Result::ok).any(|e| e.file_name().to_string_lossy().contains("damaged-") && fs::read(e.path()).unwrap_or_default() == original));
}

#[test]
fn regression_download_body_error_is_retried() {
    let p=paths(); let http=MockHttp::new();
    let result=http.provider().download_verified_progress(&format!("{}/partial",http.base),None,None,&p.root.join("download.jar"),&mut |_,_|{});
    assert!(result.is_err());
    assert_eq!(http.hits.lock().unwrap().iter().filter(|s| *s=="/partial").count(),4);
}

fn sync_server(state: sync::SharedPackState) -> u16 {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap(); let port=listener.local_addr().unwrap().port(); drop(listener);
    sync::start_sync_server(port,state,Arc::new(AtomicBool::new(true)),Arc::new(AtomicBool::new(true)),None).unwrap(); port
}

#[test]
fn regression_pack_update_preserves_instance_and_saves() {
    let host=paths(); let client=paths(); let i=instance(&host);
    fs::write(i.game_dir.join("mods/test.jar"),b"version1").unwrap();
    let pack1=sync::build_shared_pack(&i).unwrap();
    let state=Arc::new(Mutex::new(Some(pack1.clone()))); let port=sync_server(state.clone()); let ip="127.0.0.1".parse().unwrap();
    let first=sync::synchronize_pack(&client,ip,port,&pack1.manifest,|_,_|{}).unwrap();
    fs::create_dir_all(first.game_dir.join("saves/LocalWorld")).unwrap();
    fs::write(i.game_dir.join("mods/test.jar"),b"version2").unwrap();
    let pack2=sync::build_shared_pack(&i).unwrap(); assert_ne!(pack1.manifest.pack_id,pack2.manifest.pack_id);
    *state.lock().unwrap()=Some(pack2.clone());
    let second=sync::synchronize_pack(&client,ip,port,&pack2.manifest,|_,_|{}).unwrap();
    assert_eq!(first.id,second.id); assert!(second.game_dir.join("saves/LocalWorld").exists());
    let backups=second.game_dir.join(".imlauncher/sync-backups");
    let before=fs::read_dir(&backups).unwrap().count();
    let again=sync::synchronize_pack(&client,ip,port,&pack2.manifest,|_,_|{}).unwrap();
    assert_eq!(again.id,second.id);
    assert_eq!(fs::read_dir(backups).unwrap().count(),before);
}

#[test]
fn regression_valid_large_manifest_is_transferred() {
    let p=paths(); let manifest=sync::PackManifest { protocol:1, source_id:String::new(), pack_id:"a".repeat(64), name:"Large pack".into(), minecraft:"1.20.1".into(), loader:"Fabric".into(), loader_version:None,
        files:(0..4000).map(|n| sync::PackFile { relative_path:format!("config/subfolder/config-{n:05}.json"),size:1,sha256:"a".repeat(64) }).collect() };
    let bytes=serde_json::to_vec(&manifest).unwrap().len(); assert!(bytes>512*1024);
    let port=sync_server(Arc::new(Mutex::new(Some(sync::SharedPack {root:p.root, manifest}))));
    assert!(sync::fetch_manifest("127.0.0.1".parse().unwrap(),port).is_ok());
}

#[test]
fn missing_required_dependency_does_not_change_live_mods() {
    let p=paths();let http=MockHttp::new();let mods=p.root.join("mods");fs::create_dir_all(&mods).unwrap();fs::write(mods.join("keep.jar"),b"keep").unwrap();
    let parent=http.version("parent","p1","parent.jar",b"parent".to_vec(),json!([{"dependency_type":"required","project_id":"missing","version_id":null}]));
    http.json("/project/parent/version",json!([parent]));http.json("/project/missing/version",json!([]));
    assert!(http.provider().install_project_with_dependencies_progress("parent","1.20.1","fabric",&mods,&mut|_,_,_|{}).is_err());
    assert_eq!(fs::read(mods.join("keep.jar")).unwrap(),b"keep");assert!(!mods.join("parent.jar").exists());
}

#[test]
fn chat_history_is_persistent() {
    let p=paths(); let history=p.root.join("chat.json");
    let state=crate::imlink::social::SocialState::with_history(history.clone());
    let id=state.push_outgoing_chat("friend:127.0.0.1".into(),"Player".into(),"Hello".into());
    state.set_delivery(&id,"Доставлено 1/1");
    let restored=crate::imlink::social::SocialState::with_history(history);
    let messages=restored.chat_snapshot("friend:127.0.0.1");assert_eq!(messages.len(),1);assert_eq!(messages[0].delivery,"Доставлено 1/1");
}

#[test]
fn lan_chat_retry_keeps_one_message_and_advertises_real_port() {
    let state=crate::imlink::social::SocialState::default();state.trust_peer("127.0.0.1".parse().unwrap());
    let presence=Arc::new(Mutex::new(crate::imlink::Presence{nickname:"Bob".into(),..Default::default()}));
    crate::imlink::social::start_social_server(0,presence.clone(),state.clone(),Arc::new(AtomicBool::new(true))).unwrap();
    let port=presence.lock().unwrap().social_port.unwrap();assert!(port>0);
    let id=uuid::Uuid::new_v4().to_string();
    for _ in 0..2 {crate::imlink::social::send_chat_with_id("127.0.0.1".parse().unwrap(),port,"Alice","Hello","",&id).unwrap();}
    assert_eq!(state.chat_snapshot("friend:127.0.0.1").len(),1);
}

#[test]
fn occupied_lan_port_uses_an_advertised_fallback() {
    let occupied=TcpListener::bind("127.0.0.1:0").unwrap();let port=occupied.local_addr().unwrap().port();
    let listener=crate::network::bind_lan_listener(port).unwrap();assert_ne!(listener.local_addr().unwrap().port(),port);
}

#[test]
fn world_transfer_copies_verified_files_without_overwriting_existing_world() {
    use crate::imlink::world_share as worlds;
    let p=paths();let i=instance(&p);let source=p.root.join("source-world");fs::create_dir_all(source.join("region")).unwrap();
    fs::write(source.join("level.dat"),b"world-state").unwrap();fs::write(source.join("region/r.0.0.mca"),b"chunk-data").unwrap();
    let shared=worlds::build_shared_world(&source,"MyWorld",|_,_|{}).unwrap();
    let offers=Arc::new(Mutex::new(Vec::new()));
    let receiver_offers=offers.clone();
    let (port,_)=worlds::start_world_server(0,Arc::new(Mutex::new(Some(shared.clone()))),offers,Arc::new(AtomicBool::new(true))).unwrap();
    worlds::send_offer("127.0.0.1".parse().unwrap(),port,&shared,"Alice",port).unwrap();
    assert_eq!(worlds::peek_offer(&receiver_offers).unwrap().sender_port,port);
    fs::create_dir_all(i.game_dir.join("saves/MyWorld")).unwrap();fs::write(i.game_dir.join("saves/MyWorld/level.dat"),b"keep-local").unwrap();
    let offer=worlds::IncomingWorldOffer{offer_id:shared.manifest.offer_id.clone(),world_name:"MyWorld".into(),total_size:shared.manifest.total_size,file_count:shared.manifest.files.len(),sender_nickname:"Alice".into(),sender_ip:"127.0.0.1".parse().unwrap(),sender_port:port,received_unix:0};
    let received=worlds::accept_offer(&i.game_dir,&offer,|_,_|{}).unwrap();
    assert_eq!(fs::read(received.join("level.dat")).unwrap(),b"world-state");assert_eq!(fs::read(i.game_dir.join("saves/MyWorld/level.dat")).unwrap(),b"keep-local");
}

#[test]
fn legacy_skin_conversion_restores_left_arm_and_leg() {
    let p=paths();let input=p.root.join("legacy.png");image::RgbaImage::from_pixel(64,32,image::Rgba([120,130,140,255])).save(&input).unwrap();
    let hash=crate::cosmetics::import_skin(&p,&input).unwrap();let path=crate::cosmetics::find_object(&p,&hash).unwrap();let image=image::open(path).unwrap().to_rgba8();
    assert_eq!(image.get_pixel(22,56).0[3],255);assert_eq!(image.get_pixel(38,56).0[3],255);assert_eq!(image.get_pixel(55,60).0[3],0);
}

#[test]
fn friends_exchange_skins_and_repair_the_cache_for_the_game_provider() {
    let host=paths();let receiver=paths();let instance=instance(&receiver);
    crate::core::config::save_instance(&receiver,&instance).unwrap();
    fs::create_dir_all(instance.game_dir.join("CustomSkinLoader")).unwrap();
    let source=host.root.join("skin.png");image::RgbaImage::from_pixel(64,64,image::Rgba([130,150,200,255])).save(&source).unwrap();
    let mut alice=crate::core::models::OfflineProfile::new("Alice");alice.cosmetics.model="slim".into();alice.cosmetics.skin_hash=crate::cosmetics::import_skin(&host,&source).unwrap();
    let state=crate::imlink::social::SocialState::default();state.trust_peer("127.0.0.1".parse().unwrap());
    let share=crate::imlink::cosmetics::build_share(&host,&alice).unwrap();
    let (port,_)=crate::imlink::cosmetics::start_server(0,Arc::new(Mutex::new(Some(share))),Arc::new(AtomicBool::new(true)),state).unwrap();
    let manifest=crate::imlink::cosmetics::sync_peer("127.0.0.1".parse().unwrap(),port,&receiver).unwrap();
    let cached=receiver.cosmetics.join("peer_objects").join(&manifest.skin_hash);fs::write(&cached,b"corrupt").unwrap();
    crate::imlink::cosmetics::sync_peer("127.0.0.1".parse().unwrap(),port,&receiver).unwrap();
    let mut config=AppConfig::default();config.imlink.friends.push(crate::core::config::ImLinkFriend{address:"127.0.0.1".into(),nickname:"Alice".into(),profile_id:alice.id.to_string(),added_unix:0});
    let bob=crate::core::models::OfflineProfile::new("Bob");crate::cosmetics::lan_runtime::refresh_all(&receiver,&bob,&config).unwrap();
    let profile:Value=serde_json::from_slice(&fs::read(instance.game_dir.join("CustomSkinLoader/ImLauncher/Alice.json")).unwrap()).unwrap();assert!(profile["skins"]["slim"].is_string());
    assert_eq!(crate::cosmetics::sha256_hex(&fs::read(cached).unwrap()),alice.cosmetics.skin_hash);
}

#[test]
fn settings_commit_preserves_edits_across_multiple_categories() {
    if !isolated_slint_test(settings_commit_preserves_edits_across_multiple_categories) { return; }
    use slint::platform::{Platform,PlatformError,WindowAdapter,software_renderer::{MinimalSoftwareWindow,RepaintBufferType}};
    type Events=Arc<Mutex<Vec<Box<dyn FnOnce()+Send>>>>;
    #[derive(Clone)]struct Proxy(Events);
    impl slint::platform::EventLoopProxy for Proxy {
        fn quit_event_loop(&self)->Result<(),slint::EventLoopError>{Ok(())}
        fn invoke_from_event_loop(&self,event:Box<dyn FnOnce()+Send>)->Result<(),slint::EventLoopError>{self.0.lock().unwrap().push(event);Ok(())}
    }
    struct TestPlatform(std::rc::Rc<MinimalSoftwareWindow>,std::rc::Rc<std::cell::RefCell<String>>,Events);
    impl Platform for TestPlatform {fn new_event_loop_proxy(&self)->Option<Box<dyn slint::platform::EventLoopProxy>>{Some(Box::new(Proxy(self.2.clone())))} fn create_window_adapter(&self)->Result<std::rc::Rc<dyn WindowAdapter>,PlatformError>{Ok(self.0.clone())} fn clipboard_text(&self,_:slint::platform::Clipboard)->Option<String>{Some(self.1.borrow().clone())} fn set_clipboard_text(&self,text:&str,_:slint::platform::Clipboard){*self.1.borrow_mut()=text.into();}}
    let events:Events=Arc::new(Mutex::new(vec![]));
    let window=MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);let clipboard=std::rc::Rc::new(std::cell::RefCell::new(String::new()));slint::platform::set_platform(Box::new(TestPlatform(window.clone(),clipboard.clone(),events.clone()))).unwrap();
    let ui=crate::MainWindow::new().unwrap();
    slint::select_bundled_translation("ru").unwrap();
    crate::locale::set_language("ru");
    let p=paths();let cfg=Arc::new(Mutex::new(AppConfig::default()));let enabled=Arc::new(AtomicBool::new(true));
    crate::settings::register(&ui,cfg.clone(),p.clone(),enabled);
    crate::apply_config_to_ui(&ui,&AppConfig::default());
    ui.set_setting_color_primary("#B1A0FF".into());ui.set_setting_hide_on_launch(false);ui.set_setting_parallel_downloads(3);ui.set_setting_lan_skins(false);ui.set_imlink_show_pack_name(false);
    ui.invoke_save_all_settings();
    let saved=AppConfig::load_or_create(&p).unwrap();assert_eq!(saved.appearance.primary,"#B1A0FF");assert!(!saved.runtime.minimize_on_launch);assert_eq!(saved.downloads.parallel_downloads,3);assert!(!saved.imlink.lan_skins);assert!(!saved.imlink.show_pack_name);

    // Exercise the actual UI callbacks for shared and per-build game settings.
    let running=Arc::new(AtomicBool::new(false));crate::enhancements::register(&ui,p.clone(),cfg.clone(),running);
    let build=instance(&p);crate::core::config::save_instance(&p,&build).unwrap();ui.set_active_instance_id(build.id.to_string().into());ui.invoke_load_performance(false);assert!(ui.get_launch_use_defaults());
    ui.invoke_set_launch_inheritance(false);ui.set_performance_render(9);ui.set_performance_fps(70);ui.invoke_save_performance();
    let custom=crate::core::config::load_instances(&p).unwrap().into_iter().find(|i|i.id==build.id).unwrap();assert!(!custom.launch.use_launcher_settings);assert_eq!(custom.launch.graphics.render_distance,9);
    ui.invoke_load_performance(true);ui.set_performance_render(18);ui.invoke_save_all_settings();assert_eq!(AppConfig::load_or_create(&p).unwrap().game.graphics.render_distance,18);assert_eq!(crate::performance::effective(&p,&custom).graphics.render_distance,9);
    // Hit-test the play button and the rest of the card separately.
    ui.set_gc_collector("g1".into());ui.set_gc_pause(120);ui.set_gc_parallel_threads(4);ui.set_gc_dedup(true);ui.set_gc_custom_enabled(true);ui.set_gc_custom_args("-XX:ConcGCThreads=2".into());ui.invoke_save_all_settings();
    let saved=AppConfig::load_or_create(&p).unwrap();assert_eq!(saved.game.garbage_collector.collector,"g1");assert_eq!(saved.game.garbage_collector.pause_ms,120);assert!(saved.game.garbage_collector.string_deduplication);assert_eq!(saved.game.garbage_collector.custom_args,"-XX:ConcGCThreads=2");
    ui.invoke_load_performance(false);assert_eq!(ui.get_gc_collector().as_str(),"auto","per-build overrides keep their own GC");
    use slint::platform::{WindowEvent,PointerEventButton};
    let launched=Arc::new(std::sync::atomic::AtomicUsize::new(0));let counter=launched.clone();ui.on_launch_instance(move|_|{counter.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});ui.on_open_instance(|_|{});ui.on_search_catalog(|_,_,_,_,_,_,_|{});
    ui.set_page(0);ui.set_instances(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec![crate::InstanceCard{id:build.id.to_string().into(),title:"Test build".into(),meta:"1.21.1".into(),detail:"".into(),accent:"Fabric".into(),icon:slint::Image::default(),cover:slint::Image::default()}]))));
    ui.set_library_all_items(ui.get_instances());
    ui.set_launch_profile_name("Player".into());
    window.set_size(slint::PhysicalSize::new(1440,860));ui.show().unwrap();let mut pixels=slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(1440,860);window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    let click=|x,y|{let position=slint::LogicalPosition::new(x,y);window.dispatch_event(WindowEvent::PointerPressed{position,button:PointerEventButton::Left});window.dispatch_event(WindowEvent::PointerReleased{position,button:PointerEventButton::Left});};
    // The full library is now one click away from Panorama.
    click(1310.0,648.0);
    assert!(ui.get_panorama_all());
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(151.0,392.0);assert_eq!(launched.load(std::sync::atomic::Ordering::SeqCst),1);assert_eq!(ui.get_page(),0);
    click(151.0,302.0);assert_eq!(ui.get_page(),1);assert_eq!(launched.load(std::sync::atomic::Ordering::SeqCst),1);
    assert!(ui.get_instance_loading(),"opening must show its loader in the click handler");
    // The outgoing menu stays alive while fading, then the latest destination
    // appears. This verifies animation over time, not just the target value.
    assert_eq!(ui.get_displayed_page(),0);
    let start=ui.get_navigation_reveal();assert!(start>0.95);
    slint::platform::update_timers_and_animations();thread::sleep(Duration::from_millis(70));slint::platform::update_timers_and_animations();
    let halfway=ui.get_navigation_reveal();assert!(halfway>0.0&&halfway<0.95,"intermediate opacity {halfway}");
    ui.set_page(6);thread::sleep(Duration::from_millis(110));slint::platform::update_timers_and_animations();assert_eq!(ui.get_displayed_page(),6);let _=ui.get_navigation_reveal();
    thread::sleep(Duration::from_millis(240));slint::platform::update_timers_and_animations();assert!(ui.get_navigation_reveal()>0.99);
    // Confirmation captures input; Cancel never calls the destructive action.
    let deleted=Arc::new(std::sync::atomic::AtomicUsize::new(0));let count=deleted.clone();ui.on_delete_instance(move |_| {count.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    ui.set_instance_delete_id(build.id.to_string().into());ui.set_instance_delete_name("Test build".into());ui.set_instance_delete_stage(1);
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(520.0,560.0);assert_eq!(ui.get_instance_delete_stage(),0);assert_eq!(deleted.load(std::sync::atomic::Ordering::SeqCst),0);
    ui.set_instance_delete_stage(1);window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(870.0,560.0);assert_eq!(deleted.load(std::sync::atomic::Ordering::SeqCst),1);
    ui.set_instance_delete_stage(0);ui.set_instance_loading(false);
    // Wide layouts add columns instead of stretching 16:9 photos into strips.
    window.set_size(slint::PhysicalSize::new(2560,1440));assert!(ui.get_library_columns()>=5);assert!(ui.get_library_card_width()<=440.0);assert!(ui.get_library_card_height()>=202.0);
    window.set_size(slint::PhysicalSize::new(1440,860));
    ui.set_page(1);ui.set_instance_section(0);
    let updates=Arc::new(std::sync::atomic::AtomicUsize::new(0));let toggles=Arc::new(std::sync::atomic::AtomicUsize::new(0));let opens=Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c=updates.clone();ui.on_update_single_mod(move|_,_|{c.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    let c=toggles.clone();ui.on_toggle_installed_mod(move|_|{c.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    let c=opens.clone();ui.on_open_installed_project(move|_,_|{c.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    // Delete opens the existing installed-content confirmation, rather than
    // overlapping the toggle or update action.
    ui.set_installed_mods(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec![crate::InstalledModCard{file_name:"sample.jar".into(),disabled:false,title:"Long mod name".into(),version:"1".into(),meta:"mod".into(),project_id:"sample".into(),pending:false,icon:slint::Image::default()}]))));
    for _ in 0..7{slint::platform::update_timers_and_animations();let _=(ui.get_navigation_reveal(),ui.get_workspace_reveal());thread::sleep(Duration::from_millis(70));}
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(111.0,475.0);assert_eq!(updates.load(std::sync::atomic::Ordering::SeqCst),1);assert_eq!(toggles.load(std::sync::atomic::Ordering::SeqCst),0);
    click(161.0,515.0);assert_eq!(toggles.load(std::sync::atomic::Ordering::SeqCst),1);assert_eq!(updates.load(std::sync::atomic::Ordering::SeqCst),1);
    click(161.0,421.0);assert_eq!(opens.load(std::sync::atomic::Ordering::SeqCst),1);
    click(251.0,475.0);assert_eq!(ui.get_installed_delete_name().as_str(),"sample.jar");ui.set_installed_delete_name("".into());
    // The top navigation displays the selected head, and its whole card opens
    // the profile. Inspect a real rendered pixel in the head, not just a model.
    let head=vec![210u8,35,70,255].repeat(32*32);ui.set_profile_head_preview(slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&head,32,32)));
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    let face=pixels.as_slice()[30*1440+1308];assert_eq!((face.r,face.g,face.b),(210,35,70));
    click(1360.0,30.0);assert_eq!(ui.get_page(),10);
    assert_eq!(ui.get_previous_page(),1);click(1360.0,30.0);assert_eq!(ui.get_previous_page(),1,"repeated profile click must preserve Back destination");
    ui.set_profile_panel(1);ui.set_profile_catalog_items(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec![crate::CosmeticCatalogCard{id:"skin".into(),name:"Chosen skin".into(),detail:"test".into(),remote_url:"https://laby.net/texture/test.png".into(),model:"slim".into(),preview:ui.get_profile_head_preview()}]))));
    for _ in 0..7{slint::platform::update_timers_and_animations();let _=ui.get_navigation_reveal();thread::sleep(Duration::from_millis(70));}
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    let applied=Arc::new(std::sync::atomic::AtomicUsize::new(0));let c=applied.clone();ui.on_apply_catalog_skin(move|_,model,_|{assert_eq!(model.as_str(),"slim");c.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    click(125.0,450.0);assert!(ui.get_skin_preview_open());assert_eq!(applied.load(std::sync::atomic::Ordering::SeqCst),0);
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(1050.0,760.0);assert_eq!(applied.load(std::sync::atomic::Ordering::SeqCst),1);assert!(!ui.get_skin_preview_open());
    ui.set_project_detail_open(true);ui.set_project_detail_tab(1);ui.set_project_detail_kind("mod".into());ui.set_project_detail_instance(build.id.to_string().into());ui.set_project_detail_id("project".into());
    ui.set_project_versions(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec![
        crate::ModVersionCard{id:"exact-version".into(),name:"Release 2".into(),compatible:true,channel:"release".into(),..Default::default()},
        crate::ModVersionCard{id:"incompatible-version".into(),name:"Release 1".into(),compatible:false,channel:"release".into(),..Default::default()}
    ]))));
    let installs=Arc::new(std::sync::atomic::AtomicUsize::new(0));let c=installs.clone();ui.on_install_project_version(move|_,project,version,kind|{assert_eq!(project.as_str(),"project");assert_eq!(version.as_str(),"exact-version");assert_eq!(kind.as_str(),"mod");c.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(1270.0,420.0);assert_eq!(installs.load(std::sync::atomic::Ordering::SeqCst),1);
    click(1270.0,588.0);assert_eq!(installs.load(std::sync::atomic::Ordering::SeqCst),1,"incompatible versions cannot be installed");
    ui.set_project_detail_open(false);
    ui.set_skin_preview_open(false);ui.set_page(5);
    for _ in 0..7{slint::platform::update_timers_and_animations();let _=ui.get_navigation_reveal();thread::sleep(Duration::from_millis(70));}
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    *clipboard.borrow_mut()="26.12.34.56".into();click(110.0,288.0);
    window.dispatch_event(WindowEvent::KeyPressed{text:slint::platform::Key::Control.into()});window.dispatch_event(WindowEvent::KeyPressed{text:"м".into()});window.dispatch_event(WindowEvent::KeyReleased{text:"м".into()});window.dispatch_event(WindowEvent::KeyReleased{text:slint::platform::Key::Control.into()});
    assert_eq!(ui.get_friend_ip_input().as_str(),"26.12.34.56","Russian Ctrl+V must paste at the focused address field");
    ui.set_friend_ip_input("".into());*clipboard.borrow_mut()="100.90.80.70".into();click(90.0,328.0);assert_eq!(ui.get_friend_ip_input().as_str(),"100.90.80.70","explicit Paste button must work");
    // A request stays above other dialogs, and Later preserves the invitation.
    let request=crate::imlink::social::IncomingSocialRequest{request_id:"native-ui-request".into(),kind:"friend_request".into(),sender_nickname:"Alice".into(),sender_ip:"100.90.80.70".parse().unwrap(),sender_profile_id:uuid::Uuid::new_v4().to_string(),sender_social_port:Some(48891),detail:"test".into(),group_id:String::new(),group_name:String::new(),group_members:vec![],received_unix:0};
    ui.set_pack_dialog_open(true);ui.global::<crate::Doctor>().set_open(true);ui.set_pending_social_count(1);crate::populate_social_request(&ui,Some(&request));window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(690.0,560.0);assert!(ui.global::<crate::Doctor>().get_open());ui.global::<crate::Doctor>().set_open(false);assert_eq!(ui.get_social_snoozed_id().as_str(),"native-ui-request");assert!(!ui.get_incoming_social_visible());assert!(ui.get_pack_dialog_open(),"the background dialog must not receive the click");
    crate::populate_social_request(&ui,Some(&request));assert!(!ui.get_incoming_social_visible(),"refresh must not undo Later");
    ui.set_pack_dialog_open(false);ui.set_social_snoozed_id("".into());crate::populate_social_request(&ui,Some(&request));assert!(ui.get_incoming_social_visible());ui.set_incoming_social_visible(false);
    // Purchases, live previews and free mode use the same callbacks as the UI.
    crate::studio::bridge::register(&ui,p.clone(),cfg.clone());
    let studio=ui.global::<crate::Studio>();
    // Free themes already include Portals and Journal. Shelf and Stars remain paid.
    studio.invoke_command("buy-equip".into(),"lib-shelf".into());assert_eq!(studio.get_library(),2);
    let saved=crate::studio::Store::load(p.root.join("studio.json")).unwrap();assert_eq!(saved.state.balance,40);
    assert!(saved.state.unlocked.contains("lib-shelf"));
    studio.invoke_command("preview-live".into(),"card-crystal".into());assert_eq!(studio.get_cards(),3);
    assert_eq!(crate::studio::Store::load(p.root.join("studio.json")).unwrap().state.style.cards,0);
    studio.invoke_command("cancel-preview".into(),"".into());assert_eq!(studio.get_cards(),0);
    studio.invoke_command("free".into(),"on".into());studio.invoke_command("equip".into(),"menu-journal".into());assert_eq!(studio.get_menu(),2);
    studio.invoke_command("equip".into(),"decor-stars".into());assert_eq!(studio.get_decor(),2);
    studio.invoke_command("free".into(),"off".into());assert_eq!(studio.get_menu(),2);
    assert_eq!(studio.get_decor(),0);assert_eq!(studio.get_library(),2);
    studio.invoke_command("equip".into(),"menu-classic".into());assert_eq!(studio.get_menu(),0);
    studio.invoke_command("equip".into(),"lib-classic".into());
    studio.invoke_command("select-game".into(),"1".into());studio.invoke_command("play".into(),"".into());
    let before=fs::read(p.root.join("studio.json")).unwrap();studio.invoke_command("play".into(),"".into());assert_eq!(fs::read(p.root.join("studio.json")).unwrap(),before,"a second click during the animation must not create another round");
    studio.set_spin(0);ui.set_page(14);studio.set_tab(0);
    for _ in 0..7{slint::platform::update_timers_and_animations();let _=ui.get_navigation_reveal();thread::sleep(Duration::from_millis(50));}
    let fx=ui.global::<crate::VisualFX>();fx.set_active(true);let pulses=fx.get_pulse_count();window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});click(440.0,182.0);assert_eq!(studio.get_tab(),1,"the Arcade tab must remain clickable at its actual position");assert!(fx.get_pulse_count()>pulses,"the real tab click must emit a native pulse");studio.invoke_command("effects".into(),"0".into());let pulses=fx.get_pulse_count();click(155.0,182.0);assert_eq!(fx.get_pulse_count(),pulses,"disabled click effects must not run");studio.invoke_command("effects".into(),"2".into());studio.invoke_command("select-game".into(),"3".into());studio.invoke_command("play".into(),"".into());let balance=crate::studio::Store::load(p.root.join("studio.json")).unwrap().state.balance;studio.invoke_command("hit".into(),studio.get_reaction_cell().to_string().into());studio.invoke_command("finish-reaction".into(),"".into());assert_eq!(crate::studio::Store::load(p.root.join("studio.json")).unwrap().state.balance,balance+2);let paid=fs::read(p.root.join("studio.json")).unwrap();studio.invoke_command("finish-reaction".into(),"".into());assert_eq!(fs::read(p.root.join("studio.json")).unwrap(),paid);assert_eq!(fx.get_kind(),2);studio.invoke_command("select-game".into(),"4".into());assert_eq!(fx.get_kind(),0,"a previous reward must not cover the next game");
    let skin=ui.global::<crate::SkinStudio>();let profiles_before=fs::read(p.profiles_file()).ok();skin.set_color("#123456".into());skin.invoke_stroke(8,8,0);skin.invoke_stroke(10,8,1);skin.invoke_stroke(0,0,2);assert!(skin.get_undo());skin.invoke_command("draft".into());
    let image=image::open(p.root.join("skin-studio/draft.png")).unwrap().to_rgba8();assert_eq!(image.get_pixel(9,8)[0],0x12);assert_eq!(fs::read(p.profiles_file()).ok(),profiles_before,"drawing and saving a draft must not replace the worn skin");
    skin.invoke_command("undo".into());assert!(skin.get_redo());skin.set_slim(true);skin.invoke_command("model".into());skin.invoke_command("draft".into());let model:Value=serde_json::from_slice(&fs::read(p.root.join("skin-studio/draft-model.json")).unwrap()).unwrap();assert_eq!(model["slim"],true);
    skin.set_yaw(0);skin.set_pitch(0);skin.set_zoom(100);skin.set_layer(1);skin.set_editor_3d(true);skin.invoke_command("show-all".into());skin.invoke_command("view".into());skin.set_color("#DE4422".into());ui.set_page(15);
    for _ in 0..7{slint::platform::update_timers_and_animations();let _=ui.get_navigation_reveal();thread::sleep(Duration::from_millis(70));}
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    let before3d=image::open(p.root.join("skin-studio/draft.png")).unwrap().to_rgba8();click(693.0,318.0);
    let painted=image::open(p.root.join("skin-studio/draft.png")).unwrap().to_rgba8();let hit=crate::cosmetics::render3d::editor::pick(&before3d,true,crate::cosmetics::render3d::editor::View{yaw:0,pitch:0,zoom:100,..Default::default()},0.5,0.18).unwrap();
    assert_eq!(painted.get_pixel(hit.x,hit.y).0,[0xDE,0x44,0x22,255],"the native 3D canvas must paint the UV under the pointer");
    skin.invoke_command("undo".into());skin.invoke_command("draft".into());assert_eq!(image::open(p.root.join("skin-studio/draft.png")).unwrap().to_rgba8(),before3d);
    window.dispatch_event(WindowEvent::PointerPressed{position:slint::LogicalPosition::new(788.0,400.0),button:slint::platform::PointerEventButton::Right});window.dispatch_event(WindowEvent::PointerMoved{position:slint::LogicalPosition::new(888.0,400.0)});window.dispatch_event(WindowEvent::PointerReleased{position:slint::LogicalPosition::new(888.0,400.0),button:slint::platform::PointerEventButton::Right});assert_eq!(skin.get_yaw(),65,"RMB dragging must rotate without a left-button press");
    skin.invoke_command("draft".into());assert_eq!(image::open(p.root.join("skin-studio/draft.png")).unwrap().to_rgba8(),before3d,"orbiting must not paint");
    skin.set_yaw(0);skin.set_layer(2);skin.set_color("#33CC99".into());skin.invoke_surface(0.5,0.18,0);skin.invoke_surface(0.5,0.18,2);let outer=image::open(p.root.join("skin-studio/draft.png")).unwrap().to_rgba8();let h=crate::cosmetics::render3d::editor::pick(&before3d,true,crate::cosmetics::render3d::editor::View{yaw:0,pitch:0,zoom:100,target:2,..Default::default()},0.5,0.18).unwrap();assert_eq!(outer.get_pixel(h.x,h.y).0,[0x33,0xCC,0x99,255]);assert_eq!(outer.get_pixel(hit.x,hit.y),before3d.get_pixel(hit.x,hit.y));skin.invoke_command("solo-0".into());assert_eq!(skin.get_body_parts().row_data(0),Some(true));assert_eq!(skin.get_body_parts().row_data(1),Some(false));assert_eq!(fs::read(p.profiles_file()).ok(),profiles_before);
    // Filtering must operate on the populated model, including Cyrillic names,
    // even if metadata becomes temporarily unavailable after the view was built.
    let mut cached_build=build.clone();cached_build.name="Тестовая сборка".into();
    let metadata=crate::core::config::save_instance(&p,&cached_build).unwrap();
    crate::populate_instances(&ui,&p);let before=ui.get_library_all_items().row_count();assert!(before>0);
    let metadata_bytes=fs::read(&metadata).unwrap();fs::remove_file(&metadata).unwrap();
    for all in ["Все","ВСЕ","все","all",""]{crate::populate_instances_filtered(&ui,&p,"",all);assert_eq!(ui.get_instances().row_count(),before,"the all filter must show the full populated library");}
    crate::populate_instances_filtered(&ui,&p,"ТЕСТОВАЯ","fabric");assert_eq!(ui.get_instances().row_count(),1);
    crate::populate_instances_filtered(&ui,&p,"ТЕСТОВАЯ","neoforge");assert_eq!(ui.get_instances().row_count(),0);
    assert!(ui.get_library_summary().starts_with(&format!("Всего сборок: {before}")),"search must not turn the total library count into zero");
    assert!(ui.get_library_summary().contains("показано 0"));
    fs::write(metadata,metadata_bytes).unwrap();
    let weak=ui.as_weak();let filter_paths=p.clone();ui.on_filter_instances(move|query,loader|if let Some(ui)=weak.upgrade(){crate::populate_instances_filtered(&ui,&filter_paths,query.as_str(),loader.as_str());});
    ui.set_library_query("no matching build".into());ui.set_library_loader_filter("NeoForge".into());ui.invoke_filter_instances("no matching build".into(),"NeoForge".into());ui.set_page(0);
    for _ in 0..7{slint::platform::update_timers_and_animations();let _=ui.get_navigation_reveal();thread::sleep(Duration::from_millis(60));}
    assert_eq!(ui.get_displayed_page(),0,"the library transition must finish before clicking its reset button");
    if let Some(output)=std::env::var_os("IMLAUNCHER_UI_CHECKS_DIR"){let output=std::path::PathBuf::from(output);fs::create_dir_all(&output).unwrap();crate::ui_preview::snapshot(&ui,&window,&output,"library-filtered",1440,860).unwrap();}
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});click(124.0,355.0);
    assert_eq!(ui.get_library_query().as_str(),"");assert_eq!(ui.get_library_loader_filter().as_str(),"Все");assert_eq!(ui.get_instances().row_count(),before);
    // The ImCraft menu entry and its primary action are hit-tested on the real UI.
    ui.set_library_query("".into());ui.set_imcraft_instance_choices(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec!["Test build".into()]))));
    ui.set_imcraft_selected_label("Test build".into());ui.set_imcraft_selected_id(build.id.to_string().into());ui.set_imcraft_compatible(true);ui.set_imcraft_busy(false);
    ui.set_page(0);for _ in 0..7{slint::platform::update_timers_and_animations();let _=ui.get_navigation_reveal();thread::sleep(Duration::from_millis(60));}
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});click(899.0,30.0);
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});
    click(885.0,142.0);assert_eq!(ui.get_page(),16);
    let played=Arc::new(std::sync::atomic::AtomicUsize::new(0));let count=played.clone();ui.on_play_imcraft(move||{count.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    for _ in 0..7{slint::platform::update_timers_and_animations();let _=ui.get_navigation_reveal();thread::sleep(Duration::from_millis(60));}
    if let Some(output)=std::env::var_os("IMLAUNCHER_UI_CHECKS_DIR"){let output=std::path::PathBuf::from(output);fs::create_dir_all(&output).unwrap();crate::ui_preview::snapshot(&ui,&window,&output,"imcraft-before-click",1440,860).unwrap();}
    window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});click(245.0,570.0);assert_eq!(played.load(std::sync::atomic::Ordering::SeqCst),1);
    let cancelled=Arc::new(std::sync::atomic::AtomicUsize::new(0));let count=cancelled.clone();ui.on_cancel_downloads(move||{count.fetch_add(1,std::sync::atomic::Ordering::SeqCst);});
    ui.set_download_active(true);ui.set_download_cancelling(false);window.request_redraw();window.draw_if_needed(|r|{r.render(pixels.make_mut_slice(),1440);});click(1340.0,845.0);assert_eq!(cancelled.load(std::sync::atomic::Ordering::SeqCst),1);ui.set_download_active(false);
    // Run the actual resourcepack installation callback while the game flag is true.
    let http=MockHttp::new();let mut version=http.version("hot-pack","hot-exact","hot.zip",b"verified resourcepack".to_vec(),json!([]));version["game_versions"]=json!(["1.20.1"]);http.json("/version/hot-exact",version);
    let mut hot_config=AppConfig::default();hot_config.content.active_provider="modrinth".into();hot_config.content.modrinth_api_base=http.base.clone();
    let running=Arc::new(AtomicBool::new(true));crate::content::details::register(&ui,&p,Arc::new(Mutex::new(hot_config)),running.clone());
    ui.set_content_operation_project("".into());ui.set_project_install_busy(false);ui.set_minecraft_running(true);
    ui.invoke_install_project_version(build.id.to_string().into(),"hot-pack".into(),"hot-exact".into(),"resourcepack".into());assert!(ui.get_project_install_busy());
    let deadline=std::time::Instant::now()+Duration::from_secs(8);
    while ui.get_project_install_busy()&&std::time::Instant::now()<deadline {
        let callbacks=std::mem::take(&mut *events.lock().unwrap());for callback in callbacks{callback();}thread::sleep(Duration::from_millis(10));
    }
    assert!(!ui.get_project_install_busy(),"asset worker did not finish");assert!(running.load(std::sync::atomic::Ordering::SeqCst),"hot resource download must never clear the running-game flag");
    assert_eq!(fs::read(build.game_dir.join("resourcepacks/hot.zip")).unwrap(),b"verified resourcepack");
    assert!(crate::content::registry::ContentRegistry::load(&build.game_dir).contains("hot-pack","resourcepack"));
    ui.set_instance_loading(false);ui.set_minecraft_running(false);

    if let Some(output)=std::env::var_os("IMLAUNCHER_UI_CHECKS_DIR"){
        let output=std::path::PathBuf::from(output);fs::create_dir_all(&output).unwrap();
        ui.set_library_query("".into());ui.set_library_loader_filter("Все".into());crate::populate_instances(&ui,&p);ui.set_page(0);
        crate::ui_preview::snapshot(&ui,&window,&output,"library-filled",1100,680).unwrap();
        ui.set_page(16);ui.set_imcraft_instance_choices(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec!["ImCraft · 1.21.8 · Fabric".into()]))));ui.set_imcraft_selected_label("ImCraft · 1.21.8 · Fabric".into());ui.set_imcraft_target("Fabric · Minecraft 1.21.8".into());ui.set_imcraft_build_info("Minecraft 1.21.8 · Fabric 0.17.3".into());ui.set_imcraft_trust_info("Доступен ImTrust 0.6.0. Нужный файл подберётся с imcraft.ru.".into());ui.set_imcraft_status("Проверка компоновки · тестовые данные".into());ui.set_imcraft_can_install(true);ui.set_imcraft_checking(false);
        crate::ui_preview::snapshot(&ui,&window,&output,"imcraft",1440,860).unwrap();crate::ui_preview::snapshot(&ui,&window,&output,"imcraft-small",1100,680).unwrap();

    }
    crate::network::set_download_policy(8,0);
}

#[test]
fn mod_metadata_cache_invalidates_replaced_files_and_keeps_full_validation() {
    let p=paths();let build=instance(&p);let file=build.game_dir.join("mods/test.jar");let cache=p.cache.join("mods.json");
    fs::write(&file,jar("First","1")).unwrap();let first=crate::content::scanner::scan_mod_directory_cached(&build.game_dir.join("mods"),&cache).unwrap();
    assert!(first[0].sha512.is_some());assert!(cache.is_file());
    fs::write(&file,jar("Replacement with a different length","2.0.1")).unwrap();
    let changed=crate::content::scanner::scan_mod_directory_cached(&build.game_dir.join("mods"),&cache).unwrap();assert_eq!(changed[0].display_version.as_deref(),Some("2.0.1"));assert_ne!(first[0].sha512,changed[0].sha512);
    assert_eq!(crate::content::scanner::scan_mod_directory(&build.game_dir.join("mods")).unwrap()[0].sha512,changed[0].sha512);
}
#[cfg(windows)]
#[test]
fn unchanged_mod_cache_avoids_reopening_the_archive() {
    use std::os::windows::fs::OpenOptionsExt;
    let p=paths();let build=instance(&p);let file=build.game_dir.join("mods/test.jar");let cache=p.cache.join("mods.json");fs::write(&file,jar("Cached","1")).unwrap();
    let first=crate::content::scanner::scan_mod_directory_cached(&build.game_dir.join("mods"),&cache).unwrap();
    let lock=fs::OpenOptions::new().read(true).share_mode(0).open(file).unwrap();
    let cached=crate::content::scanner::scan_mod_directory_cached(&build.game_dir.join("mods"),&cache).unwrap();assert_eq!(cached[0].sha512,first[0].sha512);assert_eq!(cached[0].display_name,first[0].display_name);
    assert!(crate::content::scanner::scan_mod_directory(&build.game_dir.join("mods")).unwrap()[0].sha512.is_none());drop(lock);
}
#[test]
fn prepared_build_view_is_sendable_read_only_and_includes_disabled_mods() {
    fn assert_send<T:Send>(){}assert_send::<crate::instance_view::Detail>();
    let p=paths();let build=instance(&p);let metadata=crate::core::config::save_instance(&p,&build).unwrap();let original=fs::read(&metadata).unwrap();
    fs::write(build.game_dir.join("mods/enabled.jar"),jar("Enabled","1")).unwrap();fs::write(build.game_dir.join("mods/off.jar.disabled"),jar("Off","1")).unwrap();
    fs::create_dir_all(build.game_dir.join("saves/World/region")).unwrap();fs::write(build.game_dir.join("saves/World/level.dat"),b"world").unwrap();
    let prepared=thread::spawn({let p=p.clone();let id=build.id.to_string();move||crate::instance_view::prepare(&p,&id,|_|true).unwrap()}).join().unwrap();
    assert_eq!(prepared.mods.len(),2);assert_eq!(prepared.instance.mods.len(),1);assert_eq!(prepared.worlds[0].name,"World");assert_eq!(prepared.worlds[0].detail,"Локальный мир");assert_eq!(fs::read(metadata).unwrap(),original);
}
#[test]
fn cancelled_open_stops_before_data_preparation_and_old_selection_is_rejected() {
    let p=paths();let build=instance(&p);crate::core::config::save_instance(&p,&build).unwrap();let requests=crate::instance_view::Requests::default();let old=requests.next();let newer=requests.next();
    assert!(crate::instance_view::prepare(&p,&build.id.to_string(),|_|requests.current(old)).is_err());assert!(!p.cache.join("mod-metadata").exists());
    assert!(requests.current(newer));requests.next();assert!(!requests.current(newer));
}

#[test]
fn mixed_mod_description_renders_html_markdown_and_entities_as_blocks(){
    let source=r#"Displays a map.
<p><img src="https://chocolateminecraft.com/images/minimap_2020.png" /></p>
### Features
<p>Unlike other mods, <strong>supports terrain</strong> &amp; markers.&nbsp;Works.</p>
<ul><li>First feature</li><li><em>Second feature</em></li></ul>
<p><a href="https://example.org/docs?a=1&amp;b=2">Documentation</a></p>"#;
    let blocks=crate::markup::parse(source);assert!(blocks.iter().any(|b|b.kind==1&&b.plain=="Features"));
    assert!(blocks.iter().any(|b|b.kind==3&&b.url.ends_with("minimap_2020.png")));
    assert!(blocks.iter().any(|b|b.markdown.contains("**supports terrain**")));
    assert!(blocks.iter().any(|b|b.plain.contains("& markers.")));assert_eq!(blocks.iter().filter(|b|b.prefix=="•").count(),2);
    assert!(blocks.iter().any(|b|b.markdown.contains("https://example.org/docs?a=1&b=2")));
    assert!(!blocks.iter().any(|b|b.plain.contains("<strong>")||b.plain.contains("&nbsp;")));
    for b in blocks.iter().filter(|b|b.kind==0||b.kind==1){assert!(slint::StyledText::from_markdown(&b.markdown).is_ok(),"{}",b.markdown);}
}
#[test]
fn mod_description_preserves_code_and_formats_tables(){
    let source="```html\n<script>literal code</script>\n```\n\n| MC | Loader |\n|---|---|\n|1.21.1|NeoForge|\n\n<table><tr><th>Version</th><th>Status</th></tr><tr><td>2.0</td><td>Stable</td></tr></table>";
    let blocks=crate::markup::parse(source);assert!(blocks.iter().any(|b|b.kind==2&&b.plain.contains("<script>literal code</script>")));
    assert_eq!(blocks.iter().filter(|b|b.kind==4).count(),2);assert!(blocks.iter().any(|b|b.kind==4&&b.plain.contains("NeoForge")));assert!(blocks.iter().any(|b|b.kind==4&&b.plain.contains("Stable")));
}
#[test]
fn descriptions_drop_executable_content_and_unsafe_url_schemes(){
    let blocks=crate::markup::parse("<script>alert('bad')</script>\n\n<p>Safe <a href='javascript:alert(1)'>link</a><img src='file:///C:/secret.png' alt='Picture'></p>");
    assert!(!blocks.iter().any(|b|b.plain.contains("alert('bad')")));
    assert!(crate::markup::safe_url("javascript:alert(1)").is_none());assert!(crate::markup::safe_url("file:///C:/secret").is_none());assert!(crate::markup::safe_url("https://user:password@example.org/").is_none());
    assert!(!blocks.iter().any(|b|b.url.starts_with("file:")||b.markdown.contains("javascript:")));
}
#[test]
fn description_handles_bad_html_and_bounds_document_size(){
    let blocks=crate::markup::parse("<p><strong>Unclosed <b>bold</p>\n\n# Heading\n\nText");assert!(!blocks.is_empty());assert!(blocks.iter().any(|b|b.plain.contains("Unclosed")));
    assert!(crate::markup::parse(&"paragraph\n\n".repeat(2000)).len()<=1201);
}
#[test]
fn version_list_filters_release_loader_mc_filename_and_sorts_full_timestamp(){
    let make=|id:&str,date:&str,channel:&str,loader:&str|crate::ModVersionCard{id:id.into(),name:format!("Map {id}").into(),number:id.into(),meta:"1.21.1".into(),loaders:loader.into(),filename:format!("map-{id}.jar").into(),channel:channel.into(),published:date.into(),..Default::default()};
    let all=vec![make("2","2026-11-07T08:00:00Z","release","NeoForge"),make("3-beta","2026-11-07T12:00:00Z","beta","Fabric"),make("1","2026-10-01T00:00:00Z","release","NeoForge")];
    assert_eq!(crate::content::details::filtered_versions(&all,"","all","newest")[0].id.as_str(),"3-beta");
    let filtered=crate::content::details::filtered_versions(&all,"neoforge 1.21.1 map-2.jar","release","newest");assert_eq!(filtered.len(),1);assert_eq!(filtered[0].id.as_str(),"2");
    assert_eq!(crate::content::details::filtered_versions(&all,"","release","oldest")[0].id.as_str(),"1");assert!(crate::content::details::filtered_versions(&all,"missing","all","newest").is_empty());
}
#[test]
fn gc_old_settings_migrate_and_existing_presets_keep_behaviour(){
    let mut s:LaunchSettings=serde_json::from_str(r#"{"gc_preset":"smooth","max_memory_mb":2048}"#).unwrap();
    assert_eq!(s.garbage_collector.collector,"auto");assert!(crate::gc::plan(&s,17).unwrap().contains(&"-XX:+UseG1GC".into()));assert!(crate::gc::plan(&s,17).unwrap().contains(&"-XX:MaxGCPauseMillis=80".into()));
    s.gc_preset="memory".into();assert_eq!(crate::gc::plan(&s,17).unwrap(),vec!["-XX:+UseSerialGC"]);
}

#[test]
fn module_split_diagnosis_does_not_blame_discovered_mods_or_reflect(){
    let p=paths();let mut build=instance(&p);build.loader=LoaderKind::Forge;fs::create_dir_all(build.game_dir.join("logs")).unwrap();
    fs::write(build.game_dir.join("mods/Reflect-1.6.2.jar"),jar("reflect","1")).unwrap();fs::write(build.game_dir.join("mods/CustomSkinLoader.jar"),jar("customskinloader","15")).unwrap();
    let text="Found mod file BadOptimizations-2.4.1-1.20.1.jar\nFound mod file CustomSkinLoader-Common.jar\nFound mod file Reflect-1.6.2.jar of type GAMELIBRARY with provider net.minecraftforge.fml.loading.moddiscovery.Jar\nException in thread \"main\" java.lang.module.ResolutionException: Modules minecraft and customskinloader export package net.minecraft.client.renderer to module Reflect\n";
    fs::write(build.game_dir.join("logs/latest.log"),text).unwrap();let report=crate::diagnostics::diagnose_instance(&p,&build).unwrap();assert!(report.title.contains("CustomSkinLoader"));assert!(!report.detail.contains("BadOptimizations"));assert!(!report.detail.contains("Reflect-1.6.2.jar"));
    assert_eq!(report.suspects.len(),1);assert_eq!(report.suspects[0].file_name,"CustomSkinLoader.jar");assert!(report.action.contains("Reflect"));assert!(report.action.contains("ForgeV2"));
}

const SKIN_PATCH_CRASH:&str="---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.IllegalStateException: Transformation rule 'customskinloader:skin-manager-patch/skin-manager.constructor.v1' selected net/minecraft/client/resources/SkinManager for protocol=0, world=0 but did not modify any bytecode. If you want to force CustomSkinLoader to ignore this patch failure, add -Dcustomskinloader.ignorePatchFailure=true to the JVM arguments.\n\tat LAYER SERVICE/customskinloader.bootstrap/customskinloader.bootstrap.transformer.TransformationPlan.transform(TransformationPlan.java:160) ~[__imlauncher_runtime_skinloader.jar%23368!/:15.1] {}\n";
const SKIN_PATCH_NOISE:&str="[21:49:13] [main/WARN]: Error loading class: org/jetbrains/annotations/ApiStatus$Internal (java.lang.ClassNotFoundException: org.jetbrains.annotations.ApiStatus$Internal)\n[Render thread/INFO] [Iris/]: OpenGL 4.5 detected, enabling DSA.\n[pool-33-thread-4/INFO] [org.anarres.cpp.DefaultPreprocessorListener/]: null:858:81: error: Bad token in expression:\n\tat ignored.Mixin.foo() ~[MixinSquared-0.3.7-beta.1.jar] {re:mixin}\n";

#[test]
fn skin_patch_crash_beats_shader_noise_and_preserves_root_of_large_report(){
    let p=paths();let mut build=instance(&p);build.loader=LoaderKind::NeoForge;build.minecraft_version="1.21.1".into();
    fs::create_dir_all(build.game_dir.join("crash-reports")).unwrap();fs::create_dir_all(build.game_dir.join("logs")).unwrap();
    fs::write(build.game_dir.join("mods/innocent.jar"),jar("innocent","1")).unwrap();
    let report_path=build.game_dir.join("crash-reports/current.txt");fs::write(&report_path,format!("{SKIN_PATCH_CRASH}\n-- System Details --\n{}", "module list\n".repeat(210000))).unwrap();
    fs::write(build.game_dir.join("logs/latest.log"),SKIN_PATCH_NOISE).unwrap();
    let report=crate::diagnostics::diagnose_instance(&p,&build).unwrap();assert!(report.title.contains("Сбой патча CustomSkinLoader"));assert!(!report.detail.contains("Нативный"));assert!(!report.detail.contains("Отсутствующий класс"));assert!(!report.detail.contains("Bad token"));assert!(!report.detail.contains("MixinSquared"));assert!(report.detail.contains("IllegalStateException"));assert_eq!(report.source,Some(report_path));assert!(report.suspects.is_empty());
}
#[test]
fn opengl_info_and_optional_class_warnings_are_not_crash_causes(){
    let p=paths();let build=instance(&p);fs::create_dir_all(build.game_dir.join("logs")).unwrap();fs::write(build.game_dir.join("logs/latest.log"),SKIN_PATCH_NOISE).unwrap();
    let report=crate::diagnostics::diagnose_instance(&p,&build).unwrap();assert!(!report.title.contains("Нативный"));assert!(!report.title.contains("Отсутствующий класс"));assert!(!report.detail.contains("Bad token"));assert!(!report.detail.contains("MixinSquared"));
}
#[test]
fn real_native_and_fatal_missing_class_errors_are_still_detected(){
    let p=paths();let build=instance(&p);fs::create_dir_all(build.game_dir.join("logs")).unwrap();let log=build.game_dir.join("logs/latest.log");
    for text in ["# EXCEPTION_ACCESS_VIOLATION (0xc0000005)\n# Problematic frame:\n# C [nvoglv64.dll+0x123]", "[Render thread/ERROR] OpenGL Error: 1282", "java.lang.NoClassDefFoundError: example/Required\nCaused by: java.lang.ClassNotFoundException: example.Required"]{
        fs::write(&log,text).unwrap();let report=crate::diagnostics::diagnose_instance(&p,&build).unwrap();assert!(report.title.contains("Нативный")||report.title.contains("Отсутствующий класс"));assert!(!report.title.contains("Неизвестная"));
    }
}
#[test]
fn current_manual_diagnosis_excludes_previous_session_crash(){
    let p=paths();let build=instance(&p);fs::create_dir_all(build.game_dir.join("crash-reports")).unwrap();
    fs::write(build.game_dir.join("crash-reports/previous.txt"),"java.lang.OutOfMemoryError: Java heap space").unwrap();thread::sleep(Duration::from_millis(20));
    fs::write(p.logs.join("launch-last.txt"),format!("instance: {}\n",build.name)).unwrap();thread::sleep(Duration::from_millis(20));
    fs::write(p.logs.join(format!("game-{}.log",build.id)),SKIN_PATCH_CRASH).unwrap();
    let report=crate::diagnostics::diagnose_instance(&p,&build).unwrap();assert!(report.title.contains("Сбой патча"));assert!(!report.detail.contains("Недостаточно памяти"));
}
#[test]
fn gc_switch_removes_other_collector_and_incompatible_profile_flags(){
    let mut s=LaunchSettings::default();s.garbage_collector.collector="serial".into();
    let mut args=vec!["-Xmx4G".into(),"-XX:+UseG1GC".into(),"-XX:G1NewSizePercent=20".into(),"-XX:+UseStringDeduplication".into()];crate::gc::apply(&mut args,&s,21).unwrap();
    assert_eq!(args,vec!["-Xmx4G","-XX:+UseSerialGC"]);
    s.garbage_collector.collector="g1".into();s.garbage_collector.pause_ms=120;s.garbage_collector.parallel_threads=4;s.garbage_collector.string_deduplication=true;
    let args=crate::gc::plan(&s,21).unwrap();assert!(args.contains(&"-XX:MaxGCPauseMillis=120".into()));assert!(args.contains(&"-XX:ParallelGCThreads=4".into()));assert!(args.contains(&"-XX:+UseStringDeduplication".into()));
}
#[test]
fn gc_respects_java_versions_and_generational_zgc_changes(){
    let mut s=LaunchSettings::default();s.garbage_collector.collector="cms".into();assert!(crate::gc::plan(&s,8).is_ok());assert!(crate::gc::plan(&s,13).is_ok());assert!(crate::gc::plan(&s,14).is_err());assert!(crate::gc::plan(&s,21).is_err());
    s.garbage_collector.collector="zgc".into();assert!(crate::gc::plan(&s,8).is_err());assert!(!crate::gc::plan(&s,17).unwrap().contains(&"-XX:+ZGenerational".into()));assert!(crate::gc::plan(&s,21).unwrap().contains(&"-XX:+ZGenerational".into()));assert!(!crate::gc::plan(&s,23).unwrap().iter().any(|a|a.contains("ZGenerational")));assert!(!crate::gc::plan(&s,24).unwrap().iter().any(|a|a.contains("ZGenerational")));
}
#[test]
fn gc_custom_and_advanced_arguments_override_without_conflicting_collectors(){
    let mut s=LaunchSettings::default();s.garbage_collector.collector="g1".into();s.garbage_collector.pause_ms=80;s.garbage_collector.custom_enabled=true;s.garbage_collector.custom_args="-XX:MaxGCPauseMillis=120".into();
    let plan=crate::gc::plan(&s,21).unwrap();assert!(plan.contains(&"-XX:MaxGCPauseMillis=120".into()));assert!(!plan.contains(&"-XX:MaxGCPauseMillis=80".into()));
    s.advanced=true;s.extra_jvm_args="-XX:+UseZGC".into();let mut args=vec!["-XX:+UseG1GC".into()];crate::gc::apply(&mut args,&s,21).unwrap();crate::performance::merge_jvm_args(&mut args,&s).unwrap();assert_eq!(args.iter().filter(|a|crate::gc::selector(a).is_some()).count(),1);assert!(args.contains(&"-XX:+UseZGC".into()));
    assert!(crate::gc::custom_args("-jar other.jar").is_err());assert!(crate::gc::custom_args("-XX:+UseG1GC -XX:+UseSerialGC").is_err());assert!(crate::gc::custom_args("-Xmx16G").is_err());
}

#[test]
fn deleting_build_removes_files_and_blocks_stale_background_save() {
    let paths=paths();let build=instance(&paths);crate::core::config::save_instance(&paths,&build).unwrap();
    fs::create_dir_all(build.game_dir.join("saves/World")).unwrap();fs::write(build.game_dir.join("saves/World/level.dat"),b"test world").unwrap();
    let other=instance(&paths);crate::core::config::save_instance(&paths,&other).unwrap();
    let mut progress=0;crate::instance_deletion::delete(&paths,&build.id.to_string(),|p|progress=p).unwrap();assert_eq!(progress,100);
    assert!(!paths.instances.join(build.id.to_string()).exists());assert!(!build.game_dir.exists());
    assert!(crate::core::config::save_instance(&paths,&build).is_err());
    let remaining=crate::core::config::load_instances(&paths).unwrap();assert_eq!(remaining.len(),1);assert_eq!(remaining[0].id,other.id);
}

#[test]
fn deleting_legacy_folder_resolves_id_and_preserves_adopted_source() {
    let paths=paths();let mut build=instance(&paths);let external=paths.root.join("other-launcher/PerfectWorld");fs::create_dir_all(&external).unwrap();fs::write(external.join("original.txt"),b"keep").unwrap();
    build.game_dir=external.clone();crate::core::config::save_instance(&paths,&build).unwrap();
    let legacy=paths.instances.join("Old folder name");fs::rename(paths.instances.join(build.id.to_string()),&legacy).unwrap();
    crate::instance_deletion::delete(&paths,&build.id.to_string(),|_|{}).unwrap();assert!(!legacy.exists());assert_eq!(fs::read(external.join("original.txt")).unwrap(),b"keep");assert!(crate::core::config::load_instances(&paths).unwrap().is_empty());
    assert!(crate::instance_deletion::delete(&paths,"../other-launcher",|_|{}).is_err());assert!(external.exists());
}

#[cfg(windows)]
#[test]
fn failed_deletion_of_locked_file_remains_visible_and_retryable() {
    use std::os::windows::fs::OpenOptionsExt;
    let paths=paths();let build=instance(&paths);crate::core::config::save_instance(&paths,&build).unwrap();
    let file=build.game_dir.join("mods/locked.jar");fs::write(&file,b"locked").unwrap();
    let lock=fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    assert!(crate::instance_deletion::delete(&paths,&build.id.to_string(),|_|{}).is_err());
    assert_eq!(crate::core::config::load_instances(&paths).unwrap().len(),1);drop(lock);
    crate::instance_deletion::delete(&paths,&build.id.to_string(),|_|{}).unwrap();assert!(!build.game_dir.exists());
}

#[test]
fn lan_loopback_addresses_refer_to_the_host_not_the_guest() {
    let peer=crate::imlink::Peer{address:"192.168.1.25:48888".parse().unwrap(),presence:crate::imlink::Presence{joinable:true,server_address:Some("localhost:25565".into()),..Default::default()},last_seen:std::time::Instant::now()};
    assert_eq!(crate::imlink::safe_join_address(&peer).unwrap(),"192.168.1.25:25565");
}

#[test]
fn unicode_input_cannot_panic_the_hex_color_parser() { assert!(crate::parse_hex_rgb("aжbж").is_none()); }


#[test]
fn diagnosis_uses_current_session_and_identifies_only_evidenced_mods() {
    let paths=paths();let instance=instance(&paths);
    fs::write(instance.game_dir.join("mods/broken.jar"),jar("broken","1")).unwrap();
    fs::write(instance.game_dir.join("mods/innocent.jar"),jar("innocent","1")).unwrap();
    let old=instance.game_dir.join("crash-reports");fs::create_dir_all(&old).unwrap();
    fs::write(old.join("old.txt"),"java.lang.OutOfMemoryError: Java heap space").unwrap();
    let start=std::time::SystemTime::now();thread::sleep(Duration::from_millis(20));
    let log=paths.logs.join(format!("game-{}.log",instance.id));
    fs::write(&log,"java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'broken'!\nMixin apply failed broken.mixins.json\n").unwrap();
    let report=crate::diagnostics::diagnose_instance_since(&paths,&instance,Some(start)).unwrap();
    assert!(!report.detail.contains("Недостаточно памяти"));assert_eq!(report.suspects.len(),1);assert_eq!(report.suspects[0].file_name,"broken.jar");
    crate::content::toggle::set_enabled(&instance.game_dir.join("mods"),&[report.suspects[0].file_name.clone()],false).unwrap();
    assert!(instance.game_dir.join("mods/innocent.jar").is_file());
    assert_eq!(crate::content::toggle::scan_disabled(&instance.game_dir.join("mods")).unwrap().len(),1);
}
#[test]
fn corrupt_disabled_mod_remains_visible_and_can_be_restored() {
    let paths=paths();let instance=instance(&paths);let dir=instance.game_dir.join("mods");fs::write(dir.join("broken.jar"),b"bad zip").unwrap();
    crate::content::toggle::set_enabled(&dir,&["broken.jar".into()],false).unwrap();
    let disabled=crate::content::toggle::scan_disabled(&dir).unwrap();assert_eq!(disabled.len(),1);assert_eq!(disabled[0].file_name,"broken.jar.disabled");
    crate::content::toggle::set_enabled(&dir,&[disabled[0].file_name.clone()],true).unwrap();assert_eq!(fs::read(dir.join("broken.jar")).unwrap(),b"bad zip");
}
#[test]
fn crash_report_detection_ignores_old_reports_and_accepts_new_reports() {
    let paths=paths();let instance=instance(&paths);let reports=instance.game_dir.join("crash-reports");fs::create_dir_all(&reports).unwrap();fs::write(reports.join("old.txt"),"old").unwrap();
    let start=std::time::SystemTime::now();assert!(!crate::diagnostics::has_fresh_crash(&instance,start));thread::sleep(Duration::from_millis(20));fs::write(reports.join("new.txt"),"fresh").unwrap();assert!(crate::diagnostics::has_fresh_crash(&instance,start));
}
#[test]
fn launcher_settings_follow_updates_but_custom_build_keeps_its_values() {
    let paths=paths();let mut instance=instance(&paths);instance.launch.profile_name="PersonalName".into();
    let mut config=AppConfig::default();config.game.graphics.render_distance=18;config.game.max_memory_mb=2048;config.save(&paths).unwrap();
    let inherited=crate::performance::effective(&paths,&instance);assert_eq!(inherited.graphics.render_distance,18);assert_eq!(inherited.profile_name,"PersonalName");
    config.game.graphics.render_distance=22;config.save(&paths).unwrap();assert_eq!(crate::performance::effective(&paths,&instance).graphics.render_distance,22);
    instance.launch.use_launcher_settings=false;instance.launch.graphics.render_distance=7;assert_eq!(crate::performance::effective(&paths,&instance).graphics.render_distance,7);
}
#[test]
fn cover_import_survives_removal_of_original_picture() {
    let paths=paths();let instance=instance(&paths);crate::core::config::save_instance(&paths,&instance).unwrap();
    let source=paths.cache.join("source.png");let mut art=image::RgbaImage::from_pixel(80,160,image::Rgba([10,80,120,255]));art.put_pixel(0,0,image::Rgba([255,0,0,255]));art.put_pixel(79,159,image::Rgba([0,255,0,255]));art.save(&source).unwrap();
    crate::gallery::set_cover(&paths,&instance.id.to_string(),&source).unwrap();fs::remove_file(source).unwrap();let cover=crate::gallery::cover_path(&paths,&instance.id.to_string());assert_eq!(image::image_dimensions(&cover).unwrap(),(80,160));
    let saved=image::open(cover).unwrap().to_rgba8();assert_eq!(saved.get_pixel(0,0).0,[255,0,0,255]);assert_eq!(saved.get_pixel(79,159).0,[0,255,0,255]);
}
#[test]
fn minecraft_server_bookmarks_keep_gzip_and_existing_entries() {
    use std::io::Write;
    let paths=paths();let instance=instance(&paths);crate::server::bookmarks::upsert(&instance.game_dir,"First","a.example.org:25565").unwrap();let original=fs::read(instance.game_dir.join("servers.dat")).unwrap();
    let mut gzip=flate2::write::GzEncoder::new(Vec::new(),flate2::Compression::default());gzip.write_all(&original).unwrap();fs::write(instance.game_dir.join("servers.dat"),gzip.finish().unwrap()).unwrap();
    crate::server::bookmarks::upsert(&instance.game_dir,"Second","b.example.org:25565").unwrap();let compressed=fs::read(instance.game_dir.join("servers.dat")).unwrap();assert!(compressed.starts_with(&[31,139]));
    let mut bytes=Vec::new();flate2::read::GzDecoder::new(compressed.as_slice()).read_to_end(&mut bytes).unwrap();let text=String::from_utf8_lossy(&bytes);assert!(text.contains("a.example.org:25565"));assert!(text.contains("b.example.org:25565"));
}
#[cfg(windows)]
#[test]
fn managed_server_reads_ready_and_stops_through_its_console() {
    let paths=paths();let dir=paths.servers.join("process-fixture");fs::create_dir_all(&dir).unwrap();let script=dir.join("server.cmd");
    fs::write(&script,"@echo off\r\necho Done (0.1s)! For help, type help\r\n:read\r\nset /p command=\r\nif \"%command%\"==\"stop\" exit /b 0\r\necho Received %command%\r\ngoto read\r\n").unwrap();
    let spec=crate::server::installer::ServerLaunchSpec{program:PathBuf::from(std::env::var("COMSPEC").unwrap_or_else(|_|"cmd.exe".into())),args:vec!["/D".into(),"/Q".into(),"/C".into(),script.to_string_lossy().into()],working_dir:dir};
    let server=crate::server::manager::ManagedServer::start_spec(&spec).unwrap();let start=std::time::Instant::now();while !server.is_ready()&&start.elapsed()<Duration::from_secs(5){thread::sleep(Duration::from_millis(10));}assert!(server.is_ready());server.command("list").unwrap();server.graceful_stop(Duration::from_secs(3)).unwrap();assert!(!server.is_running());
}


#[test]
fn tlauncher_perfect_world_import_is_launchable_and_preserves_source() {
    use crate::import::{discovery::LauncherKind,parsers::enumerate_instances,transfer::{import_instance,ImportMode}};
    let paths=paths();let source=paths.root.join("tlauncher");let pack=source.join("versions/PerfectWorld");fs::create_dir_all(pack.join("mods")).unwrap();fs::create_dir_all(pack.join("saves/My World")).unwrap();
    let json=include_bytes!("import/testdata/perfect-world.json");let mut bom=vec![239,187,191];bom.extend(json);fs::write(pack.join("PerfectWorld.json"),&bom).unwrap();fs::write(pack.join("mods/example.jar"),jar("example","1")).unwrap();fs::write(pack.join("saves/My World/level.dat"),b"save").unwrap();fs::write(source.join("TlauncherProfiles.json"),br#"{"selectedVersion":"PerfectWorld"}"#).unwrap();
    let found=enumerate_instances(&LauncherKind::TLauncher,&source).unwrap();assert_eq!(found.len(),1);assert_eq!(found[0].name,"PerfectWorld");assert_eq!(found[0].game_dir,pack);assert_eq!(found[0].minecraft_version,"1.21.1");assert_eq!(found[0].loader,LoaderKind::NeoForge);assert_eq!(found[0].loader_version.as_deref(),Some("21.1.248"));
    let imported=import_instance(&paths,&found[0],ImportMode::Copy).unwrap();assert_eq!(imported.minecraft_version,"1.21.1");assert_eq!(imported.loader_version.as_deref(),Some("21.1.248"));assert_eq!(imported.launch.java_mode,"auto");assert_eq!(fs::read(imported.game_dir.join("saves/My World/level.dat")).unwrap(),b"save");assert_eq!(fs::read(pack.join("PerfectWorld.json")).unwrap(),bom);
    assert_eq!(crate::runtime::java::recommended_major_for_minecraft(&imported.minecraft_version),21);
    assert_eq!(crate::resolve_created_loader_version(&imported.loader,&imported.minecraft_version,imported.loader_version.as_deref().unwrap()).unwrap().as_deref(),Some("21.1.248"));
}
#[test]
fn already_imported_unknown_pack_can_be_repaired_from_copied_json() {
    let paths=paths();let mut instance=instance(&paths);instance.name="PerfectWorld".into();instance.minecraft_version="PerfectWorld".into();instance.loader=LoaderKind::Unknown;instance.loader_version=None;instance.source=InstanceSource::Imported{launcher:"TLauncher".into(),original_path:paths.root.join("unavailable-original")};
    fs::write(instance.game_dir.join("PerfectWorld.json"),include_bytes!("import/testdata/perfect-world.json")).unwrap();crate::import::metadata::ensure_launchable(&mut instance).unwrap();assert_eq!(instance.minecraft_version,"1.21.1");assert_eq!(instance.loader,LoaderKind::NeoForge);assert_eq!(instance.loader_version.as_deref(),Some("21.1.248"));
}
#[test]
fn launcher_inheritance_follows_parent_metadata_and_rejects_cycles() {
    let paths=paths();let versions=paths.root.join("source/versions");let child=versions.join("CustomName");let parent=versions.join("ForgeAlias");fs::create_dir_all(&child).unwrap();fs::create_dir_all(&parent).unwrap();fs::write(child.join("CustomName.json"),br#"{"id":"CustomName","inheritsFrom":"ForgeAlias"}"#).unwrap();fs::write(parent.join("ForgeAlias.json"),br#"{"id":"ForgeAlias","inheritsFrom":"1.20.1","libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.4.0"}]}"#).unwrap();
    let mut i=instance(&paths);i.game_dir=child.clone();i.minecraft_version="unknown".into();i.loader=LoaderKind::Unknown;i.loader_version=None;crate::import::metadata::ensure_launchable(&mut i).unwrap();assert_eq!(i.minecraft_version,"1.20.1");assert_eq!(i.loader,LoaderKind::Forge);assert_eq!(i.loader_version.as_deref(),Some("47.4.0"));
    fs::write(parent.join("ForgeAlias.json"),br#"{"id":"ForgeAlias","inheritsFrom":"CustomName"}"#).unwrap();i.minecraft_version="unknown".into();i.loader=LoaderKind::Unknown;i.loader_version=None;assert!(crate::import::metadata::ensure_launchable(&mut i).is_err());
}
#[test]
fn prism_minecraft_subdirectory_and_components_are_imported() {
    let paths=paths();let root=paths.root.join("prism");let pack=root.join("instances/Named Pack");fs::create_dir_all(pack.join("minecraft/mods")).unwrap();fs::write(pack.join("mmc-pack.json"),br#"{"components":[{"uid":"net.minecraft","version":"1.21.8"},{"uid":"net.fabricmc.fabric-loader","version":"0.17.2"}]}"#).unwrap();
    let rows=crate::import::parsers::enumerate_instances(&crate::import::discovery::LauncherKind::Prism,&root).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].minecraft_version,"1.21.8");assert_eq!(rows[0].loader,LoaderKind::Fabric);assert_eq!(rows[0].game_dir,pack.join("minecraft"));
}
#[test]
fn unknown_import_is_rejected_before_creating_destination() {
    let paths=paths();let mut i=instance(&paths);i.minecraft_version="PerfectWorld".into();i.loader=LoaderKind::Unknown;let before=fs::read_dir(&paths.instances).unwrap().count();assert!(crate::import::transfer::import_instance(&paths,&i,crate::import::transfer::ImportMode::Copy).is_err());assert_eq!(fs::read_dir(&paths.instances).unwrap().count(),before);
}

#[test]
fn build_preview_reads_metadata_without_hashing_all_mod_payloads(){
    let p=paths();let build=instance(&p);fs::write(build.game_dir.join("mods/test.jar"),jar("Preview","1.2.3")).unwrap();
    let cache=p.cache.join("preview-only.json");
    let rows=crate::content::scanner::scan_mod_directory_preview_cached(&build.game_dir.join("mods"),&cache).unwrap();
    assert_eq!(rows[0].display_version.as_deref(),Some("1.2.3"));assert!(rows[0].sha512.is_none());
    assert!(crate::content::scanner::scan_mod_directory(&build.game_dir.join("mods")).unwrap()[0].sha512.is_some());
}
#[test]
fn corrupt_or_oversized_library_entry_does_not_hide_valid_builds(){
    let p=paths();let build=instance(&p);crate::core::config::save_instance(&p,&build).unwrap();
    fs::create_dir_all(p.instances.join("bad")).unwrap();fs::write(p.instances.join("bad/instance.json"),b"bad json").unwrap();
    fs::create_dir_all(p.instances.join("huge")).unwrap();fs::File::create(p.instances.join("huge/instance.json")).unwrap().set_len(17*1024*1024).unwrap();
    let rows=crate::core::config::load_instances(&p).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].id,build.id);
}

#[test]
fn live_session_prepares_the_played_pack_without_preparing_disabled_shares(){
    let p=paths();let first=instance(&p);let state=Arc::new(Mutex::new(Some(sync::build_shared_pack(&first).unwrap())));
    let mut played=instance(&p);played.name="Direct Play".into();played.minecraft_version="1.21.1".into();played.loader=LoaderKind::NeoForge;played.loader_version=Some("21.1.248".into());fs::write(played.game_dir.join("mods/specific.jar"),b"specific content").unwrap();
    assert!(!sync::prepare_session_pack(&played,&state,false).unwrap());assert_eq!(state.lock().unwrap().as_ref().unwrap().manifest.source_id,first.id.to_string());
    assert!(sync::prepare_session_pack(&played,&state,true).unwrap());let guard=state.lock().unwrap();let pack=guard.as_ref().unwrap();assert_eq!(pack.manifest.source_id,played.id.to_string());assert_eq!(pack.manifest.minecraft,"1.21.1");assert_eq!(pack.manifest.loader_version.as_deref(),Some("21.1.248"));assert!(pack.manifest.files.iter().any(|f|f.relative_path=="mods/specific.jar"));
}


#[test]
fn beta14_recovered_identity_preserves_ram_and_manual_changes() {
    let p=paths();let mut old=instance(&p);old.minecraft_version="unknown".into();old.loader=LoaderKind::Unknown;old.loader_version=None;
    crate::core::config::save_instance(&p,&old).unwrap();
    fs::write(old.game_dir.join("modrinth.index.json"),serde_json::to_vec(&json!({"dependencies":{"minecraft":"1.21.8","fabric-loader":"0.17.3"}})).unwrap()).unwrap();
    let repaired=crate::import::metadata::resolve_instance(&p,&old.id.to_string()).unwrap();assert_eq!(repaired.minecraft_version,"1.21.8");assert_eq!(repaired.loader,LoaderKind::Fabric);
    let mut current=repaired.clone();current.memory_mb=8192;current.name="My renamed build".into();crate::core::config::save_instance(&p,&current).unwrap();
    let mut proposed=repaired.clone();proposed.loader_version=Some("0.18.0".into());
    let merged=crate::core::config::merge_instance_identity(&p,&repaired,&proposed).unwrap();assert_eq!(merged.memory_mb,8192);assert_eq!(merged.name,"My renamed build");
    let mut manual=merged.clone();manual.minecraft_version="1.20.1".into();crate::core::config::save_instance(&p,&manual).unwrap();
    let ignored=crate::core::config::merge_instance_identity(&p,&merged,&proposed).unwrap();assert_eq!(ignored.minecraft_version,"1.20.1");
}
#[test]
fn beta14_invalid_loader_placeholder_does_not_skip_recovery() {
    let p=paths();let mut i=instance(&p);i.loader=LoaderKind::Forge;i.loader_version=Some("auto".into());
    fs::write(i.game_dir.join("manifest.json"),serde_json::to_vec(&json!({"minecraft":{"version":"1.20.1","modLoaders":[{"id":"forge-47.4.0","primary":true}]}})).unwrap()).unwrap();
    assert!(crate::import::metadata::refine(&mut i,false));assert_eq!(i.loader_version.as_deref(),Some("47.4.0"));
    assert_eq!(LoaderKind::from_text("neo_forge"),LoaderKind::NeoForge);
}
#[test]
fn beta14_repair_never_resurrects_deleted_instance() {
    let p=paths();let i=instance(&p);crate::core::config::save_instance(&p,&i).unwrap();
    fs::remove_file(p.instances.join(i.id.to_string()).join("instance.json")).unwrap();
    assert!(crate::core::config::merge_instance_identity(&p,&i,&i).is_err());assert!(!p.instances.join(i.id.to_string()).join("instance.json").exists());
}
#[test]
fn beta14_online_pack_versions_ignore_unrelated_active_instance() {
    let p=paths();let i=instance(&p);let http=MockHttp::new();
    let mut value=http.version("pack","v1","pack.mrpack",vec![],json!([]));value["game_versions"]=json!(["1.21.8"]);value["loaders"]=json!(["neoforge"]);
    let version=serde_json::from_value(value).unwrap();
    let context=crate::content::details::VersionContext::new("modpack",Some(&i),false,"1.21.8","neoforge").unwrap();
    assert_eq!(context.minecraft,"1.21.8");assert!(context.compatible("modpack",&version,None));
    let empty_library=crate::content::details::VersionContext::new("modpack",None,false,"","Любой").unwrap();assert!(empty_library.compatible("modpack",&version,None));
    let mut bad=i;bad.minecraft_version="unknown".into();assert!(crate::content::details::VersionContext::new("mod",Some(&bad),false,"","").is_err());
}
fn beta14_pack(http:&MockHttp,overrides:&[(&str,&[u8])],missing:bool)->(Vec<u8>,Value) {
    let modbytes=jar("pinned_mod","2.3.4");let hash=hex::encode(Sha512::digest(&modbytes));
    http.bytes("/files/mod.jar",modbytes.clone());
    let mut modversion=http.version("pinned","mod-exact","mod.jar",modbytes,json!([]));modversion["version_number"]=json!("2.3.4");modversion["name"]=json!("Pinned Mod 2.3.4");modversion["loaders"]=json!(["fabric"]);
    http.json("/version_files",json!({(hash.clone()):modversion}));
    let index=json!({"formatVersion":1,"game":"minecraft","versionId":"pack-exact","name":"Exact Pack","dependencies":{"minecraft":"1.21.8","fabric-loader":"0.17.3"},
        "files":[{"path":"mods/pinned.jar","hashes":{"sha512":hash},"downloads":[format!("{}/files/{}",http.base,if missing{"absent.jar"}else{"mod.jar"})],"env":{"client":"required"}}]});
    let mut zip=zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));let options=zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json",options).unwrap();zip.write_all(serde_json::to_string(&index).unwrap().as_bytes()).unwrap();
    for(name,bytes)in overrides{zip.start_file(*name,options).unwrap();zip.write_all(bytes).unwrap();}
    let bytes=zip.finish().unwrap().into_inner();let mut version=http.version("pack","pack-exact","exact.mrpack",bytes.clone(),json!([]));
    version["game_versions"]=json!(["1.21.8"]);version["loaders"]=json!(["fabric"]);version["files"][0]["size"]=json!(bytes.len());(bytes,version)
}
#[test]
fn beta14_online_preview_lists_exact_mod_version_resources_shaders_and_worlds() {
    let p=paths();let http=MockHttp::new();let(_,version)=beta14_pack(&http,&[("overrides/resourcepacks/pack.zip",b"resource"),("overrides/shaderpacks/shader.zip",b"shader"),("overrides/saves/Spawn/level.dat",b"world"),("overrides/saves/Spawn/region/r.0.0.mca",b"region")],false);
    let preview=crate::content::mrpack::preview_modrinth_pack(&http.provider(),"pack",&serde_json::from_value(version).unwrap()).unwrap();
    assert_eq!(preview.minecraft,"1.21.8");assert_eq!(preview.loader_version.as_deref(),Some("0.17.3"));assert_eq!(preview.identified,1);
    assert!(preview.entries.iter().any(|e|e.kind=="mod"&&e.detail.contains("2.3.4")));
    for kind in ["resourcepack","shader","world"]{assert_eq!(preview.entries.iter().filter(|e|e.kind==kind).count(),1);}
    assert_eq!(fs::read_dir(&p.instances).unwrap().count(),0);
    assert!(!http.hits.lock().unwrap().iter().any(|u|u=="/files/mod.jar"));
}
#[test]
fn beta14_selected_pack_release_is_pinned_and_archive_cache_is_reused() {
    let p=paths();let http=MockHttp::new();let(_,version)=beta14_pack(&http,&[("overrides/config/settings.txt",b"base"),("client-overrides/config/settings.txt",b"client")],false);
    http.json("/project/pack/version",json!([]));let version=serde_json::from_value(version).unwrap();
    let report=crate::content::mrpack::install_modrinth_pack_version(&p,&http.provider(),"pack",&version,&mut|_,_|{}).unwrap();
    assert_eq!(report.instance.minecraft_version,"1.21.8");assert_eq!(report.instance.loader_version.as_deref(),Some("0.17.3"));
    assert_eq!(fs::read(report.instance.game_dir.join("config/settings.txt")).unwrap(),b"client");
    let second=crate::content::mrpack::install_modrinth_pack_version(&p,&http.provider(),"pack",&version,&mut|_,_|{}).unwrap();assert_ne!(report.instance.id,second.instance.id);
    let hits=http.hits.lock().unwrap();assert_eq!(hits.iter().filter(|u|u.as_str()=="/files/exact.mrpack").count(),1);assert!(!hits.iter().any(|u|u=="/project/pack/version"));
}
#[test]
fn beta14_failed_pack_install_removes_only_its_new_instance() {
    let p=paths();let keep=instance(&p);crate::core::config::save_instance(&p,&keep).unwrap();fs::write(keep.game_dir.join("keep.txt"),b"unchanged").unwrap();
    let http=MockHttp::new();let(_,version)=beta14_pack(&http,&[],true);
    assert!(crate::content::mrpack::install_modrinth_pack_version(&p,&http.provider(),"pack",&serde_json::from_value(version).unwrap(),&mut|_,_|{}).is_err());
    assert_eq!(fs::read_dir(&p.instances).unwrap().count(),1);assert_eq!(fs::read(keep.game_dir.join("keep.txt")).unwrap(),b"unchanged");
}
#[test]
fn beta14_unsafe_overrides_are_rejected_and_new_instance_is_rolled_back() {
    let p=paths();let http=MockHttp::new();let(_,version)=beta14_pack(&http,&[("overrides/../../outside.txt",b"bad")],false);let version=serde_json::from_value(version).unwrap();
    assert!(crate::content::mrpack::preview_modrinth_pack(&http.provider(),"pack",&version).is_err());
    assert!(crate::content::mrpack::install_modrinth_pack_version(&p,&http.provider(),"pack",&version,&mut|_,_|{}).is_err());
    assert_eq!(fs::read_dir(&p.instances).unwrap().count(),0);assert!(!p.root.join("outside.txt").exists());
}
#[test]
fn beta14_registry_parallel_records_preserve_both_and_reject_corrupt_data() {
    let p=paths();let game=p.root.join("game");let a=game.clone();let b=game.clone();
    let t1=thread::spawn(move||crate::content::registry::ContentRegistry::record_saved(&a,"a","resourcepack","A",vec![a.join("resourcepacks/a.zip")]));
    let t2=thread::spawn(move||crate::content::registry::ContentRegistry::record_saved(&b,"b","shader","B",vec![b.join("shaderpacks/b.zip")]));
    t1.join().unwrap().unwrap();t2.join().unwrap().unwrap();assert_eq!(crate::content::registry::ContentRegistry::load(&game).items.len(),2);
    fs::write(game.join(".imlauncher/content.json"),b"{broken").unwrap();assert!(crate::content::registry::ContentRegistry::record_saved(&game,"c","shader","C",vec![]).is_err());assert_eq!(fs::read(game.join(".imlauncher/content.json")).unwrap(),b"{broken");
}
#[test]
fn beta14_cancelled_http_body_stops_without_publishing_or_retrying() {
    let p=paths();let listener=TcpListener::bind("127.0.0.1:0").unwrap();let url=format!("http://{}/slow",listener.local_addr().unwrap());
    thread::spawn(move||{let(mut socket,_)=listener.accept().unwrap();let mut request=[0;4096];let _=socket.read(&mut request);socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nConnection: close\r\n\r\nchunk").unwrap();socket.flush().unwrap();thread::sleep(Duration::from_secs(2));});
    let destination=p.root.join("existing.zip");fs::write(&destination,b"old verified data").unwrap();let token=Arc::new(AtomicBool::new(false));
    let _scope=crate::downloads::Scope::inherit(Some(token.clone()));let start=std::time::Instant::now();
    let result=ModrinthProvider::new(ContentSettings::default()).download_verified_progress(&url,None,None,&destination,&mut|done,_|if done>0{token.store(true,std::sync::atomic::Ordering::SeqCst)});
    assert!(crate::downloads::is_cancelled_error(&result.unwrap_err()));assert!(start.elapsed()<Duration::from_secs(1));assert_eq!(fs::read(&destination).unwrap(),b"old verified data");
    assert!(!fs::read_dir(&p.root).unwrap().flatten().any(|e|e.file_name().to_string_lossy().contains(".part")));
}


struct RangeHttp {url:String,sent:Arc<std::sync::atomic::AtomicUsize>,stop:Arc<AtomicBool>}
impl RangeHttp {
    fn new(bytes:Vec<u8>,corrupt_range:bool)->Self {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();listener.set_nonblocking(true).unwrap();let url=format!("http://{}/archive",listener.local_addr().unwrap());
        let sent=Arc::new(std::sync::atomic::AtomicUsize::new(0));let stop=Arc::new(AtomicBool::new(false));let count=sent.clone();let quit=stop.clone();
        thread::spawn(move||while !quit.load(std::sync::atomic::Ordering::SeqCst){match listener.accept(){
            Ok((mut socket,_))=>{socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();let mut request=vec![];let mut byte=[0];
                while request.len()<16384&&socket.read(&mut byte).unwrap_or(0)>0{request.push(byte[0]);if request.ends_with(b"\r\n\r\n"){break}}
                let request=String::from_utf8_lossy(&request);let range=request.lines().filter_map(|l|l.split_once(':')).find(|(k,_)|k.eq_ignore_ascii_case("range")).and_then(|(_,v)|v.trim().strip_prefix("bytes=")).and_then(|v|v.split_once('-')).map(|(a,b)|(a.parse::<usize>().unwrap(),b.parse::<usize>().unwrap()));
                let (start,end)=range.unwrap_or((0,bytes.len()-1));let end=end.min(bytes.len()-1);let reported=bytes.len()+usize::from(corrupt_range&&(start!=0||end!=0));
                let header=format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nETag: \"fixture-v1\"\r\nConnection: close\r\n\r\n",end-start+1,start,end,reported);
                let _=socket.write_all(header.as_bytes());let _=socket.write_all(&bytes[start..=end]);count.fetch_add(end-start+1,std::sync::atomic::Ordering::SeqCst);
            },Err(e)if e.kind()==std::io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(5)),Err(_)=>break}
        });Self{url,sent,stop}
    }
}
impl Drop for RangeHttp {fn drop(&mut self){self.stop.store(true,std::sync::atomic::Ordering::SeqCst);}}
#[test]
fn beta14_range_preview_does_not_download_large_embedded_world() {
    let http=MockHttp::new();let(index_pack,mut version)=beta14_pack(&http,&[],false);
    let mut input=zip::ZipArchive::new(std::io::Cursor::new(index_pack)).unwrap();let mut index=vec![];input.by_name("modrinth.index.json").unwrap().read_to_end(&mut index).unwrap();
    let mut zip=zip::ZipWriter::new(std::io::Cursor::new(vec![]));let options=zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("modrinth.index.json",options).unwrap();zip.write_all(&index).unwrap();zip.start_file("overrides/saves/Large/region/r.0.0.mca",options).unwrap();zip.write_all(&vec![7;2*1024*1024]).unwrap();
    let bytes=zip.finish().unwrap().into_inner();let total=bytes.len();version["files"][0]["hashes"]["sha512"]=json!(hex::encode(Sha512::digest(&bytes)));let remote=RangeHttp::new(bytes,false);version["files"][0]["url"]=json!(remote.url);version["files"][0]["size"]=json!(total);
    let preview=crate::content::mrpack::preview_modrinth_pack(&http.provider(),"pack",&serde_json::from_value(version).unwrap()).unwrap();
    assert!(preview.entries.iter().any(|e|e.kind=="world"&&e.title=="Large"));assert!(remote.sent.load(std::sync::atomic::Ordering::SeqCst)<total/2);
}
#[test]
fn beta14_range_reader_rejects_a_changed_archive_before_publishing_data() {
    let http=MockHttp::new();let remote=RangeHttp::new(vec![4;1024*1024],true);
    let mut reader=crate::content::archive::RemoteArchive::open(http.provider().archive_client(),&remote.url,1024*1024).unwrap();let mut buffer=[0;8];assert!(reader.read_exact(&mut buffer).is_err());
}
fn beta14_trust_jar(loader:LoaderKind,minecraft:&str)->Vec<u8> {
    trust_jar_with_browser_requirement(loader, minecraft, false)
}

fn trust_jar_with_browser_requirement(loader: LoaderKind, minecraft: &str, browser_required: bool) -> Vec<u8> {
    let mut zip=zip::ZipWriter::new(std::io::Cursor::new(vec![]));let options=zip::write::SimpleFileOptions::default();
    let (meta, bytes) = match loader {
        LoaderKind::Fabric => {
            let mut metadata = json!({"schemaVersion":1,"id":"imtrust","version":"0.6-test","name":"ImTrust","depends":{"minecraft":minecraft,"fabricloader":">=0.17.3"}});
            if browser_required {
                metadata["depends"]["mcef"] = json!("*");
            }
            ("fabric.mod.json", serde_json::to_vec(&metadata).unwrap())
        }
        LoaderKind::Forge | LoaderKind::NeoForge => {
            let name = if loader == LoaderKind::Forge { "META-INF/mods.toml" } else { "META-INF/neoforge.mods.toml" };
            let browser = if browser_required { "\n[[dependencies.imtrust]]\nmodId=\"mcef\"\nmandatory=true\nside=\"CLIENT\"\n" } else { "" };
            let metadata = format!(r#"modLoader="javafml"
loaderVersion="[1,)"
[[mods]]
modId="imtrust"
version="0.6-test"
[[dependencies.imtrust]]
modId="minecraft"
versionRange="[{minecraft}]"
{browser}"#);
            (name, metadata.into_bytes())
        }
        _ => panic!("unsupported test loader"),
    };
    zip.start_file(meta,options).unwrap();zip.write_all(&bytes).unwrap();
    for name in ["ru/imcraft/imbridge/client/ImBridgeClient.class","META-INF/jars/fabric-api-bundled.jar"]{zip.start_file(name,options).unwrap();zip.write_all(b"fixture-not-executed").unwrap();}
    zip.finish().unwrap().into_inner()
}
#[test]
fn beta14_imtrust_installer_checks_loader_and_preserves_other_mods() {
    for loader in [LoaderKind::Fabric,LoaderKind::Forge,LoaderKind::NeoForge] {
        let p=paths();let mut i=instance(&p);i.loader=loader.clone();i.loader_version=Some("0.17.3".into());i.minecraft_version="1.21.8".into();crate::core::config::save_instance(&p,&i).unwrap();
        fs::write(i.game_dir.join("mods/other.jar"),jar("other","1")).unwrap();let old=beta14_trust_jar(loader.clone(),"1.21.8");fs::write(i.game_dir.join("mods/old-trust.jar"),&old).unwrap();
        let directory=p.root.join("bundle");fs::create_dir(&directory).unwrap();let bytes=beta14_trust_jar(loader.clone(),"1.21.8");fs::write(directory.join("ImTrust.jar"),&bytes).unwrap();
        let release=crate::imcraft::Release{version:"0.6-test".into(),minecraft:"1.21.8".into(),loader,files:vec![crate::imcraft::Payload{file:"ImTrust.jar".into(),sha512:hex::encode(Sha512::digest(&bytes))}]};
        crate::imcraft::install_release(&p,&mut i,&directory,&release).unwrap();assert!(i.game_dir.join("mods/ImTrust.jar").is_file());assert!(!i.game_dir.join("mods/old-trust.jar").exists());assert!(i.game_dir.join("mods/other.jar").is_file());
        let backups=walkdir::WalkDir::new(i.game_dir.join("imtrust-backups")).into_iter().flatten().filter(|e|e.file_name()=="old-trust.jar").map(|e|e.into_path()).collect::<Vec<_>>();assert_eq!(backups.len(),1);assert_eq!(fs::read(&backups[0]).unwrap(),old);
    }
}
#[test]
fn imtrust_declared_browser_dependency_requires_an_enabled_mod() {
    for loader in [LoaderKind::Fabric, LoaderKind::Forge, LoaderKind::NeoForge] {
        let paths = paths();
        let mut instance = instance(&paths);
        instance.loader = loader.clone();
        instance.loader_version = Some("0.17.3".into());
        instance.minecraft_version = "1.21.8".into();
        crate::core::config::save_instance(&paths, &instance).unwrap();
        let mods = instance.game_dir.join("mods");
        fs::write(mods.join("mcef.jar.disabled"), jar("mcef", "1")).unwrap();
        let bundle = paths.root.join("bundle");
        fs::create_dir(&bundle).unwrap();
        let bytes = trust_jar_with_browser_requirement(loader.clone(), "1.21.8", true);
        fs::write(bundle.join("ImTrust.jar"), &bytes).unwrap();
        let release = crate::imcraft::Release {
            version: "0.6-test".into(), minecraft: "1.21.8".into(), loader,
            files: vec![crate::imcraft::Payload { file: "ImTrust.jar".into(), sha512: hex::encode(Sha512::digest(&bytes)) }],
        };
        let error = crate::imcraft::install_release(&paths, &mut instance, &bundle, &release).unwrap_err();
        assert!(error.contains("mcef"), "{error}");
        assert!(!mods.join("ImTrust.jar").exists());
        fs::rename(mods.join("mcef.jar.disabled"), mods.join("mcef.jar")).unwrap();
        crate::imcraft::install_release(&paths, &mut instance, &bundle, &release).unwrap();
        assert!(mods.join("mcef.jar").is_file());
        assert!(mods.join("ImTrust.jar").is_file());
    }
}

#[test]
fn beta14_imtrust_wrong_minecraft_loader_or_hash_never_touches_mods() {
    let p=paths();let mut i=instance(&p);i.minecraft_version="1.21.8".into();i.loader_version=Some("0.17.3".into());crate::core::config::save_instance(&p,&i).unwrap();
    let directory=p.root.join("bundle");fs::create_dir(&directory).unwrap();let bytes=beta14_trust_jar(LoaderKind::NeoForge,"1.21.8");fs::write(directory.join("ImTrust.jar"),&bytes).unwrap();
    let mut release=crate::imcraft::Release{version:"0.6-test".into(),minecraft:"1.21.8".into(),loader:LoaderKind::Fabric,files:vec![crate::imcraft::Payload{file:"ImTrust.jar".into(),sha512:hex::encode(Sha512::digest(&bytes))}]};
    assert!(crate::imcraft::install_release(&p,&mut i,&directory,&release).is_err());assert_eq!(fs::read_dir(i.game_dir.join("mods")).unwrap().count(),0);
    release.files[0].sha512="0".repeat(128);assert!(crate::imcraft::install_release(&p,&mut i,&directory,&release).is_err());
    release.minecraft="1.20.1".into();assert!(crate::imcraft::install_release(&p,&mut i,&directory,&release).is_err());assert_eq!(fs::read_dir(i.game_dir.join("mods")).unwrap().count(),0);
}

#[test]
fn beta14_cancelled_version_request_does_not_wait_for_response_headers() {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();let base=format!("http://{}",listener.local_addr().unwrap());let(seen,received)=std::sync::mpsc::channel();
    thread::spawn(move||{let(mut socket,_)=listener.accept().unwrap();let mut buffer=[0;4096];let _=socket.read(&mut buffer);let _=seen.send(());thread::sleep(Duration::from_secs(2));});
    let token=Arc::new(AtomicBool::new(false));let cancel=token.clone();thread::spawn(move||{received.recv().unwrap();cancel.store(true,std::sync::atomic::Ordering::SeqCst);});
    let _scope=crate::downloads::Scope::inherit(Some(token));let mut settings=ContentSettings::default();settings.active_provider="modrinth".into();settings.modrinth_api_base=base;
    let start=std::time::Instant::now();let error=ModrinthProvider::new(settings).project_versions("pack","1.21.8",Some("fabric")).unwrap_err();
    assert!(crate::downloads::is_cancelled_error(&error));assert!(start.elapsed()<Duration::from_secs(1));
}

#[test]
fn beta14_forge_manifest_version_and_legacy_cache_are_recovered() {
    let p=paths();let i=instance(&p);let path=i.game_dir.join("mods/forge.jar");let cache=p.cache.join("metadata.json");
    let mut zip=zip::ZipWriter::new(std::io::Cursor::new(vec![]));let options=zip::write::SimpleFileOptions::default();
    zip.start_file("META-INF/mods.toml",options).unwrap();zip.write_all(b"modLoader=\"javafml\"\n[[mods]]\nmodId=\"real_forge_mod\"\nversion=\"${file.jarVersion}\"\n").unwrap();
    zip.start_file("META-INF/MANIFEST.MF",options).unwrap();zip.write_all(b"Manifest-Version: 1.0\r\nImplementation-Version: 4.2.7\r\n\r\n").unwrap();fs::write(&path,zip.finish().unwrap().into_inner()).unwrap();
    let preview=crate::content::scanner::scan_mod_directory_preview_cached(&i.game_dir.join("mods"),&cache).unwrap();assert_eq!(preview[0].mod_id.as_deref(),Some("real_forge_mod"));assert_eq!(preview[0].display_version.as_deref(),Some("4.2.7"));assert!(preview[0].sha512.is_none());
    let full=crate::content::scanner::scan_mod_directory_cached(&i.game_dir.join("mods"),&cache).unwrap();assert!(full[0].sha512.is_some());
    let mut old:Value=serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();old.as_object_mut().unwrap().remove("schema");old["entries"]["forge.jar"]["item"]["mod_id"]=Value::Null;old["entries"]["forge.jar"]["item"]["display_version"]=Value::Null;
    fs::write(&cache,serde_json::to_vec(&old).unwrap()).unwrap();let recovered=crate::content::scanner::scan_mod_directory_preview_cached(&i.game_dir.join("mods"),&cache).unwrap();assert_eq!(recovered[0].display_version.as_deref(),Some("4.2.7"));assert_eq!(recovered[0].mod_id.as_deref(),Some("real_forge_mod"));
}

#[cfg(windows)]
#[test]
fn beta14_temporary_file_lock_does_not_cache_unknown_mod_forever() {
    use std::os::windows::fs::OpenOptionsExt;
    let p=paths();let i=instance(&p);let file=i.game_dir.join("mods/locked.jar");let cache=p.cache.join("locked-cache.json");fs::write(&file,jar("unlocked_mod","7.1")).unwrap();
    let held=fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    let first=crate::content::scanner::scan_mod_directory_preview_cached(&i.game_dir.join("mods"),&cache).unwrap();assert!(first[0].mod_id.is_none());drop(held);
    let second=crate::content::scanner::scan_mod_directory_preview_cached(&i.game_dir.join("mods"),&cache).unwrap();assert_eq!(second[0].mod_id.as_deref(),Some("unlocked_mod"));assert_eq!(second[0].display_version.as_deref(),Some("7.1"));
}

fn beta15_site(http:&MockHttp)->Value{
 let mut releases=vec![];
 for (loader,slug) in [(LoaderKind::Fabric,"fabric"),(LoaderKind::Forge,"forge"),(LoaderKind::NeoForge,"neoforge")]{
  let bytes=beta14_trust_jar(loader,"1.21.8");let path=format!("clients/1.21.8/{slug}/ImTrust.jar");http.bytes(&format!("/{path}"),bytes.clone());
  releases.push(json!({"version":"0.6-test","minecraft":"1.21.8","loader":slug,"files":[{"file":"ImTrust.jar","path":path,"bytes":bytes.len(),"sha512":hex::encode(Sha512::digest(bytes))}]}));
 }
 json!({"format":1,"releases":releases})
}
#[test]
fn beta15_site_download_selects_exact_loader_installs_and_reuses_verified_cache(){
 let http=MockHttp::new();http.json("/manifest-v1.json",beta15_site(&http));
 for loader in [LoaderKind::Fabric,LoaderKind::Forge,LoaderKind::NeoForge]{
  let p=paths();let mut build=instance(&p);build.loader=loader.clone();build.minecraft_version="1.21.8".into();build.loader_version=Some("0.17.3".into());crate::core::config::save_instance(&p,&build).unwrap();
  let catalog=crate::imcraft::releases::catalogue(&p,&format!("{}/manifest-v1.json",http.base)).unwrap();let published=catalog.for_instance(&build).unwrap();assert_eq!(published.release.loader,loader);
  let base=crate::imcraft::releases::download(&p,published,&mut|_,_,_|{}).unwrap();let before=http.hits.lock().unwrap().len();crate::imcraft::releases::download(&p,published,&mut|_,_,_|{}).unwrap();assert_eq!(http.hits.lock().unwrap().len(),before,"verified cache must not download again");
  crate::imcraft::install_release(&p,&mut build,&base,&published.release).unwrap();assert_eq!(crate::content::scanner::inspect_mod_jar(&build.game_dir.join("mods/ImTrust.jar")).unwrap().mod_id.as_deref(),Some("imtrust"));
  build.minecraft_version="1.21.1".into();assert!(catalog.for_instance(&build).is_none(),"never substitute another Minecraft version");
 }
}
#[test]
fn beta15_site_manifest_rejects_unsafe_paths_unknown_loaders_duplicates_and_fake_hashes(){
 let http=MockHttp::new();let good=beta15_site(&http);let url=format!("{}/manifest-v1.json",http.base);
 for mutation in 0..7{let mut bad=good.clone();match mutation{
  0=>bad["releases"][0]["files"][0]["path"]=json!("../private.jar"),
  1=>bad["releases"][0]["files"][0]["path"]=json!("https://elsewhere.invalid/ImTrust.jar"),
  2=>bad["releases"][0]["files"][0]["sha512"]=json!("not-a-hash"),
  3=>bad["releases"][0]["files"][0]["bytes"]=json!(0),
  4=>bad["releases"][0]["loader"]=json!("made-up-forge"),
  5=>{let duplicate=bad["releases"][0].clone();bad["releases"].as_array_mut().unwrap().push(duplicate);},
  _=>bad["releases"][0]["files"][0]["file"]=json!("../ImTrust.jar")};
  assert!(crate::imcraft::releases::parse(&serde_json::to_vec(&bad).unwrap(),&url).is_err(),"unsafe variant {mutation}");
 }
 assert!(crate::imcraft::releases::parse(&serde_json::to_vec(&good).unwrap(),"http://imcraft.ru/files/imtrust/manifest-v1.json").is_err());
}
#[test]
fn beta15_site_unpublished_loaders_are_not_offered_and_missing_manifest_is_clear(){
 let http=MockHttp::new();let p=paths();let mut manifest=beta15_site(&http);manifest["releases"][1]=json!({"minecraft":"1.21.8","loader":"forge","available":false});
 let parsed=crate::imcraft::releases::parse(&serde_json::to_vec(&manifest).unwrap(),&format!("{}/manifest-v1.json",http.base)).unwrap();assert_eq!(parsed.len(),2);assert!(parsed.iter().all(|p|p.release.loader!=LoaderKind::Forge));
 let error=crate::imcraft::releases::catalogue(&p,&format!("{}/missing.json",http.base)).err().unwrap();assert!(error.contains("не опубликован"));
}
#[test]
fn beta15_site_bad_download_does_not_touch_existing_mods_or_leave_parts(){
 let http=MockHttp::new();let p=paths();let i=instance(&p);fs::write(i.game_dir.join("mods/old-trust.jar"),b"preserve me").unwrap();let manifest=beta15_site(&http);
 let published=crate::imcraft::releases::parse(&serde_json::to_vec(&manifest).unwrap(),&format!("{}/manifest-v1.json",http.base)).unwrap().remove(0);
 http.bytes("/clients/1.21.8/fabric/ImTrust.jar",b"corrupt or truncated".to_vec());
 assert!(crate::imcraft::releases::download(&p,&published,&mut|_,_,_|{}).is_err());assert_eq!(fs::read(i.game_dir.join("mods/old-trust.jar")).unwrap(),b"preserve me");
 assert!(walkdir::WalkDir::new(p.cache.join("imtrust-downloads")).into_iter().flatten().filter(|e|e.file_type().is_file()).next().is_none());
}
#[test]
fn beta15_site_corrupt_cache_is_redownloaded_and_network_failure_uses_validated_catalog(){
 let http=MockHttp::new();let p=paths();http.json("/manifest-v1.json",beta15_site(&http));let url=format!("{}/manifest-v1.json",http.base);let catalog=crate::imcraft::releases::catalogue(&p,&url).unwrap();let published=&catalog.releases[0];
 let base=crate::imcraft::releases::download(&p,published,&mut|_,_,_|{}).unwrap();let old=fs::read(base.join("ImTrust.jar")).unwrap();fs::write(base.join("ImTrust.jar"),b"broken cache").unwrap();
 crate::imcraft::releases::download(&p,published,&mut|_,_,_|{}).unwrap();assert_eq!(fs::read(base.join("ImTrust.jar")).unwrap(),old);
 http.routes.lock().unwrap().remove("/manifest-v1.json");let cached=crate::imcraft::releases::catalogue(&p,&url).unwrap();assert!(!cached.notice.is_empty());assert_eq!(cached.releases.len(),3);
}
#[test]
fn beta15_site_cancel_before_download_does_not_install_or_create_cache(){
 let http=MockHttp::new();let p=paths();let manifest=beta15_site(&http);let published=crate::imcraft::releases::parse(&serde_json::to_vec(&manifest).unwrap(),&format!("{}/manifest-v1.json",http.base)).unwrap().remove(0);
 let _scope=crate::downloads::Scope::inherit(Some(Arc::new(AtomicBool::new(true))));let error=crate::imcraft::releases::download(&p,&published,&mut|_,_,_|{}).unwrap_err();assert!(crate::downloads::is_cancelled_error(&error));assert!(!p.cache.join("imtrust-downloads").exists());assert!(http.hits.lock().unwrap().is_empty());
}
#[test]
fn beta15_library_bom_and_damaged_record_do_not_hide_other_builds_or_rewrite_metadata(){
 let p=paths();let i=instance(&p);let file=crate::core::config::save_instance(&p,&i).unwrap();let mut bytes=vec![239,187,191];bytes.extend(fs::read(&file).unwrap());fs::write(&file,&bytes).unwrap();
 let bad=p.instances.join("damaged/instance.json");fs::create_dir_all(bad.parent().unwrap()).unwrap();fs::write(&bad,b"{damaged}").unwrap();
 let report=crate::core::config::read_instances_report(&p).unwrap();assert_eq!(report.instances.len(),1);assert_eq!(report.instances[0].id,i.id);assert_eq!(report.issues.len(),1);assert_eq!(fs::read(file).unwrap(),bytes);assert_eq!(fs::read(bad).unwrap(),b"{damaged}");
 let output=p.root.join("library-report.json");crate::library_probe::run(&p.root,&output).unwrap();let report:Value=serde_json::from_slice(&fs::read(output).unwrap()).unwrap();assert_eq!(report["count"],1);assert_eq!(report["metadata_unchanged"],true);
}

#[test]
fn catalog_switch_publishes_resourcepacks_before_slow_icons_and_clears_errors() {
    if !isolated_slint_test(catalog_switch_publishes_resourcepacks_before_slow_icons_and_clears_errors) { return; }
    use slint::platform::{Platform,PlatformError,WindowAdapter,software_renderer::{MinimalSoftwareWindow,RepaintBufferType}};
    type Events=Arc<Mutex<Vec<Box<dyn FnOnce()+Send>>>>;
    #[derive(Clone)]struct Proxy(Events);
    impl slint::platform::EventLoopProxy for Proxy {
        fn quit_event_loop(&self)->Result<(),slint::EventLoopError>{Ok(())}
        fn invoke_from_event_loop(&self,event:Box<dyn FnOnce()+Send>)->Result<(),slint::EventLoopError>{self.0.lock().unwrap().push(event);Ok(())}
    }
    struct TestPlatform(std::rc::Rc<MinimalSoftwareWindow>,Events);
    impl Platform for TestPlatform {
        fn new_event_loop_proxy(&self)->Option<Box<dyn slint::platform::EventLoopProxy>>{Some(Box::new(Proxy(self.1.clone())))}
        fn create_window_adapter(&self)->Result<std::rc::Rc<dyn WindowAdapter>,PlatformError>{Ok(self.0.clone())}
    }
    let events:Events=Arc::new(Mutex::new(vec![]));
    let window=MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone(),events.clone()))).unwrap();
    let ui=crate::MainWindow::new().unwrap();
    let p=paths();let http=MockHttp::new();
    let icon_listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let icon_url=format!("http://{}/icon.png",icon_listener.local_addr().unwrap());
    let release=Arc::new(AtomicBool::new(false));let pending=release.clone();
    thread::spawn(move || {if let Ok((mut stream,_))=icon_listener.accept(){
        let deadline=std::time::Instant::now()+Duration::from_secs(10);
        while !pending.load(std::sync::atomic::Ordering::SeqCst)&&std::time::Instant::now()<deadline {thread::sleep(Duration::from_millis(10));}
        let _=stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }});
    http.json("/search",json!({"hits":[{"project_id":"pack","title":"Pack","description":"Pack","project_type":"resourcepack","icon_url":icon_url}],"total_hits":1}));
    let mut cfg=AppConfig::default();cfg.content.active_provider="modrinth".into();cfg.content.modrinth_api_base=http.base.clone();
    let cfg=Arc::new(Mutex::new(cfg));
    let old=crate::CatalogCard{title:"Old mod".into(),project_type:"mod".into(),..Default::default()};
    ui.set_catalog_items(slint::ModelRc::from(std::rc::Rc::new(slint::VecModel::from(vec![old]))));
    let fetch=|kind:&str|crate::fetch_catalog_async(ui.as_weak(),cfg.clone(),p.clone(),String::new(),"1.21.1".into(),String::new(),kind.into(),String::new(),"downloads".into(),String::new(),0,false,String::new());
    fetch("resourcepack");
    assert_eq!(ui.get_catalog_items().row_count(),0,"previous mods must disappear immediately");
    assert!(ui.get_catalog_loading());
    let drain=||{let queued=std::mem::take(&mut *events.lock().unwrap());for event in queued{event();}};
    let deadline=std::time::Instant::now()+Duration::from_secs(5);
    while ui.get_catalog_loading()&&std::time::Instant::now()<deadline {drain();thread::sleep(Duration::from_millis(10));}
    assert!(!ui.get_catalog_loading(),"metadata waited for stalled icon");
    assert_eq!(ui.get_catalog_items().row_data(0).unwrap().project_type.as_str(),"resourcepack");
    assert!(!release.load(std::sync::atomic::Ordering::SeqCst));
    release.store(true,std::sync::atomic::Ordering::SeqCst);
    http.routes.lock().unwrap().remove("/search");fetch("shader");
    assert_eq!(ui.get_catalog_items().row_count(),0);
    let deadline=std::time::Instant::now()+Duration::from_secs(5);
    while ui.get_catalog_loading()&&std::time::Instant::now()<deadline {drain();thread::sleep(Duration::from_millis(10));}
    assert!(!ui.get_catalog_error().is_empty());
    assert_eq!(ui.get_catalog_items().row_count(),0,"failed shader lookup must not show old resourcepacks");

    let build = instance(&p);
    crate::core::config::save_instance(&p, &build).unwrap();
    ui.set_catalog_error("".into());
    // Hot installs must update only the affected content while keeping the open catalog.
    let http = MockHttp::new();
    let mut hot_config = AppConfig::default();
    hot_config.content.active_provider = "modrinth".into();
    hot_config.content.modrinth_api_base = http.base.clone();
    let running = Arc::new(AtomicBool::new(true));
    crate::content::details::register(&ui, &p, Arc::new(Mutex::new(hot_config)), running.clone());
    ui.on_open_instance(|_| panic!("hot installs must not reopen an instance"));
    ui.on_search_catalog(|_, _, _, _, _, _, _| panic!("hot installs must not search again"));
    ui.set_active_instance_id(build.id.to_string().into());
    ui.set_instance_loading(false);
    ui.set_catalog_has_more(false);
    ui.set_minecraft_running(true);
    for (kind, folder, section) in [("resourcepack", "resourcepacks", 1), ("shader", "shaderpacks", 2)] {
        let project = format!("hot-{kind}");
        let mut version = http.version(&project, &project, "hot.zip", b"hot content".to_vec(), json!([]));
        version["game_versions"] = json!(["1.20.1"]);
        http.json(&format!("/version/{project}"), version);
        ui.set_instance_section(section);
        ui.set_search_query("keep this query".into());
        ui.set_catalog_offset(60);
        ui.set_catalog_scroll_y(-120.0);
        let cards = slint::ModelRc::new(slint::VecModel::from(vec![crate::CatalogCard {
            project_id: project.as_str().into(),
            project_type: kind.into(),
            ..Default::default()
        }]));
        ui.set_catalog_items(cards.clone());
        ui.invoke_install_project_version(build.id.to_string().into(), project.as_str().into(), project.as_str().into(), kind.into());
        assert!(ui.get_project_install_busy());
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while ui.get_project_install_busy() && std::time::Instant::now() < deadline {
            let callbacks = std::mem::take(&mut *events.lock().unwrap());
            for callback in callbacks {
                callback();
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!ui.get_project_install_busy(), "asset worker did not finish");
        assert!(running.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(fs::read(build.game_dir.join(folder).join("hot.zip")).unwrap(), b"hot content");
        assert!(crate::content::registry::ContentRegistry::load(&build.game_dir).contains(&project, kind));
        assert!(cards.row_data(0).unwrap().installed);
        let installed = if kind == "shader" { ui.get_shaderpacks() } else { ui.get_resourcepacks() };
        assert!(installed.iter().any(|row| row.name.as_str() == "hot.zip"));
        assert_eq!(ui.get_instance_section(), section);
        assert_eq!(ui.get_catalog_offset(), 60);
        assert_eq!(ui.get_catalog_scroll_y(), -120.0);
        assert_eq!(ui.get_search_query().as_str(), "keep this query");
        assert!(!ui.get_instance_loading());
    }

    if let Some(output) = std::env::var_os("IMLAUNCHER_UI_CHECKS_DIR") {
        let output = std::path::PathBuf::from(output);
        fs::create_dir_all(&output).unwrap();
        ui.show().unwrap();
        crate::settings::register(&ui, cfg.clone(), p.clone(), Arc::new(AtomicBool::new(false)));
        ui.invoke_preview_theme_preset("slate".into());
        ui.set_page(6);
        ui.set_settings_section(6);
        ui.set_launcher_version(env!("CARGO_PKG_VERSION").into());
        ui.set_update_supported(true);
        ui.set_update_version("0.2.0-beta.22".into());
        ui.set_update_state(crate::LauncherUpdateState::Ready);
        crate::ui_preview::snapshot(&ui, &window, &output, "about-updates", 1100, 680).unwrap();
    }
}

#[test]
fn curseforge_and_modrinth_preferences_merge_only_shared_projects_across_pages() {
    let card = |id: &str, identity: &str, pending| crate::CatalogCard {
        project_id: id.into(), identity: identity.into(), pending, title: "Same visible name".into(), ..Default::default()
    };
    let rows = vec![
        card("modrinth1", "shared\nowner", false),
        card("modrinth2", "same-slug\nother-author", false),
        card("curseforge:10", "same-slug\nauthor", false),
        card("curseforge:11", "shared\nowner", false),
        card("curseforge:11", "shared\nowner", false),
    ];
    let ids = |rows: Vec<crate::CatalogCard>| rows.into_iter().map(|row| row.project_id.to_string()).collect::<Vec<_>>();
    assert_eq!(ids(crate::merge_catalog_rows(rows.clone(), false)), ["modrinth1", "modrinth2", "curseforge:10"]);
    assert_eq!(ids(crate::merge_catalog_rows(rows, true)), ["curseforge:11", "modrinth2", "curseforge:10"]);
    let pending = [card("modrinth1","shared\nowner", false), card("curseforge:11","shared\nowner", true)];
    assert_eq!(ids(crate::merge_catalog_rows(pending, false)), ["curseforge:11"]);
}
