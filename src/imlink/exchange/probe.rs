//! Run two isolated localhost clients; never contact the user's friends.
use super::*;
pub fn run(output:&Path, sample:Option<&Path>)->Result<(),Box<dyn std::error::Error>> {
    fs::create_dir_all(output)?;
    let temporary=tempfile::tempdir()?;
    let root=temporary.path();
    super::super::multiserver::probe_commit(&root.join("commit-probe"))?;
    let paths=crate::core::paths::AppPaths{instances:root.join("instances"),cache:root.join("cache"),objects:root.join("objects"),logs:root.join("logs"),servers:root.join("servers"),runtime:root.join("runtime"),cosmetics:root.join("cosmetics"),root:root.to_path_buf()};
    paths.ensure()?;
    let id=uuid::Uuid::new_v4();let game=paths.instances.join(id.to_string()).join("game");fs::create_dir_all(game.join("mods"))?;fs::create_dir_all(game.join("config"))?;
    // Incompressible enough to require several transfer chunks.
    let padding=(0..1_200_000).map(|i|((i*73+i/97)%256)as u8).collect::<Vec<_>>();
    let mut jar=zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    jar.start_file("fabric.mod.json",zip::write::SimpleFileOptions::default())?;
    jar.write_all(br#"{"schemaVersion":1,"id":"exchange_fixture","version":"1.2.3","name":"Exchange fixture","environment":"*"}"#)?;
    jar.start_file("fixture.bin",zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;jar.write_all(&padding)?;
    let bytes=jar.finish()?.into_inner();
    fs::write(game.join("mods/offline.jar"),&bytes)?;
    fs::write(game.join("config/gameplay.toml"),b"difficulty=3\n")?;
    fs::write(game.join("config/accounts.json"),br#"{"token":"private"}"#)?;
    fs::create_dir_all(game.join("logs"))?;
    fs::write(game.join("logs/latest.log"), b"[main/INFO]: Loading Minecraft 1.21.8 with Fabric Loader 0.21.1\n")?;
    let instance=crate::core::models::Instance{id,name:"Exchange test".into(),minecraft_version:"1.21.8".into(),loader:crate::core::models::LoaderKind::Fabric,loader_version:None,game_dir:game.clone(),icon_path:None,java_path:None,memory_mb:4096,launch:Default::default(),source:crate::core::models::InstanceSource::Native,mods:vec![]};
    let (export,file)=portable::create_offline(&paths,&instance,&root.join("exports"),|_|{})?;
    assert_eq!(export.recipe.files.len(),2);
    assert!(!serde_json::to_string(&export.recipe)?.contains("accounts"));
    assert_eq!(fs::read_dir(&export.directory)?.count(),1,"Export must contain exactly one .impack");
    let recipe=portable::inspect(&file)?;assert_eq!(recipe.loader_version.as_deref(),Some("0.21.1"));
    let mut mixed=export.clone();mixed.directory=root.join("mixed");fs::create_dir_all(&mixed.directory)?;
    let source=mixed.recipe.files.iter_mut().find(|f|f.path=="mods/offline.jar").unwrap();
    source.source=Some(crate::pack_link::Source{project:"fixed-project".into(),version:"fixed-version".into(),version_name:"1.2.3".into(),title:"Fixture mod".into(),icon:String::new(),url:"https://cdn.modrinth.com/data/fixed-project/versions/fixed-version/mod.jar".into()});
    let rows=portable::rows(&mixed.recipe);assert_eq!(rows[0].title.as_str(),"Fixture mod");assert_eq!(rows[0].origin.as_str(),"online");assert_eq!(rows.last().unwrap().origin.as_str(),"offline");
    let mixed_file=portable::create(&mixed,&game)?;
    let preview=portable::inspect(&mixed_file)?;assert_eq!(preview.files.iter().filter(|f|f.source.is_some()).count(),1);
    let mut zip=zip::ZipArchive::new(File::open(&mixed_file)?)?;assert!(zip.by_name("mods/offline.jar").is_err());drop(zip);

    // The production importer delegates only the pinned online file to a download function.
    let fetches=std::cell::Cell::new(0);
    let online_import=crate::pack_link::import_using(&paths,&preview,Some(&mixed_file),|_|{},|file,dest|{
        assert_eq!(file.source.as_ref().unwrap().version,"fixed-version");fetches.set(fetches.get()+1);
        fs::write(dest,&bytes).map_err(|e|e.to_string())
    })?;
    assert_eq!(fetches.get(),1);assert_eq!(fs::read(online_import.game_dir.join("mods/offline.jar"))?,bytes);
    let enabled=Arc::new(AtomicBool::new(true));let trust=super::super::social::SocialState::default();trust.trust_peer("127.0.0.1".parse()?);
    let a=uuid::Uuid::new_v4().to_string();let b=uuid::Uuid::new_v4().to_string();
    let presence=|profile:&str|Arc::new(Mutex::new(super::super::Presence{profile_id:profile.into(),..Default::default()}));
    let sender=Exchange::start(enabled.clone(),trust.clone(),presence(&a),None)?;
    let receiver=Exchange::start(enabled.clone(),trust,presence(&b),None)?;
    let target=SocketAddr::from(([127,0,0,1],receiver.port));
    let send_one=||sender.send_offer(target,&b,&a,"Alice",file.clone(),recipe.clone());
    let first=send_one()?;let incoming=receiver.pending().ok_or("Offer was not queued")?;
    let address=SocketAddr::from(([127,0,0,1],sender.port));
    assert!(send(address,&Request::Read{id:first.clone(),token:incoming.offer.token.clone(),offset:0}).is_err(),"Bytes accessible before acceptance");
    assert!(send(address,&Request::Decision{id:first.clone(),token:uuid::Uuid::new_v4().to_string(),accepted:true}).is_err(),"Wrong token accepted");
    Exchange::decide(&incoming,false)?;assert_eq!(sender.status(&first).as_deref(),Some("declined"));receiver.remove(&first);
    let second=send_one()?;let incoming=receiver.pending().ok_or("Second offer missing")?;
    assert_eq!(incoming.offer.recipe.loader_version.as_deref(),Some("0.21.1"));
    let cancel=Arc::new(AtomicBool::new(false));let c=cancel.clone();
    let result=receive(&incoming,&paths.cache,&cancel,|done,_|{if done>=128*1024{c.store(true,Ordering::Relaxed);}});
    assert!(result.is_err());let partial=paths.cache.join(format!("{}.partial",incoming.offer.sha512));let length=fs::metadata(&partial)?.len();assert!(length>0&&length<incoming.offer.size);
    cancel.store(false,Ordering::Relaxed);let mut resumed=0;
    let received=receive(&incoming,&paths.cache,&cancel,|done,_|{if resumed==0{resumed=done;} })?;
    assert_eq!(resumed,length,"Transfer did not resume at saved offset");
    assert_eq!(digest(&received)?,digest(&file)?);
    let imported=portable::import(&paths,&received,&crate::core::config::ContentSettings::default(),|_|{})?;
    assert_eq!(fs::read(imported.game_dir.join("mods/offline.jar"))?,bytes);assert_ne!(imported.id,instance.id);
    assert_eq!(imported.loader_version.as_deref(),Some("0.21.1"));
    assert_eq!(imported.mods.len(),1);assert_eq!(imported.mods[0].display_version.as_deref(),Some("1.2.3"));
    assert!(!imported.game_dir.join("config/accounts.json").exists());
    Exchange::complete(&incoming)?;assert_eq!(sender.status(&second).as_deref(),Some("done"));
    assert!(send(address,&Request::Read{id:second,token:incoming.offer.token.clone(),offset:0}).is_err(),"Completed grant stayed open");
    receiver.remove(&incoming.offer.id);
    let third=send_one()?;let incoming=receiver.pending().ok_or("Third offer missing")?;sender.cancel(&third);
    assert!(Exchange::decide(&incoming,true).is_err(),"Cancelled sender grant accepted");
    // Modified payload fails before a new instance is created.
    let bad=root.join("bad.impack");fs::copy(&file,&bad)?;
    let mut raw=fs::read(&bad)?;let needle=&bytes[0..128];let offset=raw.windows(needle.len()).position(|v|v==needle).ok_or("Payload missing")?;raw[offset]^=1;fs::write(&bad,raw)?;
    let count=fs::read_dir(&paths.instances)?.count();assert!(portable::import(&paths,&bad,&Default::default(),|_|{}).is_err());assert_eq!(fs::read_dir(&paths.instances)?.count(),count);
    sender.stop();receiver.stop();
    // Only the recipient's social port is reachable. Both advertised
    // exchange endpoints below are deliberately unusable.
    let localhost = std::net::IpAddr::from([127,0,0,1]);
    let sender_peers = super::super::PeerStore::with_identity(a.clone());
    let receiver_peers = super::super::PeerStore::with_identity(b.clone());
    let alice = presence(&a);
    let bob = presence(&b);
    let trust_a = super::super::social::SocialState::default();
    let trust_b = super::super::social::SocialState::default();
    trust_a.trust_peer(localhost);
    trust_b.trust_peer(localhost);
    let mut origin = Exchange::start(enabled.clone(),trust_a,alice.clone(),Some(sender_peers.clone()))?;
    let destination = Exchange::start(enabled.clone(),trust_b.clone(),bob.clone(),Some(receiver_peers.clone()))?;
    let _social = super::super::social::start_social_server(0,bob.clone(),trust_b.clone(),enabled.clone())?;
    origin.port = 1;
    let mut public = bob.lock().unwrap().clone();
    public.exchange_port = Some(1);
    sender_peers.upsert_direct(localhost,public);
    receiver_peers.upsert_direct(localhost,alice.lock().unwrap().clone());
    let (endpoint, remote) = sender_peers.resolve_contact(localhost,&b,"Alice")?;
    assert!(remote.pack_duplex);
    let unreachable = SocketAddr::new(endpoint.ip(),1);
    let send_duplex=||origin.send_offer(unreachable,&b,&a,"Alice",file.clone(),recipe.clone());
    let session=send_duplex()?;
    let incoming=destination.pending().ok_or("Social offer missing")?;
    assert_eq!(incoming.offer.port,1);
    let duplex_cache=paths.cache.join("duplex");
    let paused=receive(&incoming,&duplex_cache,&cancel,|done,total|{
        if done>0 && done<total { cancel.store(true,Ordering::Relaxed); }
    });
    assert!(paused.is_err());
    let offset=fs::metadata(duplex_cache.join(format!("{}.partial", incoming.offer.sha512)))?.len();
    assert!(offset>0 && offset<incoming.offer.size);
    cancel.store(false,Ordering::Relaxed);
    let mut resumed_at=None;
    let received=receive(&incoming,&duplex_cache,&cancel,|done,_|{resumed_at.get_or_insert(done);})?;
    assert_eq!(resumed_at,Some(offset));
    assert_eq!(digest(&received)?,digest(&file)?);
    assert_eq!(origin.progress(&session),1.0);
    Exchange::complete(&incoming)?;
    assert_eq!(origin.status(&session).as_deref(),Some("done"));
    destination.remove(&session);
    let declined=send_duplex()?;
    let incoming=destination.pending().ok_or("Missing offer for decline")?;
    Exchange::decide(&incoming,false)?;
    assert_eq!(origin.status(&declined).as_deref(),Some("declined"));
    destination.remove(&declined);
    // Optional real-world sample: only transfer to localhost. Do not fetch
    // external mods or install the sample into the user's library.
    let mut sample_report = serde_json::Value::Null;
    if let Some(sample) = sample {
        let manifest = portable::inspect(sample)?;
        let offer_id = origin.send_offer(unreachable, &b, &a, "Alice", sample.into(), manifest.clone())?;
        let offered = destination.pending().ok_or("Missing sample")?;
        if offered.offer.recipe != manifest { return Err("Sample preview mismatch".into()); }
        let downloaded = receive(&offered, &paths.cache.join("sample"), &cancel, |_,_|{})?;
        if digest(&downloaded)? != digest(sample)? { return Err("Sample hash mismatch".into()); }
        crate::pack_link::archive_entries(Some(&downloaded), &manifest)?;
        Exchange::complete(&offered)?;
        destination.remove(&offer_id);
        sample_report = serde_json::json!({
            "files": manifest.files.len(), "online": manifest.files.iter().filter(|f| f.source.is_some()).count(),
            "name": manifest.name, "loader": manifest.loader, "loader_version": manifest.loader_version,
            "minecraft": manifest.minecraft, "size": fs::metadata(sample)?.len(),
            "sha512_verified": true, "offline_verified": true, "completion_received": origin.status(&offer_id).as_deref()==Some("done")
        });
    }
    trust_b.untrust_peer(localhost);
    assert_eq!(send_duplex().unwrap_err(),explain("not_friends"));
    assert!(destination.pending().is_none());
    origin.stop();destination.stop();
    enabled.store(false,Ordering::SeqCst);
    fs::write(output.join("result.json"),serde_json::to_vec_pretty(&serde_json::json!({"sample":sample_report,"single_impack":true,"social_port_only":true,"duplex_resumed_at":offset,"duplex_import_bytes_verified":true,"duplex_decline":true,"untrusted_sender_refused":true,"multiserver_commit_rollback":true,"mixed_online_offline":true,"offers_delivered":true,"acceptance_required":true,"invalid_token_rejected":true,"decline_revokes_access":true,"resumed_at":resumed,"sha512_verified":true,"import_exact_versions":true,"personal_files_excluded":true,"fresh_instance":true,"sender_cancellation":true,"corrupt_payload_rollback":true}))?)?;
    Ok(())
}
