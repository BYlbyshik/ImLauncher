#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod content;
mod downloads;
mod dialogs;
mod imcraft;
mod library_probe;
mod locale;
mod loader_update;
mod cosmetics;
mod core;
mod diagnostics;
mod import;
mod imlink;
mod network;
mod performance;
mod client_options;
mod pack_link;
mod orbit_integration;
mod gc;
mod markup;
mod enhancements;
mod gallery;
mod instance_deletion;
mod instance_view;
mod runtime;
mod server;
mod onboarding;
mod updater;
mod settings;
mod studio;
mod skin_editor;
mod ui_preview;
mod worlds;
mod zapret;
#[cfg(test)] mod regression_tests;

use std::{
    collections::HashSet,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}},
    thread,
    time::Duration,
};

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{
    content::{
        local_icons::{cache_mod_icon, cache_pack_icon, cache_world_icon, cached_project_icon},
        modrinth::ModrinthProvider,
        queue::{PendingContentQueue, apply_pending_content},
        registry::ContentRegistry,
        repair::{analyze_migration, latest_rollback_description, migrate_instance, prune_expired_update_backups, rollback_latest_update, update_all_mods, update_single_mod},
    },
    core::{
        config::{AppConfig, AppearanceSettings, ImLinkFriend, ImLinkPendingFriendRequest, ImLinkGroup, ImLinkGroupMember, load_instances, merge_offline_profile_names, save_instance},
        models::{Instance, InstanceSource, LaunchSettings, LoaderKind, OfflineProfile},
        paths::AppPaths,
    },
    import::{
        profiles::extract_safe_profile_names,
        transfer::{ImportMode, import_instance},
    },
};

slint::include_modules!();
static TRAY_AVAILABLE: AtomicBool = AtomicBool::new(true);
static PROFILE_UI_REQUEST: AtomicU64 = AtomicU64::new(0);
static PROFILE_MODEL_REQUEST: AtomicU64 = AtomicU64::new(0);


#[derive(Debug)]
struct CatalogCardData {
    title: String,
    description: String,
    meta: String,
    project_id: String,
    project_type: String,
    icon_path: Option<PathBuf>,
    installed: bool,
    pending: bool,
    identity: String,
    website: String,
    external_only: bool,
}

#[derive(Debug, Clone)]
struct ScreenshotEntry {
    title: String,
    instance_name: String,
    detail: String,
    path: PathBuf,
    thumbnail_path: Option<PathBuf>,
    modified_unix: u64,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if updater::handle_helper()? { return Ok(()); }
    let arguments=std::env::args().collect::<Vec<_>>();
    if crate::dialogs::run_helper(&arguments)? { return Ok(()); }
    let orbit_action = match arguments.get(1).map(String::as_str) {
        Some("--orbit-catalog") if arguments.len() == 2 => {
            return Ok(crate::orbit_integration::publish_catalog(&AppPaths::resolve()?)?);
        }
        Some("--orbit") => {
            let [_, _, mode, id] = arguments.as_slice() else { return Err("Usage: --orbit <launch|join|host> <uuid>".into()); };
            Some(crate::orbit_integration::Action::parse(mode, id).ok_or("Invalid Orbit action")?)
        }
        _ => None,
    };
    if let Some(index) = arguments.iter().position(|arg| arg == "--probe-exchange") {
        return crate::imlink::exchange::probe::run(Path::new(arguments.get(index+1).ok_or("Missing report directory")?), arguments.get(index+2).map(Path::new));
    }
    if let Some(index) = arguments.iter().position(|arg| arg == "--probe-setup") {
        let output = arguments.get(index + 1).ok_or("Specify a screenshot output directory")?;
        return crate::ui_preview::setup::run(Path::new(output));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-library") {
        return crate::library_probe::run(Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку данных"))?),Path::new(arguments.get(index+2).ok_or(crate::locale::tr("Укажи файл отчёта"))?));
    }

    if let Some(index)=arguments.iter().position(|arg|arg=="--configure-zapret") {
        let root=Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку zapret"))?);
        let report=crate::zapret::configure_zapret(root)?;
        let paths=AppPaths::resolve()?;paths.ensure()?;
        crate::core::files::atomic_write(&paths.logs.join("zapret-configure-last.txt"),report.summary().as_bytes())?;
        return Ok(());
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--render-goal-preview") {
        return crate::ui_preview::goal::render(Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку превью"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--update-loader") {
        let paths=AppPaths::resolve()?;paths.ensure()?;
        crate::loader_update::update(&paths,arguments.get(index+1).ok_or(crate::locale::tr("Укажи сборку"))?,arguments.get(index+2).ok_or(crate::locale::tr("Укажи версию загрузчика"))?).map_err(std::io::Error::other)?;
        return Ok(());
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-metadata") {
        let url=arguments.get(index+1).ok_or(crate::locale::tr("Укажи URL"))?;
        let output=Path::new(arguments.get(index+2).ok_or(crate::locale::tr("Укажи файл"))?);
        let text=metadata_get_text(&metadata_client()?,&[url],crate::locale::tr("метаданные"))?;
        crate::core::files::atomic_write(output,text.as_bytes())?;
        return Ok(());
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-download") {
        let url=arguments.get(index+1).ok_or(crate::locale::tr("Укажи URL"))?;
        let destination=Path::new(arguments.get(index+2).ok_or(crate::locale::tr("Укажи файл"))?);
        crate::runtime::launcher::probe_download(url,destination,arguments.get(index+3).map(String::as_str)).map_err(std::io::Error::other)?;
        return Ok(());
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-network") {
        let paths=AppPaths::at(PathBuf::from(arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку отчёта"))?));
        paths.ensure()?;
        crate::network::diagnose_minecraft_network(&paths);
        return Ok(());
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-imlink-remote") {
        return crate::imlink::social::probe_remote(crate::imlink::social::parse_peer_address(arguments.get(index+1).ok_or(crate::locale::tr("Укажи адрес ImLink"))?)?,Path::new(arguments.get(index+2).ok_or(crate::locale::tr("Укажи папку отчёта"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-imlink") {
        return crate::imlink::social::probe_pair(arguments.get(index+1).ok_or(crate::locale::tr("Укажи локальный IP проверки"))?.parse()?,Path::new(arguments.get(index+2).ok_or(crate::locale::tr("Укажи папку отчёта"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-pack-export") {
        return crate::pack_link::ui::probe(Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи JSON сборки"))?),Path::new(arguments.get(index+2).ok_or(crate::locale::tr("Укажи папку игры"))?),Path::new(arguments.get(index+3).ok_or(crate::locale::tr("Укажи папку отчёта"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-diagnostics") {
        return crate::diagnostics::probe(Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи JSON сборки"))?),Path::new(arguments.get(index+2).ok_or(crate::locale::tr("Укажи папку игры"))?),Path::new(arguments.get(index+3).ok_or(crate::locale::tr("Укажи папку отчёта"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--render-preview") {
        let output=arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку для изображений"))?;
        return crate::ui_preview::render(Path::new(output));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--render-visual-preview") {
        return crate::ui_preview::render_visual(Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку превью"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-catalog") {
        let output=arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку результатов проверки"))?;
        return crate::ui_preview::probe_catalog(Path::new(output));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-gc") {
        return crate::gc::probe(Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку результатов"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-project-doc") {
        return crate::markup::probe(Path::new(arguments.get(index+1).ok_or(crate::locale::tr("Укажи папку результатов"))?));
    }
    if let Some(index)=arguments.iter().position(|arg|arg=="--probe-import") {
        let source=arguments.get(index+1).ok_or(crate::locale::tr("Укажи исходный JSON сборки"))?;
        let output=arguments.get(index+2).ok_or(crate::locale::tr("Укажи папку результатов"))?;
        return crate::ui_preview::probe_import(Path::new(source),Path::new(output));
    }
    let paths = AppPaths::resolve()?;
    paths.ensure()?;
    let _session=match crate::core::session::SessionLock::acquire(&paths.root){Ok(lock)=>lock,Err(error)=>{
        if crate::core::activation::request(&paths.root, orbit_action){return Ok(());}
        rfd::MessageDialog::new().set_title("ImLauncher").set_description(crate::locale::formatted("Не удалось открыть данные лаунчера. Возможно, другой экземпляр уже запущен — проверь трей.\n\n{error}", &[], &[("error", format!("{}", error))])).set_level(rfd::MessageLevel::Warning).show();
        return Ok(());
    }};
    let activation=crate::core::activation::Activation::listen(&paths.root)?;
    crate::network::append_startup_diagnostic(&paths);
    // Bulk-update rollback snapshots are intentionally short-lived. Prune them
    // at every launcher start as well as when the update page is opened.
    let orbit_paths = paths.clone();
    thread::spawn(move || { let _ = crate::orbit_integration::publish_catalog(&orbit_paths); });
    let cleanup_paths=paths.clone();
    thread::spawn(move||{for instance in load_instances(&cleanup_paths).unwrap_or_default(){let _=prune_expired_update_backups(&instance);}});
    let mut initial_config = AppConfig::load_or_create(&paths)?;
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    initial_config.imlink.pending_friend_requests.retain(|r|now.saturating_sub(r.created_unix)<=crate::imlink::outbox::REQUEST_TTL);
    crate::network::set_download_policy(initial_config.downloads.parallel_downloads, initial_config.downloads.bandwidth_limit_kib);
    // ImProfile is local-first. The first profile is the stable local identity:
    // its UUID survives nickname changes and keeps the selected skin attached to the same profile.
    let primary_profile = crate::cosmetics::ensure_primary_profile(&paths, &initial_config.imlink.network_name)?;
    initial_config.imlink.network_name = primary_profile.name.clone();
    // ImLink discovery deliberately uses one stable port. Allowing every
    // client to pick a different port makes peers invisible to each other.
    initial_config.imlink.discovery_port = 48888;
    let imlink_enabled = Arc::new(AtomicBool::new(initial_config.imlink.enabled));
    let imlink_port = initial_config.imlink.discovery_port;
    let sync_port = imlink_port.saturating_add(1).max(1025);
    let world_share_port = crate::imlink::world_share::DEFAULT_WORLD_SHARE_PORT;
    let social_port = crate::imlink::social::DEFAULT_SOCIAL_PORT;
    let multiserver_port = crate::imlink::multiserver::DEFAULT_MULTISERVER_PORT;
    let cosmetics_port = crate::imlink::cosmetics::DEFAULT_COSMETICS_PORT;
    let cosmetics_share: crate::imlink::cosmetics::SharedCosmeticsState = Arc::new(Mutex::new(
        crate::imlink::cosmetics::build_share(&paths, &primary_profile).ok()
    ));
    // Persist the fixed discovery port immediately so an old config cannot
    // silently bring back a custom port on the next start.
    let _ = initial_config.save(&paths);
    let imlink_presence = Arc::new(Mutex::new(crate::imlink::Presence {
        nickname: initial_config.imlink.network_name.clone(),
        social_addresses: crate::network::local_peer_addresses(),
        sync_port: Some(sync_port),
        multiserver_port: Some(multiserver_port),
        cosmetics_port: Some(cosmetics_port),
        profile_id: primary_profile.id.to_string(),
        cosmetics_revision: primary_profile.cosmetics.revision,
        cosmetics_hash: crate::cosmetics::cosmetic_hash(&primary_profile),
        ..Default::default()
    }));
    let imlink_peers = crate::imlink::PeerStore::with_identity(primary_profile.id.to_string());
    let imlink_share: crate::imlink::sync::SharedPackState = Arc::new(Mutex::new(None));
    let imlink_world_share: crate::imlink::world_share::SharedWorldState = Arc::new(Mutex::new(None));
    let imlink_world_offers: crate::imlink::world_share::IncomingWorldOfferState = Arc::new(Mutex::new(Vec::new()));
    let imlink_social = crate::imlink::social::SocialState::with_history(paths.root.join("chat-history.json"))
        .with_peers(imlink_peers.clone());
    let imlink_share_allowed = Arc::new(AtomicBool::new(false));
    let pending_join_target: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let managed_server: Arc<Mutex<Option<crate::server::manager::ManagedServer>>> = Arc::new(Mutex::new(None));
    let multiserver_active_host: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let multiserver_claims = crate::imlink::multiserver::HostClaimRegistry::default();
    // Used for every host transition (start/stop/revision publish) so the LAN
    // watcher does not clear the host lock while Java is still being prepared.
    let multiserver_publish_busy = Arc::new(AtomicBool::new(false));
    let _imlink_listener = crate::imlink::start_listener(imlink_port, imlink_peers.clone(), Arc::clone(&imlink_enabled)).ok();
    let _imlink_announcer = crate::imlink::start_announcer(imlink_port, Arc::clone(&imlink_presence), Arc::clone(&imlink_enabled)).ok();
    let sync_server = crate::imlink::sync::start_sync_server(sync_port, Arc::clone(&imlink_share), Arc::clone(&imlink_enabled), Arc::clone(&imlink_share_allowed), Some(imlink_social.clone())).ok();
    if let Ok(mut p) = imlink_presence.lock() { p.sync_port = sync_server.as_ref().map(|(port,_)|*port); }
    let _imlink_sync_server = sync_server;
    let world_server = crate::imlink::world_share::start_world_server(
        world_share_port,
        Arc::clone(&imlink_world_share),
        Arc::clone(&imlink_world_offers),
        Arc::clone(&imlink_enabled),
    ).ok();
    let world_share_port = world_server.as_ref().map(|(port,_)|*port).unwrap_or(world_share_port);
    if let Ok(mut p) = imlink_presence.lock() { p.world_port = world_server.as_ref().map(|(port,_)|*port); }
    let _imlink_world_server = world_server;
    let _imlink_social_server = crate::imlink::social::start_social_server(
        social_port,
        Arc::clone(&imlink_presence),
        imlink_social.clone(),
        Arc::clone(&imlink_enabled),
    ).ok();
    let multi_sync_server = crate::imlink::multiserver::start_sync_server(
        multiserver_port,
        paths.clone(),
        Arc::clone(&imlink_enabled),
        Arc::clone(&multiserver_active_host),
        multiserver_claims.clone(),
    ).ok();
    if let Ok(mut p) = imlink_presence.lock() { p.multiserver_port = multi_sync_server.as_ref().map(|(port,_)|*port); }
    let _imlink_multiserver_server = multi_sync_server;
    let config = Arc::new(Mutex::new(initial_config));
    {
        let guard = config.lock().expect("config lock");
        for friend in &guard.imlink.friends {
            if let Ok(ip) = friend.address.parse::<std::net::IpAddr>() { imlink_social.trust_contact(ip, &friend.profile_id); }
        }
        for pending in &guard.imlink.pending_friend_requests {
            if let Ok(ip) = pending.address.parse::<std::net::IpAddr>() { imlink_social.restore_friend_request(&pending.request_id, ip); }
        }
        for group in &guard.imlink.groups {
            imlink_social.trust_group(&group.id);
            for member in &group.members {
                if let Ok(ip) = member.address.parse::<std::net::IpAddr>() { imlink_social.trust_group_peer(&group.id, ip); }
            }
        }
    }
    let pack_exchange = crate::imlink::exchange::Exchange::start(imlink_enabled.clone(), imlink_social.clone(), imlink_presence.clone(), Some(imlink_peers.clone())).ok();
    if let Ok(mut presence) = imlink_presence.lock() { presence.exchange_port = pack_exchange.as_ref().map(|service| service.port); }
    crate::imlink::outbox::start(paths.clone(),config.clone(),imlink_peers.clone(),imlink_social.clone(),imlink_presence.clone(),imlink_enabled.clone());
    let cosmetics_server = crate::imlink::cosmetics::start_server(
        cosmetics_port,
        Arc::clone(&cosmetics_share),
        Arc::clone(&imlink_enabled),
        imlink_social.clone(),
    ).ok();
    let cosmetics_bound_port = cosmetics_server.as_ref().map(|(port,_)|*port);
    let cosmetics_server_available = cosmetics_bound_port.is_some();
    if !cosmetics_server_available {
        if let Ok(mut p) = imlink_presence.lock() { p.cosmetics_port = None; }
    }
    let _imlink_cosmetics_server = cosmetics_server;

    // Keep the advertised cosmetic revision in sync with profiles.json without
    // forcing every UI callback to own networking state.
    {
        let paths = paths.clone();
        let presence = Arc::clone(&imlink_presence);
        let share = Arc::clone(&cosmetics_share);
        let enabled = Arc::clone(&imlink_enabled);
        let server_available = cosmetics_server_available;
        thread::spawn(move || loop {
            if let Ok(profile) = crate::cosmetics::ensure_primary_profile(&paths, "Player") {
                if let Ok(next_share) = crate::imlink::cosmetics::build_share(&paths, &profile) {
                    if let Ok(mut guard) = share.lock() { *guard = Some(next_share); }
                }
                if let Ok(mut p) = presence.lock() {
                    p.nickname = profile.name.clone();
                    p.social_addresses=crate::network::local_peer_addresses();
                    p.profile_id = profile.id.to_string();
                    p.cosmetics_revision = profile.cosmetics.revision;
                    p.cosmetics_hash = crate::cosmetics::cosmetic_hash(&profile);
                    p.cosmetics_port = if server_available && enabled.load(Ordering::Relaxed) { cosmetics_bound_port } else { None };
                }
            }
            thread::sleep(Duration::from_secs(2));
        });
    }

    // LAN skin cache is friend-only: unknown broadcast peers never receive
    // or trigger skin transfers.
    {
        let peers = imlink_peers.clone();
        let config = Arc::clone(&config);
        let paths = paths.clone();
        let enabled = Arc::clone(&imlink_enabled);
        thread::spawn(move || {
            let mut synced: std::collections::HashMap<std::net::IpAddr, String> = std::collections::HashMap::new();
            loop {
                if !enabled.load(Ordering::Relaxed) { thread::sleep(Duration::from_secs(2)); continue; }
                let trusted = config.lock().expect("config lock").imlink.friends.clone();
                for peer in peers.verified_snapshot() {
                    let ip = peer.address.ip();
                    if !trusted.iter().any(|friend| matches_friend(friend, &peer)) { continue; }
                    let Some(port) = peer.presence.cosmetics_port else { continue; };
                    if peer.presence.cosmetics_hash.is_empty() { continue; }
                    if synced.get(&ip).is_some_and(|hash| hash == &peer.presence.cosmetics_hash) { continue; }
                    if crate::imlink::cosmetics::sync_peer(ip, port, &paths).is_ok() {
                        synced.insert(ip, peer.presence.cosmetics_hash.clone());
                    }
                }
                if let Ok(profile) = crate::cosmetics::ensure_primary_profile(&paths, "Player") {
                    let cfg = config.lock().expect("config lock").clone();
                    let _ = crate::cosmetics::lan_runtime::refresh_all(&paths, &profile, &cfg);
                }
                thread::sleep(Duration::from_secs(3));
            }
        });
    }
    let game_running = Arc::new(AtomicBool::new(false));
    let import_candidates: Arc<Mutex<Vec<Instance>>> = Arc::new(Mutex::new(Vec::new()));
    let import_selection: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
    let group_selection: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));

    let ui = MainWindow::new()?;
    onboarding::register(&ui, &primary_profile, &paths, &config, &imlink_presence)?;

    let tray = AppTray::new()?;
    ui.set_system_memory_mb(system_memory_mb().clamp(4096, 262_144) as i32);
    ui.set_status_text(locale::text("Готов. ImLauncher работает без браузерного движка.", "Ready to play.").into());
    apply_config_to_ui(&ui, &config.lock().expect("config lock"));
    refresh_profile_ui(&ui, &paths);

    // ImLauncher is a resident desktop app: closing or hiding the main window
    // keeps ImLink discovery alive through the native Slint system tray icon.
    ui.window().on_close_requested(|| slint::CloseRequestResponse::HideWindow);
    {
        let weak = ui.as_weak();
        tray.on_show_main(move || {
            if let Some(ui) = weak.upgrade() { crate::core::activation::reveal(&ui); }
        });
    }
    {
        let server=Arc::clone(&managed_server);let weak=ui.as_weak();
        tray.on_quit_app(move || {
            if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Сохраняем сервер перед выходом…", "Saving the server before closing…").into());}
            let server=Arc::clone(&server);let weak=weak.clone();
            thread::spawn(move || {
                let result=server.lock().map_err(|_|crate::locale::tr("Состояние сервера недоступно").to_string()).and_then(|guard|guard.as_ref().map(|s|s.graceful_stop(Duration::from_secs(25)).map_err(|e|e.to_string())).unwrap_or(Ok(())));
                let _=slint::invoke_from_event_loop(move || match result {Ok(())=>{let _=slint::quit_event_loop();},Err(error)=>if let Some(ui)=weak.upgrade(){let _=ui.show();ui.set_status_text(locale::message!("Сервер не остановлен: {error}", "Could not stop the server: {error}"; error).into());}});
            });
        });
    }

    {
        let guard = config.lock().expect("config lock");
        refresh_minecraft_versions_async(
            ui.as_weak(),
            guard.versions.show_releases,
            guard.versions.show_snapshots,
            guard.versions.show_old_beta,
            guard.versions.show_old_alpha,
            ui.get_create_loader().to_string(),
            paths.cache.join("versions"),
        );
    }

    {
        // Accepted direct-IP friends are actively probed, so they keep working
        // even when UDP broadcast discovery cannot cross a routed LAN/VLAN.
        let peers = imlink_peers.clone();
        let enabled = Arc::clone(&imlink_enabled);
        let config = Arc::clone(&config);
        thread::spawn(move || loop {
            if !enabled.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_secs(2));
                continue;
            }
            let (friends, nickname) = {
                let guard = config.lock().expect("config lock");
                (guard.imlink.friends.clone(), guard.imlink.network_name.clone())
            };
            for batch in friends.chunks(8) {
                thread::scope(|scope| {
                    for friend in batch {
                        let peers = peers.clone(); let nickname = &nickname;
                        scope.spawn(move || {
                            let Ok(ip) = friend.address.parse::<std::net::IpAddr>() else { return; };
                            let _ = peers.resolve_contact(ip, &friend.profile_id, nickname);
                        });
                    }
                });
            }
            // Accepted direct-IP friends are refreshed even when UDP broadcast
            // discovery cannot cross a routed subnet/overlay network.
            thread::sleep(Duration::from_secs(4));
        });
    }

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let offers = Arc::clone(&imlink_world_offers);
        let enabled = Arc::clone(&imlink_enabled);
        let social = imlink_social.clone();
        let config = Arc::clone(&config);
        let paths = paths.clone();
        let group_selection = Arc::clone(&group_selection);
        let presence = Arc::clone(&imlink_presence);
        let server_state = Arc::clone(&managed_server);
        let active_host = Arc::clone(&multiserver_active_host);
        let publish_busy = Arc::clone(&multiserver_publish_busy);
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(1));
            if !enabled.load(Ordering::Relaxed) { continue; }

            let mut event_status: Option<String> = None;
            let events = social.drain_events();
            if !events.is_empty() {
                let mut guard = config.lock().expect("config lock");
                let mut changed = false;
                for event in events {
                    match event.kind.as_str() {
                        "friend_accepted" => {
                            let profile = event.presence.as_ref().map(|p| p.profile_id.as_str()).unwrap_or("");
                            let Some(pending) = guard.imlink.pending_friend_requests.iter().find(|r| r.request_id == event.detail) else { continue; };
                            if !pending.profile_id.is_empty() && pending.profile_id != profile {
                                social.remember_friend_request(&event.detail, event.peer_ip);
                                continue;
                            }
                            upsert_imlink_friend(&mut guard, &event.peer_ip.to_string(), &event.peer_nickname, profile);
                            social.trust_contact(event.peer_ip, profile);
                            if let Some(presence) = event.presence { peers.upsert_direct(event.peer_ip, presence); }
                            guard.imlink.pending_friend_requests.retain(|pending| pending.request_id != event.detail);
                            event_status = Some(crate::locale::formatted("{} теперь в друзьях · связь ImLink установлена.", &[format!("{}", event.peer_nickname)], &[]));
                            changed = true;
                        }
                        "friend_declined" => {
                            guard.imlink.pending_friend_requests.retain(|pending| pending.request_id != event.detail);
                            event_status = Some(crate::locale::formatted("{} отклонил приглашение в друзья.", &[format!("{}", event.peer_nickname)], &[]));
                            changed = true;
                        }
                        _ => {}
                    }
                }
                if changed { let _ = guard.save(&paths); }
            }

            let mut moved_contacts = Vec::new();
            {
                let mut guard = config.lock().expect("config lock");
                if reconcile_friend_addresses(&mut guard, &peers, &social, &mut moved_contacts) {
                    let _ = guard.save(&paths);
                }
            }
            if !moved_contacts.is_empty() {
                let mut selected = group_selection.lock().expect("group selection lock");
                for (old, new) in &moved_contacts {
                    if selected.remove(old) { selected.insert(new.clone()); }
                }
            }
            let cfg = config.lock().expect("config lock").clone();
            let mut active_id = active_host.lock().expect("multiserver host lock").clone();
            // Never hold managed_server and multiserver_active_host locks at the same time.
            // UI callbacks take the host lock first, so nesting them here in the opposite order
            // could deadlock during a status refresh.
            let (server_running, runtime) = if active_id.is_some() {
                let guard = server_state.lock().expect("managed server lock");
                match guard.as_ref() {
                    Some(server) if server.is_running() => (
                        true,
                        crate::imlink::multiserver::ActiveRuntimeSummary {
                            ready: server.is_ready(),
                            players_online: server.player_names().len() as u32,
                            uptime_seconds: server.uptime().as_secs(),
                        },
                    ),
                    _ => (false, crate::imlink::multiserver::ActiveRuntimeSummary::default()),
                }
            } else {
                (false, crate::imlink::multiserver::ActiveRuntimeSummary::default())
            };
            if let Some(crashed_id) = active_id.clone().filter(|_| !server_running) {
                if !publish_busy.swap(true, Ordering::SeqCst) {
                    // The Java process disappeared without going through the normal Stop
                    // callback. Seal the files into a recovery revision before releasing
                    // the host lock; otherwise another PC could start the old revision and
                    // create a split world history.
                    let server_dir = crate::imlink::multiserver::server_root(&paths, &crashed_id);
                    let _ = crate::server::backups::create_backup(&server_dir);
                    let _ = crate::server::backups::prune_backups(&server_dir, 3);
                    let recovered = crate::imlink::multiserver::publish_revision(&paths, &crashed_id, &cfg.imlink.network_name);
                    *server_state.lock().expect("managed server lock") = None;
                    *active_host.lock().expect("multiserver host lock") = None;
                    active_id = None;
                    publish_busy.store(false, Ordering::SeqCst);
                    event_status = Some(match recovered {
                        Ok(record) => crate::locale::formatted("MultiServer завершился нештатно. Локальные изменения сохранены recovery-ревизией #{}; перед синхронизацией проверь мир.", &[format!("{}", record.revision)], &[]),
                        Err(err) => crate::locale::formatted("MultiServer завершился нештатно. Host lock снят, но recovery-ревизию создать не удалось: {err}", &[], &[("err", format!("{}", err))]),
                    });
                }
            }
            let adverts = crate::imlink::multiserver::list_adverts(&paths, active_id.as_deref(), runtime, &cfg.imlink.network_name);
            if let Ok(mut local_presence) = presence.lock() {
                local_presence.multi_servers = adverts;
            }

            let peers_ui = peers.clone();
            let weak_ui = weak.clone();
            let offer = crate::imlink::world_share::peek_offer(&offers);
            let social_request = social.peek_request();
            let selected = group_selection.lock().expect("group selection lock").clone();
            let social_ui = social.clone();
            let paths_ui = paths.clone();
            let active_ui = active_id.clone();
            let nickname_ui = cfg.imlink.network_name.clone();
            if slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak_ui.upgrade() {
                    populate_friends(&ui, &peers_ui, &cfg, &selected);
                    for (old, new) in &moved_contacts {
                        if ui.get_friend_selected_address().as_str() == old.as_str() {
                            select_friend_in_ui(&ui, &peers_ui, &cfg, new);
                        }
                    }
                    populate_groups(&ui, &cfg);
                    populate_multiservers(&ui, &paths_ui, &peers_ui, active_ui.as_deref(), runtime, &nickname_ui);
                    populate_incoming_world_offer(&ui, offer.as_ref());
                    ui.set_pending_social_count(social_ui.request_count().min(i32::MAX as usize) as i32);
                    populate_social_request(&ui, social_request.as_ref());
                    populate_current_chat(&ui, &social_ui);
                    if let Some(status) = event_status { ui.set_status_text(status.into()); }
                }
            }).is_err() { break; }
        });
    }

    {
        let weak = ui.as_weak();
        let server = Arc::clone(&managed_server);
        let multi_host = Arc::clone(&multiserver_active_host);
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(1));
            let (running, ready, log_path, uptime, players, metrics) = {
                let guard = server.lock().expect("managed server lock");
                match guard.as_ref() {
                    Some(srv) => (
                        srv.is_running(),
                        srv.is_ready(),
                        Some(srv.log_path.clone()),
                        srv.uptime(),
                        srv.player_names(),
                        srv.process_metrics(),
                    ),
                    None => (false, false, None, Duration::ZERO, Vec::new(), crate::server::manager::ProcessMetrics::default()),
                }
            };
            let tail = log_path.as_deref().and_then(|p| read_text_tail(p, 18_000).ok()).unwrap_or_default();
            let tps = parse_server_tps(&tail).map(|value| format!("{value:.1}")).unwrap_or_else(|| crate::locale::tr("н/д").into());
            let uptime_label = format_duration(uptime);
            let player_label = if players.is_empty() { crate::locale::tr("Никого нет").into() } else { players.join(", ") };
            let player_names = if players.is_empty() { crate::locale::tr("Нет игроков").into() } else { players.join("\n") };
            let memory_label = format_bytes(metrics.memory_bytes);
            let cpu_label = format!("{:.1}%", metrics.cpu_percent);
            let active_multi = multi_host.lock().expect("multiserver host lock").clone();
            let weak = weak.clone();
            if slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    if active_multi.is_some() {
                        // active_multi means this PC owns the host lock even while
                        // the Java runtime is still being prepared. Keep that state
                        // visible as STARTING instead of flashing back to OFFLINE.
                        ui.set_multi_online(true);
                        ui.set_multi_local_host(true);
                        ui.set_multi_ready(ready && running);
                        ui.set_multi_players_online(players.len() as i32);
                        ui.set_multi_player_names(player_names.into());
                        ui.set_multi_memory_live(memory_label.into());
                        ui.set_multi_cpu_live(cpu_label.into());
                        ui.set_multi_uptime(uptime_label.into());
                        ui.set_multi_tps(tps.into());
                        if !tail.is_empty() { ui.set_multi_log_tail(tail.into()); }
                    } else {
                        ui.set_server_running(running);
                        ui.set_server_ready(ready && running);
                        ui.set_server_players_online(players.len() as i32);
                        ui.set_server_player_list(player_label.into());
                        ui.set_server_player_names(player_names.into());
                        ui.set_server_memory_live(memory_label.into());
                        ui.set_server_cpu_live(cpu_label.into());
                        ui.set_server_uptime(uptime_label.into());
                        ui.set_server_tps(tps.into());
                        if !tail.is_empty() { ui.set_server_log_tail(tail.into()); }
                    }
                }
            }).is_err() { break; }
        });
    }

    populate_instances(&ui, &paths);
    {
        let nickname = config.lock().expect("config lock").imlink.network_name.clone();
        populate_multiservers(&ui, &paths, &imlink_peers, None, crate::imlink::multiserver::ActiveRuntimeSummary::default(), &nickname);
    }
    // Detail archives, screenshots and share hashes are loaded only on demand.
    if let Ok(profile)=crate::cosmetics::ensure_primary_profile(&paths,"Player") {
        ui.set_launch_profile_name(profile.name.into());
    }
    crate::import::interface::register(&ui,paths.clone(),import_candidates.clone(),import_selection.clone());

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let config = Arc::clone(&config);
        let group_selection = Arc::clone(&group_selection);
        let social = imlink_social.clone();
        ui.on_refresh_friends(move || {
            if let Some(ui) = weak.upgrade() {
                let cfg = config.lock().expect("config lock").clone();
                let selected = group_selection.lock().expect("group selection lock").clone();
                populate_friends(&ui, &peers, &cfg, &selected);
                populate_groups(&ui, &cfg);
                populate_current_chat(&ui, &social);
                ui.set_status_text(locale::text("ImLink: список друзей и групп обновлён.", "ImLink friends and groups updated.").into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let config = Arc::clone(&config);
        let social = imlink_social.clone();
        ui.on_select_friend(move |address| {
            if let Some(ui) = weak.upgrade() {
                let cfg = config.lock().expect("config lock").clone();
                select_friend_in_ui(&ui, &peers, &cfg, address.as_str());
                ui.set_selected_group_id("".into());
                ui.set_selected_group_name("".into());
                populate_current_chat(&ui, &social);
            }
        });
    }

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let sync_paths = paths.clone();
        let pending_join = Arc::clone(&pending_join_target);
        let config = Arc::clone(&config);
        ui.on_join_friend(move |address| {
            let address = address.to_string();
            let Ok(ip) = address.parse::<std::net::IpAddr>() else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("ImLink: некорректный адрес друга.", "Invalid friend address.").into()); }
                return;
            };
            let (nickname, expected) = {
                let guard = config.lock().expect("config lock");
                let expected = guard.imlink.friends.iter().find(|f| f.address == address)
                    .map(|f| f.profile_id.clone()).unwrap_or_else(|| peers.identity_for_address(ip));
                (guard.imlink.network_name.clone(), expected)
            };
            if let Some(ui) = weak.upgrade() {
                ui.set_launch_busy(true);
                ui.set_launch_progress(2);
                ui.set_launch_stage(locale::text("Проверка друга", "Checking friend").into());
                ui.set_status_text(locale::message!("ImLink: проверяем соединение с {address}…", "Testing the connection to {address}…"; address).into());
            }
            let weak_thread = weak.clone();
            let peers_thread = peers.clone();
            let paths = sync_paths.clone();
            let pending = Arc::clone(&pending_join);
            thread::spawn(move || {
                let result = (|| -> Result<(Instance, String), String> {
                    let (route, presence) = peers_thread.resolve_contact(ip, &expected, &nickname)
                        .map_err(|e| crate::locale::formatted("друг не отвечает: {e}", &[], &[("e", format!("{}", e))]))?;
                    let ip = route.ip();
                    let peer = crate::imlink::Peer { address: route, presence, last_seen: std::time::Instant::now() };
                    let target = crate::imlink::safe_join_address(&peer)
                        .ok_or_else(|| crate::locale::tr("сессия не открыта для подключения").to_string())?;
                    let sync_port = peer.presence.sync_port
                        .ok_or_else(|| crate::locale::tr("у друга недоступна синхронизация сборки").to_string())?;
                    let remote_name = peer.presence.nickname.clone();
                    let weak_stage = weak_thread.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_stage.upgrade() {
                            ui.set_launch_progress(4);
                            ui.set_launch_stage(locale::text("Получение manifest", "Getting the manifest").into());
                            ui.set_status_text(locale::message!("Подключение к {remote_name}: получаем manifest сборки…", "Connecting to {remote_name} and fetching the instance manifest…"; remote_name).into());
                        }
                    });
                    let manifest = crate::imlink::sync::fetch_manifest(ip, sync_port).map_err(|e| format!("manifest: {e}"))?;
                    let weak_progress = weak_thread.clone();
                    let instance = crate::imlink::sync::synchronize_pack(&paths, ip, sync_port, &manifest, move |stage, percent| {
                        let weak = weak_progress.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_launch_progress(percent.clamp(5, 92));
                                ui.set_launch_stage(stage.clone().into());
                                ui.set_status_text(stage.into());
                            }
                        });
                    }).map_err(|e| format!("sync: {e}"))?;
                    Ok((instance, target))
                })();
                let paths_done = paths.clone();
                let weak_done = weak_thread.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_done.upgrade() {
                        match result {
                            Ok((instance, target)) => {
                                let id = instance.id.to_string();
                                *pending.lock().expect("pending join lock") = Some(target);
                                populate_instances(&ui, &paths_done);
                                populate_instance_detail(&ui, &paths_done, &id);
                                ui.set_active_instance_id(id.clone().into());
                                ui.set_page(1);
                                ui.set_instance_section(4);
                                ui.set_launch_progress(96);
                                ui.set_launch_stage(locale::text("Запуск и подключение", "Launching and connecting").into());
                                ui.set_status_text(locale::text("Сборка синхронизирована. Запускаем Minecraft и подключаемся…", "Instance synchronized. Launching Minecraft and connecting…").into());
                                ui.invoke_launch_instance(id.into());
                            }
                            Err(err) => {
                                ui.set_launch_busy(false);
                                ui.set_launch_progress(0);
                                ui.set_launch_stage(locale::text("Ошибка ImLink", "ImLink error").into());
                                ui.set_status_text(format!("ImLink: {err}").into());
                            }
                        }
                    }
                });
            });
        });
    }
    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let presence = Arc::clone(&imlink_presence);
        let config = Arc::clone(&config);
        let social = imlink_social.clone();
        let paths = paths.clone();
        ui.on_add_friend_by_ip(move |raw| {
            if let Some(ui)=weak.upgrade(){if ui.get_friend_connect_busy(){return}if !ui.get_imlink_enabled(){ui.set_friend_connect_status(crate::locale::tr("Включи ImLink в настройках.").into());return}}
            let raw = raw.to_string();
            let endpoint=match crate::imlink::social::parse_peer_address(&raw){Ok(v)=>v,Err(err)=>{if let Some(ui)=weak.upgrade(){ui.set_friend_connect_status(err.clone().into());ui.set_status_text(err.into());}return}};
            let ip=endpoint.ip();let remote_port=endpoint.port();
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            let local_presence = presence.lock().map(|p| p.clone()).unwrap_or_default();
            if local_presence.social_port.is_none(){if let Some(ui)=weak.upgrade(){ui.set_friend_connect_status(crate::locale::tr("Служба ImLink не смогла открыть порт. Закрой старые экземпляры лаунчера и перезапусти этот.").into());}return}
            if let Some(ui) = weak.upgrade() { ui.set_friend_connect_busy(true);ui.set_friend_connect_status(crate::locale::formatted("Проверяем {endpoint}…", &[], &[("endpoint", format!("{}", endpoint))]).into());ui.set_status_text(locale::message!("ImLink: связываемся с {ip}…", "Contacting {ip}…"; ip).into()); }
            let weak_thread = weak.clone();
            let peers_thread = peers.clone();
            let social_thread = social.clone();
            let config_thread = Arc::clone(&config);
            let paths_thread = paths.clone();
            thread::spawn(move || {
                let result: Result<(String, crate::imlink::Presence), std::io::Error> = (|| {
                    let expected=peers_thread.identity_for_address(ip);
                    let (route,remote)=crate::imlink::social::find_peer(peers_thread.route_candidates(ip,remote_port,&expected),&expected,&nickname)?;
                    if !remote.profile_id.is_empty()&&remote.profile_id==local_presence.profile_id{return Err(std::io::Error::other(crate::locale::tr("Оба клиента используют одинаковый профиль ImLauncher. Создай отдельный профиль на втором компьютере; возможно, введён твой собственный IP.")))}
                    peers_thread.upsert_direct(route.ip(), remote.clone());
                    let request_id;
                    {
                        let mut guard=config_thread.lock().expect("config lock");
                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                        crate::imlink::outbox::prune_expired(&mut guard, &social_thread, now);
                        let original_pending=guard.imlink.pending_friend_requests.clone();
                        let old = original_pending.iter().find(|r| {
                            if !r.profile_id.is_empty() { r.profile_id == remote.profile_id }
                            else { r.address == route.ip().to_string() }
                        });
                        request_id=old.map(|r|r.request_id.clone()).unwrap_or_else(||uuid::Uuid::new_v4().to_string());
                        guard.imlink.pending_friend_requests.retain(|r|r.request_id!=request_id);
                        guard.imlink.pending_friend_requests.push(ImLinkPendingFriendRequest{
                            request_id:request_id.clone(), address:route.ip().to_string(), nickname:remote.nickname.clone(),
                            created_unix:old.map(|r|r.created_unix).unwrap_or(now), profile_id:remote.profile_id.clone(),
                            social_port:Some(route.port()), delivered:false
                        });
                        if let Err(error)=guard.save(&paths_thread){guard.imlink.pending_friend_requests=original_pending;return Err(error)}
                        social_thread.remember_friend_request(&request_id, route.ip());
                    }
                    crate::imlink::social::send_friend_request_with_id(route.ip(),route.port(),&nickname,&local_presence,&request_id)?;
                    {let mut guard=config_thread.lock().expect("config lock");if let Some(r)=guard.imlink.pending_friend_requests.iter_mut().find(|r|r.request_id==request_id){r.delivered=true;}guard.save(&paths_thread)?;}
                    Ok((request_id, remote))
                })();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_friend_connect_busy(false);
                        match result {
                            Ok((_request_id, remote)) => {
                                ui.set_friend_connect_status(crate::locale::formatted("{} подтвердил получение приглашения. Ждём принятия в разделе «Запросы».", &[format!("{}", remote.nickname)], &[]).into());
                                ui.set_friend_ip_input("".into());
                                ui.set_status_text(locale::message!("Приглашение отправлено {}. После подтверждения друг сохранится автоматически.", "Invitation sent to {}. Your friend will be saved when they accept.", remote.nickname).into());
                                ui.invoke_refresh_friends();
                            }
                            Err(err) => {ui.set_friend_connect_status(format!("{err}").into());ui.set_status_text(locale::message!("Не удалось связаться: {err}", "Connection failed: {err}"; err).into());},
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let config = Arc::clone(&config);
        let paths = paths.clone();
        let social = imlink_social.clone();
        ui.on_remove_friend(move |address| {
            let address = address.to_string();
            let mut guard = config.lock().expect("config lock");
            let removed_profiles: Vec<String> = guard.imlink.friends.iter().filter(|f| f.address == address).map(|f| f.profile_id.clone()).collect();
            guard.imlink.friends.retain(|friend| friend.address != address);
            guard.imlink.pending_friend_requests.retain(|pending| {
                let remove = pending.address == address || (!pending.profile_id.is_empty() && removed_profiles.contains(&pending.profile_id));
                if remove { social.forget_friend_request(&pending.request_id); }
                !remove
            });
            for group in &mut guard.imlink.groups { group.members.retain(|member| member.address != address); }
            guard.imlink.groups.retain(|group| !group.members.is_empty());
            let _ = guard.save(&paths);
            drop(guard);
            if let Ok(ip) = address.parse::<std::net::IpAddr>() { social.untrust_peer(ip); }
            // If the peer is still visible by stable profile id, it remains a LAN contact but no longer a friend.
            if let Some(ui) = weak.upgrade() {
                ui.set_friend_selected_address("".into());
                ui.set_friend_selected_is_friend(false);
                ui.set_status_text(if removed_profiles.is_empty() { crate::locale::tr("Контакт уже не был в друзьях.").into() } else { crate::locale::tr("Друг удалён. В LAN он всё ещё может отображаться как обычный найденный игрок.").into() });
                let cfg = config.lock().expect("config lock").clone();
                populate_friends(&ui, &peers, &cfg, &HashSet::new());
                populate_groups(&ui, &cfg);
            }
        });
    }

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let config = Arc::clone(&config);
        let group_selection = Arc::clone(&group_selection);
        ui.on_toggle_group_member(move |address| {
            let address = address.to_string();
            let mut selected = group_selection.lock().expect("group selection lock");
            if !selected.insert(address.clone()) { selected.remove(&address); }
            if let Some(ui) = weak.upgrade() {
                ui.set_group_selection_count(selected.len() as i32);
                let cfg = config.lock().expect("config lock").clone();
                populate_friends(&ui, &peers, &cfg, &selected);
            }
        });
    }

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let config = Arc::clone(&config);
        let group_selection = Arc::clone(&group_selection);
        ui.on_clear_group_selection(move || {
            group_selection.lock().expect("group selection lock").clear();
            if let Some(ui) = weak.upgrade() {
                ui.set_group_selection_count(0);
                let cfg = config.lock().expect("config lock").clone();
                populate_friends(&ui, &peers, &cfg, &HashSet::new());
            }
        });
    }

    // Resolve the intended contact on a worker, without holding the settings
    // lock during TCP probes. Keep personal payloads off stale/default ports.
    let resolve_social = {
        let config = Arc::clone(&config);
        let peers = imlink_peers.clone();
        move |ip: std::net::IpAddr, nickname: &str| -> std::io::Result<std::net::SocketAddr> {
            let address = ip.to_string();
            let expected = {
                let guard = config.lock().expect("config lock");
                if !guard.imlink.enabled { return Err(std::io::Error::other(crate::locale::tr("Включи ImLink в настройках."))); }
                match guard.imlink.friends.iter().find(|f| f.address == address) {
                    Some(friend) => friend.profile_id.clone(),
                    None if guard.imlink.groups.iter().any(|g| g.members.iter().any(|m| m.address == address)) => peers.identity_for_address(ip),
                    None => return Err(std::io::Error::other(crate::locale::tr("Друг недоступен"))),
                }
            };
            peers.resolve_contact(ip, &expected, nickname).map(|(endpoint, _)| endpoint)
        }
    };

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let config = Arc::clone(&config);
        let group_selection = Arc::clone(&group_selection);
        let paths = paths.clone();
        let imlink_social = imlink_social.clone();
        let resolve_social = resolve_social.clone();
        ui.on_create_group(move |name| {
            let name: String = name.to_string().trim().chars().take(64).collect();
            if name.is_empty() {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Введите название группы.", "Enter a group name.").into()); }
                return;
            }
            let selected = group_selection.lock().expect("group selection lock").clone();
            if selected.is_empty() {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Выберите хотя бы одного онлайн-друга для группы.", "Choose at least one online friend.").into()); }
                return;
            }
            let (nickname, members) = {
                let guard = config.lock().expect("config lock");
                let members: Vec<ImLinkGroupMember> = guard.imlink.friends.iter()
                    .filter(|friend| selected.contains(&friend.address) && peers.snapshot().iter().any(|peer| matches_friend(friend, peer)))
                    .map(|friend| ImLinkGroupMember { address: friend.address.clone(), nickname: friend.nickname.clone() })
                    .collect();
                (guard.imlink.network_name.clone(), members)
            };
            if members.is_empty() {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Выбранные друзья сейчас офлайн.", "The selected friends are offline.").into()); }
                return;
            }
            let group_id = uuid::Uuid::new_v4().to_string();
            {
                let mut guard = config.lock().expect("config lock");
                guard.imlink.groups.push(ImLinkGroup { id: group_id.clone(), name: name.clone(), members: members.clone() });
                let _ = guard.save(&paths);
            }
            imlink_social.trust_group(&group_id);
            for member in &members {
                if let Ok(ip) = member.address.parse::<std::net::IpAddr>() { imlink_social.trust_group_peer(&group_id, ip); }
            }
            group_selection.lock().expect("group selection lock").clear();
            if let Some(ui) = weak.upgrade() {
                ui.set_group_create_mode(false);
                ui.set_group_selection_count(0);
                ui.set_selected_group_id(group_id.clone().into());
                ui.set_selected_group_name(name.clone().into());
                populate_groups(&ui, &config.lock().expect("config lock"));
                ui.set_status_text(locale::message!("Группа «{name}» создана. Отправляем приглашения…", "Group “{name}” created. Sending invitations…"; name).into());
            }
            let weak_thread = weak.clone();
            let resolve_social = resolve_social.clone();
            thread::spawn(move || {
                let wire_members: Vec<crate::imlink::social::GroupMemberWire> = members.iter().map(|member| crate::imlink::social::GroupMemberWire {
                    address: member.address.clone(), nickname: member.nickname.clone(),
                }).collect();
                let mut delivered = 0usize;
                for member in &members {
                    let Ok(ip) = member.address.parse::<std::net::IpAddr>() else { continue; };
                    if resolve_social(ip, &nickname).and_then(|route| crate::imlink::social::send_group_invite(route.ip(), route.port(), &nickname, &group_id, &name, &wire_members)).is_ok() { delivered += 1; }
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_status_text(locale::message!("Приглашение в «{name}» доставлено: {delivered}/{}.", "“{name}” invitations delivered: {delivered}/{}.", members.len(); name, delivered).into());
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let social = imlink_social.clone();
        ui.on_select_group(move |group_id| {
            let group_id = group_id.to_string();
            if let Some(ui) = weak.upgrade() {
                let guard = config.lock().expect("config lock");
                if let Some(group) = guard.imlink.groups.iter().find(|group| group.id == group_id) {
                    ui.set_selected_group_id(group.id.clone().into());
                    ui.set_selected_group_name(group.name.clone().into());
                    ui.set_friend_selected_address("".into());
                    ui.set_friend_selected_is_friend(false);
                    populate_current_chat(&ui, &social);
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let social = imlink_social.clone();
        let resolve_social = resolve_social.clone();
        ui.on_send_chat(move |friend_address, group_id, text| {
            let friend_address = friend_address.to_string();
            let group_id = group_id.to_string();
            let text: String = text.to_string().trim().chars().take(1024).collect();
            if text.is_empty() { return; }
            let (nickname, targets, conversation) = {
                let guard = config.lock().expect("config lock");
                if !group_id.is_empty() {
                    let Some(group) = guard.imlink.groups.iter().find(|group| group.id == group_id) else {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Группа больше не найдена.", "This group is no longer available.").into()); }
                        return;
                    };
                    (guard.imlink.network_name.clone(), group.members.iter().map(|m| m.address.clone()).collect::<Vec<_>>(), format!("group:{group_id}"))
                } else {
                    if !guard.imlink.friends.iter().any(|friend| friend.address == friend_address) {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Чат доступен после взаимного добавления в друзья.", "Chat becomes available when both players have accepted the friend request.").into()); }
                        return;
                    }
                    (guard.imlink.network_name.clone(), vec![friend_address.clone()], format!("friend:{friend_address}"))
                }
            };
            let message_id = social.push_outgoing_chat(conversation, nickname.clone(), text.clone());
            if let Some(ui) = weak.upgrade() { populate_current_chat(&ui, &social); }
            let weak_thread = weak.clone();
            let social = social.clone();
            let resolve_social = resolve_social.clone();
            thread::spawn(move || {
                let mut delivered = 0usize;
                for address in &targets {
                    let Ok(ip) = address.parse::<std::net::IpAddr>() else { continue; };
                    if resolve_social(ip, &nickname).and_then(|route| crate::imlink::social::send_chat_with_id(route.ip(), route.port(), &nickname, &text, &group_id, &message_id)).is_ok() { delivered += 1; }
                }
                social.set_delivery(&message_id, &crate::locale::formatted("Доставлено {delivered}/{}", &[format!("{}", targets.len())], &[("delivered", format!("{}", delivered))]));
                let w = weak_thread.clone(); let social_ui = social.clone();
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = w.upgrade() { populate_current_chat(&ui, &social_ui); });
                if delivered < targets.len() {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_thread.upgrade() {
                            ui.set_status_text(locale::message!("Сообщение доставлено {delivered}/{} получателей. Офлайн-участники его не получили.", "Message delivered to {delivered}/{} recipients. Offline members did not receive it.", targets.len(); delivered).into());
                        }
                    });
                }
            });
        });
    }

    {
        let weak = ui.as_weak();
        let presence = Arc::clone(&imlink_presence);
        let resolve_social = resolve_social.clone();
        ui.on_invite_friend_to_session(move |address| {
            let address = address.to_string();
            let snapshot = presence.lock().map(|p| p.clone()).unwrap_or_default();
            if !snapshot.joinable {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сначала откройте свой мир для LAN или запустите сервер — приглашать пока некуда.", "Open a world to LAN or start a server before inviting friends.").into()); }
                return;
            }
            let Ok(ip) = address.parse::<std::net::IpAddr>() else { return; };
            let nickname = snapshot.nickname.clone();
            let weak_thread = weak.clone();
            let resolve_social = resolve_social.clone();
            thread::spawn(move || {
                let result = resolve_social(ip, &nickname).and_then(|route| crate::imlink::social::send_session_invite(route.ip(), route.port(), &nickname));
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_status_text(match result { Ok(_) => crate::locale::tr("Приглашение подключиться отправлено.").into(), Err(err) => crate::locale::formatted("Не удалось отправить приглашение: {err}", &[], &[("err", format!("{}", err))]).into() });
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let resolve_social = resolve_social.clone();
        ui.on_request_friend_session(move |address| {
            let address = address.to_string();
            let Ok(ip) = address.parse::<std::net::IpAddr>() else { return; };
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            let weak_thread = weak.clone();
            let resolve_social = resolve_social.clone();
            thread::spawn(move || {
                let result = resolve_social(ip, &nickname).and_then(|route| crate::imlink::social::send_join_request(route.ip(), route.port(), &nickname));
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_status_text(match result { Ok(_) => crate::locale::tr("Запрос на подключение отправлен. Друг должен разрешить вход.").into(), Err(err) => crate::locale::formatted("Запрос не отправлен: {err}", &[], &[("err", format!("{}", err))]).into() });
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let resolve_social = resolve_social.clone();
        ui.on_request_friend_world(move |address| {
            let address = address.to_string();
            let Ok(ip) = address.parse::<std::net::IpAddr>() else { return; };
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            let weak_thread = weak.clone();
            let resolve_social = resolve_social.clone();
            thread::spawn(move || {
                let result = resolve_social(ip, &nickname).and_then(|route| crate::imlink::social::send_world_request(route.ip(), route.port(), &nickname));
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_status_text(match result { Ok(_) => crate::locale::tr("Запрос мира отправлен. Друг сам выберет, какой мир предложить.").into(), Err(err) => crate::locale::formatted("Запрос мира не отправлен: {err}", &[], &[("err", format!("{}", err))]).into() });
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let presence = Arc::clone(&imlink_presence);
        let resolve_social = resolve_social.clone();
        ui.on_invite_group_to_session(move |group_id| {
            let group_id = group_id.to_string();
            let snapshot = presence.lock().map(|p| p.clone()).unwrap_or_default();
            if !snapshot.joinable {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сначала откройте свой мир или сервер для подключения.", "Open your world or server to connections first.").into()); }
                return;
            }
            let members = config.lock().expect("config lock").imlink.groups.iter().find(|g| g.id == group_id).map(|g| g.members.clone()).unwrap_or_default();
            let nickname = snapshot.nickname;
            let weak_thread = weak.clone();
            let resolve_social = resolve_social.clone();
            thread::spawn(move || {
                let mut delivered = 0usize;
                for member in &members {
                    let Ok(ip) = member.address.parse::<std::net::IpAddr>() else { continue; };
                    if resolve_social(ip, &nickname).and_then(|route| crate::imlink::social::send_group_session_invite(route.ip(), route.port(), &nickname, &group_id)).is_ok() { delivered += 1; }
                }
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_status_text(locale::message!("Приглашение в мир отправлено участникам группы: {delivered}/{}.", "World invitations delivered: {delivered}/{}.", members.len(); delivered).into());
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let social = imlink_social.clone();
        let config = Arc::clone(&config);
        let presence = Arc::clone(&imlink_presence);
        let peers = imlink_peers.clone();
        let paths = paths.clone();
        let resolve_social = resolve_social.clone();
        ui.on_respond_social_request(move |request_id, kind, accepted, world_name| {
            let request_id = request_id.to_string();
            let kind = kind.to_string();
            let world_name = world_name.to_string();
            let Some(request) = social.get_request(&request_id) else {
                if let Some(ui) = weak.upgrade() { populate_social_request(&ui, social.peek_request().as_ref()); }
                return;
            };
            if !accepted {
                if kind == "friend_request" {
                    if let Err(error)=social.decide_friend(&request_id,false){if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::message!("Не удалось сохранить решение: {error}", "Could not save your decision: {error}"; error).into());}return}
                    let nickname = config.lock().expect("config lock").imlink.network_name.clone();
                    let ip = request.sender_ip;
                    let request_id_thread = request_id.clone();
                    let reply_port=request.sender_social_port.unwrap_or(social_port);
                    thread::spawn(move || { let _ = crate::imlink::social::send_friend_decline(ip, reply_port, &request_id_thread, &nickname); });
                }
                social.dismiss_request(&request_id);
                if let Some(ui) = weak.upgrade() {
                    populate_social_request(&ui, social.peek_request().as_ref());
                    ui.set_status_text(locale::text("Запрос отклонён.", "Request declined.").into());
                }
                return;
            }

            match kind.as_str() {
                "friend_request" => {
                    {
                        let mut guard = config.lock().expect("config lock");
                        let original=guard.clone();
                        upsert_imlink_friend(&mut guard, &request.sender_ip.to_string(), &request.sender_nickname, &request.sender_profile_id);
                        if let Err(error)=guard.save(&paths){*guard=original;if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::message!("Не удалось сохранить друга: {error}", "Could not save friend: {error}"; error).into());}return}
                    }
                    if let Err(error)=social.decide_friend(&request_id,true){if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::message!("Не удалось сохранить подтверждение: {error}", "Could not save confirmation: {error}"; error).into());}return}
                    social.trust_contact(request.sender_ip, &request.sender_profile_id);
                    let nickname = config.lock().expect("config lock").imlink.network_name.clone();
                    let local_presence = presence.lock().map(|p| p.clone()).unwrap_or_default();
                    let ip = request.sender_ip;
                    let sender = request.sender_nickname.clone();
                    let reply_port=request.sender_social_port.unwrap_or(social_port);
                    let weak_thread = weak.clone();
                    let peers_thread = peers.clone();
                    thread::spawn(move || {
                        let result = crate::imlink::social::send_friend_accept(ip, reply_port, &request_id, &nickname, &local_presence)
                            .and_then(|_| crate::imlink::social::probe_peer(ip, reply_port, &nickname));
                        if let Ok(remote_presence) = &result { peers_thread.upsert_direct(ip, remote_presence.clone()); }
                        let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                            ui.set_status_text(match result { Ok(_) => crate::locale::formatted("{} добавлен в друзья.", &[format!("{}", sender)], &[]).into(), Err(err) => crate::locale::formatted("Решение сохранено. Отправитель получит его при проверке статуса запроса; обратное соединение пока не ответило: {err}", &[], &[("err", format!("{}", err))]).into() });
                            ui.invoke_refresh_friends();
                        });
                    });
                }
                "group_invite" => {
                    let local_ip = local_ip_for_peer(request.sender_ip).map(|ip| ip.to_string());
                    let mut members: Vec<ImLinkGroupMember> = request.group_members.iter()
                        .filter(|member| local_ip.as_deref() != Some(member.address.as_str()))
                        .map(|member| ImLinkGroupMember { address: member.address.clone(), nickname: member.nickname.clone() })
                        .collect();
                    if !members.iter().any(|member| member.address == request.sender_ip.to_string()) {
                        members.push(ImLinkGroupMember { address: request.sender_ip.to_string(), nickname: request.sender_nickname.clone() });
                    }
                    {
                        let mut guard = config.lock().expect("config lock");
                        guard.imlink.groups.retain(|group| group.id != request.group_id);
                        guard.imlink.groups.push(ImLinkGroup { id: request.group_id.clone(), name: request.group_name.clone(), members });
                        social.trust_group(&request.group_id);
                        social.trust_group_peer(&request.group_id, request.sender_ip);
                        for member in &guard.imlink.groups.iter().find(|group| group.id == request.group_id).map(|group| group.members.clone()).unwrap_or_default() {
                            if let Ok(ip) = member.address.parse::<std::net::IpAddr>() { social.trust_group_peer(&request.group_id, ip); }
                        }
                        let _ = guard.save(&paths);
                    }
                    social.dismiss_request(&request_id);
                    if let Some(ui) = weak.upgrade() {
                        populate_groups(&ui, &config.lock().expect("config lock"));
                        ui.set_selected_group_id(request.group_id.into());
                        ui.set_selected_group_name(request.group_name.into());
                        ui.set_status_text(locale::text("Приглашение в группу принято.", "Group invitation accepted.").into());
                    }
                }
                "session_invite" | "join_approved" => {
                    social.dismiss_request(&request_id);
                    if let Some(ui) = weak.upgrade() {
                        populate_social_request(&ui, social.peek_request().as_ref());
                        ui.invoke_join_friend(request.sender_ip.to_string().into());
                    }
                }
                "join_request" => {
                    let snapshot = presence.lock().map(|p| p.clone()).unwrap_or_default();
                    if !snapshot.joinable {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Нельзя одобрить запрос: ваша текущая сессия не открыта для подключения.", "Open your current session to connections before accepting this request.").into()); }
                        return;
                    }
                    social.dismiss_request(&request_id);
                    let nickname = snapshot.nickname;
                    let ip = request.sender_ip;
                    let weak_thread = weak.clone();
                    let resolve_social = resolve_social.clone();
                    thread::spawn(move || {
                        let result = resolve_social(ip, &nickname).and_then(|route| crate::imlink::social::send_join_approved(route.ip(), route.port(), &request_id, &nickname));
                        let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                            ui.set_status_text(match result { Ok(()) => crate::locale::tr("Доступ разрешён. Друг получил подтверждение.").into(), Err(err) => crate::locale::formatted("Не удалось доставить разрешение: {err}", &[], &[("err", format!("{}", err))]).into() });
                        });
                    });
                }
                "world_request" => {
                    if world_name.trim().is_empty() {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Выберите локальный мир, который хотите предложить.", "Choose a local world to share.").into()); }
                        return;
                    }
                    social.dismiss_request(&request_id);
                    if let Some(ui) = weak.upgrade() {
                        let active = ui.get_active_instance_id().to_string();
                        populate_social_request(&ui, social.peek_request().as_ref());
                        ui.invoke_offer_world(active.into(), world_name.into(), request.sender_ip.to_string().into());
                    }
                }
                _ => {
                    social.dismiss_request(&request_id);
                    if let Some(ui) = weak.upgrade() { populate_social_request(&ui, social.peek_request().as_ref()); }
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let peers = imlink_peers.clone();
        let share_state = Arc::clone(&imlink_world_share);
        let presence = Arc::clone(&imlink_presence);
        let share_paths = paths.clone();
        let social = imlink_social.clone();
        ui.on_offer_world(move |instance_id, world_name, friend_address| {
            let instance_id = instance_id.to_string();
            let world_name = world_name.to_string();
            let friend_address = friend_address.to_string();
            let Some(peer) = peers.snapshot().into_iter().find(|peer| peer.address.ip().to_string() == friend_address
                && social.can_share_profile(peer.address.ip(), &peer.presence.profile_id)) else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("ImLink: друг больше не отвечает.", "Your friend has stopped responding.").into()); }
                return;
            };
            let Some(receiver_world_port) = peer.presence.world_port.or_else(|| peer.presence.sync_port.and_then(|port|port.checked_add(1))) else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("ImLink: у друга недоступен канал синхронизации.", "Your friend's sync service is unavailable.").into()); }
                return;
            };
            let Some(instance) = load_instances(&share_paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == instance_id) else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сборка для отправки мира не найдена.", "The instance containing the world could not be found.").into()); }
                return;
            };
            let saves = instance.game_dir.join("saves");
            let Ok(info) = crate::worlds::inspect_world(&saves, &world_name) else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Мир для отправки не найден или недоступен.", "The selected world is unavailable.").into()); }
                return;
            };
            let sender_nickname = presence.lock().ok().map(|p| p.nickname.clone()).unwrap_or_else(|| "Player".into());
            if let Some(ui) = weak.upgrade() {
                ui.set_world_share_busy(true);
                ui.set_world_share_progress(2);
                ui.set_world_share_stage(crate::locale::tr("Подготовка manifest").into());
                ui.set_status_text(locale::message!("Готовим мир «{}» к безопасной LAN-передаче…", "Preparing “{}” for LAN transfer…", info.name).into());
            }
            let weak_thread = weak.clone();
            let share_state = Arc::clone(&share_state);
            let world_path = info.path.clone();
            let world_name_thread = info.name.clone();
            let peer_ip = peer.address.ip();
            thread::spawn(move || {
                let weak_progress = weak_thread.clone();
                let result = crate::imlink::world_share::build_shared_world(&world_path, &world_name_thread, move |stage, percent| {
                    let weak = weak_progress.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_world_share_progress(percent.clamp(2, 90));
                            ui.set_world_share_stage(stage.into());
                        }
                    });
                }).and_then(|shared| {
                    *share_state.lock().expect("shared world lock") = Some(shared.clone());
                    crate::imlink::world_share::send_offer(
                        peer_ip,
                        receiver_world_port,
                        &shared,
                        &sender_nickname,
                        world_share_port,
                    )
                });
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_world_share_busy(false);
                        match result {
                            Ok(()) => {
                                ui.set_world_share_progress(100);
                                ui.set_world_share_stage(crate::locale::tr("Предложение отправлено").into());
                                ui.set_status_text(locale::text("Предложение мира отправлено. Передача начнётся только после подтверждения друга.", "World offered. Transfer will begin when your friend accepts.").into());
                            }
                            Err(err) => {
                                ui.set_world_share_progress(0);
                                ui.set_world_share_stage(crate::locale::tr("Ошибка передачи").into());
                                ui.set_status_text(locale::message!("Не удалось предложить мир: {err}", "Could not offer world: {err}"; err).into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let offers = Arc::clone(&imlink_world_offers);
        let receive_paths = paths.clone();
        ui.on_accept_world_offer(move |offer_id| {
            let offer_id = offer_id.to_string();
            let offer = offers.lock().ok().and_then(|guard| guard.iter().find(|offer| offer.offer_id == offer_id).cloned());
            let Some(offer) = offer else {
                if let Some(ui) = weak.upgrade() { populate_incoming_world_offer(&ui, None); ui.set_status_text(locale::text("Предложение мира уже недоступно.", "This world offer has expired.").into()); }
                return;
            };
            let Some(ui_now) = weak.upgrade() else { return; };
            let active_id = ui_now.get_active_instance_id().to_string();
            if active_id.is_empty() {
                ui_now.set_status_text(locale::text("Сначала выберите сборку, в которую сохранить мир.", "Choose the instance where you want to save the world.").into());
                return;
            }
            let Some(instance) = load_instances(&receive_paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == active_id) else {
                ui_now.set_status_text(locale::text("Активная сборка не найдена.", "Active instance not found.").into());
                return;
            };
            ui_now.set_incoming_world_offer_visible(false);
            ui_now.set_page(1);
            ui_now.set_instance_section(3);
            ui_now.set_world_operation_busy(true);
            ui_now.set_world_operation_progress(2);
            ui_now.set_world_operation_stage(crate::locale::formatted("Получаем мир от {}", &[format!("{}", offer.sender_nickname)], &[]).into());
            drop(ui_now);

            let weak_thread = weak.clone();
            let offers_done = Arc::clone(&offers);
            let paths_done = receive_paths.clone();
            thread::spawn(move || {
                let weak_progress = weak_thread.clone();
                let result = crate::imlink::world_share::accept_offer(&instance.game_dir, &offer, move |stage, percent| {
                    let weak = weak_progress.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_world_operation_progress(percent.clamp(1, 100));
                            ui.set_world_operation_stage(stage.into());
                        }
                    });
                });
                let offer_id_done = offer.offer_id.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_world_operation_busy(false);
                        match result {
                            Ok(path) => {
                                crate::imlink::world_share::dismiss_offer(&offers_done, &offer_id_done);
                                populate_instance_detail(&ui, &paths_done, &ui.get_active_instance_id().to_string());
                                ui.set_status_text(locale::message!("Мир получен: {}", "World received: {}", path.file_name().and_then(|n| n.to_str()).unwrap_or("world")).into());
                                populate_incoming_world_offer(&ui, crate::imlink::world_share::peek_offer(&offers_done).as_ref());
                            }
                            Err(err) => {
                                ui.set_status_text(locale::message!("Передача мира не завершена: {err}", "World transfer incomplete: {err}"; err).into());
                                populate_incoming_world_offer(&ui, Some(&offer));
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let offers = Arc::clone(&imlink_world_offers);
        ui.on_decline_world_offer(move |offer_id| {
            let offer_id = offer_id.to_string();
            crate::imlink::world_share::dismiss_offer(&offers, &offer_id);
            if let Some(ui) = weak.upgrade() {
                populate_incoming_world_offer(&ui, crate::imlink::world_share::peek_offer(&offers).as_ref());
                ui.set_status_text(locale::text("Предложение мира отклонено. Файлы не передавались.", "World offer declined. No files were transferred.").into());
            }
        });
    }


    {
        let weak = ui.as_weak();
        let filter_paths = paths.clone();
        ui.on_filter_instances(move |query, loader| {
            if let Some(ui) = weak.upgrade() {
                populate_instances_filtered(&ui, &filter_paths, query.as_str(), loader.as_str());
                ui.set_status_text(locale::text("Фильтр библиотеки применён.", "Library filter applied.").into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        ui.on_filter_installed_mods(move |query| {
            if let Some(ui) = weak.upgrade() { populate_installed_mods_filtered(&ui, query.as_str()); }
        });
        let weak = ui.as_weak();
        let scan_paths = paths.clone();
        let scan_config = Arc::clone(&config);
        ui.on_scan_installed_mods(move |instance_id| {
            let id = instance_id.to_string();
            if id.is_empty() { return }
            if let Some(ui) = weak.upgrade() {
                if ui.get_installed_scan_busy() { return }
                ui.set_installed_scan_busy(true);
                ui.set_installed_scan_status(crate::locale::tr("Считаем хеши JAR и сверяем версии…").into());
            }
            let weak = weak.clone();
            let paths = scan_paths.clone();
            let settings = scan_config.lock().expect("config lock").content.clone();
            thread::spawn(move || {
                let result = load_instances(&paths).map_err(|e| e.to_string())
                    .and_then(|items| items.into_iter().find(|item| item.id.to_string() == id)
                        .ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string()))
                    .and_then(|instance| crate::content::recognition::scan(
                        &instance.game_dir, &ModrinthProvider::new(settings)));
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_installed_scan_busy(false);
                        let message = match result {
                            Ok(report) => crate::locale::formatted("Modrinth: {} из {} · не найдены: {}", &[format!("{}", report.recognized), format!("{}", report.total), format!("{}", report.unknown)], &[]),
                            Err(error) => crate::locale::formatted("Проверка не выполнена: {error}", &[], &[("error", format!("{}", error))]),
                        };
                        if ui.get_active_instance_id().as_str() == id {
                            populate_instance_detail(&ui, &paths, &id);
                            ui.set_installed_scan_status(message.clone().into());
                        }
                        ui.set_status_text(message.into());
                    }
                });
            });
        });
    }


    {
        let weak = ui.as_weak();
        let selector_paths = paths.clone();
        ui.on_select_instance_by_name(move |name| {
            let name = name.to_string();
            if let Some(ui) = weak.upgrade() {
                if let Some(instance) = load_instances(&selector_paths).unwrap_or_default().into_iter().find(|i| i.name == name) {
                    let id = instance.id.to_string();
                    ui.set_active_instance_id(id.clone().into());
                    ui.set_active_instance_name(instance.name.clone().into());
                    ui.invoke_open_instance(id.into());
                    ui.set_status_text(locale::message!("Активная сборка: {}", "Active instance: {}", instance.name).into());
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let create_paths = paths.clone();
        ui.on_create_instance(move |name, minecraft, loader, loader_version| {
            let name = name.to_string().trim().to_string();
            let minecraft = minecraft.to_string().trim().to_string();
            let loader_text = loader.to_string().trim().to_string();
            let requested_loader_version = loader_version.to_string().trim().to_string();
            if name.is_empty() || minecraft.is_empty() {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Укажи название и версию Minecraft.", "Enter a name and a Minecraft version.").into()); }
                return;
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(locale::message!("Проверяем Minecraft {minecraft} и доступность загрузчика…", "Checking Minecraft {minecraft} and loader availability…"; minecraft).into());
            }
            let weak = weak.clone();
            let paths = create_paths.clone();
            thread::spawn(move || {
                let result = create_native_instance(&paths, &name, &minecraft, &loader_text, &requested_loader_version);
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        match result {
                            Ok(instance) => {
                                let id = instance.id.to_string();
                                populate_instances(&ui, &paths_done);
                                populate_instance_detail(&ui, &paths_done, &id);
                                ui.set_active_instance_id(id.into());
                                ui.set_active_instance_name(instance.name.into());
                                ui.set_page(1);
                                ui.set_instance_section(0);
                                ui.set_content_kind("mod".into());
                                ui.set_status_text(locale::text("Сборка создана. Можно ставить контент или сразу запускать.", "Instance created. Add content or play now.").into());
                            }
                            Err(err) => ui.set_status_text(locale::message!("Не удалось создать сборку: {err}", "Could not create instance: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let catalog_paths = paths.clone();
        ui.on_search_catalog(move |query, minecraft, loader, project_type, category, sort, environment| {
            let active_instance_id = weak.upgrade().map(|ui| ui.get_active_instance_id().to_string()).unwrap_or_default();
            fetch_catalog_async(
                weak.clone(), Arc::clone(&config), catalog_paths.clone(),
                query.to_string(), minecraft.to_string(), loader.to_string(), project_type.to_string(),
                category.to_string(), sort.to_string(), environment.to_string(), 0, false, active_instance_id,
            );
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let catalog_paths = paths.clone();
        ui.on_load_more_catalog(move |query, minecraft, loader, project_type, category, sort, environment, offset| {
            let active_instance_id = weak.upgrade().map(|ui| ui.get_active_instance_id().to_string()).unwrap_or_default();
            fetch_catalog_async(
                weak.clone(), Arc::clone(&config), catalog_paths.clone(),
                query.to_string(), minecraft.to_string(), loader.to_string(), project_type.to_string(),
                category.to_string(), sort.to_string(), environment.to_string(), offset.max(0) as u32, true, active_instance_id,
            );
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let modpack_paths = paths.clone();
        ui.on_install_modpack(move |project_id| {
            let project_id = project_id.to_string();
            let weak = weak.clone();
            let config = Arc::clone(&config);
            let paths = modpack_paths.clone();
            let (filter_mc,filter_loader)=weak.upgrade().map(|ui|(ui.get_modpack_minecraft().to_string(),ui.get_modpack_loader().to_string())).unwrap_or_default();
            if let Some(ui) = weak.upgrade() {
                if ui.get_project_install_busy() || !ui.get_content_operation_project().is_empty(){return;}
                ui.set_content_operation_project(project_id.clone().into());
                ui.set_content_operation_progress(0);
                ui.set_content_operation_stage(crate::locale::tr("Подготовка modpack").into());
                ui.set_status_text(locale::text("Скачиваем manifest модпака…", "Downloading the modpack manifest…").into());
            }
            thread::spawn(move || {
                let _download=crate::downloads::Scope::new(crate::locale::tr("Установка онлайн-сборки"));
                let content = config.lock().expect("config lock").content.clone();
                let provider = ModrinthProvider::new(content);
                let weak_progress = weak.clone();
                let mut progress = move |message: String, percent: i32| {
                    let weak = weak_progress.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_content_operation_progress(percent.clamp(0, 100));
                            ui.set_content_operation_stage(if message.len() > 32 { crate::locale::tr("Установка файлов").into() } else { message.clone().into() });
                            ui.set_status_text(message.into());
                        }
                    });
                };
                let result = (|| {
                    let context=crate::content::details::VersionContext::new("modpack",None,false,&filter_mc,&filter_loader)?;
                    let version=provider.project_versions(&project_id,&context.minecraft,context.loader.as_deref())?.into_iter().find(|v|context.compatible("modpack",v,None)).ok_or(crate::locale::tr("Нет выпуска под выбранные фильтры каталога"))?;
                    crate::content::mrpack::install_modrinth_pack_version(&paths,&provider,&project_id,&version,&mut progress)
                })();
                let paths_done = paths.clone();
                let weak_done = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_done.upgrade() {
                        match result {
                            Ok(report) => {
                                let id = report.instance.id.to_string();
                                populate_instances(&ui, &paths_done);
                                ui.set_active_instance_id(id.clone().into());
                                ui.set_page(1);
                                ui.set_instance_loading(true);
                                ui.invoke_open_instance(id.into());
                                ui.set_instance_section(0);
                                ui.set_content_kind("mod".into());
                                ui.set_catalog_items(ModelRc::from(Rc::new(VecModel::from(Vec::<CatalogCard>::new()))));
                                ui.set_content_operation_project("".into());
                                ui.set_content_operation_progress(0);
                                ui.set_content_operation_stage("".into());
                                ui.set_status_text(locale::message!(
                                    "Модпак установлен: {} файлов, server-only пропущено: {}.", "Modpack installed: {} files, {} server-only files skipped.",
                                    report.downloaded_files, report.skipped_server_only
                                ).into());
                            }
                            Err(err) => {
                                ui.set_content_operation_project("".into());
                                ui.set_content_operation_progress(0);
                                ui.set_content_operation_stage("".into());
                                ui.set_status_text(locale::message!("Не удалось установить модпак: {err}", "Could not install modpack: {err}"; err).into());
                            },
                        }
                    }
                });
            });
        });
    }


    {
        let weak = ui.as_weak();
        let candidates_state = Arc::clone(&import_candidates);
        let selection_state = Arc::clone(&import_selection);
        ui.on_toggle_import_item(move |key| {
            let key = key.to_string();
            let mut selection = selection_state.lock().expect("import selection");
            if !selection.insert(key.clone()) {
                selection.remove(&key);
            }
            let candidates = candidates_state.lock().expect("import candidates").clone();
            if let Some(ui) = weak.upgrade() {
                populate_import_items(&ui, &candidates, &selection);
                ui.set_status_text(locale::message!("Выбрано сборок: {}", "Selected instances: {}", selection.len()).into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let candidates_state = Arc::clone(&import_candidates);
        let selection_state = Arc::clone(&import_selection);
        ui.on_apply_import_override(move |key, name, minecraft, loader, loader_version| {
            let key = key.to_string();
            let name = name.to_string();
            let minecraft = minecraft.to_string();
            let loader = loader.to_string();
            let loader_version = loader_version.to_string();
            let candidates = {
                let mut candidates = candidates_state.lock().expect("import candidates");
                if let Some(instance) = candidates.iter_mut().find(|instance| instance.id.to_string() == key) {
                    if !name.trim().is_empty() { instance.name = name.trim().to_string(); }
                    if !minecraft.trim().is_empty() { instance.minecraft_version = minecraft.trim().to_string(); }
                    instance.loader = LoaderKind::from_text(&loader);
                    instance.loader_version = if loader_version.trim().is_empty() || loader_version.eq_ignore_ascii_case("auto") {
                        None
                    } else {
                        Some(loader_version.trim().to_string())
                    };
                }
                candidates.clone()
            };
            if let Some(ui) = weak.upgrade() {
                let selection = selection_state.lock().expect("import selection");
                populate_import_items(&ui, &candidates, &selection);
                ui.set_status_text(locale::text("Параметры импорта сохранены. Эти значения имеют приоритет над автоопределением.", "Import settings saved. Your choices override automatic detection.").into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let import_paths = paths.clone();
        let candidates_state = Arc::clone(&import_candidates);
        let selection_state = Arc::clone(&import_selection);
        let mutation_running=game_running.clone();
        ui.on_import_selected(move |launcher_name, root_path| {
            let Some(operation)=crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Дождись завершения операции и закрой Minecraft перед импортом.", "Wait for the current operation to finish and close Minecraft before importing.").into());}return;
            };
            let launcher_name = launcher_name.to_string();
            let root_path = root_path.to_string();
            let selected = selection_state.lock().expect("import selection").clone();
            let sources: Vec<Instance> = candidates_state.lock().expect("import candidates").iter()
                .filter(|instance| selected.contains(&instance.id.to_string()))
                .cloned()
                .collect();
            if sources.is_empty() {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Отметь хотя бы одну сборку для импорта.", "Select at least one instance to import.").into()); }
                return;
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_import_busy(true);
                ui.set_status_text(locale::message!("Импортируем выбранные сборки из {launcher_name}…", "Importing selected instances from {launcher_name}…"; launcher_name).into());
            }
            let weak = weak.clone();
            let paths = import_paths.clone();
            thread::spawn(move || {
                let source_root = PathBuf::from(&root_path);
                let _ = write_import_report(&paths, &launcher_name, &source_root, &sources);
                let candidate_kind = crate::import::discovery::detect_source(&source_root).map(|item|item.kind);
                let imported_profiles = candidate_kind.as_ref()
                    .map(|kind| extract_safe_profile_names(kind, &source_root))
                    .map(|names| merge_offline_profile_names(&paths, names).unwrap_or(0))
                    .unwrap_or(0);

                let total = sources.len();
                let mut imported_instances = Vec::new();
                let mut failures = Vec::new();
                for source in sources {
                    let name = source.name.clone();
                    match import_instance(&paths, &source, ImportMode::Copy) {
                        Ok(instance) => imported_instances.push(instance),
                        Err(err) => failures.push(format!("{name}: {err}")),
                    }
                    let weak_progress = weak.clone();
                    let done = imported_instances.len() + failures.len();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_progress.upgrade() {
                            ui.set_status_text(locale::message!("Импорт: {name} ({done}/{total})", "Importing {name} ({done}/{total})"; name, done, total).into());
                        }
                    });
                }

                drop(operation);
                let imported = imported_instances.len();
                let failed = failures.len();
                let first_imported = imported_instances.first().cloned();
                let failure_summary = failures.first().cloned();
                let weak_done = weak.clone();
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_done.upgrade() {
                        ui.set_import_busy(false);
                        // Reset library filters so a freshly imported build cannot be
                        // hidden by a search/loader filter left from earlier.
                        ui.set_library_query("".into());
                        ui.set_library_loader_filter("all".into());
                        populate_instances(&ui, &paths_done);
                        if let Some(instance) = first_imported.as_ref() {
                            ui.set_active_instance_id(instance.id.to_string().into());
                            ui.set_active_instance_name(instance.name.clone().into());
                            populate_instance_detail(&ui, &paths_done, &instance.id.to_string());
                        }
                        let status = if let Some(reason) = failure_summary {
                            crate::locale::formatted("Импорт завершён: {imported} сборок, {imported_profiles} локальных профилей, ошибок: {failed}. Первая ошибка: {reason}", &[], &[("imported", format!("{}", imported)), ("imported_profiles", format!("{}", imported_profiles)), ("failed", format!("{}", failed)), ("reason", format!("{}", reason))])
                        } else {
                            crate::locale::formatted("Импорт завершён: {imported} сборок, {imported_profiles} локальных профилей, ошибок: {failed}.", &[], &[("imported", format!("{}", imported)), ("imported_profiles", format!("{}", imported_profiles)), ("failed", format!("{}", failed))])
                        };
                        ui.set_status_text(status.into());
                        ui.set_import_items(ModelRc::from(Rc::new(VecModel::from(Vec::<ImportInstanceCard>::new()))));
                        ui.set_import_source_name("".into());
                        ui.set_import_source_path("".into());
                        ui.set_page(0);
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let install_paths = paths.clone();
        let asset_config=config.clone();
        ui.on_install_catalog_project(move |project_id, instance_id, project_type, title| {
            let paths = install_paths.clone();
            let project_id = project_id.to_string();
            let instance_id = instance_id.to_string();
            let project_type = project_type.to_string();
            let title = title.to_string();
            if matches!(project_type.as_str(),"resourcepack"|"shader") {
                let Some(ui)=weak.upgrade()else{return};
                if ui.get_project_install_busy()||!ui.get_content_operation_project().is_empty(){return}
                ui.set_content_operation_project(project_id.clone().into());ui.set_content_operation_progress(0);ui.set_content_operation_stage(crate::locale::tr("Подбираем версию").into());
                let weak=weak.clone();let content=asset_config.lock().unwrap().content.clone();
                thread::spawn(move||{
                    let _download=crate::downloads::Scope::new(crate::locale::tr("Подбор ресурспака или шейдера"));
                    let result=(||->Result<String,String>{
                        crate::downloads::check()?;let instance=crate::import::metadata::resolve_instance(&paths,&instance_id)?;
                        if !crate::import::metadata::is_game_version(&instance.minecraft_version){return Err(crate::locale::tr("Уточни Minecraft в параметрах сборки").into());}
                        let provider=ModrinthProvider::new(content);
                        let selected=provider.newest_compatible_version_for(&project_id,&instance.minecraft_version,None)?.ok_or(crate::locale::tr("Нет совместимой версии"))?;
                        crate::downloads::check()?;Ok(selected.id)
                    })();
                    let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_content_operation_project("".into());ui.set_content_operation_stage("".into());match result{
                        Ok(version)=>ui.invoke_install_project_version(instance_id.into(),project_id.into(),version.into(),project_type.into()),
                        Err(e)=>ui.set_status_text(e.into())
                    }});
                });
                return;
            }

            let Some(ui) = weak.upgrade() else { return };
            if content_queue_busy(&ui) { return; }
            ui.set_content_operation_project(project_id.clone().into());
            ui.set_content_operation_progress(0);
            let weak = weak.clone();
            thread::spawn(move || {
                let result = (|| -> Result<usize, String> {
                    if project_type != "mod" {
                        return Err(crate::locale::tr("Этот тип проекта нельзя добавить в очередь. Modpack устанавливается сразу отдельной сборкой.").into());
                    }
                    let instance = crate::import::metadata::resolve_instance(&paths, &instance_id)?;
                    let loader = instance.loader.modrinth_slug()
                        .ok_or(crate::locale::tr("Для модов нужен Fabric/Quilt/Forge/NeoForge loader"))?;
                    if ContentRegistry::load(&instance.game_dir).contains(&project_id, &project_type) {
                        return Err(crate::locale::tr("Этот объект уже установлен в сборку").into());
                    }
                    if let Some(id) = crate::content::curseforge::project_id(&project_id) {
                        crate::content::curseforge::Provider::required()?.check_installable(id, &instance.minecraft_version, loader)?;
                    }
                    PendingContentQueue::edit(&instance.game_dir, |queue| {
                        queue.enqueue(&project_id, &project_type, &title)
                    })
                })();
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak.upgrade() {
                    ui.set_content_operation_project("".into());
                    match result {
                        Ok(queued) => {
                            if ui.get_active_instance_id().as_str() == instance_id {
                                update_queued_content_row(&ui, &project_id, &project_type, Some(&title));
                            }
                            ui.set_status_text(locale::message!(
                                "{title} добавлен в очередь. Сейчас ничего не скачивается — {} объект(ов) установятся перед следующим запуском Minecraft.", "{title} queued. {} item(s) will be installed before the next Minecraft launch.", queued; title
                            ).into());
                        }
                        Err(err) => ui.set_status_text(locale::message!("Не удалось добавить в очередь: {err}", "Could not queue item: {err}"; err).into()),
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        ui.on_cancel_queued_content(move |id, kind, project| {
            let Some(ui) = weak.upgrade() else { return };
            if content_queue_busy(&ui) { return; }
            ui.set_content_operation_project(project.clone());
            ui.set_content_operation_progress(0);
            let weak = weak.clone();
            let paths = paths.clone();
            thread::spawn(move || {
                let result = crate::import::metadata::resolve_instance(&paths, id.as_str())
                    .and_then(|instance| PendingContentQueue::edit(&instance.game_dir, |queue| {
                        queue.remove(project.as_str(), kind.as_str())
                    }));
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak.upgrade() {
                    ui.set_content_operation_project("".into());
                    match result {
                        Ok(remaining) => {
                            if ui.get_active_instance_id() == id {
                                update_queued_content_row(&ui, project.as_str(), kind.as_str(), None);
                            }
                            ui.set_status_text(locale::message!("Убрано из очереди. Осталось: {remaining}.", "Removed from queue. {remaining} remaining."; remaining).into());
                        }
                        Err(err) => ui.set_status_text(locale::message!("Не удалось изменить очередь: {err}", "Could not update queue: {err}"; err).into()),
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let remove_paths = paths.clone();
        let mutation_running = Arc::clone(&game_running);
        ui.on_remove_catalog_project(move |project_id, instance_id, project_type, title| {
            let Some(operation)=crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Дождись завершения другой операции или закрой Minecraft перед изменением файлов сборки.", "Wait for the current operation to finish or close Minecraft before changing instance files.").into());}
                return;
            };
            let weak = weak.clone();
            let paths = remove_paths.clone();
            let project_id = project_id.to_string();
            let instance_id = instance_id.to_string();
            let project_type = project_type.to_string();
            let title = title.to_string();
            if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("Удаляем {title}…", "Removing {title}…"; title).into()); }
            thread::spawn(move || {
                let _operation=operation;
                let instances = load_instances(&paths).unwrap_or_default();
                let Some(mut instance) = instances.into_iter().find(|i| i.id.to_string() == instance_id) else { return; };
                let mut registry = ContentRegistry::load(&instance.game_dir);
                let mut result = registry.remove_project(&project_id, &project_type, &instance.game_dir);
                if result.as_ref().is_ok_and(|count| *count == 0) && project_type == "mod" {
                    let matching = instance.mods.iter().filter(|m| m.display_name.eq_ignore_ascii_case(&title)).collect::<Vec<_>>();
                    if matching.len() == 1 {
                        let path = instance.game_dir.join("mods").join(&matching[0].file_name);
                        result = fs::remove_file(&path).map(|_| 1).map_err(|e| e.to_string());
                    }
                }
                if result.is_ok() {
                    let _ = registry.save(&instance.game_dir);
                    instance.mods = crate::content::scanner::scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
                    let _ = save_instance(&paths, &instance);
                }
                let weak_done = weak.clone();
                let paths_done = paths.clone();
                let id_done = instance.id.to_string();
                let project_done = project_id.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_done.upgrade() {
                        match result {
                            Ok(count) if count > 0 => {
                                populate_instances(&ui, &paths_done);
                                populate_instance_detail(&ui, &paths_done, &id_done);
                                mark_catalog_project_state(&ui, &project_done, false, false);
                                ui.set_status_text(locale::message!("{title} удалён. Удалено файлов: {count}.", "Removed {title} and {count} file(s)."; title, count).into());
                            }
                            Ok(_) => ui.set_status_text(locale::text("Не удалось безопасно определить файл этого импортированного объекта. Удаление отменено.", "The imported file could not be identified. Removal cancelled.").into()),
                            Err(err) => ui.set_status_text(locale::message!("Удаление не удалось: {err}", "Removal failed: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let instance_paths = paths.clone();
        let mutation_running = Arc::clone(&game_running);
        ui.on_update_single_mod(move |instance_id, file_name| {
            let Some(operation)=crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Дождись завершения другой операции или закрой Minecraft перед изменением файлов сборки.", "Wait for the current operation to finish or close Minecraft before changing instance files.").into());}
                return;
            };
            let weak = weak.clone();
            let config = Arc::clone(&config);
            let paths = instance_paths.clone();
            let instance_id = instance_id.to_string();
            let file_name = file_name.to_string();
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(locale::message!("Проверяем обновление только для {file_name}…", "Checking for updates to {file_name}…"; file_name).into());
            }
            thread::spawn(move || {
                let _operation=operation;
                let instances = load_instances(&paths).unwrap_or_default();
                let Some(mut instance) = instances.into_iter().find(|i| i.id.to_string() == instance_id) else { return; };
                if let Some(item) = ContentRegistry::load(&instance.game_dir).curseforge_mod(&file_name) {
                    let project = item.project_id.clone();
                    drop(_operation);
                    let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak.upgrade() {
                        ui.invoke_open_project_details(instance_id.into(), project.into(), "mod".into(), false);
                    });
                    return;
                }
                let content = config.lock().expect("config lock").content.clone();
                let provider = ModrinthProvider::new(content);
                let result = update_single_mod(&instance, &file_name, &provider);
                if let Ok(report) = &result {
                    if let Some(main_file_name) = report.main_file_name.as_deref() {
                        let mut registry = ContentRegistry::load(&instance.game_dir);
                        registry.record(
                            &report.project_id,
                            "mod",
                            &report.mod_name,
                            vec![instance.game_dir.join("mods").join(main_file_name)],
                            &instance.game_dir,
                        );
                        let _ = registry.save(&instance.game_dir);
                    }
                    instance.mods = crate::content::scanner::scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
                    let _ = save_instance(&paths, &instance);
                }
                let weak_done = weak.clone();
                let paths_done = paths.clone();
                let id_done = instance.id.to_string();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_done.upgrade() {
                        match result {
                            Ok(report) if report.updated => {
                                populate_instances(&ui, &paths_done);
                                populate_instance_detail(&ui, &paths_done, &id_done);
                                ui.set_status_text(locale::message!(
                                    "{}: {} → {}. Установлено файлов: {}. Старый JAR сохранён в backup.", "{}: {} → {}. Installed {} files and backed up the previous JAR.",
                                    report.mod_name, report.previous_version, report.new_version, report.installed_files
                                ).into());
                            }
                            Ok(report) => ui.set_status_text(locale::message!("{} уже на последней совместимой версии {}.", "{} is already on the latest compatible version ({}).", report.mod_name, report.new_version).into()),
                            Err(err) => ui.set_status_text(locale::message!("Обновление отменено: {err}", "Update cancelled: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let remove_paths = paths.clone();
        let mutation_running = Arc::clone(&game_running);
        ui.on_remove_installed_content(move |instance_id, kind, name| {
            let Some(operation)=crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Дождись завершения другой операции или закрой Minecraft перед изменением файлов сборки.", "Wait for the current operation to finish or close Minecraft before changing instance files.").into());}
                return;
            };
            let instance_id = instance_id.to_string();
            let kind = kind.to_string();
            let name = name.to_string();
            let weak_thread = weak.clone();
            let paths = remove_paths.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(locale::message!("Удаляем {name}…", "Removing {name}…"; name).into());
            }
            thread::spawn(move || {
                let _operation=operation;
                let result = (|| -> Result<String, String> {
                    let relative_name = Path::new(&name);
                    if name.trim().is_empty() || relative_name.is_absolute()
                        || relative_name.components().any(|part| !matches!(part, std::path::Component::Normal(_)))
                    {
                        return Err(crate::locale::tr("Небезопасное имя файла").into());
                    }
                    let mut instance = load_instances(&paths).map_err(|e| e.to_string())?.into_iter()
                        .find(|item| item.id.to_string() == instance_id)
                        .ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string())?;
                    let folder = match kind.as_str() {
                        "mod" => "mods",
                        "resourcepack" => "resourcepacks",
                        "shader" => "shaderpacks",
                        _ => return Err(crate::locale::tr("Неизвестный тип содержимого").into()),
                    };
                    let target = instance.game_dir.join(folder).join(&name);
                    if target.is_file() {
                        fs::remove_file(&target).map_err(|e| e.to_string())?;
                    } else if target.is_dir() && kind != "mod" {
                        fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
                    } else {
                        return Err(crate::locale::tr("Файл уже отсутствует").into());
                    }
                    let relative = format!("{folder}/{}", name.replace('\\', "/"));
                    let mut registry = ContentRegistry::load(&instance.game_dir);
                    registry.items.retain(|item| !item.files.iter().any(|file| file.eq_ignore_ascii_case(&relative)));
                    let _ = registry.save(&instance.game_dir);
                    if kind == "mod" {
                        instance.mods = crate::content::scanner::scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
                        let _ = save_instance(&paths, &instance);
                    }
                    Ok(instance.id.to_string())
                })();
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        match result {
                            Ok(id) => {
                                populate_instances(&ui, &paths_done);
                                populate_instance_detail(&ui, &paths_done, &id);
                                ui.set_status_text(locale::message!("Удалено: {name}", "Removed {name}"; name).into());
                            }
                            Err(err) => ui.set_status_text(locale::message!("Удаление не выполнено: {err}", "Could not remove item: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let update_paths = paths.clone();
        let update_config = Arc::clone(&config);
        ui.on_prepare_update_page(move |instance_id| {
            let id = instance_id.to_string();
            let instance = load_instances(&update_paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == id);
            let Some(instance) = instance else { return; };
            if let Some(ui) = weak.upgrade() {
                let rollback = latest_rollback_description(&instance);
                ui.set_rollback_available(rollback.is_some());
                ui.set_rollback_detail(rollback.unwrap_or_else(|| crate::locale::tr("Откат появится после первого массового обновления и хранится 7 дней.").into()).into());
                ui.set_migration_ready(false);
                ui.set_migration_analysis(crate::locale::tr("Выбери новую версию Minecraft и нажми «Проверить совместимость». Старая сборка останется нетронутой.").into());
                ui.set_loader_current_version(format!("{} {}", instance.loader.label(), instance.loader_version.as_deref().unwrap_or("автоматически")).into());
                ui.set_loader_target_version("".into());
                ui.set_loader_version_items(ModelRc::default());
                ui.set_loader_versions_loading(true);
                ui.set_loader_update_status(crate::locale::tr("Получаем доступные версии…").into());
            }
            let loader_weak = weak.clone();
            let loader_id = instance.id.to_string();
            let loader_kind = instance.loader.clone();
            let loader_minecraft = instance.minecraft_version.clone();
            let loader_current = instance.loader_version.clone();
            thread::spawn(move || {
                let result = fetch_loader_versions(&loader_kind, &loader_minecraft);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = loader_weak.upgrade() {
                        if ui.get_active_instance_id().as_str() != loader_id { return }
                        ui.set_loader_versions_loading(false);
                        match result {
                            Ok(items) => {
                                let selected = items.first().filter(|v| Some(v.as_str()) != loader_current.as_deref()).cloned().unwrap_or_default();
                                ui.set_loader_version_items(ModelRc::from(Rc::new(VecModel::from(items.into_iter().map(Into::into).collect::<Vec<slint::SharedString>>()))));
                                ui.set_loader_target_version(selected.into());
                                ui.set_loader_update_status(if ui.get_loader_target_version().is_empty() { crate::locale::tr("Установлена последняя доступная версия. Другую можно выбрать вручную.") } else { crate::locale::tr("Выбери версию и нажми «Применить».") }.into());
                            }
                            Err(error) => ui.set_loader_update_status(crate::locale::formatted("Список недоступен: {error}", &[], &[("error", format!("{}", error))]).into()),
                        }
                    }
                });
            });
            let weak_thread = weak.clone();
            let paths = update_paths.clone();
            let cfg = update_config.lock().expect("config lock").versions.clone();
            let loader = instance.loader.modrinth_slug().unwrap_or("vanilla").to_string();
            let current = instance.minecraft_version.clone();
            thread::spawn(move || {
                let result = fetch_minecraft_versions(
                    cfg.show_releases, cfg.show_snapshots, cfg.show_old_beta, cfg.show_old_alpha,
                    &loader, &paths.cache.join("versions"),
                );
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        match result {
                            Ok(items) => {
                                // Mojang/loader metadata is ordered newest first. If the
                                // current version is present, only offer genuinely newer
                                // compatible targets; if it is absent (for example a custom
                                // imported build), fall back to every compatible version
                                // except the current one.
                                let targets = if let Some(current_pos) = items.iter().position(|v| v == &current) {
                                    items.into_iter().take(current_pos).collect::<Vec<_>>()
                                } else {
                                    items.into_iter().filter(|v| v != &current).collect::<Vec<_>>()
                                };
                                let first = targets.first().cloned().unwrap_or_default();
                                ui.set_migration_version_items(ModelRc::from(Rc::new(VecModel::from(targets.into_iter().map(Into::into).collect::<Vec<slint::SharedString>>()))));
                                if ui.get_migration_target_version().is_empty() || ui.get_migration_target_version().to_string() == current {
                                    ui.set_migration_target_version(first.into());
                                }
                            }
                            Err(err) => ui.set_migration_analysis(crate::locale::formatted("Не удалось получить список версий: {err}", &[], &[("err", format!("{}", err))]).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let update_paths = paths.clone();
        let mutation_running = Arc::clone(&game_running);
        ui.on_update_loader_version(move |instance_id, target| {
            let id = instance_id.to_string();
            let target = target.trim().to_string();
            if id.is_empty() || target.is_empty() { return }
            let Some(operation) = crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui) = weak.upgrade() { ui.set_loader_update_status(crate::locale::tr("Сначала закрой игру и дождись завершения другой операции.").into()); }
                return;
            };
            if let Some(ui) = weak.upgrade() {
                ui.set_loader_update_busy(true);
                ui.set_loader_update_status(crate::locale::tr("Проверяем версию загрузчика…").into());
            }
            let weak = weak.clone();
            let paths = update_paths.clone();
            thread::spawn(move || {
                let _operation = operation;
                let result = (|| -> Result<String, String> {
                    let mut instance = load_instances(&paths).map_err(|e| e.to_string())?
                        .into_iter().find(|item| item.id.to_string() == id)
                        .ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string())?;
                    let available = fetch_loader_versions(&instance.loader, &instance.minecraft_version)?;
                    if !available.iter().any(|value| value == &target) {
                        return Err(crate::locale::formatted("Версия {target} не найдена для Minecraft {}", &[format!("{}", instance.minecraft_version)], &[("target", format!("{}", target))]));
                    }
                    if instance.loader_version.as_deref() == Some(target.as_str()) {
                        return Ok(crate::locale::formatted("{} {target} уже выбрана", &[format!("{}", instance.loader.label())], &[("target", format!("{}", target))]));
                    }
                    instance.loader_version = Some(target.clone());
                    save_instance(&paths, &instance).map_err(|e| e.to_string())?;
                    Ok(crate::locale::formatted("{} {target} выбрана. Ядро загрузится при следующем запуске игры.", &[format!("{}", instance.loader.label())], &[("target", format!("{}", target))]))
                })();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_loader_update_busy(false);
                        let message = match result { Ok(message) => message, Err(error) => crate::locale::formatted("Обновление отменено: {error}", &[], &[("error", format!("{}", error))]) };
                        if ui.get_active_instance_id().as_str() == id {
                            if let Some(instance) = load_instances(&paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == id) {
                                ui.set_loader_current_version(format!("{} {}", instance.loader.label(), instance.loader_version.as_deref().unwrap_or("автоматически")).into());
                            }
                            ui.set_loader_update_status(message.clone().into());
                            populate_instance_detail(&ui, &paths, &id);
                        }
                        ui.set_status_text(message.into());
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let update_paths = paths.clone();
        let update_config = Arc::clone(&config);
        let mutation_running = Arc::clone(&game_running);
        ui.on_update_all_mods(move |instance_id| {
            let Some(operation)=crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Дождись завершения другой операции или закрой Minecraft перед изменением файлов сборки.", "Wait for the current operation to finish or close Minecraft before changing instance files.").into());}
                return;
            };
            let id = instance_id.to_string();
            let weak_thread = weak.clone();
            let paths = update_paths.clone();
            let content = update_config.lock().expect("config lock").content.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_update_busy(true);
                ui.set_update_progress(0);
                ui.set_update_stage(crate::locale::tr("Подготавливаем безопасный backup…").into());
                ui.set_migration_ready(false);
            }
            thread::spawn(move || {
                let _operation=operation;
                let Some(mut instance) = load_instances(&paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == id) else {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_thread.upgrade() {
                            ui.set_update_busy(false);
                            ui.set_update_summary(locale::text("Сборка больше не найдена.", "This instance is no longer available.").into());
                        }
                    });
                    return;
                };
                let provider = ModrinthProvider::new(content);
                let weak_progress = weak_thread.clone();
                let result = update_all_mods(&instance, &provider, move |percent, stage| {
                    let weak = weak_progress.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_update_progress(percent);
                            ui.set_update_stage(stage.into());
                        }
                    });
                });
                if result.is_ok() {
                    instance.mods = crate::content::scanner::scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
                    let _ = save_instance(&paths, &instance);
                }
                let id_done = instance.id.to_string();
                let paths_done = paths.clone();
                let rollback = latest_rollback_description(&instance);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_update_busy(false);
                        ui.set_update_progress(100);
                        ui.set_rollback_available(rollback.is_some());
                        ui.set_rollback_detail(rollback.unwrap_or_else(|| crate::locale::tr("Откат недоступен").into()).into());
                        match result {
                            Ok(report) => {
                                populate_instances(&ui, &paths_done);
                                populate_instance_detail(&ui, &paths_done, &id_done);
                                let mut summary = crate::locale::formatted("Проверено: {} · обновлено: {} · уже актуальны: {}", &[format!("{}", report.scanned), format!("{}", report.updated), format!("{}", report.unchanged)], &[]);
                                if !report.unresolved.is_empty() { summary.push_str(&crate::locale::formatted(" · не распознано/несовместимо: {}", &[format!("{}", report.unresolved.len())], &[])); }
                                if !report.failed.is_empty() { summary.push_str(&crate::locale::formatted(" · ошибок загрузки: {}", &[format!("{}", report.failed.len())], &[])); }
                                ui.set_update_summary(summary.clone().into());
                                ui.set_status_text(summary.into());
                            }
                            Err(err) => {
                                ui.set_update_summary(locale::message!("Обновление не применено: {err}", "Could not apply update: {err}"; err).into());
                                ui.set_status_text(locale::message!("Обновление не применено: {err}", "Could not apply update: {err}"; err).into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let rollback_paths = paths.clone();
        let mutation_running = Arc::clone(&game_running);
        ui.on_rollback_mod_update(move |instance_id| {
            let Some(operation)=crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Дождись завершения другой операции или закрой Minecraft перед изменением файлов сборки.", "Wait for the current operation to finish or close Minecraft before changing instance files.").into());}
                return;
            };
            let id = instance_id.to_string();
            let weak_thread = weak.clone();
            let paths = rollback_paths.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_update_busy(true);
                ui.set_update_progress(25);
                ui.set_update_stage(crate::locale::tr("Восстанавливаем предыдущий набор модов…").into());
            }
            thread::spawn(move || {
                let _operation=operation;
                let Some(mut instance) = load_instances(&paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == id) else {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_thread.upgrade() {
                            ui.set_update_busy(false);
                            ui.set_status_text(locale::text("Сборка больше не найдена.", "This instance is no longer available.").into());
                        }
                    });
                    return;
                };
                let result = rollback_latest_update(&instance);
                if result.is_ok() {
                    instance.mods = crate::content::scanner::scan_mod_directory(&instance.game_dir.join("mods")).unwrap_or_default();
                    let _ = save_instance(&paths, &instance);
                }
                let id_done = instance.id.to_string();
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_update_busy(false);
                        ui.set_update_progress(100);
                        match result {
                            Ok(_) => {
                                populate_instances(&ui, &paths_done);
                                populate_instance_detail(&ui, &paths_done, &id_done);
                                ui.set_rollback_available(false);
                                ui.set_rollback_detail(crate::locale::tr("Откат применён. Этот snapshot больше не используется.").into());
                                ui.set_update_summary(crate::locale::tr("Предыдущий набор модов восстановлен.").into());
                                ui.set_status_text(locale::text("Обновление модов успешно отменено.", "Mod update rolled back.").into());
                            }
                            Err(err) => ui.set_status_text(locale::message!("Откат не выполнен: {err}", "Could not roll back: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let migration_paths = paths.clone();
        let migration_config = Arc::clone(&config);
        ui.on_analyze_migration(move |instance_id, target| {
            let id = instance_id.to_string();
            let target = target.to_string();
            let weak_thread = weak.clone();
            let paths = migration_paths.clone();
            let content = migration_config.lock().expect("config lock").content.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_update_busy(true);
                ui.set_update_progress(0);
                ui.set_update_stage(crate::locale::formatted("Проверяем перенос на Minecraft {target}…", &[], &[("target", format!("{}", target))]).into());
                ui.set_migration_ready(false);
            }
            thread::spawn(move || {
                let instance = load_instances(&paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == id);
                let result = instance.ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string()).and_then(|instance| {
                    let provider = ModrinthProvider::new(content);
                    let weak_progress = weak_thread.clone();
                    analyze_migration(&instance, &target, &provider, move |percent, stage| {
                        let weak = weak_progress.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() { ui.set_update_progress(percent); ui.set_update_stage(stage.into()); }
                        });
                    })
                });
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_update_busy(false);
                        match result {
                            Ok(analysis) => {
                                let text = format_migration_analysis(&analysis, &target);
                                ui.set_migration_analysis(text.into());
                                ui.set_migration_ready(true);
                                ui.set_status_text(locale::message!("Проверка завершена: {} переносимо, {} не переносимо.", "Check complete: {} compatible, {} incompatible.", analysis.transferable(), analysis.blocked()).into());
                            }
                            Err(err) => {
                                ui.set_migration_analysis(crate::locale::formatted("Проверка не удалась: {err}", &[], &[("err", format!("{}", err))]).into());
                                ui.set_migration_ready(false);
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let migration_paths = paths.clone();
        let migration_config = Arc::clone(&config);
        let mutation_running = Arc::clone(&game_running);
        ui.on_execute_migration(move |instance_id, target| {
            let Some(operation)=crate::core::operation::MutationGuard::acquire(&mutation_running) else {
                if let Some(ui)=weak.upgrade(){ui.set_status_text(locale::text("Дождись завершения другой операции или закрой Minecraft перед изменением файлов сборки.", "Wait for the current operation to finish or close Minecraft before changing instance files.").into());}
                return;
            };
            let id = instance_id.to_string();
            let target = target.to_string();
            let weak_thread = weak.clone();
            let paths = migration_paths.clone();
            let content = migration_config.lock().expect("config lock").content.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_update_busy(true);
                ui.set_update_progress(0);
                ui.set_update_stage(crate::locale::formatted("Создаём новую сборку для Minecraft {target}…", &[], &[("target", format!("{}", target))]).into());
            }
            thread::spawn(move || {
                let _operation=operation;
                let source = load_instances(&paths).unwrap_or_default().into_iter().find(|item| item.id.to_string() == id);
                let result = source.ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string()).and_then(|source| {
                    let provider = ModrinthProvider::new(content);
                    let weak_progress = weak_thread.clone();
                    migrate_instance(&paths, &source, &target, &provider, move |percent, stage| {
                        let weak = weak_progress.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() { ui.set_update_progress(percent); ui.set_update_stage(stage.into()); }
                        });
                    })
                });
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_update_busy(false);
                        match result {
                            Ok(report) => {
                                populate_instances(&ui, &paths_done);
                                ui.set_active_instance_id(report.instance.id.to_string().into());
                                ui.set_active_instance_name(report.instance.name.clone().into());
                                populate_instance_detail(&ui, &paths_done, &report.instance.id.to_string());
                                ui.set_instance_section(6);
                                ui.set_migration_ready(false);
                                ui.set_migration_analysis(crate::locale::formatted("Новая сборка «{}» создана. Установлено проектов: {}. Не перенесено: {}. Старая сборка сохранена без изменений.", &[format!("{}", report.instance.name), format!("{}", report.installed_projects), format!("{}", report.skipped_projects)], &[]).into());
                                ui.set_status_text(locale::message!("Перенос завершён: {}", "Migration complete: {}", report.instance.name).into());
                            }
                            Err(err) => {
                                ui.set_migration_analysis(locale::message!("Перенос не выполнен: {err}", "Migration failed: {err}"; err).into());
                                ui.set_status_text(locale::message!("Перенос не выполнен: {err}", "Migration failed: {err}"; err).into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let requests=crate::instance_view::Requests::default();
        let weak=ui.as_weak();let cancel=requests.clone();
        ui.on_cancel_instance_open(move || {
            cancel.next();
            if let Some(ui)=weak.upgrade(){ui.set_instance_loading(false);ui.set_instance_open_error("".into());ui.set_page(0);}
        });
        let weak=ui.as_weak();let detail_paths=paths.clone();
        let detail_config=Arc::clone(&config);
        ui.on_open_instance(move |raw_id| {
            let id=raw_id.to_string();let ticket=requests.next();
            if let Some(ui)=weak.upgrade() {
                ui.set_instance_loading(true);ui.set_instance_open_error("".into());
                ui.set_instance_loading_stage(crate::locale::tr("Читаем параметры сборки…").into());
                ui.set_active_instance_id(id.clone().into());
                focus_panorama(&ui, &id);
                if let Some(card)=ui.get_library_all_items().iter().find(|c|c.id.as_str()==id) {
                    ui.set_instance_loading_title(card.title.clone());ui.set_active_instance_name(card.title);
                    ui.set_active_instance_meta(card.meta);
                    ui.set_active_instance_cover(card.cover);
                }
                ui.set_installed_mods(ModelRc::default());ui.set_installed_mods_all(ModelRc::default());
                ui.set_installed_mod_query("".into());
                ui.set_installed_scan_status(crate::locale::tr("Сверить JAR с Modrinth по хешу").into());
                ui.set_resourcepacks(ModelRc::default());
                ui.set_shaderpacks(ModelRc::default());ui.set_worlds(ModelRc::default());
            }
            let weak=weak.clone();let paths=detail_paths.clone();let requests=requests.clone();
            let content=detail_config.lock().expect("config lock").content.clone();
            thread::spawn(move || {
                let stage_weak=weak.clone();let stage_requests=requests.clone();
                let result=crate::instance_view::prepare(&paths,&id,move |stage| {
                    if !stage_requests.current(ticket){return false;}
                    let weak=stage_weak.clone();let requests=stage_requests.clone();let stage=stage.to_string();
                    let _=slint::invoke_from_event_loop(move ||{if requests.current(ticket){if let Some(ui)=weak.upgrade(){ui.set_instance_loading_stage(stage.into());}}});
                    true
                });
                let instance=result.as_ref().ok().map(|d|d.instance.clone());
                let done_weak=weak.clone();let done_paths=paths.clone();let done_requests=requests.clone();let done_id=id.clone();
                let _=slint::invoke_from_event_loop(move || {
                    if !done_requests.current(ticket){return;}
                    if let Some(ui)=done_weak.upgrade() {
                        if ui.get_active_instance_id().as_str()!=done_id{return;}
                        match result {
                            Ok(detail)=>{
                                apply_instance_detail(&ui,&done_paths,detail);
                                ui.set_status_text(locale::message!("Открыта сборка: {}", "Opened instance: {}",ui.get_active_instance_name()).into());
                                if ui.get_page()==1 && ui.get_instance_section()<=2 {
                                    ui.set_catalog_loading(true);
                                    ui.invoke_search_catalog(ui.get_search_query(),ui.get_search_minecraft(),ui.get_search_loader(),ui.get_content_kind(),ui.get_mod_category(),ui.get_mod_sort(),ui.get_mod_environment());
                                }
                            },
                            Err(error)=>{ui.set_instance_open_error(error.clone().into());ui.set_status_text(locale::message!("Не удалось открыть сборку: {error}", "Could not open instance: {error}"; error).into());}
                        }
                        ui.set_instance_loading(false);
                    }
                });
                if !requests.current(ticket){return;}
                let Some(instance)=instance else{return};
                let updated=hydrate_external_pack_icons(&paths,content,&id).unwrap_or(0);
                if updated==0 || !requests.current(ticket){return;}
                let resources=crate::instance_view::files(&instance.game_dir,&instance.game_dir.join("resourcepacks"),crate::locale::tr("Ресурспак"),&paths.cache,"resourcepack");
                let shaders=crate::instance_view::files(&instance.game_dir,&instance.game_dir.join("shaderpacks"),crate::locale::tr("Шейдер"),&paths.cache,"shader");
                let _=slint::invoke_from_event_loop(move || {
                    if !requests.current(ticket){return;}
                    if let Some(ui)=weak.upgrade(){
                        if ui.get_active_instance_id().as_str()!=id{return;}
                        let mut rows=crate::instance_view::file_cards(resources);rows.extend(ui.get_resourcepacks().iter().filter(|r|r.pending));ui.set_resourcepacks(ModelRc::from(Rc::new(VecModel::from(rows))));
                        let mut rows=crate::instance_view::file_cards(shaders);rows.extend(ui.get_shaderpacks().iter().filter(|r|r.pending));ui.set_shaderpacks(ModelRc::from(Rc::new(VecModel::from(rows))));
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let save_paths = paths.clone();
        let save_config = Arc::clone(&config);
        let save_presence = Arc::clone(&imlink_presence);
        ui.on_save_instance_settings(move |instance_id, min_memory, max_memory, width, height, fullscreen, java_mode, java_path, gc_preset, profile_name, allow_unsafe_memory| {
            let id = instance_id.to_string();
            let mut instances = load_instances(&save_paths).unwrap_or_default();
            let Some(mut instance) = instances.drain(..).find(|i| i.id.to_string() == id) else { return; };
            let profile_name = profile_name.to_string().trim().to_string();
            if !profile_name.is_empty() && !is_valid_minecraft_username(&profile_name) {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(locale::text("Ник должен содержать 3–16 символов: латинские буквы, цифры или _.", "Use 3–16 letters (A–Z), digits, or underscores.").into());
                }
                return;
            }
            let physical_memory = system_memory_mb().clamp(2048, u32::MAX as u64) as u32;
            let safe_memory_ceiling = ((physical_memory as u64 * 80) / 100).max(2048) as u32;
            let effective_ceiling = if allow_unsafe_memory { physical_memory } else { safe_memory_ceiling };
            let max_memory = (max_memory.max(1024) as u32).min(effective_ceiling);
            let min_memory = min_memory.max(512).min(max_memory as i32) as u32;
            instance.launch.min_memory_mb = min_memory;
            instance.launch.max_memory_mb = max_memory;
            instance.launch.allow_unsafe_memory = allow_unsafe_memory;
            instance.launch.resolution_width = width.max(640) as u32;
            instance.launch.resolution_height = height.max(360) as u32;
            instance.launch.fullscreen = fullscreen;
            instance.launch.java_mode = java_mode.to_string();
            instance.launch.java_path = nonempty_path(java_path.as_str());
            instance.launch.gc_preset = gc_preset.to_string();
            instance.launch.profile_name = profile_name;
            instance.memory_mb = max_memory;
            instance.java_path = instance.launch.java_path.clone();
            let save_result = save_instance(&save_paths, &instance);
            if !instance.launch.profile_name.is_empty() {
                let nickname = instance.launch.profile_name.clone();
                let model = crate::cosmetics::ensure_primary_profile(&save_paths, &nickname)
                    .map(|p| p.cosmetics.model)
                    .unwrap_or_else(|_| "wide".into());
                let _ = update_primary_profile_identity(&save_paths, &nickname, &model);
                if let Ok(mut guard) = save_config.lock() {
                    guard.imlink.network_name = nickname.clone();
                    guard.imlink.discovery_port = 48888;
                    let _ = guard.save(&save_paths);
                }
                if let Ok(mut presence) = save_presence.lock() { presence.nickname = nickname; }
            }
            if let Some(ui) = weak.upgrade() {
                match save_result {
                    Ok(_) => {
                        populate_instances(&ui, &save_paths);
                        populate_instance_detail(&ui, &save_paths, &id);
                        ui.set_status_text(locale::text("Параметры запуска этой сборки сохранены.", "Launch settings saved for this instance.").into());
                    }
                    Err(err) => ui.set_status_text(locale::message!("Не удалось сохранить параметры: {err}", "Could not save settings: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let launch_paths = paths.clone();
        let config = Arc::clone(&config);
        let game_running = Arc::clone(&game_running);
        let imlink_presence = Arc::clone(&imlink_presence);
        let pending_join_target = Arc::clone(&pending_join_target);
        let launch_share=Arc::clone(&imlink_share);
        let imlink_share_allowed = Arc::clone(&imlink_share_allowed);
        let tray_weak = tray.as_weak();
        ui.on_launch_instance(move |instance_id| {
            let quick_join_target = pending_join_target.lock().expect("pending join lock").take();
            if weak.upgrade().is_some_and(|ui| {
                ui.get_project_install_busy() || !ui.get_content_operation_project().is_empty()
            }) {
                return;
            }
            let id = instance_id.to_string();
            let instances = load_instances(&launch_paths).unwrap_or_default();
            let Some(mut instance) = instances.into_iter().find(|i| i.id.to_string() == id) else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сборка не найдена.", "Instance not found.").into()); }
                return;
            };
            let profile = match select_or_create_profile(&launch_paths, &instance) {
                Ok(profile) => profile,
                Err(err) => {
                    if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("Не удалось подготовить локальный профиль: {err}", "Could not prepare local profile: {err}"; err).into()); }
                    return;
                }
            };
            if game_running.swap(true, Ordering::SeqCst) {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(locale::text("Minecraft уже запущен или сейчас подготавливается.", "Minecraft is running or preparing to launch.").into());
                }
                return;
            }
            let app_config = config.lock().expect("config lock").clone();
            if let Ok(mut presence) = imlink_presence.lock() {
                presence.nickname = app_config.imlink.network_name.clone();
                presence.minecraft_version = instance.minecraft_version.clone();
                presence.loader = instance.loader.label().to_string();
                presence.loader_version = instance.loader_version.clone().unwrap_or_default();
                presence.pack_id = if app_config.imlink.show_pack_name { instance.name.clone() } else { String::new() };
                presence.pack_hash = instance.id.to_string();
                presence.mod_count = instance.mods.len() as u32;
                presence.playing = app_config.imlink.show_playing;
                presence.joinable = false;
                presence.game_port = None;
                presence.server_address = None;
            }
            let content_settings = app_config.content.clone();
            let mut runtime_settings = app_config.runtime.clone();
            runtime_settings.minimize_on_launch &= TRAY_AVAILABLE.load(Ordering::SeqCst);
            if runtime_settings.minimize_on_launch {
                // A launch that goes to the tray must always return to the main
                // window once Minecraft exits.
                runtime_settings.restore_after_game = true;
            }
            if !runtime_settings.low_power_while_game_running {
                // Window/tray behavior is independent from the low-power mode.
                runtime_settings.lower_launcher_priority = false;
                runtime_settings.pause_background_scans = false;
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(locale::message!("Подготавливаем {}…", "Preparing {}…", instance.name).into());
                focus_panorama(&ui, &instance.id.to_string());
                ui.set_launch_busy(true);
                ui.set_launch_progress(3);
                ui.set_launch_stage(locale::text("Подготовка runtime", "Preparing the runtime").into());
                ui.set_launch_log_tail(crate::locale::formatted("Запуск: {}\nMinecraft {} • {}", &[format!("{}", instance.name), format!("{}", instance.minecraft_version), format!("{}", instance.loader.label())], &[]).into());
                ui.set_launch_details_open(false);
            }
            let weak_thread = weak.clone();
            let paths_thread = launch_paths.clone();
            let game_running = Arc::clone(&game_running);
            let presence_thread = Arc::clone(&imlink_presence);
            let advertise_session = app_config.imlink.enabled && app_config.imlink.show_joinable_session;
            let session_share=Arc::clone(&launch_share);
            let advertise_playing = app_config.imlink.show_playing;
            let imlink_share_allowed_thread = Arc::clone(&imlink_share_allowed);
            let tray_thread = tray_weak.clone();
            thread::spawn(move || {
                let weak_progress = weak_thread.clone();
                let mut last_percent = 3i32;
                let mut log_tail = String::new();
                let mut progress = move |message: String| {
                    last_percent = launch_progress_for_message(&message, last_percent);
                    append_launch_log(&mut log_tail, &message);
                    let weak = weak_progress.clone();
                    let stage = launch_stage_label(&message);
                    let percent = last_percent;
                    let log = log_tail.clone();
                    let status = message.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            ui.set_status_text(status.into());
                            ui.set_launch_progress(percent);
                            ui.set_launch_stage(stage.into());
                            ui.set_launch_log_tail(log.into());
                        }
                    });
                };
                if matches!(instance.source,InstanceSource::Imported{..}) {
                    let missing=!crate::import::metadata::is_game_version(&instance.minecraft_version)||instance.loader==LoaderKind::Unknown;
                    if crate::import::metadata::refine(&mut instance,missing) {
                        if missing {instance.launch.java_mode="auto".into();instance.launch.java_path=None;instance.java_path=None;}
                        if let Err(error)=save_instance(&paths_thread,&instance){
                            game_running.store(false,Ordering::SeqCst);let weak=weak_thread.clone();let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_launch_busy(false);ui.set_status_text(locale::message!("Не удалось сохранить исправленные параметры импорта: {error}", "Could not save corrected import settings: {error}"; error).into());});return;
                        }
                        progress(crate::locale::formatted("Импорт восстановлен: Minecraft {} · {} {}", &[format!("{}", instance.minecraft_version), format!("{}", instance.loader.label()), format!("{}", instance.loader_version.as_deref().unwrap_or("авто"))], &[]));
                    }
                }
                if matches!(instance.loader,LoaderKind::Forge|LoaderKind::NeoForge)&&instance.loader_version.is_none(){
                    match resolve_created_loader_version(&instance.loader,&instance.minecraft_version,"") {
                        Ok(version)=>{instance.loader_version=version;if let Err(error)=save_instance(&paths_thread,&instance){progress(crate::locale::formatted("Параметры загрузчика не сохранены: {error}", &[], &[("error", format!("{}", error))]));}},
                        Err(error)=>{game_running.store(false,Ordering::SeqCst);let weak=weak_thread.clone();let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_launch_busy(false);ui.set_status_text(locale::message!("Не удалось подобрать загрузчик импортированной сборки: {error}", "Could not determine the loader for the imported instance: {error}"; error).into());});return;}
                    }
                }
                let pending_before = PendingContentQueue::load(&instance.game_dir).items.len();
                if pending_before > 0 {
                    progress(crate::locale::formatted("Очередь контента • {pending_before} объект(ов) перед запуском", &[], &[("pending_before", format!("{}", pending_before))]));
                    let provider = ModrinthProvider::new(content_settings.clone());
                    match apply_pending_content(&mut instance, &provider, &mut progress) {
                        Ok(report) => {
                            if let Err(err) = save_instance(&paths_thread, &instance) {
                                game_running.store(false, Ordering::SeqCst);
                                if let Ok(mut p) = presence_thread.lock() { p.playing = false; p.joinable = false; }
                                let weak = weak_thread.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = weak.upgrade() {
                                        let _ = ui.show();
                                        ui.set_launch_busy(false);
                                        ui.set_minecraft_running(false);
                                        ui.set_launch_stage(locale::text("Ошибка очереди контента", "Content queue error").into());
                                        ui.set_status_text(locale::message!("Контент скачан, но состояние сборки не сохранено: {err}", "Content downloaded, but instance state could not be saved: {err}"; err).into());
                                    }
                                });
                                return;
                            }
                            if let Ok(mut p) = presence_thread.lock() { p.mod_count = instance.mods.len() as u32; }
                            let weak_refresh = weak_thread.clone();
                            let paths_refresh = paths_thread.clone();
                            let id_refresh = instance.id.to_string();
                            let status = crate::locale::formatted("Очередь установлена: {} объектов, {} файлов. Продолжаем запуск…", &[format!("{}", report.installed_projects), format!("{}", report.installed_files)], &[]);
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = weak_refresh.upgrade() {
                                    populate_instances(&ui, &paths_refresh);
                                    populate_instance_detail(&ui, &paths_refresh, &id_refresh);
                                    ui.set_status_text(status.into());
                                }
                            });
                        }
                        Err(err) => {
                            game_running.store(false, Ordering::SeqCst);
                            if let Ok(mut p) = presence_thread.lock() { p.playing = false; p.joinable = false; }
                            let report = format!(
                                "ImLauncher pending content error
instance: {}
minecraft: {}
loader: {} {:?}
error: {}
",
                                instance.name, instance.minecraft_version, instance.loader.label(), instance.loader_version, err
                            );
                            let _ = fs::create_dir_all(&paths_thread.logs);
                            let _ = fs::write(paths_thread.logs.join("launch-error-last.txt"), report);
                            let weak = weak_thread.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = weak.upgrade() {
                                    let _ = ui.show();
                                    ui.set_launch_busy(false);
                                    ui.set_minecraft_running(false);
                                    ui.set_launch_stage(locale::text("Ошибка очереди контента", "Content queue error").into());
                                    ui.set_status_text(locale::message!("Запуск остановлен: {err}", "Launch stopped: {err}"; err).into());
                                    ui.set_diagnostic_title(locale::text("Не удалось установить контент из очереди", "Could not install queued content").into());
                                    ui.set_diagnostic_detail(err.clone().into());
                                    ui.set_diagnostic_action(crate::locale::tr("Проверь сеть или убери проблемный объект из очереди. Остальные элементы сохраняются и не теряются.").into());
                                    ui.set_diagnostic_source(paths_thread.logs.join("launch-error-last.txt").to_string_lossy().to_string().into());
                                }
                            });
                            return;
                        }
                    }
                }

                let mut launch_instance=instance.clone();
                launch_instance.launch=crate::performance::effective(&paths_thread,&instance);
                launch_instance.launch.use_launcher_settings=false;
                let mut plan = match crate::runtime::launcher::prepare_launch(
                    &paths_thread,
                    &launch_instance,
                    &profile,
                    &mut progress,
                ) {
                    Ok(plan) => plan,
                    Err(err) => {
                        game_running.store(false, Ordering::SeqCst);
                        if let Ok(mut p) = presence_thread.lock() { p.playing = false; p.joinable = false; }
                        if crate::downloads::is_cancelled_error(&err) {
                            let weak=weak_thread.clone();
                            let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){let _=ui.show();ui.set_launch_busy(false);ui.set_minecraft_running(false);ui.set_launch_stage(locale::text("Отменено", "Cancelled").into());ui.set_status_text(locale::text("Загрузка и подготовка запуска отменены. Готовые проверенные файлы остались в кэше.", "Launch preparation cancelled. Verified downloads remain in the cache.").into());});
                            return;
                        }
                        let report = format!(
                            "ImLauncher prepare error\ninstance: {}\nminecraft: {}\nloader: {} {:?}\nerror: {}\n",
                            instance.name, instance.minecraft_version, instance.loader.label(), instance.loader_version, err
                        );
                        let _ = fs::create_dir_all(&paths_thread.logs);
                        let _ = fs::write(paths_thread.logs.join("launch-error-last.txt"), report);
                        let weak = weak_thread.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                let _ = ui.show();
                                ui.set_launch_busy(false);
                                ui.set_minecraft_running(false);
                                ui.set_launch_stage(locale::text("Ошибка подготовки", "Preparation failed").into());
                                ui.set_status_text(locale::message!("Запуск не подготовлен: {err}", "Launch preparation failed: {err}"; err).into());
                                ui.set_diagnostic_title(locale::text("Не удалось подготовить запуск", "Could not prepare the launch").into());
                                ui.set_diagnostic_detail(err.clone().into());
                                ui.set_diagnostic_action(crate::locale::tr("Открой вкладку «Диагностика». Подробность сохранена в launch-error-last.txt.").into());
                                ui.set_diagnostic_source(paths_thread.logs.join("launch-error-last.txt").to_string_lossy().to_string().into());
                                ui.set_page(1);
                                ui.set_instance_section(5);
                            }
                        });
                        return;
                    }
                };

                if let Some(target) = quick_join_target.as_deref() {
                    if let Err(error) = crate::server::bookmarks::upsert(&instance.game_dir,crate::locale::tr("ImLauncher · сервер"),target) { progress(crate::locale::formatted("Не удалось сохранить адрес в servers.dat: {error}", &[], &[("error", format!("{}", error))])); }
                    if supports_quick_play(&instance.minecraft_version) {
                        plan.args.push("--quickPlayMultiplayer".into());
                        plan.args.push(target.to_string());
                        progress(crate::locale::formatted("Автоподключение: {target}", &[], &[("target", format!("{}", target))]));
                    } else {
                        progress(crate::locale::formatted("Сборка синхронизирована. Minecraft {} не поддерживает quickPlayMultiplayer; сервер: {target}", &[format!("{}", instance.minecraft_version)], &[("target", format!("{}", target))]));
                    }
                }

                let session_ready=if advertise_session {
                    progress(locale::text("Готовим сборку для подключения друзей…", "Preparing the instance for friends to join…").into());
                    match crate::imlink::sync::prepare_session_pack(&instance,&session_share,true){
                        Ok(ready)=>ready,
                        Err(error)=>{progress(crate::locale::formatted("Не удалось подготовить передачу сборки: {error}. Игра запустится, публикация этой сессии отключена.", &[], &[("error", format!("{}", error))]));false}
                    }
                }else{false};
                // Start log-based presence only when Java is actually about to start.
                // While the content queue/runtime is being prepared, an old latest.log
                // must not make ImLink advertise a stale playing/joinable state.
                let _bridge = crate::imlink::start_log_bridge(
                    instance.game_dir.clone(),
                    Arc::clone(&presence_thread),
                    Arc::clone(&game_running),
                    advertise_playing,
                    advertise_session && session_ready,
                    Arc::clone(&imlink_share_allowed_thread),
                );

                let mut launch_started = std::time::SystemTime::now();
                let process = crate::runtime::process::GameProcess::spawn(
                    &plan.java,
                    &plan.working_dir,
                    &plan.args,
                    &plan.log_file,
                    &runtime_settings,
                );
                let process = match process {
                    Ok(process) => process,
                    Err(err) => {
                        game_running.store(false, Ordering::SeqCst);
                        if let Ok(mut p) = presence_thread.lock() { p.playing = false; p.joinable = false; }
                        let weak = weak_thread.clone();
                        let tray = tray_thread.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                let _ = ui.show();
                                ui.set_launch_busy(false);
                                ui.set_minecraft_running(false);
                                ui.set_launch_stage(locale::text("Ошибка запуска Java", "Java launch failed").into());
                                ui.set_status_text(locale::message!("Не удалось запустить Java: {err}", "Could not start Java: {err}"; err).into());
                            }
                            if let Some(tray) = tray.upgrade() { tray.set_game_running(false); }
                        });
                        return;
                    }
                };

                // Remember only launches that reached a running Java process.
                let _ = fs::write(paths_thread.cache.join("last-played-id"), instance.id.to_string());
                let weak_started = weak_thread.clone();
                let tray_started = tray_thread.clone();
                let version_id = plan.version_id.clone();
                let hide_on_launch = runtime_settings.minimize_on_launch;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_started.upgrade() {
                        ui.set_launch_progress(100);
                        ui.set_launch_stage(locale::text("Minecraft запущен", "Minecraft is running").into());
                        ui.set_launch_busy(false);
                        ui.set_minecraft_running(true);
                        ui.set_launch_details_open(false);
                        ui.set_status_text(locale::message!("Minecraft запущен: {version_id}. ImLauncher продолжает работать в трее и поддерживает ImLink.", "Minecraft {version_id} is running. ImLauncher is available in the system tray."; version_id).into());
                        if hide_on_launch { let _ = ui.hide(); }
                    }
                    if let Some(tray) = tray_started.upgrade() { tray.set_game_running(true); }
                });

                let mut result = process.wait();
                let mut skin_recovery=None;
                if result.as_ref().map(|s|!s.success()).unwrap_or(true)||crate::diagnostics::has_fresh_crash(&instance,launch_started){
                    match crate::cosmetics::lan_runtime::recover_after_crash(&paths_thread,&instance,launch_started){
                        Ok(Some(notice))=>{
                            skin_recovery=Some(notice.clone());
                            let weak=weak_thread.clone();let _=slint::invoke_from_event_loop(move||{if let Some(ui)=weak.upgrade(){ui.set_launch_busy(true);ui.set_minecraft_running(false);ui.set_launch_stage(locale::text("Повторный запуск без модуля скинов…", "Retrying without the skin module…").into());ui.set_status_text(notice.into());}});
                            // Exactly one retry, with the same game settings and mod set.
                            // Only the confirmed faulty launcher-owned skin hook is parked.
                            launch_started=std::time::SystemTime::now();
                            match crate::runtime::process::GameProcess::spawn(&plan.java,&plan.working_dir,&plan.args,&plan.log_file,&runtime_settings){
                                Ok(retry)=>{
                                    let weak=weak_thread.clone();let _=slint::invoke_from_event_loop(move||{if let Some(ui)=weak.upgrade(){ui.set_launch_busy(false);ui.set_minecraft_running(true);ui.set_launch_stage(locale::text("Запуск без модуля скинов", "Launching without the skin module").into());}});
                                    result=retry.wait();
                                }
                                Err(err)=>result=Err(err),
                            }
                        }
                        Ok(None)=>{},
                        Err(err)=>skin_recovery=Some(crate::locale::formatted("Не удалось безопасно отключить модуль скинов: {err}", &[], &[("err", format!("{}", err))])),
                    }
                }
                game_running.store(false, Ordering::SeqCst);
                if let Ok(mut p) = presence_thread.lock() {
                    p.playing = false; p.joinable = false; p.game_port = None; p.server_address = None; p.world_name = None;
                }
                let crashed = result.as_ref().map(|s|!s.success()).unwrap_or(true)
                    || crate::diagnostics::has_fresh_crash(&instance,launch_started);
                let crash_report = if crashed {crate::diagnostics::diagnose_instance_since(&paths_thread,&instance,Some(launch_started)).ok()}else{None};
                let diagnostic_instance_id = instance.id.to_string();
                let weak_done = weak_thread.clone();
                let tray_done = tray_thread.clone();
                let restore = runtime_settings.restore_after_game || runtime_settings.minimize_on_launch;
                let log_file = plan.log_file.clone();
                let log_file_text = log_file.to_string_lossy().to_string();
                let log_preview = read_log_preview(&log_file).unwrap_or_else(|err| crate::locale::formatted("Не удалось прочитать игровой лог: {err}", &[], &[("err", format!("{}", err))]));
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(tray) = tray_done.upgrade() { tray.set_game_running(false); }
                    if let Some(ui) = weak_done.upgrade() {
                        ui.set_launch_busy(false);
                        ui.set_minecraft_running(false);
                        if restore { let _ = ui.show(); }
                        match result {
                            Ok(status) if status.success() && !crashed => ui.set_status_text(if skin_recovery.is_some(){crate::locale::tr("Minecraft закрыт. Служебный модуль скинов отключён для этой сборки после вылета; остальные моды сохранены.")}else{crate::locale::tr("Minecraft закрыт. ImLauncher развёрнут из трея и снова активен.")}.into()),
                            Ok(status) => {
                                let _ = ui.show();
                                ui.set_diagnostic_instance_id(diagnostic_instance_id.clone().into());
                                ui.set_crash_open(true);
                                ui.set_diagnostic_title(locale::text("Minecraft завершился с ошибкой", "Minecraft exited with an error").into());
                                ui.set_diagnostic_detail(crate::locale::formatted("Код завершения: {:?}. Можно запустить Crash Doctor.", &[format!("{:?}", status.code())], &[]).into());
                                ui.set_diagnostic_action(crate::locale::tr("Открой Crash Doctor: он проверит latest.log и crash-reports этой сборки.").into());
                                ui.set_diagnostic_source(log_file_text.clone().into());
                                ui.set_diagnostic_log_items(ModelRc::from(Rc::new(VecModel::from(vec![slint::SharedString::from(log_file_text.clone())]))));
                                ui.set_diagnostic_log_preview(log_preview.clone().into());
                                if let Some(report)=crash_report.as_ref() {
                                    crate::enhancements::set_diagnostic_suspects(&ui,report);
                                    ui.set_diagnostic_title(report.title.clone().into());
                                    ui.set_diagnostic_detail(crate::locale::formatted("Код завершения: {:?}\n\n{}", &[format!("{:?}", status.code()), format!("{}", report.detail)], &[]).into());
                                    ui.set_diagnostic_action(report.action.clone().into());
                                    if let Some(source)=report.source.as_ref(){ui.set_diagnostic_source(source.to_string_lossy().to_string().into());}
                                }
                                if let Some(notice)=skin_recovery.as_ref(){ui.set_diagnostic_action(format!("{notice}\n\n{}",ui.get_diagnostic_action()).into());}
                                ui.set_status_text(locale::text("Minecraft завершился нештатно. Диагностический лог сохранён и доступен для просмотра.", "Minecraft closed unexpectedly. The diagnostic log is ready to view.").into());
                            }
                            Err(err) => ui.set_status_text(locale::message!("Ошибка ожидания процесса Minecraft: {err}", "Error waiting for Minecraft to exit: {err}"; err).into()),
                        }
                    }
                });
                // A game session may have produced new screenshots. Refresh the unified
                // home gallery after the process is gone without blocking the UI thread.
                refresh_screenshot_gallery_async(weak_thread.clone(), paths_thread.clone());
            });
        });
    }

    // MultiServer callbacks: LAN-synchronized dedicated servers with a single active host.
    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let peers = imlink_peers.clone();
        let active_host = Arc::clone(&multiserver_active_host);
        let server_state = Arc::clone(&managed_server);
        let config = Arc::clone(&config);
        ui.on_refresh_multiservers(move || {
            let active = active_host.lock().expect("multiserver host lock").clone();
            let runtime = if active.is_some() {
                let guard = server_state.lock().expect("managed server lock");
                guard.as_ref().filter(|server| server.is_running()).map(|server| crate::imlink::multiserver::ActiveRuntimeSummary {
                    ready: server.is_ready(), players_online: server.player_names().len() as u32, uptime_seconds: server.uptime().as_secs(),
                }).unwrap_or_default()
            } else { crate::imlink::multiserver::ActiveRuntimeSummary::default() };
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            if let Some(ui) = weak.upgrade() {
                populate_multiservers(&ui, &paths, &peers, active.as_deref(), runtime, &nickname);
                ui.set_status_text(locale::text("MultiServer: состояние LAN обновлено.", "MultiServer LAN status updated.").into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let peers = imlink_peers.clone();
        let active_host = Arc::clone(&multiserver_active_host);
        let server_state = Arc::clone(&managed_server);
        let config = Arc::clone(&config);
        ui.on_select_multiserver(move |server_id, address| {
            let server_id = server_id.to_string();
            if let Some(ui) = weak.upgrade() { ui.set_multi_selected_address(address.to_string().into()); }
            let active = active_host.lock().expect("multiserver host lock").clone();
            let runtime = if active.as_deref() == Some(server_id.as_str()) {
                let guard = server_state.lock().expect("managed server lock");
                guard.as_ref().filter(|server| server.is_running()).map(|server| crate::imlink::multiserver::ActiveRuntimeSummary {
                    ready: server.is_ready(), players_online: server.player_names().len() as u32, uptime_seconds: server.uptime().as_secs(),
                }).unwrap_or_default()
            } else { crate::imlink::multiserver::ActiveRuntimeSummary::default() };
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            if let Some(ui) = weak.upgrade() { populate_multiserver_detail(&ui, &paths, &peers, &server_id, active.as_deref(), runtime, &nickname); }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let config = Arc::clone(&config);
        let peers = imlink_peers.clone();
        ui.on_create_multiserver(move |instance_id| {
            let instance_id = instance_id.to_string();
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            let weak_thread = weak.clone();
            let paths_thread = paths.clone();
            let peers_thread = peers.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_multi_busy(true); ui.set_multi_progress(5); ui.set_multi_stage(crate::locale::tr("Подготовка MultiServer").into());
                ui.set_status_text(locale::text("Создаём MultiServer и начальную ревизию…", "Creating the MultiServer and its first revision…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<crate::imlink::multiserver::MultiServerRecord, String> {
                    let instance = load_instances(&paths_thread).map_err(|e| e.to_string())?.into_iter()
                        .find(|instance| instance.id.to_string() == instance_id).ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string())?;
                    let weak_progress = weak_thread.clone();
                    let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_progress.upgrade() {
                        ui.set_multi_progress(30); ui.set_multi_stage(crate::locale::tr("Копирование server-compatible контента").into());
                    });
                    crate::imlink::multiserver::create_from_instance(&paths_thread, &instance, &nickname).map_err(|e| e.to_string())
                })();
                let paths_done = paths_thread.clone();
                let peers_done = peers_thread.clone();
                let nickname_done = nickname.clone();
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_multi_busy(false); ui.set_multi_progress(100); ui.set_multi_stage(crate::locale::tr("Готово").into());
                    match result {
                        Ok(record) => {
                            ui.set_multi_selected_id(record.id.clone().into());
                            populate_multiservers(&ui, &paths_done, &peers_done, None, crate::imlink::multiserver::ActiveRuntimeSummary::default(), &nickname_done);
                            ui.set_page(9);
                            ui.set_status_text(locale::message!("MultiServer «{}» создан. Ревизия #{} готова.", "MultiServer “{}” created. Revision #{} is ready.", record.name, record.revision).into());
                        }
                        Err(err) => ui.set_status_text(locale::message!("MultiServer не создан: {err}", "Could not create MultiServer: {err}"; err).into()),
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let peers = imlink_peers.clone();
        let server_state = Arc::clone(&managed_server);
        ui.on_sync_multiserver(move |server_id, address, instance_id| {
            let server_id = server_id.to_string();
            let address = address.to_string();
            let instance_id = instance_id.to_string();
            if server_state.lock().expect("managed server lock").as_ref().is_some_and(|server| server.is_running()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Останови локальный сервер перед синхронизацией MultiServer.", "Stop the local server before synchronizing.").into()); }
                return;
            }
            let Ok(ip) = address.parse::<std::net::IpAddr>() else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("MultiServer: адрес источника недоступен.", "The source address is unavailable.").into()); }
                return;
            };
            let Some(peer) = peers.snapshot().into_iter().find(|peer| peer.address.ip() == ip) else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("MultiServer: друг больше не отвечает в LAN.", "Your friend has stopped responding on the LAN.").into()); }
                return;
            };
            let Some(port) = peer.presence.multiserver_port else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("MultiServer: у друга недоступен канал синхронизации.", "Your friend's MultiServer sync service is unavailable.").into()); }
                return;
            };
            if peer.presence.multi_servers.iter().any(|advert| advert.id == server_id && advert.active) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Пока сервер запущен у друга, мир не синхронизируется. Можно подключиться к игре или дождаться остановки хоста.", "Your friend is hosting the world. Join the game or wait for the host to stop before syncing.").into()); }
                return;
            }
            let weak_thread = weak.clone();
            let paths_thread = paths.clone();
            let peers_thread = peers.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_multi_busy(true); ui.set_multi_progress(2); ui.set_multi_stage(locale::text("Получение manifest", "Getting the manifest").into());
                ui.set_status_text(locale::text("MultiServer: проверяем и получаем новую ревизию…", "Checking and downloading the new revision…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<crate::imlink::multiserver::MultiServerRecord, String> {
                    let instance = load_instances(&paths_thread).map_err(|e| e.to_string())?.into_iter()
                        .find(|instance| instance.id.to_string() == instance_id).ok_or_else(|| crate::locale::tr("Выбранная локальная сборка не найдена").to_string())?;
                    let weak_progress = weak_thread.clone();
                    crate::imlink::multiserver::synchronize_from_peer(&paths_thread, &instance, ip, port, &server_id, move |stage, percent| {
                        let weak = weak_progress.clone();
                        let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak.upgrade() {
                            ui.set_multi_progress(percent.clamp(0, 100)); ui.set_multi_stage(stage.clone().into()); ui.set_status_text(stage.into());
                        });
                    }).map_err(|e| e.to_string())
                })();
                let paths_done = paths_thread.clone();
                let peers_done = peers_thread.clone();
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_multi_busy(false);
                    match result {
                        Ok(record) => {
                            ui.set_multi_selected_id(record.id.clone().into());
                            populate_multiservers(&ui, &paths_done, &peers_done, None, crate::imlink::multiserver::ActiveRuntimeSummary::default(), "");
                            ui.set_status_text(locale::message!("MultiServer синхронизирован до ревизии #{}.", "MultiServer synchronized to revision #{}.", record.revision).into());
                        }
                        Err(err) => ui.set_status_text(locale::message!("Синхронизация MultiServer не удалась: {err}", "MultiServer synchronization failed: {err}"; err).into()),
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let peers = imlink_peers.clone();
        let server_state = Arc::clone(&managed_server);
        let active_host = Arc::clone(&multiserver_active_host);
        let claims = multiserver_claims.clone();
        let transition_busy = Arc::clone(&multiserver_publish_busy);
        let config = Arc::clone(&config);
        ui.on_start_multiserver(move |server_id| {
            let server_id = server_id.to_string();
            if server_state.lock().expect("managed server lock").as_ref().is_some_and(|server| server.is_running()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Уже запущен другой server Java-процесс. Останови его перед сменой хоста.", "Stop the other Java server before changing hosts.").into()); }
                return;
            }
            let record = match crate::imlink::multiserver::load_record(&paths, &server_id) {
                Ok(record) => record,
                Err(err) => { if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("MultiServer не найден: {err}", "MultiServer not found: {err}"; err).into()); } return; }
            };
            for peer in peers.snapshot() {
                for advert in &peer.presence.multi_servers {
                    if advert.id != server_id { continue; }
                    if advert.active {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("Сервер уже жив у {}. Подключись к нему вместо запуска второй копии.", "{} is hosting the server. Join the active game.", peer.presence.nickname).into()); }
                        return;
                    }
                    if advert.revision > record.revision {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("У {} есть более новая ревизия #{}. Сначала синхронизируй.", "{} has a newer revision (#{}). Synchronize first.", peer.presence.nickname, advert.revision).into()); }
                        return;
                    }
                    if advert.revision == record.revision && !advert.state_hash.is_empty() && advert.state_hash != record.state_hash {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Обнаружено расхождение одной ревизии на двух ПК. Автоматическое слияние запрещено — выбери, чью копию сохранить.", "The same revision differs on the two PCs. Choose which copy to keep.").into()); }
                        return;
                    }
                    if !record.server_mod_hash.is_empty() && !advert.server_mod_hash.is_empty() && advert.server_mod_hash != record.server_mod_hash {
                        if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("У {} отличается набор server-compatible модов. Сначала синхронизируй одинаковую сборку.", "{} has a different set of server-compatible mods. Synchronize the instance first.", peer.presence.nickname).into()); }
                        return;
                    }
                }
            }
            let server_dir = crate::imlink::multiserver::server_root(&paths, &server_id);
            if !crate::server::builder::eula_is_accepted(&server_dir) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сначала прими Minecraft EULA на этом компьютере.", "Accept the Minecraft EULA on this computer first.").into()); }
                return;
            }
            if transition_busy.swap(true, Ordering::SeqCst) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("MultiServer уже выполняет запуск, остановку или публикацию ревизии.", "The MultiServer is already starting, stopping, or publishing a revision.").into()); }
                return;
            }
            let weak_thread = weak.clone();
            let paths_thread = paths.clone();
            let peers_thread = peers.clone();
            let local_nickname = config.lock().expect("config lock").imlink.network_name.clone();
            let state = Arc::clone(&server_state);
            let active = Arc::clone(&active_host);
            let claims_thread = claims.clone();
            let transition = Arc::clone(&transition_busy);
            if let Some(ui) = weak.upgrade() {
                ui.set_multi_busy(true); ui.set_multi_progress(8); ui.set_multi_stage(crate::locale::tr("Host lock в локальной сети").into()); ui.set_multi_log_tail("".into());
                ui.set_multi_status_label(crate::locale::tr("ЗАПУСКАЕТСЯ").into()); ui.set_status_text(locale::text("MultiServer: согласуем единственного хоста с компьютерами в LAN…", "Agreeing on a single host with the other LAN clients…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<(), String> {
                    let instance = load_instances(&paths_thread).map_err(|e| e.to_string())?.into_iter()
                        .find(|instance| instance.id.to_string() == record.instance_id).ok_or_else(|| crate::locale::tr("Привязанная сборка удалена").to_string())?;
                    // JARs are never trusted from another peer. Rebuild server-compatible
                    // mods from this PC's installed instance and publish a new revision
                    // first if the bound assembly changed. The host-claim then negotiates
                    // using that new revision/state hash, so two different modsets cannot
                    // silently become parallel hosts.
                    let record = crate::imlink::multiserver::refresh_server_mods_from_instance(
                        &paths_thread, &server_id, &instance, &local_nickname,
                    ).map_err(|e| crate::locale::formatted("Не удалось подготовить server-compatible моды: {e}", &[], &[("e", format!("{}", e))]))?;

                    // Two-phase LAN host claim. If two friends press "Стать хостом"
                    // at nearly the same moment, deterministic reservations make one
                    // claim win instead of allowing two independent world histories.
                    let claimant = uuid::Uuid::new_v4().to_string();
                    if !claims_thread.reserve(&server_id, &claimant) {
                        return Err(crate::locale::tr("Не удалось получить локальный host lock. Повтори запуск через несколько секунд.").into());
                    }
                    let mut accepted: Vec<(std::net::IpAddr, u16)> = Vec::new();
                    for peer in peers_thread.snapshot() {
                        if !peer.presence.multi_servers.iter().any(|advert| advert.id == server_id) { continue; }
                        let Some(port) = peer.presence.multiserver_port else {
                            for (ip, accepted_port) in &accepted { let _ = crate::imlink::multiserver::release_host_on_peer(*ip, *accepted_port, &server_id, &claimant); }
                            claims_thread.release(&server_id, &claimant);
                            return Err(crate::locale::formatted("{} видит этот MultiServer, но не поддерживает безопасную выдачу host lock. Обнови ImLauncher у друга.", &[format!("{}", peer.presence.nickname)], &[]));
                        };
                        match crate::imlink::multiserver::claim_host_on_peer(peer.address.ip(), port, &server_id, record.revision, &record.state_hash, &claimant) {
                            Ok(()) => accepted.push((peer.address.ip(), port)),
                            Err(err) => {
                                for (ip, accepted_port) in &accepted { let _ = crate::imlink::multiserver::release_host_on_peer(*ip, *accepted_port, &server_id, &claimant); }
                                claims_thread.release(&server_id, &claimant);
                                return Err(crate::locale::formatted("Host lock отклонён компьютером {}: {err}", &[format!("{}", peer.presence.nickname)], &[("err", format!("{}", err))]));
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(150));
                    if !claims_thread.owns(&server_id, &claimant) {
                        for (ip, port) in &accepted { let _ = crate::imlink::multiserver::release_host_on_peer(*ip, *port, &server_id, &claimant); }
                        claims_thread.release(&server_id, &claimant);
                        return Err(crate::locale::tr("Другой компьютер одновременно запросил host lock и выиграл выбор хоста. Повтори запуск после обновления статуса.").into());
                    }

                    // From this moment the active-host flag itself protects the server.
                    // Reservations can be released so a later restart is not delayed.
                    *active.lock().expect("multiserver host lock") = Some(server_id.clone());
                    claims_thread.release(&server_id, &claimant);
                    for (ip, port) in &accepted { let _ = crate::imlink::multiserver::release_host_on_peer(*ip, *port, &server_id, &claimant); }

                    let weak_prepare = weak_thread.clone();
                    let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_prepare.upgrade() {
                        ui.set_multi_progress(28); ui.set_multi_stage(crate::locale::tr("Подготовка server runtime").into());
                        ui.set_multi_local_host(true); ui.set_multi_online(true);
                    });
                    let settings = crate::server::builder::load_server_settings(&server_dir);
                    let spec = crate::server::installer::ensure_server_runtime(&paths_thread, &instance, &server_dir, settings.memory_mb.max(1024), &mut |_msg| {})?;
                    let managed = crate::server::manager::ManagedServer::start_spec(&spec).map_err(|e| e.to_string())?;
                    *state.lock().expect("managed server lock") = Some(managed);
                    let weak_wait = weak_thread.clone();
                    let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_wait.upgrade() {
                        ui.set_multi_progress(65); ui.set_multi_stage(crate::locale::tr("Ожидание Done").into()); ui.set_multi_local_host(true); ui.set_multi_online(true);
                    });
                    for _ in 0..240 {
                        let status = state.lock().expect("managed server lock").as_ref().map(|server| (server.is_running(), server.is_ready())).unwrap_or((false, false));
                        if status.1 { return Ok(()); }
                        if !status.0 { *active.lock().expect("multiserver host lock") = None; return Err(crate::locale::tr("Java-процесс завершился до готовности. Проверь live console.").into()); }
                        thread::sleep(Duration::from_millis(500));
                    }
                    Err(crate::locale::tr("Сервер не сообщил готовность за 120 секунд. Процесс оставлен запущенным для диагностики.").into())
                })();

                // If preparation failed before a Java server was actually started,
                // release the active-host flag. If Java is still alive after a Done
                // timeout, keep the lock to avoid a second host starting elsewhere.
                let server_running = state.lock().expect("managed server lock").as_ref().is_some_and(|server| server.is_running());
                if result.is_err() && !server_running {
                    *active.lock().expect("multiserver host lock") = None;
                }
                transition.store(false, Ordering::SeqCst);
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_multi_busy(false);
                    match result {
                        Ok(()) => { ui.set_multi_progress(100); ui.set_multi_stage("ONLINE".into()); ui.set_multi_online(true); ui.set_multi_local_host(true); ui.set_multi_ready(true); ui.set_multi_status_label(crate::locale::tr("ONLINE · ЭТОТ ПК").into()); ui.set_status_text(locale::text("MultiServer запущен. Этот ПК — единственный активный хост.", "MultiServer started. This PC is hosting.").into()); }
                        Err(err) if server_running => { ui.set_multi_online(true); ui.set_multi_local_host(true); ui.set_multi_ready(false); ui.set_multi_status_label(crate::locale::tr("ЗАПУЩЕН · ЖДЁМ ГОТОВНОСТИ").into()); ui.set_status_text(format!("MultiServer: {err}").into()); }
                        Err(err) => { ui.set_multi_online(false); ui.set_multi_local_host(false); ui.set_multi_ready(false); ui.set_multi_status_label(crate::locale::tr("ОШИБКА ЗАПУСКА").into()); ui.set_status_text(format!("MultiServer: {err}").into()); }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let server_state = Arc::clone(&managed_server);
        let active_host = Arc::clone(&multiserver_active_host);
        let publish_busy = Arc::clone(&multiserver_publish_busy);
        let config = Arc::clone(&config);
        ui.on_stop_multiserver(move || {
            let Some(server_id) = active_host.lock().expect("multiserver host lock").clone() else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Этот компьютер сейчас не является хостом MultiServer.", "This PC is not currently hosting the MultiServer.").into()); }
                return;
            };
            publish_busy.store(true, Ordering::SeqCst);
            if let Some(ui) = weak.upgrade() { ui.set_multi_busy(true); ui.set_multi_progress(20); ui.set_multi_stage(crate::locale::tr("Корректная остановка").into()); ui.set_multi_status_label(crate::locale::tr("ОСТАНОВКА · СОХРАНЯЕМ МИР").into()); ui.set_status_text(locale::text("Сохраняем мир и останавливаем Java…", "Saving the world and stopping Java…").into()); }
            let weak_thread = weak.clone();
            let paths_thread = paths.clone();
            let state = Arc::clone(&server_state);
            let active = Arc::clone(&active_host);
            let publishing = Arc::clone(&publish_busy);
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            thread::spawn(move || {
                let result = (|| -> Result<crate::imlink::multiserver::MultiServerRecord, String> {
                    if let Some(server) = state.lock().expect("managed server lock").as_ref() { server.graceful_stop(Duration::from_secs(25)).map_err(|e| e.to_string())?; }
                    let weak_stage = weak_thread.clone();
                    let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_stage.upgrade() { ui.set_multi_progress(65); ui.set_multi_stage(crate::locale::tr("Фиксируем новую ревизию").into()); });
                    let server_dir = crate::imlink::multiserver::server_root(&paths_thread, &server_id);
                    let _ = crate::server::backups::create_backup(&server_dir);
                    let _ = crate::server::backups::prune_backups(&server_dir, 3);
                    crate::imlink::multiserver::publish_revision(&paths_thread, &server_id, &nickname).map_err(|e| e.to_string())
                })();
                let still_running = state.lock().expect("managed server lock").as_ref().is_some_and(|server| server.is_running());
                if !still_running {
                    *state.lock().expect("managed server lock") = None;
                    *active.lock().expect("multiserver host lock") = None;
                }
                publishing.store(false, Ordering::SeqCst);
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_multi_busy(false);
                    if still_running {
                        ui.set_multi_online(true); ui.set_multi_local_host(true); ui.set_multi_ready(false);
                        ui.set_multi_status_label(crate::locale::tr("ONLINE · ОСТАНОВКА НЕ УДАЛАСЬ").into());
                        ui.set_status_text(match result { Ok(_) => crate::locale::tr("Java всё ещё работает после остановки; host lock сохранён для безопасности.").into(), Err(err) => crate::locale::formatted("Не удалось остановить MultiServer: {err}. Host lock сохранён, второй хост не запустится.", &[], &[("err", format!("{}", err))]).into() });
                    } else {
                        ui.set_multi_online(false); ui.set_multi_local_host(false); ui.set_multi_ready(false); ui.set_multi_uptime("00:00:00".into()); ui.set_multi_players_online(0);
                        match result {
                            Ok(record) => { ui.set_multi_local_revision(record.revision.min(i32::MAX as u64) as i32); ui.set_multi_remote_revision(record.revision.min(i32::MAX as u64) as i32); ui.set_multi_status_label(crate::locale::tr("OFFLINE · СВОБОДЕН").into()); ui.set_status_text(locale::message!("MultiServer остановлен. Опубликована стабильная ревизия #{}.", "MultiServer stopped. Revision #{} published.", record.revision).into()); }
                            Err(err) => { ui.set_multi_status_label(crate::locale::tr("OFFLINE · НУЖНА ПРОВЕРКА").into()); ui.set_status_text(locale::message!("Сервер остановлен, но ревизия не опубликована: {err}", "Server stopped, but the revision could not be published: {err}"; err).into()); }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let server_state = Arc::clone(&managed_server);
        let active_host = Arc::clone(&multiserver_active_host);
        let publish_busy = Arc::clone(&multiserver_publish_busy);
        let config = Arc::clone(&config);
        ui.on_restart_multiserver(move |server_id| {
            let id = server_id.to_string();
            if active_host.lock().expect("multiserver host lock").as_deref() != Some(id.as_str()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Перезапуск доступен только текущему хосту.", "Only the current host can restart the server.").into()); }
                return;
            }
            publish_busy.store(true, Ordering::SeqCst);
            let weak_thread = weak.clone();
            let paths_thread = paths.clone();
            let state = Arc::clone(&server_state);
            let active = Arc::clone(&active_host);
            let publishing = Arc::clone(&publish_busy);
            let nickname = config.lock().expect("config lock").imlink.network_name.clone();
            if let Some(ui) = weak.upgrade() { ui.set_multi_busy(true); ui.set_multi_progress(15); ui.set_multi_stage(crate::locale::tr("Перезапуск · сохранение мира").into()); }
            thread::spawn(move || {
                let result = (|| -> Result<(), String> {
                    if let Some(server) = state.lock().expect("managed server lock").as_ref() { server.graceful_stop(Duration::from_secs(25)).map_err(|e| e.to_string())?; }
                    let server_dir = crate::imlink::multiserver::server_root(&paths_thread, &id);
                    let _ = crate::server::backups::create_backup(&server_dir);
                    let _ = crate::server::backups::prune_backups(&server_dir, 3);
                    crate::imlink::multiserver::publish_revision(&paths_thread, &id, &nickname).map_err(|e| e.to_string())?;
                    Ok(())
                })();
                let still_running = state.lock().expect("managed server lock").as_ref().is_some_and(|server| server.is_running());
                if !still_running {
                    *state.lock().expect("managed server lock") = None;
                    *active.lock().expect("multiserver host lock") = None;
                }
                publishing.store(false, Ordering::SeqCst);
                let id_for_start = id.clone();
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_multi_busy(false);
                    if still_running {
                        ui.set_multi_status_label(crate::locale::tr("ONLINE · ПЕРЕЗАПУСК НЕ УДАЛСЯ").into());
                        ui.set_status_text(match result { Ok(()) => crate::locale::tr("Java всё ещё работает; перезапуск отменён, host lock сохранён.").into(), Err(err) => crate::locale::formatted("Не удалось остановить MultiServer для перезапуска: {err}", &[], &[("err", format!("{}", err))]).into() });
                    } else {
                        match result {
                            Ok(()) => { ui.set_status_text(locale::text("Мир сохранён. Запускаем MultiServer заново…", "World saved. Restarting MultiServer…").into()); ui.invoke_start_multiserver(id_for_start.into()); }
                            Err(err) => { ui.set_multi_online(false); ui.set_multi_local_host(false); ui.set_multi_status_label(crate::locale::tr("OFFLINE · НУЖНА ПРОВЕРКА").into()); ui.set_status_text(locale::message!("MultiServer остановлен, но перезапуск отменён: {err}", "MultiServer stopped, but restart was cancelled: {err}"; err).into()); }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let peers = imlink_peers.clone();
        let pending = Arc::clone(&pending_join_target);
        ui.on_join_multiserver(move |server_id| {
            let server_id = server_id.to_string();
            let Some((address, _, _, advert)) = best_remote_multiserver(&peers, &server_id) else {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Активный хост MultiServer не найден.", "No active MultiServer host found.").into()); }
                return;
            };
            if !advert.active || advert.game_port == 0 {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("MultiServer сейчас не запущен у друга.", "Your friend is not hosting the MultiServer.").into()); }
                return;
            }
            let record = match crate::imlink::multiserver::load_record(&paths, &server_id) {
                Ok(record) => record,
                Err(_) => { if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сначала создай локальную копию MultiServer, чтобы ImLauncher знал нужную сборку.", "Create a local MultiServer copy so ImLauncher can select the right instance.").into()); } return; }
            };
            let target = format!("{}:{}", address, advert.game_port);
            *pending.lock().expect("pending join lock") = Some(target);
            if let Some(ui) = weak.upgrade() {
                populate_instance_detail(&ui, &paths, &record.instance_id);
                ui.set_active_instance_id(record.instance_id.clone().into());
                ui.set_page(1); ui.set_instance_section(4);
                ui.set_status_text(locale::text("MultiServer найден. Запускаем Minecraft и подключаемся к текущему хосту…", "Host found. Launching Minecraft and connecting…").into());
                ui.invoke_launch_instance(record.instance_id.into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let active_host = Arc::clone(&multiserver_active_host);
        ui.on_save_multiserver_settings(move |server_id, memory, port, max_players| {
            let id = server_id.to_string();
            if active_host.lock().expect("multiserver host lock").as_deref() == Some(id.as_str()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Останови MultiServer перед изменением настроек.", "Stop the MultiServer before editing its settings.").into()); }
                return;
            }
            let dir = crate::imlink::multiserver::server_root(&paths, &id);
            let mut settings = crate::server::builder::load_server_settings(&dir);
            settings.memory_mb = memory.max(1024) as u32;
            settings.port = port.clamp(1, 65535) as u16;
            settings.max_players = max_players.clamp(1, 1000) as u32;
            let result = crate::server::builder::save_server_settings(&dir, &settings);
            if let Some(ui) = weak.upgrade() { ui.set_status_text(match result { Ok(()) => crate::locale::tr("Настройки MultiServer сохранены. Общие игровые настройки попадут в следующую ревизию.").into(), Err(err) => crate::locale::formatted("Настройки не сохранены: {err}", &[], &[("err", format!("{}", err))]).into() }); }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        ui.on_accept_multiserver_eula(move |server_id| {
            let dir = crate::imlink::multiserver::server_root(&paths, server_id.as_str());
            let result = crate::server::builder::accept_eula(&dir);
            if let Some(ui) = weak.upgrade() { match result { Ok(()) => { ui.set_multi_eula_accepted(true); ui.set_status_text(locale::text("Minecraft EULA принята на этом компьютере.", "Minecraft EULA accepted on this computer.").into()); }, Err(err) => ui.set_status_text(locale::message!("Не удалось сохранить EULA: {err}", "Could not save EULA acceptance: {err}"; err).into()) } }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let active_host = Arc::clone(&multiserver_active_host);
        ui.on_backup_multiserver(move |server_id| {
            let id = server_id.to_string();
            if active_host.lock().expect("multiserver host lock").as_deref() == Some(id.as_str()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Останови MultiServer перед ручным backup.", "Stop the MultiServer before making a manual backup.").into()); }
                return;
            }
            let server_dir = crate::imlink::multiserver::server_root(&paths, &id);
            let result = crate::server::backups::create_backup(&server_dir);
            if result.is_ok() { let _ = crate::server::backups::prune_backups(&server_dir, 3); }
            if let Some(ui) = weak.upgrade() { ui.set_status_text(match result { Ok(info) => crate::locale::formatted("Backup MultiServer создан: {} · храним 3 последних", &[format!("{}", info.path.display())], &[]).into(), Err(err) => locale::message!("Backup не создан: {err}", "Could not create backup: {err}"; err).into() }); }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let active_host = Arc::clone(&multiserver_active_host);
        let peers = imlink_peers.clone();
        ui.on_delete_multiserver(move |server_id| {
            let id = server_id.to_string();
            if active_host.lock().expect("multiserver host lock").as_deref() == Some(id.as_str()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Нельзя удалить MultiServer, пока этот ПК является хостом.", "Stop hosting before deleting the MultiServer.").into()); }
                return;
            }
            let result = crate::imlink::multiserver::delete(&paths, &id);
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(()) => { ui.set_multi_selected_id("".into()); populate_multiservers(&ui, &paths, &peers, None, crate::imlink::multiserver::ActiveRuntimeSummary::default(), ""); ui.set_page(8); ui.set_status_text(locale::text("Локальная копия MultiServer удалена. Копии друзей не затронуты.", "Local MultiServer copy removed. Friends keep their copies.").into()); }
                    Err(err) => ui.set_status_text(locale::message!("Не удалось удалить MultiServer: {err}", "Could not delete MultiServer: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let server_state = Arc::clone(&managed_server);
        let active_host = Arc::clone(&multiserver_active_host);
        ui.on_send_multiserver_command(move |command| {
            if active_host.lock().expect("multiserver host lock").is_none() {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Команды доступны только текущему локальному хосту MultiServer.", "Only the current local host can send server commands.").into()); }
                return;
            }
            let command = command.to_string();
            let result = server_state.lock().expect("managed server lock").as_ref().map(|server| server.command(&command));
            if let Some(ui) = weak.upgrade() { if let Some(Err(err)) = result { ui.set_status_text(locale::message!("Команда не отправлена: {err}", "Could not send command: {err}"; err).into()); } }
        });
    }

    {
        let weak = ui.as_weak();
        let server_paths = paths.clone();
        ui.on_build_server(move |instance_id| {
            let weak = weak.clone();
            let paths = server_paths.clone();
            let instance_id = instance_id.to_string();
            let (memory, port, max_players) = weak.upgrade().map(|ui| (
                ui.get_server_memory().max(1024) as u32,
                ui.get_server_port().clamp(1, 65535) as u16,
                ui.get_server_max_players().clamp(1, 1000) as u32,
            )).unwrap_or((4096, 25565, 20));
            if let Some(ui) = weak.upgrade() {
                ui.set_server_summary(crate::locale::tr("Анализируем моды, готовим Java и server runtime…").into());
                ui.set_server_log_tail("".into());
                ui.set_server_busy(true);
                ui.set_server_progress(5);
                ui.set_server_stage(crate::locale::tr("Проверка сборки").into());
                ui.set_status_text(locale::text("Server Manager: подготовка сервера…", "Preparing the server…").into());
            }
            thread::spawn(move || {
                let instances = load_instances(&paths).unwrap_or_default();
                let Some(instance) = instances.into_iter().find(|i| i.id.to_string() == instance_id) else { return; };
                let mut settings = crate::server::builder::ServerSettings::default();
                settings.name = format!("{} Server", instance.name);
                settings.memory_mb = memory;
                settings.port = port;
                settings.max_players = max_players;
                let weak_scaffold = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_scaffold.upgrade() {
                        ui.set_server_progress(16);
                        ui.set_server_stage(crate::locale::tr("Копирование server-compatible контента").into());
                    }
                });
                let scaffold = crate::server::builder::build_server_scaffold_with_settings(&paths, &instance, &settings);
                let result = scaffold.and_then(|report| {
                    let mut lines = Vec::new();
                    let weak_runtime = weak.clone();
                    let runtime = crate::server::installer::ensure_server_runtime(&paths, &instance, &report.server_dir, memory, &mut |msg| {
                        lines.push(msg.clone());
                        let (percent, stage) = server_install_progress(&msg);
                        let weak = weak_runtime.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_server_progress(percent);
                                ui.set_server_stage(stage.into());
                            }
                        });
                    })
                        .map_err(std::io::Error::other)?;
                    let runtime_desc = format!("{} {}", runtime.program.display(), runtime.args.join(" "));
                    Ok((report, lines, runtime_desc))
                });
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        match result {
                            Ok((report, lines, runtime_desc)) => {
                                ui.set_server_busy(false);
                                ui.set_server_progress(100);
                                ui.set_server_stage(crate::locale::tr("Сервер подготовлен").into());
                                ui.set_server_summary(crate::locale::formatted("Готово: {} модов перенесено, {} client-only пропущено. Runtime подготовлен.", &[format!("{}", report.copied_mods), format!("{}", report.skipped_client_mods)], &[]).into());
                                ui.set_server_path(report.server_dir.to_string_lossy().to_string().into());
                                ui.set_server_eula_accepted(crate::server::builder::eula_is_accepted(&report.server_dir));
                                ui.set_server_log_tail(format!("{}\n\nLaunch: {}", lines.join("\n"), runtime_desc).into());
                                ui.set_status_text(locale::text("Сервер готов. Для первого запуска нужно явно принять Minecraft EULA.", "Server ready. Accept the Minecraft EULA before starting it for the first time.").into());
                            }
                            Err(err) => {
                                ui.set_server_busy(false);
                                ui.set_server_summary(crate::locale::formatted("Не удалось подготовить сервер: {err}", &[], &[("err", format!("{}", err))]).into());
                                ui.set_status_text(locale::message!("Server Manager: ошибка: {err}", "Server Manager error: {err}"; err).into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let server_state = Arc::clone(&managed_server);
        ui.on_save_server_settings(move |instance_id, memory, port, max_players| {
            if server_state.lock().expect("managed server lock").as_ref().is_some_and(|s| s.is_running()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Останови сервер перед изменением порта, RAM или лимита игроков.", "Stop the server before changing its port, memory, or player limit.").into()); }
                return;
            }
            let server_dir = paths.servers.join(instance_id.to_string());
            if !server_dir.is_dir() {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сначала подготовь сервер.", "Prepare the server first.").into()); }
                return;
            }
            let mut settings = crate::server::builder::load_server_settings(&server_dir);
            settings.memory_mb = memory.max(1024) as u32;
            settings.port = port.clamp(1, 65535) as u16;
            settings.max_players = max_players.clamp(1, 1000) as u32;
            let result = crate::server::builder::save_server_settings(&server_dir, &settings);
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(()) => ui.set_status_text(locale::text("Настройки сервера сохранены.", "Server settings saved.").into()),
                    Err(err) => ui.set_status_text(locale::message!("Не удалось сохранить настройки сервера: {err}", "Could not save server settings: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        ui.on_accept_server_eula(move |instance_id| {
            let server_dir = paths.servers.join(instance_id.to_string());
            let result = crate::server::builder::accept_eula(&server_dir);
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(()) => { ui.set_server_eula_accepted(true); ui.set_status_text(locale::text("Minecraft EULA принята явным действием пользователя.", "Minecraft EULA accepted.").into()); }
                    Err(err) => ui.set_status_text(locale::message!("Не удалось сохранить EULA: {err}", "Could not save EULA acceptance: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let server_state = Arc::clone(&managed_server);
        let active_multi = Arc::clone(&multiserver_active_host);
        let multi_transition = Arc::clone(&multiserver_publish_busy);
        ui.on_start_server(move |instance_id, memory| {
            if active_multi.lock().expect("multiserver host lock").is_some() || multi_transition.load(Ordering::Relaxed) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сейчас активен MultiServer или выполняется передача host lock. Сначала заверши его через MultiServer админ-панель.", "Stop the MultiServer from its admin panel before continuing.").into()); }
                return;
            }
            if server_state.lock().expect("managed server lock").as_ref().is_some_and(|s| s.is_running()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сервер уже запущен.", "Server is already running.").into()); }
                return;
            }
            let instance_id = instance_id.to_string();
            let paths = paths.clone();
            let weak = weak.clone();
            let state = Arc::clone(&server_state);
            if let Some(ui) = weak.upgrade() {
                ui.set_server_busy(true);
                ui.set_server_progress(10);
                ui.set_server_stage(crate::locale::tr("Запуск Java процесса").into());
                ui.set_server_summary(crate::locale::tr("Запускаем сервер и ждём строки Done…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<(), String> {
                    let instance = load_instances(&paths).map_err(|e| e.to_string())?.into_iter().find(|i| i.id.to_string() == instance_id).ok_or(crate::locale::tr("Сборка не найдена"))?;
                    let server_dir = paths.servers.join(instance.id.to_string());
                    if !crate::server::builder::eula_is_accepted(&server_dir) { return Err(crate::locale::tr("Сначала явно прими Minecraft EULA").into()); }
                    let spec = crate::server::installer::ensure_server_runtime(&paths, &instance, &server_dir, memory.max(1024) as u32, &mut |_msg| {})?;
                    let managed = crate::server::manager::ManagedServer::start_spec(&spec).map_err(|e| e.to_string())?;
                    *state.lock().expect("managed server lock") = Some(managed);
                    let weak_wait = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_wait.upgrade() {
                            ui.set_server_progress(68);
                            ui.set_server_stage(crate::locale::tr("Ожидание готовности Minecraft server").into());
                        }
                    });
                    for _ in 0..240 {
                        let status = {
                            let guard = state.lock().expect("managed server lock");
                            guard.as_ref().map(|srv| (srv.is_running(), srv.is_ready())).unwrap_or((false, false))
                        };
                        if status.1 { return Ok(()); }
                        if !status.0 { return Err(crate::locale::tr("Процесс сервера завершился до готовности. Проверь консоль.").into()); }
                        thread::sleep(Duration::from_millis(500));
                    }
                    Err(crate::locale::tr("Сервер не сообщил готовность за 120 секунд. Процесс оставлен запущенным — проверь консоль.").into())
                })();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        match result {
                            Ok(()) => {
                                ui.set_server_busy(false);
                                ui.set_server_progress(100);
                                ui.set_server_stage(crate::locale::tr("ONLINE · готов принимать игроков").into());
                                ui.set_server_running(true);
                                ui.set_server_ready(true);
                                ui.set_server_summary(crate::locale::tr("Сервер полностью готов. Консоль и статистика обновляются автоматически.").into());
                                ui.set_status_text(locale::text("Сервер готов к подключениям.", "Server is ready for connections.").into());
                            }
                            Err(err) => {
                                ui.set_server_busy(false);
                                ui.set_server_summary(crate::locale::formatted("Запуск требует внимания: {err}", &[], &[("err", format!("{}", err))]).into());
                                ui.set_status_text(locale::message!("Сервер: {err}", "Server: {err}"; err).into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let server_state = Arc::clone(&managed_server);
        let active_multi = Arc::clone(&multiserver_active_host);
        ui.on_stop_server(move || {
            if active_multi.lock().expect("multiserver host lock").is_some() {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(locale::text("Это процесс MultiServer — останавливаем его безопасно с публикацией новой ревизии мира…", "Saving the MultiServer world and publishing its new revision…").into());
                    ui.invoke_stop_multiserver();
                }
                return;
            }
            let state = Arc::clone(&server_state);
            let weak_thread = weak.clone();
            if let Some(ui) = weak.upgrade() { ui.set_server_busy(true); ui.set_server_summary(crate::locale::tr("Сохраняем мир и останавливаем сервер…").into()); }
            thread::spawn(move || {
                let server = state.lock().expect("managed server lock").clone();
                let result = server.map(|srv| srv.graceful_stop(Duration::from_secs(20)));
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak_thread.upgrade() {
                    ui.set_server_busy(false);
                    match result {
                        Some(Ok(())) => { ui.set_server_running(false); ui.set_server_ready(false); ui.set_server_summary(crate::locale::tr("Сервер остановлен.").into()); }
                        Some(Err(err)) => ui.set_status_text(locale::message!("Ошибка остановки: {err}", "Shutdown failed: {err}"; err).into()),
                        None => ui.set_status_text(locale::text("Сервер не запущен", "Server is offline").into()),
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let server_state = Arc::clone(&managed_server);
        let active_multi = Arc::clone(&multiserver_active_host);
        ui.on_send_server_command(move |command| {
            let command = command.to_string();
            if active_multi.lock().expect("multiserver host lock").is_some() {
                if let Some(ui) = weak.upgrade() { ui.invoke_send_multiserver_command(command.into()); }
                return;
            }
            let result = server_state.lock().expect("managed server lock").as_ref().map(|srv| srv.command(&command));
            if let Some(ui) = weak.upgrade() {
                if let Some(Err(err)) = result { ui.set_status_text(locale::message!("Команда не отправлена: {err}", "Could not send command: {err}"; err).into()); }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let paths = paths.clone();
        let server_state = Arc::clone(&managed_server);
        ui.on_backup_server(move |instance_id| {
            if server_state.lock().expect("managed server lock").as_ref().is_some_and(|s| s.is_running()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Останови сервер перед ручным backup, чтобы мир был консистентным.", "Stop the server before making a consistent backup.").into()); }
                return;
            }
            let dir = paths.servers.join(instance_id.to_string());
            let result = crate::server::backups::create_backup(&dir);
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(info) => ui.set_status_text(locale::message!("Backup создан: {} ({})", "Backup created: {} ({})", info.path.display(), format_bytes(info.size_bytes)).into()),
                    Err(err) => ui.set_status_text(locale::message!("Backup не создан: {err}", "Could not create backup: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let diagnostic_paths = paths.clone();
        ui.on_diagnose_instance(move |instance_id| {
            let weak = weak.clone();
            let paths = diagnostic_paths.clone();
            let instance_id = instance_id.to_string();
            if let Some(ui) = weak.upgrade() {
                ui.set_diagnostic_instance_id(instance_id.clone().into());
                ui.set_diagnostic_title(locale::text("Читаем последние логи…", "Reading recent logs…").into());
                ui.set_diagnostic_detail(crate::locale::tr("Проверяем crash-reports, latest.log, debug.log и hs_err_pid.").into());
                ui.set_diagnostic_action(crate::locale::tr("Пока ничего не меняем в сборке.").into());
                ui.set_diagnostic_source("".into());
                ui.set_diagnostic_log_items(ModelRc::from(Rc::new(VecModel::from(Vec::<slint::SharedString>::new()))));
                ui.set_diagnostic_log_preview(crate::locale::tr("Crash Doctor собирает список логов…").into());
            }
            thread::spawn(move || {
                let instances = load_instances(&paths).unwrap_or_default();
                let Some(instance) = instances.into_iter().find(|i| i.id.to_string() == instance_id) else { return; };
                let log_files = crate::diagnostics::diagnostic_files(&paths, &instance).unwrap_or_default();
                let log_items = log_files.iter()
                    .map(|p| p.to_string_lossy().to_string().into())
                    .collect::<Vec<slint::SharedString>>();
                let mut result = crate::diagnostics::diagnose_instance(&paths, &instance);
                let mut automatic_network_detail: Option<String> = None;
                if let Ok(report) = &mut result {
                    if crate::locale::classification_text(&report.title).to_lowercase().contains("сетев") {
                        let network_report = crate::network::diagnose_minecraft_network(&paths);
                        let network_detail = crate::locale::formatted("{}\n\nРекомендация:\n{}", &[format!("{}", network_report.detail), format!("{}", network_report.action)], &[]);
                        report.detail.push_str(crate::locale::tr("\n\n=== Автоматическая диагностика сети ===\n"));
                        report.detail.push_str(&network_report.title);
                        report.detail.push('\n');
                        report.detail.push_str(&network_report.detail);
                        report.action.push_str(crate::locale::tr("\n\nСеть: "));
                        report.action.push_str(&network_report.action);
                        automatic_network_detail = Some(network_detail);
                    }
                }
                let preferred_source = result.as_ref().ok()
                    .and_then(|report| report.source.clone())
                    .or_else(|| log_files.first().cloned());
                let source = preferred_source.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                let preview = preferred_source.as_ref()
                    .map(|path| read_log_preview(path).unwrap_or_else(|err| crate::locale::formatted("Не удалось прочитать лог: {err}", &[], &[("err", format!("{}", err))])))
                    .unwrap_or_else(|| crate::locale::tr("Логи этой сборки пока не найдены.").to_string());
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_diagnostic_log_items(ModelRc::from(Rc::new(VecModel::from(log_items))));
                        match result {
                            Ok(report) => {
                                crate::enhancements::set_diagnostic_suspects(&ui,&report);
                                ui.set_diagnostic_title(report.title.into());
                                ui.set_diagnostic_detail(report.detail.into());
                                ui.set_diagnostic_action(report.action.into());
                                ui.set_diagnostic_source(source.into());
                                ui.set_diagnostic_log_preview(preview.into());
                                if let Some(network_detail) = automatic_network_detail.as_ref() {
                                    ui.set_network_diagnostic_detail(network_detail.clone().into());
                                }
                                ui.set_status_text(locale::text("Crash Doctor завершил анализ. Исходные логи доступны для просмотра ниже.", "Analysis complete. You can view the original logs below.").into());
                            }
                            Err(err) => {
                                ui.set_diagnostic_title(locale::text("Не удалось прочитать диагностику", "Could not read diagnostics").into());
                                ui.set_diagnostic_detail(crate::locale::formatted("Ошибка чтения логов: {err}", &[], &[("err", format!("{}", err))]).into());
                                ui.set_diagnostic_action(crate::locale::tr("Проверь права доступа к папке сборки.").into());
                                ui.set_diagnostic_source(source.into());
                                ui.set_diagnostic_log_preview(preview.into());
                                ui.set_status_text(format!("Crash Doctor: {err}").into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        ui.on_refresh_profile(move || {
            if let Some(ui) = weak.upgrade() { refresh_profile_ui_async(&ui, profile_paths.clone()); }
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        let config = Arc::clone(&config);
        let presence = Arc::clone(&imlink_presence);
        ui.on_save_local_profile(move |nickname, model| {
            let nickname = nickname.to_string().trim().to_string();
            let model = if model.to_string() == "slim" { "slim" } else { "wide" }.to_string();
            if !is_valid_minecraft_username(&nickname) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Ник должен содержать 3–16 символов: латинские буквы, цифры или _.", "Use 3–16 letters (A–Z), digits, or underscores.").into()); }
                return;
            }
            match update_primary_profile_identity(&profile_paths, &nickname, &model) {
                Ok(profile) => {
                    // One local identity is used by launch dock and ImLink. Keep existing
                    // instances pointed at it so renaming never creates a second UUID.
                    for mut instance in load_instances(&profile_paths).unwrap_or_default() {
                        instance.launch.profile_name = nickname.clone();
                        let _ = save_instance(&profile_paths, &instance);
                    }
                    {
                        let mut guard = config.lock().expect("config lock");
                        guard.imlink.network_name = nickname.clone();
                        guard.imlink.discovery_port = 48888;
                        let _ = guard.save(&profile_paths);
                    }
                    if let Ok(mut p) = presence.lock() { p.nickname = nickname.clone(); }
                    if let Some(ui) = weak.upgrade() {
                        ui.set_launch_profile_name(nickname.clone().into());
                        ui.set_imlink_network_name(nickname.clone().into());
                        ui.set_profile_model(profile.cosmetics.model.clone().into());
                        refresh_profile_ui(&ui, &profile_paths);
                        ui.set_status_text(locale::message!("Профиль сохранён: {nickname}.", "Profile saved: {nickname}."; nickname).into());
                    }
                }
                Err(err) => if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("Не удалось сохранить профиль: {err}", "Could not save profile: {err}"; err).into()); },
            }
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        ui.on_choose_profile_skin(move || {
            let Some(source) = rfd::FileDialog::new()
                .set_title(crate::locale::tr("Выберите Minecraft скин"))
                .add_filter("Minecraft skin PNG", &["png"])
                .pick_file() else { return; };
            let result = (|| -> Result<(), String> {
                let hash = crate::cosmetics::import_skin(&profile_paths, &source)?;
                let mut profile = crate::cosmetics::ensure_primary_profile(&profile_paths, "Player").map_err(|e| e.to_string())?;
                profile.cosmetics.skin_hash = hash;
                crate::cosmetics::touch_revision(&mut profile.cosmetics);
                crate::cosmetics::save_primary_profile(&profile_paths, &profile).map_err(|e| e.to_string())?;
                Ok(())
            })();
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(_) => { refresh_profile_ui(&ui, &profile_paths); ui.set_status_text(locale::text("Скин выбран.", "Skin selected.").into()); }
                    Err(err) => ui.set_status_text(locale::message!("Не удалось импортировать скин: {err}", "Could not import skin: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        ui.on_clear_profile_skin(move || {
            if let Ok(mut profile) = crate::cosmetics::ensure_primary_profile(&profile_paths, "Player") {
                profile.cosmetics.skin_hash.clear();
                crate::cosmetics::touch_revision(&mut profile.cosmetics);
                let _ = crate::cosmetics::save_primary_profile(&profile_paths, &profile);
            }
            if let Some(ui) = weak.upgrade() { refresh_profile_ui(&ui, &profile_paths); ui.set_status_text(locale::text("Скин удалён из профиля.", "Skin removed from profile.").into()); }
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        ui.on_render_profile_preview(move |yaw, pitch, zoom| {
            PROFILE_MODEL_REQUEST.fetch_add(1,Ordering::SeqCst);
            let result = crate::cosmetics::ensure_primary_profile(&profile_paths, "Player")
                .map_err(|e| e.to_string())
                .and_then(|profile| crate::cosmetics::render3d::render_profile_preview(
                    &profile_paths,
                    &profile,
                    crate::cosmetics::render3d::PreviewOptions { yaw, pitch, zoom_percent: zoom },
                ));
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(path) => ui.set_profile_model_preview(load_image_or_default(Some(&path))),
                    Err(err) => ui.set_status_text(locale::message!("Не удалось обновить 3D-превью: {err}", "Could not update 3D preview: {err}"; err).into()),
                }
            }
        });
    }

    let skin_catalog_generation = Arc::new(AtomicU64::new(0));
    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        let generation_guard = Arc::clone(&skin_catalog_generation);
        ui.on_refresh_skin_catalog(move |query, sort| {
            let query = query.to_string();
            let sort = sort.to_string();
            let model = weak.upgrade().map(|ui|ui.get_profile_catalog_model().to_string()).unwrap_or_else(||"all".into());
            let generation = generation_guard.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(ui) = weak.upgrade() {
                ui.set_profile_catalog_next_offset(0);
                ui.set_profile_catalog_loading(true);
                ui.set_profile_catalog_has_more(false);
                ui.set_profile_catalog_summary(if query.trim().is_empty() { crate::locale::tr("Загружаем скины…").into() } else { crate::locale::formatted("Ищем «{}»…", &[format!("{}", query.trim())], &[]).into() });
            }
            let weak_thread = weak.clone();
            let paths_thread = profile_paths.clone();
            let generation_thread = Arc::clone(&generation_guard);
            thread::spawn(move || {
                let result = crate::cosmetics::catalog::fetch_skin_catalog_page(
                    &paths_thread,
                    &query,
                    &sort,
                    0,
                    crate::cosmetics::catalog::CATALOG_PAGE_SIZE,
                    &model,
                );
                if generation_thread.load(Ordering::Relaxed) != generation { return; }
                let _ = slint::invoke_from_event_loop(move || {
                    if generation_thread.load(Ordering::Relaxed) != generation { return; }
                    let Some(ui) = weak_thread.upgrade() else { return; };
                    ui.set_profile_catalog_loading(false);
                    match result {
                        Ok(page) => {
                            let count = page.items.len();
                            let cards = page.items.into_iter().map(|item| CosmeticCatalogCard {
                                id: item.id.into(),
                                name: item.name.into(),
                                detail: item.detail.into(),
                                remote_url: item.remote_url.into(),
                                model: item.model.into(),
                                preview: load_image_or_default(Some(&item.preview_path)),
                            }).collect::<Vec<_>>();
                            ui.set_profile_catalog_items(ModelRc::from(Rc::new(VecModel::from(cards))));
                            ui.set_profile_catalog_next_offset(page.next_offset as i32);
                            ui.set_profile_catalog_has_more(page.has_more);
                            ui.set_profile_catalog_summary(if count == 0 { crate::locale::tr("Ничего не найдено.").into() } else { crate::locale::formatted("Скинов: {count}", &[], &[("count", format!("{}", count))]).into() });
                        }
                        Err(err) => {
                            ui.set_profile_catalog_items(ModelRc::from(Rc::new(VecModel::from(Vec::<CosmeticCatalogCard>::new()))));
                            ui.set_profile_catalog_has_more(false);
                            ui.set_profile_catalog_summary(err.into());
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        let generation_guard = Arc::clone(&skin_catalog_generation);
        ui.on_load_more_skin_catalog(move |query, sort, offset| {
            let query = query.to_string();
            let sort = sort.to_string();
            let offset = offset.max(0) as usize;
            let model = weak.upgrade().map(|ui|ui.get_profile_catalog_model().to_string()).unwrap_or_else(||"all".into());
            let generation = generation_guard.load(Ordering::Relaxed);
            if let Some(ui) = weak.upgrade() {
                if ui.get_profile_catalog_loading() || !ui.get_profile_catalog_has_more() { return; }
                ui.set_profile_catalog_loading(true);
                ui.set_profile_catalog_summary(crate::locale::formatted("Скинов: {offset} · загружаем ещё…", &[], &[("offset", format!("{}", offset))]).into());
            }
            let weak_thread = weak.clone();
            let paths_thread = profile_paths.clone();
            let generation_thread = Arc::clone(&generation_guard);
            thread::spawn(move || {
                let result = crate::cosmetics::catalog::fetch_skin_catalog_page(
                    &paths_thread,
                    &query,
                    &sort,
                    offset,
                    crate::cosmetics::catalog::CATALOG_PAGE_SIZE,
                    &model,
                );
                if generation_thread.load(Ordering::Relaxed) != generation { return; }
                let _ = slint::invoke_from_event_loop(move || {
                    if generation_thread.load(Ordering::Relaxed) != generation { return; }
                    let Some(ui) = weak_thread.upgrade() else { return; };
                    ui.set_profile_catalog_loading(false);
                    match result {
                        Ok(page) => {
                            let old = ui.get_profile_catalog_items();
                            let mut cards = Vec::with_capacity(old.row_count() + page.items.len());
                            for index in 0..old.row_count() {
                                if let Some(card) = old.row_data(index) { cards.push(card); }
                            }
                            let mut known_ids = cards.iter().map(|card| card.id.to_string()).collect::<HashSet<_>>();

                            for item in page.items {
                                if !known_ids.insert(item.id.clone()) { continue; }
                                cards.push(CosmeticCatalogCard {
                                    id: item.id.into(),
                                    name: item.name.into(),
                                    detail: item.detail.into(),
                                    remote_url: item.remote_url.into(),
                                    model: item.model.into(),
                                    preview: load_image_or_default(Some(&item.preview_path)),
                                });

                            }
                            let total = cards.len();
                            ui.set_profile_catalog_items(ModelRc::from(Rc::new(VecModel::from(cards))));
                            ui.set_profile_catalog_next_offset(page.next_offset as i32);
                            ui.set_profile_catalog_has_more(page.has_more);
                            ui.set_profile_catalog_summary(crate::locale::formatted("Скинов: {total}", &[], &[("total", format!("{}", total))]).into());
                        }
                        Err(err) => {
                            ui.set_profile_catalog_has_more(true);
                            ui.set_profile_catalog_summary(crate::locale::formatted("Не удалось загрузить ещё: {err}", &[], &[("err", format!("{}", err))]).into());
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        ui.on_apply_catalog_skin(move |remote_url, model, display_name| {
            let remote_url = remote_url.to_string();
            let model = model.to_string();
            let display_name = display_name.to_string();
            if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("Применяем «{display_name}»…", "Applying “{display_name}”…"; display_name).into()); }
            let weak_thread = weak.clone();
            let paths_thread = profile_paths.clone();
            thread::spawn(move || {
                let result = (|| -> Result<(), String> {
                    let (hash, catalog_model) = crate::cosmetics::catalog::apply_skin_catalog_item(&paths_thread, &remote_url, &model)?;
                    let mut profile = crate::cosmetics::ensure_primary_profile(&paths_thread, "Player").map_err(|e| e.to_string())?;
                    profile.cosmetics.skin_hash = hash;
                    profile.cosmetics.model = if catalog_model == "slim" { "slim".into() } else { "wide".into() };
                    crate::cosmetics::touch_revision(&mut profile.cosmetics);
                    crate::cosmetics::save_primary_profile(&paths_thread, &profile).map_err(|e| e.to_string())
                })();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = weak_thread.upgrade() else { return; };
                    match result {
                        Ok(()) => {
                            refresh_profile_ui(&ui, &paths_thread);
                            ui.set_status_text(locale::message!("Скин «{display_name}» выбран.", "Skin “{display_name}” selected."; display_name).into());
                        }
                        Err(err) => ui.set_status_text(locale::message!("Не удалось применить «{display_name}»: {err}", "Could not apply “{display_name}”: {err}"; display_name, err).into()),
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let profile_paths = paths.clone();
        let config = Arc::clone(&config);
        let presence = Arc::clone(&imlink_presence);
        ui.on_save_profile_name(move |_instance_id, nickname| {
            let nickname = nickname.to_string().trim().to_string();
            if !is_valid_minecraft_username(&nickname) {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(locale::text("Ник должен содержать 3–16 символов: латинские буквы, цифры или _.", "Use 3–16 letters (A–Z), digits, or underscores.").into());
                }
                return;
            }
            let current_model = crate::cosmetics::ensure_primary_profile(&profile_paths, &nickname)
                .map(|p| p.cosmetics.model)
                .unwrap_or_else(|_| "wide".into());
            match update_primary_profile_identity(&profile_paths, &nickname, &current_model) {
                Ok(_) => {
                    for mut instance in load_instances(&profile_paths).unwrap_or_default() {
                        instance.launch.profile_name = nickname.clone();
                        let _ = save_instance(&profile_paths, &instance);
                    }
                    {
                        let mut guard = config.lock().expect("config lock");
                        guard.imlink.network_name = nickname.clone();
                        guard.imlink.discovery_port = 48888;
                        let _ = guard.save(&profile_paths);
                    }
                    if let Ok(mut p) = presence.lock() { p.nickname = nickname.clone(); }
                    if let Some(ui) = weak.upgrade() {
                        ui.set_launch_profile_name(nickname.clone().into());
                        ui.set_imlink_network_name(nickname.clone().into());
                        ui.set_imlink_port(48888);
                        refresh_profile_ui(&ui, &profile_paths);
                        ui.set_status_text(locale::message!("Ник сохранён: {nickname}.", "Nickname saved: {nickname}."; nickname).into());
                    }
                }
                Err(err) => if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::message!("Не удалось сохранить ник: {err}", "Could not save nickname: {err}"; err).into()); },
            }
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let settings_paths = paths.clone();
        ui.on_save_version_settings(move |show_releases, show_snapshots, show_old_beta, show_old_alpha| {
            let mut guard = config.lock().expect("config lock");
            guard.versions.show_releases = show_releases;
            guard.versions.show_snapshots = show_snapshots;
            guard.versions.show_old_beta = show_old_beta;
            guard.versions.show_old_alpha = show_old_alpha;
            if !guard.versions.show_releases && !guard.versions.show_snapshots && !guard.versions.show_old_beta && !guard.versions.show_old_alpha {
                guard.versions.show_releases = true;
            }
            let _ = guard.save(&settings_paths);
            let values = (guard.versions.show_releases, guard.versions.show_snapshots, guard.versions.show_old_beta, guard.versions.show_old_alpha);
            drop(guard);
            if let Some(ui) = weak.upgrade() {
                ui.set_setting_show_releases(values.0);
                ui.set_setting_show_snapshots(values.1);
                ui.set_setting_show_old_beta(values.2);
                ui.set_setting_show_old_alpha(values.3);
                refresh_minecraft_versions_async(
                    ui.as_weak(), values.0, values.1, values.2, values.3,
                    ui.get_create_loader().to_string(),
                    settings_paths.cache.join("versions"),
                );
                ui.set_status_text(locale::text("Фильтр версий Minecraft сохранён.", "Minecraft version filter saved.").into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let refresh_paths = paths.clone();
        ui.on_refresh_minecraft_versions(move |loader| {
            let guard = config.lock().expect("config lock");
            refresh_minecraft_versions_async(
                weak.clone(),
                guard.versions.show_releases,
                guard.versions.show_snapshots,
                guard.versions.show_old_beta,
                guard.versions.show_old_alpha,
                loader.to_string(),
                refresh_paths.cache.join("versions"),
            );
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let settings_paths = paths.clone();
        ui.on_save_app_settings(move |low_power, hide_on_launch, lower_priority, pause_scans, restore, provider| {
            let mut guard = config.lock().expect("config lock");
            guard.runtime.low_power_while_game_running = low_power;
            guard.runtime.minimize_on_launch = hide_on_launch;
            guard.runtime.lower_launcher_priority = lower_priority;
            guard.runtime.pause_background_scans = pause_scans;
            // If the launcher is hidden to the tray for a game session, restore
            // it automatically after Minecraft exits.
            guard.runtime.restore_after_game = if hide_on_launch { true } else { restore };
            guard.content.active_provider = provider.to_string();
            let result = guard.save(&settings_paths);
            if let Some(ui) = weak.upgrade() {
                apply_config_to_ui(&ui, &guard);
                match result {
                    Ok(_) => ui.set_status_text(locale::text("Настройки ImLauncher сохранены.", "Launcher settings saved.").into()),
                    Err(err) => ui.set_status_text(locale::message!("Не удалось сохранить настройки: {err}", "Could not save settings: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        ui.on_preview_accent_theme(move |accent| {
            let accent = accent.to_string();
            let Some(palette) = derive_palette_from_accent(&accent) else {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(locale::text("Не удалось применить основной цвет.", "Could not apply the primary color.").into());
                }
                return;
            };
            if let Some(ui) = weak.upgrade() {
                ui.set_setting_theme_preset("accent".into());
                set_palette_fields(&ui, &palette);
                apply_theme_palette(&ui, &palette);
                ui.set_status_text(locale::text("Палитра собрана из основного цвета. Нажми «Сохранить», чтобы оставить её.", "Palette updated. Select Save to keep it.").into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let settings_paths = paths.clone();
        ui.on_save_appearance_settings(move |preset, primary, background, panel, surface, border, text_color, muted, danger, warning, cyan, violet, image_enabled, image_path, dim, transparency, fit| {
            let colors = [
                ("PRIMARY", primary.to_string()),
                ("BACKGROUND", background.to_string()),
                ("PANEL", panel.to_string()),
                ("SURFACE", surface.to_string()),
                ("BORDER", border.to_string()),
                ("TEXT", text_color.to_string()),
                ("MUTED", muted.to_string()),
                ("DANGER", danger.to_string()),
                ("WARNING", warning.to_string()),
                ("CYAN", cyan.to_string()),
                ("VIOLET", violet.to_string()),
            ];
            if let Some((name, value)) = colors.iter().find(|(_, value)| parse_hex_color(value).is_none()) {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(locale::message!("Цвет {name} задан неверно: {value}. Используйте #RRGGBB.", "Invalid {name} color: {value}. Enter a #RRGGBB value."; name, value).into());
                }
                return;
            }
            let image_path = image_path.to_string();
            if image_enabled && (!image_path.is_empty() && !Path::new(&image_path).is_file()) {
                if let Some(ui) = weak.upgrade() {
                    ui.set_status_text(locale::text("Фоновое изображение не найдено. Выберите существующий PNG/JPG/WebP.", "Background image not found. Choose an existing PNG, JPG, or WebP file.").into());
                }
                return;
            }
            let mut guard = config.lock().expect("config lock");
            guard.appearance.preset = preset.to_string();
            guard.appearance.primary = colors[0].1.clone();
            guard.appearance.background = colors[1].1.clone();
            guard.appearance.panel = colors[2].1.clone();
            guard.appearance.surface = colors[3].1.clone();
            guard.appearance.border = colors[4].1.clone();
            guard.appearance.text = colors[5].1.clone();
            guard.appearance.muted = colors[6].1.clone();
            guard.appearance.danger = colors[7].1.clone();
            guard.appearance.warning = colors[8].1.clone();
            guard.appearance.cyan = colors[9].1.clone();
            guard.appearance.violet = colors[10].1.clone();
            guard.appearance.background_image_enabled = image_enabled && !image_path.is_empty();
            guard.appearance.background_image_path = image_path;
            guard.appearance.background_dim_percent = dim.clamp(0, 90) as u8;
            guard.appearance.ui_transparency_percent = transparency.clamp(0, 55) as u8;
            guard.appearance.background_fit = if fit.to_string() == "contain" { "contain".into() } else { "cover".into() };
            let result = guard.save(&settings_paths);
            if let Some(ui) = weak.upgrade() {
                apply_appearance_to_ui(&ui, &guard.appearance);
                ui.set_status_text(match result {
                    Ok(_) => crate::locale::tr("Оформление ImLauncher сохранено и применено.").into(),
                    Err(err) => crate::locale::formatted("Не удалось сохранить оформление: {err}", &[], &[("err", format!("{}", err))]).into(),
                });
            }
        });
    }

    crate::dialogs::register_background(&ui,paths.clone());

    {
        let weak = ui.as_weak();
        ui.on_clear_background(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_custom_background_enabled(false);
                ui.set_setting_background_path("".into());
                ui.set_background_load_key("".into());
                ui.set_custom_background(slint::Image::default());
                ui.set_status_text(locale::text("Фон отключён в предпросмотре. Нажми «Сохранить всё».", "Preview background disabled. Select Save all to keep the change.").into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let settings_paths = paths.clone();
        let enabled = Arc::clone(&imlink_enabled);
        let presence = Arc::clone(&imlink_presence);
        ui.on_save_imlink_settings(move |is_enabled, show_playing, show_pack, show_session, network_name, _port| {
            let mut guard = config.lock().expect("config lock");
            guard.imlink.enabled = is_enabled;
            guard.imlink.show_playing = show_playing;
            guard.imlink.show_pack_name = show_pack;
            guard.imlink.show_joinable_session = show_session;
            guard.imlink.network_name = network_name.to_string().trim().chars().take(48).collect();
            if guard.imlink.network_name.is_empty() { guard.imlink.network_name = "Player".into(); }
            guard.imlink.discovery_port = 48888;
            enabled.store(is_enabled, Ordering::Relaxed);
            if let Ok(mut p) = presence.lock() { p.nickname = guard.imlink.network_name.clone(); }
            let result = guard.save(&settings_paths);
            if let Some(ui) = weak.upgrade() {
                apply_config_to_ui(&ui, &guard);
                ui.set_status_text(match result {
                    Ok(_) => crate::locale::tr("Настройки ImLink сохранены. Имя в сети привязано к игровому нику.").into(),
                    Err(err) => crate::locale::formatted("Не удалось сохранить ImLink: {err}", &[], &[("err", format!("{}", err))]).into(),
                });
            }
        });
    }

    {
        let weak = ui.as_weak();
        let gallery_paths = paths.clone();
        ui.on_refresh_screenshots(move || {
            refresh_screenshot_gallery_async(weak.clone(), gallery_paths.clone());
        });
    }

    {
        let weak = ui.as_weak();
        ui.on_open_path(move |raw_path| {
            let raw_path = raw_path.to_string();
            let result = open_in_file_manager(Path::new(&raw_path));
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(()) => ui.set_status_text(locale::message!("Открыто: {raw_path}", "Opened: {raw_path}"; raw_path).into()),
                    Err(err) => ui.set_status_text(locale::message!("Не удалось открыть путь: {err}", "Could not open path: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        ui.on_open_file(move |raw_path| {
            let raw_path = raw_path.to_string();
            let result = open_file_default(Path::new(&raw_path));
            if let Some(ui) = weak.upgrade() {
                match result {
                    Ok(()) => ui.set_status_text(locale::message!("Файл открыт: {raw_path}", "Opened file: {raw_path}"; raw_path).into()),
                    Err(err) => ui.set_status_text(locale::message!("Не удалось открыть файл: {err}", "Could not open file: {err}"; err).into()),
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        ui.on_preview_diagnostic_log(move |raw_path| {
            let path = PathBuf::from(raw_path.to_string());
            if path.as_os_str().is_empty() { return; }
            let weak_thread = weak.clone();
            thread::spawn(move || {
                let preview = read_log_preview(&path)
                    .unwrap_or_else(|err| crate::locale::formatted("Не удалось прочитать {}: {err}", &[format!("{}", path.display())], &[("err", format!("{}", err))]));
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_diagnostic_log_preview(preview.into());
                        ui.set_status_text(locale::message!("Показан лог: {}", "Showing log: {}", path.display()).into());
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let network_paths = paths.clone();
        ui.on_run_network_diagnostics(move || {
            if let Some(ui) = weak.upgrade() {
                if ui.get_network_diagnostic_busy() { return; }
                ui.set_network_diagnostic_busy(true);
                ui.set_network_diagnostic_detail(crate::locale::tr("Проверяем адреса каталога, Minecraft, загрузчиков, Java, скинов, ImCraft и резервных источников…").into());
                ui.set_status_text(locale::text("Запущена проверка сетевых сервисов…", "Checking network services…").into());
            }
            let weak_thread = weak.clone();
            let paths = network_paths.clone();
            thread::spawn(move || {
                let report = crate::network::diagnose_minecraft_network(&paths);
                let title = report.title.clone();
                let detail = crate::locale::formatted("{}\n\nРекомендация:\n{}", &[format!("{}", report.detail), format!("{}", report.action)], &[]);
                let all_ok = report.all_ok;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_network_diagnostic_busy(false);
                        ui.set_network_diagnostic_detail(detail.into());
                        ui.set_status_text(if all_ok {
                            crate::locale::tr("Диагностика сети завершена: основные Minecraft-сервисы доступны.").into()
                        } else {
                            crate::locale::formatted("Диагностика сети: {title}", &[], &[("title", format!("{}", title))]).into()
                        });
                    }
                });
            });
        });
    }

    crate::dialogs::register_zapret(&ui,Arc::clone(&config),paths.clone());

    {
        let weak = ui.as_weak();
        let config = Arc::clone(&config);
        let settings_paths = paths.clone();
        ui.on_configure_zapret(move |raw_path| {
            let raw_path = raw_path.to_string();
            if raw_path.trim().is_empty() {
                if let Some(ui) = weak.upgrade() {
                    ui.set_zapret_last_result(crate::locale::tr("Сначала выбери папку zapret.").into());
                }
                return;
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_zapret_last_result(crate::locale::tr("Проверяем hostlist и добавляем недостающие Minecraft-домены…").into());
            }
            let weak_thread = weak.clone();
            let config_thread = Arc::clone(&config);
            let paths = settings_paths.clone();
            thread::spawn(move || {
                let result = crate::zapret::configure_zapret(Path::new(&raw_path));
                if let Ok(mut guard) = config_thread.lock() {
                    guard.network.zapret_path = raw_path.clone();
                    let _ = guard.save(&paths);
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        match result {
                            Ok(report) => {
                                let changed = report.added > 0;
                                let summary = report.summary();
                                ui.set_zapret_last_result(summary.into());
                                ui.set_zapret_restart_needed(changed);
                                ui.set_status_text(if changed {
                                    crate::locale::tr("Списки zapret обновлены без удаления существующих строк. Перезапусти zapret.").into()
                                } else {
                                    crate::locale::tr("Minecraft-домены уже присутствуют в hostlist zapret. Проверь предупреждения об exclude ниже.").into()
                                });
                            }
                            Err(err) => {
                                ui.set_zapret_last_result(crate::locale::formatted("Не удалось настроить zapret: {err}", &[], &[("err", format!("{}", err))]).into());
                                ui.set_status_text(locale::text("Автонастройка zapret не выполнена.", "Automatic zapret configuration failed.").into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let delete_paths = paths.clone();
        let game_running = Arc::clone(&game_running);
        ui.on_delete_instance(move |instance_id| {
            let instance_id = instance_id.to_string();
            if let Some(ui) = weak.upgrade() {
                if ui.get_delete_operation_busy() { return; }
                // Deletion is only accepted from the explicit confirmation.
                if ui.get_instance_delete_stage() != 1 || ui.get_instance_delete_id().as_str() != instance_id { return; }
            }
            if game_running.load(Ordering::Relaxed) {
                if let Some(ui) = weak.upgrade() {
                    ui.set_instance_delete_error(crate::locale::tr("Сначала закрой Minecraft.").into());
                    ui.set_status_text(locale::text("Нельзя удалять сборку, пока Minecraft запущен.", "Close Minecraft before deleting an instance.").into());
                }
                return;
            }
            let weak_thread = weak.clone();
            let paths = delete_paths.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_delete_operation_busy(true);
                ui.set_delete_operation_progress(0);
                ui.set_delete_operation_stage(crate::locale::tr("Удаление сборки…").into());
            }
            thread::spawn(move || {
                let weak_progress = weak_thread.clone();
                let result = crate::instance_deletion::delete(&paths, &instance_id, move |percent| {
                    let weak = weak_progress.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() { ui.set_delete_operation_progress(percent); }
                    });
                }).map_err(|e| e.to_string());
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_delete_operation_busy(false);
                        match result {
                            Ok(()) => {
                                ui.set_instance_delete_stage(0);
                                ui.set_instance_delete_error("".into());
                                if ui.get_active_instance_id().to_string() == instance_id {
                                    ui.set_active_instance_id("".into());
                                    ui.set_active_instance_name(locale::text("Сборка не выбрана", "No instance selected").into());
                                    ui.set_active_instance_meta("".into());
                                }
                                populate_instances(&ui, &paths_done);
                                let next_id = ui.get_active_instance_id().to_string();
                                if !next_id.is_empty() { populate_instance_detail(&ui, &paths_done, &next_id); }
                                ui.set_page(0);
                                refresh_screenshot_gallery_async(ui.as_weak(), paths_done.clone());
                                ui.set_status_text(locale::text("Сборка полностью удалена.", "Instance deleted.").into());
                            }
                            Err(err) => {
                                populate_instances(&ui, &paths_done);
                                ui.set_instance_delete_error(crate::locale::formatted("Не удалось удалить: {err}", &[], &[("err", format!("{}", err))]).into());
                                ui.set_status_text(locale::message!("Не удалось удалить сборку: {err}", "Could not delete instance: {err}"; err).into());
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let delete_paths = paths.clone();
        let server_state = Arc::clone(&managed_server);
        ui.on_delete_server(move |instance_id| {
            if server_state.lock().expect("managed server lock").as_ref().is_some_and(|s| s.is_running()) {
                if let Some(ui) = weak.upgrade() { ui.set_status_text(locale::text("Сначала корректно останови сервер.", "Stop the server first.").into()); }
                return;
            }
            let instance_id = instance_id.to_string();
            let weak_thread = weak.clone();
            let paths = delete_paths.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_server_delete_confirm(false);
                ui.set_delete_operation_busy(true);
                ui.set_delete_operation_progress(0);
                ui.set_delete_operation_stage(crate::locale::tr("Удаление сервера…").into());
            }
            thread::spawn(move || {
                let root = paths.servers.join(&instance_id);
                let weak_progress = weak_thread.clone();
                let result = crate::worlds::delete_directory_with_progress(&root, move |percent| {
                    let weak = weak_progress.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() { ui.set_delete_operation_progress(percent); }
                    });
                }).map_err(|e| e.to_string());
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_delete_operation_busy(false);
                        match result {
                            Ok(()) => {
                                ui.set_server_path("".into());
                                ui.set_server_eula_accepted(false);
                                ui.set_server_running(false);
                                ui.set_server_log_tail("".into());
                                ui.set_server_summary(crate::locale::tr("Сервер удалён. Его можно создать заново из текущей сборки.").into());
                                ui.set_status_text(locale::text("Сервер удалён.", "Server deleted.").into());
                            }
                            Err(err) => ui.set_status_text(locale::message!("Не удалось удалить сервер: {err}", "Could not delete server: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let world_paths = paths.clone();
        ui.on_open_world(move |instance_id, world_name| {
            let instance_id = instance_id.to_string();
            let world_name = world_name.to_string();
            let result = load_instances(&world_paths).unwrap_or_default().into_iter()
                .find(|i| i.id.to_string() == instance_id)
                .ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string())
                .and_then(|instance| crate::worlds::inspect_world(&instance.game_dir.join("saves"), &world_name).map_err(|e| e.to_string()))
                .and_then(|world| open_in_file_manager(&world.path).map_err(|e| e.to_string()));
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(match result {
                    Ok(()) => crate::locale::formatted("Открыт мир: {world_name}", &[], &[("world_name", format!("{}", world_name))]).into(),
                    Err(err) => crate::locale::formatted("Не удалось открыть мир: {err}", &[], &[("err", format!("{}", err))]).into(),
                });
            }
        });
    }

    {
        let weak = ui.as_weak();
        let world_paths = paths.clone();
        ui.on_copy_world(move |instance_id, world_name| {
            let instance_id = instance_id.to_string();
            let world_name = world_name.to_string();
            let weak_thread = weak.clone();
            let paths = world_paths.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_world_operation_busy(true);
                ui.set_world_operation_progress(0);
                ui.set_world_operation_stage(crate::locale::formatted("Копируем мир {world_name}…", &[], &[("world_name", format!("{}", world_name))]).into());
            }
            thread::spawn(move || {
                let instance = load_instances(&paths).unwrap_or_default().into_iter().find(|i| i.id.to_string() == instance_id);
                let result = instance.ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string()).and_then(|instance| {
                    let saves = instance.game_dir.join("saves");
                    let weak_progress = weak_thread.clone();
                    crate::worlds::duplicate_world(&saves, &world_name, move |percent| {
                        let weak = weak_progress.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() { ui.set_world_operation_progress(percent); }
                        });
                    }).map(|path| (instance.id.to_string(), path)).map_err(|e| e.to_string())
                });
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_world_operation_busy(false);
                        match result {
                            Ok((id, path)) => {
                                populate_instance_detail(&ui, &paths_done, &id);
                                ui.set_status_text(locale::message!("Копия мира создана: {}", "World copy created: {}", path.file_name().unwrap_or_default().to_string_lossy()).into());
                            }
                            Err(err) => ui.set_status_text(locale::message!("Не удалось скопировать мир: {err}", "Could not copy world: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let world_paths = paths.clone();
        ui.on_export_world(move |instance_id, world_name| {
            let instance_id = instance_id.to_string();
            let world_name = world_name.to_string();
            let weak_thread = weak.clone();
            let paths = world_paths.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_world_operation_busy(true);
                ui.set_world_operation_progress(0);
                ui.set_world_operation_stage(crate::locale::formatted("Экспортируем {world_name} в ZIP…", &[], &[("world_name", format!("{}", world_name))]).into());
            }
            thread::spawn(move || {
                let instance = load_instances(&paths).unwrap_or_default().into_iter().find(|i| i.id.to_string() == instance_id);
                let result = instance.ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string()).and_then(|instance| {
                    let saves = instance.game_dir.join("saves");
                    let export_root = paths.root.join("exports").join("worlds");
                    let weak_progress = weak_thread.clone();
                    crate::worlds::export_world_zip(&saves, &world_name, &export_root, move |percent| {
                        let weak = weak_progress.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() { ui.set_world_operation_progress(percent); }
                        });
                    }).map_err(|e| e.to_string())
                });
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_world_operation_busy(false);
                        match result {
                            Ok(path) => {
                                ui.set_status_text(locale::message!("Мир экспортирован: {}", "World exported: {}", path.display()).into());
                                let _ = open_in_file_manager(path.parent().unwrap_or(&path));
                            }
                            Err(err) => ui.set_status_text(locale::message!("Не удалось экспортировать мир: {err}", "Could not export world: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    {
        let weak = ui.as_weak();
        let world_paths = paths.clone();
        ui.on_delete_world(move |instance_id, world_name| {
            let instance_id = instance_id.to_string();
            let world_name = world_name.to_string();
            let weak_thread = weak.clone();
            let paths = world_paths.clone();
            if let Some(ui) = weak.upgrade() {
                ui.set_world_operation_busy(true);
                ui.set_world_operation_progress(0);
                ui.set_world_operation_stage(crate::locale::formatted("Удаляем локальный мир {world_name}…", &[], &[("world_name", format!("{}", world_name))]).into());
            }
            thread::spawn(move || {
                let instance = load_instances(&paths).unwrap_or_default().into_iter().find(|i| i.id.to_string() == instance_id);
                let result = instance.ok_or_else(|| crate::locale::tr("Сборка не найдена").to_string()).and_then(|instance| {
                    let saves = instance.game_dir.join("saves");
                    let weak_progress = weak_thread.clone();
                    crate::worlds::delete_world(&saves, &world_name, move |percent| {
                        let weak = weak_progress.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() { ui.set_world_operation_progress(percent); }
                        });
                    }).map(|()| instance.id.to_string()).map_err(|e| e.to_string())
                });
                let paths_done = paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak_thread.upgrade() {
                        ui.set_world_operation_busy(false);
                        match result {
                            Ok(id) => {
                                populate_instance_detail(&ui, &paths_done, &id);
                                ui.set_status_text(locale::message!("Мир удалён: {world_name}", "World deleted: {world_name}"; world_name).into());
                            }
                            Err(err) => ui.set_status_text(locale::message!("Не удалось удалить мир: {err}", "Could not delete world: {err}"; err).into()),
                        }
                    }
                });
            });
        });
    }

    // Keep the process alive while the main window is hidden. The tray icon is
    // intentionally resident so LAN discovery, friend offers and background
    // ImLink state continue to work during Minecraft sessions.
    crate::downloads::register(&ui);
    updater::register(&ui, paths.clone(), Arc::clone(&config), Arc::clone(&game_running), Arc::clone(&managed_server));
    crate::content::details::register(&ui, &paths, Arc::clone(&config), Arc::clone(&game_running));
    crate::imcraft::register(&ui,paths.clone(),Arc::clone(&game_running),Arc::clone(&pending_join_target));
    crate::gallery::register(&ui,paths.clone());
    crate::enhancements::register(&ui,paths.clone(),Arc::clone(&config),Arc::clone(&game_running));
    crate::server::library::register(&ui,paths.clone(),Arc::clone(&managed_server),Arc::clone(&multiserver_active_host),Arc::clone(&multiserver_publish_busy),Arc::clone(&pending_join_target));
    crate::settings::register(&ui, Arc::clone(&config), paths.clone(), Arc::clone(&imlink_enabled));
    crate::studio::bridge::register(&ui,paths.clone(),Arc::clone(&config));
    crate::diagnostics::repairs::register(&ui,paths.clone(),Arc::clone(&game_running));
    crate::diagnostics::isolation::register(&ui,paths.clone(),Arc::clone(&game_running));
    crate::imlink::pack_actions::register(&ui, paths.clone(), Arc::clone(&config), imlink_peers.clone(), Arc::clone(&imlink_share), Arc::clone(&imlink_share_allowed), Arc::clone(&game_running));
    crate::pack_link::ui::register(&ui,paths.clone(),Arc::clone(&config));
    if let Some(service) = pack_exchange { crate::imlink::exchange::ui::register(&ui, service, paths.clone(), config.clone(), imlink_peers.clone(), imlink_presence.clone()); }

    {let w=ui.as_weak();let social=imlink_social.clone();ui.on_open_social_requests(move||{if let Some(ui)=w.upgrade(){ui.set_social_snoozed_id("".into());populate_social_request(&ui,social.peek_request().as_ref());let _=ui.show();}});}
    {
        let cfg=Arc::clone(&config); let p=paths.clone(); let weak=ui.as_weak();
        ui.on_save_transfer_settings(move |parallel, bandwidth, skins| {
            let mut guard=cfg.lock().expect("config lock");
            guard.downloads.parallel_downloads=parallel.clamp(1,32) as u8;
            guard.downloads.bandwidth_limit_kib=if bandwidth<=0 {0}else{bandwidth.max(64) as u32};
            guard.imlink.lan_skins=skins;
            crate::network::set_download_policy(guard.downloads.parallel_downloads,guard.downloads.bandwidth_limit_kib);
            let result=guard.save(&p);
            if let Some(ui)=weak.upgrade(){ui.set_status_text(match result{Ok(())=>crate::locale::tr("Настройки загрузок и LAN-скинов сохранены").into(),Err(e)=>e.to_string().into()});}
        });
    }
    ui.show()?;
    if let Err(error) = tray.show() {
        let _ = fs::write(paths.logs.join("tray-error.txt"), error.to_string());
        TRAY_AVAILABLE.store(false,Ordering::SeqCst);
        let tray=tray.as_weak();
        ui.window().on_close_requested(move || { if let Some(tray)=tray.upgrade(){tray.invoke_quit_app();} slint::CloseRequestResponse::KeepWindowShown });
        ui.set_status_text(locale::text("Системный трей недоступен; лаунчер работает в обычном окне.", "System tray unavailable. The launcher will use its main window.").into());
    }
    {
        let paths = paths.clone();
        let running = game_running.clone();
        activation.attach(&ui, move |ui, action| crate::orbit_integration::dispatch(ui, &paths, &running, action));
    }
    if let Some(action) = orbit_action {
        crate::orbit_integration::dispatch(&ui, &paths, &game_running, action);
    }
    slint::run_event_loop()?;
    Ok(())
}

#[derive(Debug, Clone)]
struct ThemePaletteValues {
    primary: String,
    background: String,
    panel: String,
    surface: String,
    border: String,
    text: String,
    muted: String,
    danger: String,
    warning: String,
    cyan: String,
    violet: String,
}

fn parse_hex_rgb(value: &str) -> Option<[u8; 3]> {
    let value = value.trim().trim_start_matches('#');
    if value.len() != 6 || !value.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
    Some([
        u8::from_str_radix(&value[0..2], 16).ok()?,
        u8::from_str_radix(&value[2..4], 16).ok()?,
        u8::from_str_radix(&value[4..6], 16).ok()?,
    ])
}

fn rgb_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

fn mix_rgb(a: [u8; 3], b: [u8; 3], amount: f32) -> [u8; 3] {
    let amount = amount.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f32) * (1.0 - amount) + (y as f32) * amount).round().clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

fn derive_palette_from_accent(accent: &str) -> Option<ThemePaletteValues> {
    let primary = parse_hex_rgb(accent)?;
    // The normal customization path has one decision: the accent. The rest is
    // deliberately generated from it so a young/non-technical user never has
    // to understand HEX or color-system internals.
    let background = mix_rgb([3, 5, 4], primary, 0.055);
    let surface = mix_rgb([6, 10, 8], primary, 0.115);
    let panel = mix_rgb([7, 12, 9], primary, 0.165);
    let border = mix_rgb([18, 24, 20], primary, 0.34);
    let text = mix_rgb([244, 247, 244], primary, 0.045);
    let muted = mix_rgb([104, 113, 107], primary, 0.13);
    // Semantic colors keep their meaning but are gently pulled toward the
    // selected accent so the launcher still feels like one coherent theme.
    let danger = mix_rgb([218, 84, 76], primary, 0.12);
    let warning = mix_rgb([238, 184, 76], primary, 0.12);
    let cyan = mix_rgb([74, 202, 218], primary, 0.28);
    let violet = mix_rgb([158, 110, 222], primary, 0.28);
    Some(ThemePaletteValues {
        primary: rgb_hex(primary),
        background: rgb_hex(background),
        panel: rgb_hex(panel),
        surface: rgb_hex(surface),
        border: rgb_hex(border),
        text: rgb_hex(text),
        muted: rgb_hex(muted),
        danger: rgb_hex(danger),
        warning: rgb_hex(warning),
        cyan: rgb_hex(cyan),
        violet: rgb_hex(violet),
    })
}

fn parse_hex_color(value: &str) -> Option<slint::Color> {
    let [r, g, b] = parse_hex_rgb(value)?;
    Some(slint::Color::from_rgb_u8(r, g, b))
}

fn set_palette_fields(ui: &MainWindow, palette: &ThemePaletteValues) {
    ui.set_setting_color_primary(palette.primary.clone().into());
    ui.set_setting_color_background(palette.background.clone().into());
    ui.set_setting_color_panel(palette.panel.clone().into());
    ui.set_setting_color_surface(palette.surface.clone().into());
    ui.set_setting_color_border(palette.border.clone().into());
    ui.set_setting_color_text(palette.text.clone().into());
    ui.set_setting_color_muted(palette.muted.clone().into());
    ui.set_setting_color_danger(palette.danger.clone().into());
    ui.set_setting_color_warning(palette.warning.clone().into());
    ui.set_setting_color_cyan(palette.cyan.clone().into());
    ui.set_setting_color_violet(palette.violet.clone().into());
}

fn apply_theme_palette(ui: &MainWindow, palette: &ThemePaletteValues) {
    let primary = parse_hex_rgb(&palette.primary).unwrap_or([0x70, 0xE0, 0x5A]);
    let background = parse_hex_rgb(&palette.background).unwrap_or([0x04, 0x0B, 0x07]);
    let panel = parse_hex_rgb(&palette.panel).unwrap_or([0x10, 0x22, 0x18]);
    let surface = parse_hex_rgb(&palette.surface).unwrap_or([0x0C, 0x1C, 0x12]);
    let border = parse_hex_rgb(&palette.border).unwrap_or([0x25, 0x4A, 0x2E]);
    let text = parse_hex_rgb(&palette.text).unwrap_or([0xF1, 0xFA, 0xEF]);
    let muted = parse_hex_rgb(&palette.muted).unwrap_or([0x65, 0x79, 0x68]);
    let danger = parse_hex_rgb(&palette.danger).unwrap_or([0xB9, 0x5A, 0x4F]);
    let warning = parse_hex_rgb(&palette.warning).unwrap_or([0xF4, 0xC5, 0x5E]);
    let cyan = parse_hex_rgb(&palette.cyan).unwrap_or([0x5C, 0xC8, 0xD9]);
    let violet = parse_hex_rgb(&palette.violet).unwrap_or([0xA7, 0x77, 0xD7]);

    let background_alt = mix_rgb(background, primary, 0.055);
    let panel_hover = mix_rgb(panel, primary, 0.13);
    let surface_hover = mix_rgb(surface, primary, 0.16);
    let border_strong = mix_rgb(border, primary, 0.34);
    let primary_hover = mix_rgb(primary, [255, 255, 255], 0.12);
    let primary_pressed = mix_rgb(primary, [0, 0, 0], 0.17);
    let text_soft = mix_rgb(text, muted, 0.30);
    let danger_surface = mix_rgb(background, danger, 0.24);
    let danger_hover = mix_rgb(background, danger, 0.34);
    let danger_border = mix_rgb(border, danger, 0.48);
    let luminance = 0.2126 * primary[0] as f32 + 0.7152 * primary[1] as f32 + 0.0722 * primary[2] as f32;
    let primary_text = if luminance >= 145.0 { [5, 10, 7] } else { [248, 250, 248] };

    ui.set_light_controls(0.2126 * background[0] as f32 + 0.7152 * background[1] as f32 + 0.0722 * background[2] as f32 >= 150.0);
    let theme = ui.global::<Theme>();
    theme.set_background(slint::Color::from_rgb_u8(background[0], background[1], background[2]));
    theme.set_background_alt(slint::Color::from_rgb_u8(background_alt[0], background_alt[1], background_alt[2]));
    theme.set_panel(slint::Color::from_rgb_u8(panel[0], panel[1], panel[2]));
    theme.set_panel_hover(slint::Color::from_rgb_u8(panel_hover[0], panel_hover[1], panel_hover[2]));
    theme.set_surface(slint::Color::from_rgb_u8(surface[0], surface[1], surface[2]));
    theme.set_surface_hover(slint::Color::from_rgb_u8(surface_hover[0], surface_hover[1], surface_hover[2]));
    theme.set_border(slint::Color::from_rgb_u8(border[0], border[1], border[2]));
    theme.set_border_strong(slint::Color::from_rgb_u8(border_strong[0], border_strong[1], border_strong[2]));
    theme.set_primary(slint::Color::from_rgb_u8(primary[0], primary[1], primary[2]));
    theme.set_primary_hover(slint::Color::from_rgb_u8(primary_hover[0], primary_hover[1], primary_hover[2]));
    theme.set_primary_pressed(slint::Color::from_rgb_u8(primary_pressed[0], primary_pressed[1], primary_pressed[2]));
    theme.set_primary_text(slint::Color::from_rgb_u8(primary_text[0], primary_text[1], primary_text[2]));
    theme.set_text(slint::Color::from_rgb_u8(text[0], text[1], text[2]));
    theme.set_text_soft(slint::Color::from_rgb_u8(text_soft[0], text_soft[1], text_soft[2]));
    theme.set_muted(slint::Color::from_rgb_u8(muted[0], muted[1], muted[2]));
    theme.set_danger(slint::Color::from_rgb_u8(danger[0], danger[1], danger[2]));
    theme.set_danger_surface(slint::Color::from_rgb_u8(danger_surface[0], danger_surface[1], danger_surface[2]));
    theme.set_danger_hover(slint::Color::from_rgb_u8(danger_hover[0], danger_hover[1], danger_hover[2]));
    theme.set_danger_border(slint::Color::from_rgb_u8(danger_border[0], danger_border[1], danger_border[2]));
    theme.set_warning(slint::Color::from_rgb_u8(warning[0], warning[1], warning[2]));
    theme.set_cyan(slint::Color::from_rgb_u8(cyan[0], cyan[1], cyan[2]));
    theme.set_violet(slint::Color::from_rgb_u8(violet[0], violet[1], violet[2]));
    crate::studio::bridge::sync_colors(ui);
}

fn apply_appearance_to_ui(ui: &MainWindow, appearance: &AppearanceSettings) {
    ui.set_setting_theme_preset(appearance.preset.clone().into());
    let palette = ThemePaletteValues {
        primary: appearance.primary.clone(),
        background: appearance.background.clone(),
        panel: appearance.panel.clone(),
        surface: appearance.surface.clone(),
        border: appearance.border.clone(),
        text: appearance.text.clone(),
        muted: appearance.muted.clone(),
        danger: appearance.danger.clone(),
        warning: appearance.warning.clone(),
        cyan: appearance.cyan.clone(),
        violet: appearance.violet.clone(),
    };
    set_palette_fields(ui, &palette);
    ui.set_setting_background_dim(appearance.background_dim_percent.min(90) as i32);
    ui.set_setting_ui_transparency(appearance.ui_transparency_percent.min(55) as i32);
    ui.global::<Theme>().set_ui_opacity((1.0 - (appearance.ui_transparency_percent.min(55) as f32 / 100.0)).clamp(0.45, 1.0));
    ui.set_setting_background_fit(if appearance.background_fit == "contain" { "contain".into() } else { "cover".into() });
    ui.set_setting_background_path(appearance.background_image_path.clone().into());
    ui.set_custom_background_enabled(appearance.background_image_enabled && !appearance.background_image_path.is_empty());
    apply_theme_palette(ui, &palette);

    if appearance.background_image_enabled && !appearance.background_image_path.is_empty() {
        crate::gallery::load_background_async(ui,PathBuf::from(&appearance.background_image_path));
    } else {
        ui.set_background_load_key("".into());
        ui.set_custom_background(slint::Image::default());
    }
}

fn apply_config_to_ui(ui: &MainWindow, config: &AppConfig) {
    ui.set_setting_parallel_downloads(config.downloads.parallel_downloads as i32);
    ui.set_setting_bandwidth_kib(config.downloads.bandwidth_limit_kib as i32);
    ui.set_setting_lan_skins(config.imlink.lan_skins);
    ui.set_setting_low_power(config.runtime.low_power_while_game_running);
    ui.set_setting_hide_on_launch(config.runtime.minimize_on_launch);
    ui.set_setting_lower_priority(config.runtime.lower_launcher_priority);
    ui.set_setting_pause_scans(config.runtime.pause_background_scans);
    ui.set_setting_restore_after_game(config.runtime.restore_after_game);
    ui.set_setting_provider(config.content.active_provider.clone().into());
    ui.set_setting_curseforge_first(config.content.curseforge_first);
    ui.set_setting_zapret_path(config.network.zapret_path.clone().into());
    ui.set_setting_show_releases(config.versions.show_releases);
    ui.set_setting_show_snapshots(config.versions.show_snapshots);
    ui.set_setting_show_old_beta(config.versions.show_old_beta);
    ui.set_setting_show_old_alpha(config.versions.show_old_alpha);
    ui.set_mirror_label(config.content.active_provider_label().into());
    ui.set_imlink_enabled(config.imlink.enabled);
    ui.set_imlink_show_playing(config.imlink.show_playing);
    ui.set_imlink_show_pack_name(config.imlink.show_pack_name);
    ui.set_imlink_show_session(config.imlink.show_joinable_session);
    ui.set_imlink_network_name(config.imlink.network_name.clone().into());
    ui.set_imlink_port(config.imlink.discovery_port as i32);
    apply_appearance_to_ui(ui, &config.appearance);
}

fn refresh_minecraft_versions_async(
    weak: slint::Weak<MainWindow>,
    show_releases: bool,
    show_snapshots: bool,
    show_old_beta: bool,
    show_old_alpha: bool,
    loader: String,
    version_cache_dir: PathBuf,
) {
    if let Some(ui) = weak.upgrade() {
        ui.set_minecraft_versions_loading(true);
    }
    thread::spawn(move || {
        let result = fetch_minecraft_versions(
            show_releases, show_snapshots, show_old_beta, show_old_alpha, &loader, &version_cache_dir,
        );
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_minecraft_versions_loading(false);
                match result {
                    Ok(items) if !items.is_empty() => {
                        let current = ui.get_create_minecraft().to_string();
                        let next = if items.iter().any(|v| v == &current) { current } else { items[0].clone() };
                        ui.set_minecraft_version_items(ModelRc::from(Rc::new(VecModel::from(items.iter().cloned().map(Into::into).collect::<Vec<slint::SharedString>>()))));
                        ui.set_create_minecraft(next.into());
                        ui.set_status_text(locale::message!("Доступные версии для {} обновлены.", "Available versions for {} updated.", loader_label(&loader)).into());
                    }
                    Ok(_) => ui.set_status_text(locale::text("По выбранным фильтрам версии Minecraft не найдены.", "No Minecraft versions match these filters.").into()),
                    Err(err) => ui.set_status_text(locale::message!("Не удалось обновить список версий Minecraft: {err}", "Could not refresh Minecraft versions: {err}"; err).into()),
                }
            }
        });
    });
}

fn fetch_minecraft_versions(
    show_releases: bool,
    show_snapshots: bool,
    show_old_beta: bool,
    show_old_alpha: bool,
    loader: &str,
    version_cache_dir: &Path,
) -> Result<Vec<String>, String> {
    let _ = fs::create_dir_all(version_cache_dir);
    let client = crate::network::build_client(
        "ImLauncher/0.2.0-beta.13",
        Duration::from_secs(15),
        Duration::from_secs(45),
    )?;

    let manifest_cache = version_cache_dir.join("mojang-version-manifest.json");
    let manifest = match client
        .get("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.json::<serde_json::Value>())
    {
        Ok(value) => {
            if let Ok(bytes) = serde_json::to_vec(&value) { let _ = fs::write(&manifest_cache, bytes); }
            value
        }
        Err(network_error) => {
            let bytes = fs::read(&manifest_cache)
                .map_err(|_| crate::locale::formatted("Mojang manifest: {network_error}; локального кэша версий ещё нет", &[], &[("network_error", format!("{}", network_error))]))?;
            serde_json::from_slice(&bytes)
                .map_err(|e| crate::locale::formatted("Кэш версий Minecraft повреждён: {e}", &[], &[("e", format!("{}", e))]))?
        }
    };

    let supported = fetch_loader_supported_minecraft_versions(&client, loader, version_cache_dir)?;
    let mut out = Vec::new();
    for item in manifest.get("versions").and_then(serde_json::Value::as_array).into_iter().flatten() {
        let Some(id) = item.get("id").and_then(serde_json::Value::as_str) else { continue; };
        let kind = item.get("type").and_then(serde_json::Value::as_str).unwrap_or("release");
        let allowed = match kind {
            "release" => show_releases,
            "snapshot" => show_snapshots,
            "old_beta" => show_old_beta,
            "old_alpha" => show_old_alpha,
            _ => false,
        };
        if allowed && supported.as_ref().is_none_or(|versions| versions.contains(id)) {
            out.push(id.to_string());
        }
    }
    Ok(out)
}

fn loader_label(loader: &str) -> &'static str {
    match loader.to_ascii_lowercase().as_str() {
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        _ => "Vanilla",
    }
}

fn fetch_loader_supported_minecraft_versions(
    client: &reqwest::blocking::Client,
    loader: &str,
    version_cache_dir: &Path,
) -> Result<Option<HashSet<String>>, String> {
    let normalized = loader.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized == "vanilla" || normalized == "minecraft" {
        return Ok(None);
    }
    let cache_file = version_cache_dir.join(format!("loader-{normalized}.json"));
    match fetch_loader_supported_minecraft_versions_network(client, &normalized) {
        Ok(Some(versions)) => {
            let mut serializable: Vec<String> = versions.iter().cloned().collect();
            serializable.sort();
            if let Ok(bytes) = serde_json::to_vec(&serializable) { let _ = fs::write(&cache_file, bytes); }
            Ok(Some(versions))
        }
        Ok(None) => Ok(None),
        Err(network_error) => {
            let bytes = fs::read(&cache_file)
                .map_err(|_| crate::locale::formatted("{network_error}; кэша совместимости {} ещё нет", &[format!("{}", loader_label(&normalized))], &[("network_error", format!("{}", network_error))]))?;
            let cached: Vec<String> = serde_json::from_slice(&bytes)
                .map_err(|e| crate::locale::formatted("Кэш совместимости {} повреждён: {e}", &[format!("{}", loader_label(&normalized))], &[("e", format!("{}", e))]))?;
            Ok(Some(cached.into_iter().collect()))
        }
    }
}

fn fetch_loader_supported_minecraft_versions_network(
    client: &reqwest::blocking::Client,
    loader: &str,
) -> Result<Option<HashSet<String>>, String> {
    match loader.to_ascii_lowercase().as_str() {
        "" | "vanilla" | "minecraft" => Ok(None),
        "fabric" => {
            let values: serde_json::Value = client
                .get("https://meta.fabricmc.net/v2/versions/game")
                .send().map_err(|e| format!("Fabric metadata: {e}"))?
                .error_for_status().map_err(|e| format!("Fabric metadata HTTP: {e}"))?
                .json().map_err(|e| format!("Fabric metadata JSON: {e}"))?;
            Ok(Some(values.as_array().into_iter().flatten()
                .filter_map(|v| v.get("version").and_then(serde_json::Value::as_str).map(str::to_string))
                .collect()))
        }
        "quilt" => {
            let values: serde_json::Value = client
                .get("https://meta.quiltmc.org/v3/versions/game")
                .send().map_err(|e| format!("Quilt metadata: {e}"))?
                .error_for_status().map_err(|e| format!("Quilt metadata HTTP: {e}"))?
                .json().map_err(|e| format!("Quilt metadata JSON: {e}"))?;
            Ok(Some(values.as_array().into_iter().flatten()
                .filter_map(|v| {
                    v.get("version").and_then(serde_json::Value::as_str)
                        .or_else(|| v.as_str())
                        .map(str::to_string)
                })
                .collect()))
        }
        "forge" => {
            let text = metadata_get_text(
                client,
                &[
                    "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
                    "https://files.minecraftforge.net/maven/net/minecraftforge/forge/maven-metadata.xml",
                ],
                crate::locale::tr("список Forge"),
            )?;
            let versions = extract_maven_versions(&text).into_iter()
                .filter_map(|v| v.split_once('-').map(|(mc, _)| mc.to_string()))
                .collect::<HashSet<_>>();
            Ok(Some(versions))
        }
        "neoforge" => {
            let text = metadata_get_text(
                client,
                &["https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml"],
                crate::locale::tr("список NeoForge"),
            )?;
            let mut versions = HashSet::new();
            for raw in extract_maven_versions(&text) {
                let numeric = raw.trim_start_matches(|c: char| !c.is_ascii_digit());
                let mut parts = numeric.split('.');
                let Some(major) = parts.next() else { continue; };
                let Some(minor) = parts.next() else { continue; };
                if major.chars().all(|c| c.is_ascii_digit()) && minor.chars().all(|c| c.is_ascii_digit()) {
                    if minor == "0" { versions.insert(format!("1.{major}")); }
                    versions.insert(format!("1.{major}.{minor}"));
                }
            }
            Ok(Some(versions))
        }
        other => Err(crate::locale::formatted("Неизвестное ядро {other}", &[], &[("other", format!("{}", other))])),
    }
}

fn best_remote_multiserver(
    peers: &crate::imlink::PeerStore,
    server_id: &str,
) -> Option<(String, u16, String, crate::imlink::multiserver::MultiServerAdvert)> {
    let mut best: Option<(String, u16, String, crate::imlink::multiserver::MultiServerAdvert)> = None;
    for peer in peers.snapshot() {
        let Some(port) = peer.presence.multiserver_port else { continue; };
        for advert in &peer.presence.multi_servers {
            if advert.id != server_id { continue; }
            let candidate = (peer.address.ip().to_string(), port, peer.presence.nickname.clone(), advert.clone());
            let replace = best.as_ref().is_none_or(|(_, _, _, current)| {
                (advert.active && !current.active)
                    || (advert.active == current.active && advert.revision > current.revision)
                    || (advert.active == current.active && advert.revision == current.revision && advert.updated_unix > current.updated_unix)
            });
            if replace { best = Some(candidate); }
        }
    }
    best
}

fn populate_multiservers(
    ui: &MainWindow,
    paths: &AppPaths,
    peers: &crate::imlink::PeerStore,
    active_host: Option<&str>,
    runtime: crate::imlink::multiserver::ActiveRuntimeSummary,
    local_nickname: &str,
) {
    use std::collections::HashMap;
    let locals = crate::imlink::multiserver::load_records(paths).unwrap_or_default();
    let mut remote: HashMap<String, (String, u16, String, crate::imlink::multiserver::MultiServerAdvert)> = HashMap::new();
    for peer in peers.snapshot() {
        let Some(port) = peer.presence.multiserver_port else { continue; };
        for advert in &peer.presence.multi_servers {
            let candidate = (peer.address.ip().to_string(), port, peer.presence.nickname.clone(), advert.clone());
            let replace = remote.get(&advert.id).is_none_or(|(_, _, _, current)| {
                (advert.active && !current.active)
                    || (advert.active == current.active && advert.revision > current.revision)
                    || (advert.active == current.active && advert.revision == current.revision && advert.updated_unix > current.updated_unix)
            });
            if replace { remote.insert(advert.id.clone(), candidate); }
        }
    }

    let local_ids: HashSet<String> = locals.iter().map(|record| record.id.clone()).collect();
    let mut rows = Vec::new();
    for record in &locals {
        let remote_row = remote.get(&record.id);
        let local_active = active_host == Some(record.id.as_str());
        let remote_active = remote_row.is_some_and(|(_, _, _, advert)| advert.active);
        let active = local_active || remote_active;
        let ready = if local_active { runtime.ready } else { remote_row.is_some_and(|(_, _, _, advert)| advert.ready) };
        let remote_revision = remote_row.map(|(_, _, _, advert)| advert.revision).unwrap_or(record.revision);
        let update = remote_revision > record.revision && !local_active;
        let status = if active { if ready { crate::locale::tr("ОНЛАЙН") } else { crate::locale::tr("ЗАПУСК") } } else if update { crate::locale::tr("ОБНОВИТЬ") } else { crate::locale::tr("ОФФЛАЙН") };
        let host = if local_active {
            crate::locale::formatted("Хост: {local_nickname} · этот ПК", &[], &[("local_nickname", format!("{}", local_nickname))])
        } else if let Some((_, _, nickname, advert)) = remote_row {
            if advert.active { crate::locale::formatted("Хост: {nickname} · {} игроков", &[format!("{}", advert.players_online)], &[("nickname", format!("{}", nickname))]) }
            else if update { crate::locale::formatted("Доступна ревизия #{} от {nickname}", &[format!("{}", advert.revision)], &[("nickname", format!("{}", nickname))]) }
            else { crate::locale::formatted("Синхронизировано · последний хост {}", &[format!("{}", record.last_host)], &[]) }
        } else {
            crate::locale::formatted("Последний хост: {}", &[format!("{}", if record.last_host.is_empty() { "—" } else { &record.last_host })], &[])
        };
        rows.push(MultiServerCard {
            id: record.id.clone().into(),
            name: record.name.clone().into(),
            meta: crate::locale::formatted("Minecraft {} · {} · рев. #{}", &[format!("{}", record.minecraft), format!("{}", record.loader), format!("{}", record.revision)], &[]).into(),
            detail: host.into(),
            address: remote_row.map(|(address, _, _, _)| address.clone()).unwrap_or_default().into(),
            status: status.into(),
            local: true,
            active,
            ready,
            update_available: update,
            revision: record.revision.min(i32::MAX as u64) as i32,
        });
    }
    for (id, (address, _, nickname, advert)) in &remote {
        if local_ids.contains(id) { continue; }
        let status = if advert.active { if advert.ready { crate::locale::tr("ОНЛАЙН") } else { crate::locale::tr("ЗАПУСК") } } else { crate::locale::tr("В LAN") };
        rows.push(MultiServerCard {
            id: advert.id.clone().into(),
            name: advert.name.clone().into(),
            meta: crate::locale::formatted("Minecraft {} · {} · рев. #{}", &[format!("{}", advert.minecraft), format!("{}", advert.loader), format!("{}", advert.revision)], &[]).into(),
            detail: if advert.active { crate::locale::formatted("Хост: {nickname} · {} игроков", &[format!("{}", advert.players_online)], &[("nickname", format!("{}", nickname))]) } else { crate::locale::formatted("Копия доступна у {nickname} · синхронизация по LAN", &[], &[("nickname", format!("{}", nickname))]) }.into(),
            address: address.clone().into(),
            status: status.into(),
            local: false,
            active: advert.active,
            ready: advert.ready,
            update_available: false,
            revision: advert.revision.min(i32::MAX as u64) as i32,
        });
    }
    rows.sort_by(|a, b| b.active.cmp(&a.active).then_with(|| b.local.cmp(&a.local)).then_with(|| a.name.as_str().to_lowercase().cmp(&b.name.as_str().to_lowercase())));
    ui.set_multi_servers(ModelRc::from(Rc::new(VecModel::from(rows))));

    let selected = ui.get_multi_selected_id().to_string();
    let chosen = if selected.is_empty() {
        locals.first().map(|r| r.id.clone()).or_else(|| remote.keys().next().cloned()).unwrap_or_default()
    } else { selected };
    if !chosen.is_empty() {
        populate_multiserver_detail(ui, paths, peers, &chosen, active_host, runtime, local_nickname);
    } else {
        ui.set_multi_selected_id("".into());
        ui.set_multi_selected_name(crate::locale::tr("MultiServer не выбран").into());
        ui.set_multi_selected_meta(crate::locale::tr("Создай общий сервер или дождись появления друга в LAN.").into());
        ui.set_multi_local_copy(false);
        ui.set_multi_online(false);
        ui.set_multi_update_available(false);
        ui.set_multi_local_revision(0);
        ui.set_multi_remote_revision(0);
        ui.set_multi_status_label("OFFLINE".into());
        ui.set_multi_status_detail(crate::locale::tr("Нет доступных MultiServer.").into());
    }
}

fn populate_multiserver_detail(
    ui: &MainWindow,
    paths: &AppPaths,
    peers: &crate::imlink::PeerStore,
    server_id: &str,
    active_host: Option<&str>,
    runtime: crate::imlink::multiserver::ActiveRuntimeSummary,
    local_nickname: &str,
) {
    let local = crate::imlink::multiserver::load_record(paths, server_id).ok();
    let remote = best_remote_multiserver(peers, server_id);
    ui.set_multi_selected_id(server_id.into());
    if let Some((address, _, _, _)) = &remote { ui.set_multi_selected_address(address.clone().into()); }
    else { ui.set_multi_selected_address("".into()); }

    if let Some(record) = local {
        let server_dir = crate::imlink::multiserver::server_root(paths, server_id);
        let settings = crate::server::builder::load_server_settings(&server_dir);
        let local_active = active_host == Some(server_id);
        let remote_active = remote.as_ref().is_some_and(|(_, _, _, advert)| advert.active);
        let remote_revision = remote.as_ref().map(|(_, _, _, advert)| advert.revision).unwrap_or(record.revision);
        let update_available = remote_revision > record.revision && !local_active;
        let online = local_active || remote_active;
        let ready = if local_active { runtime.ready } else { remote.as_ref().is_some_and(|(_, _, _, advert)| advert.ready) };
        let (host_name, players, uptime) = if local_active {
            (local_nickname.to_string(), runtime.players_online as i32, format_duration(Duration::from_secs(runtime.uptime_seconds)))
        } else if let Some((_, _, nickname, advert)) = &remote {
            if advert.active { (nickname.clone(), advert.players_online as i32, format_duration(Duration::from_secs(advert.uptime_seconds))) }
            else { (record.last_host.clone(), 0, "00:00:00".into()) }
        } else { (record.last_host.clone(), 0, "00:00:00".into()) };

        ui.set_multi_selected_name(record.name.clone().into());
        ui.set_multi_selected_meta(crate::locale::formatted("Minecraft {} · {}{} · сборка {}", &[format!("{}", record.minecraft), format!("{}", record.loader), format!("{}", if record.loader_version.is_empty() { String::new() } else { format!(" {}", record.loader_version) }), format!("{}", record.instance_name)], &[]).into());
        ui.set_multi_selected_instance_id(record.instance_id.clone().into());
        ui.set_multi_local_copy(true);
        ui.set_multi_online(online);
        ui.set_multi_local_host(local_active);
        ui.set_multi_ready(ready);
        ui.set_multi_update_available(update_available);
        ui.set_multi_eula_accepted(crate::server::builder::eula_is_accepted(&server_dir));
        ui.set_multi_local_revision(record.revision.min(i32::MAX as u64) as i32);
        ui.set_multi_remote_revision(remote_revision.min(i32::MAX as u64) as i32);
        ui.set_multi_host_name(if host_name.is_empty() { "—".into() } else { host_name.clone().into() });
        ui.set_multi_port(settings.port as i32);
        ui.set_multi_memory(settings.memory_mb.max(1024) as i32);
        ui.set_multi_max_players(settings.max_players as i32);
        if !local_active { ui.set_multi_players_online(players); ui.set_multi_uptime(uptime.into()); }
        if local_active {
            ui.set_multi_status_label(if ready { crate::locale::tr("ONLINE · ЭТОТ ПК").into() } else { crate::locale::tr("ЗАПУСКАЕТСЯ · ЭТОТ ПК").into() });
            ui.set_multi_status_detail(crate::locale::formatted("Этот компьютер держит host lock · 127.0.0.1:{} · ревизия #{}", &[format!("{}", settings.port), format!("{}", record.revision)], &[]).into());
        } else if remote_active {
            let address = remote.as_ref().map(|(a, _, _, _)| a.as_str()).unwrap_or("?");
            let remote_port = remote.as_ref().map(|(_, _, _, advert)| advert.game_port).unwrap_or(settings.port);
            ui.set_multi_status_label(if ready { crate::locale::tr("ONLINE · У ДРУГА").into() } else { crate::locale::tr("ЗАПУСКАЕТСЯ · У ДРУГА").into() });
            ui.set_multi_status_detail(crate::locale::formatted("Сервер жив на {}:{} · хост {} · локальный запуск заблокирован", &[format!("{}", address), format!("{}", remote_port), format!("{}", if host_name.is_empty() { "друг" } else { &host_name })], &[]).into());
        } else if update_available {
            ui.set_multi_status_label(crate::locale::tr("НУЖНА СИНХРОНИЗАЦИЯ").into());
            ui.set_multi_status_detail(crate::locale::formatted("Локально #{} · в LAN #{}. Сначала получи новую ревизию, затем можно становиться хостом.", &[format!("{}", record.revision), format!("{}", remote_revision)], &[]).into());
        } else {
            ui.set_multi_status_label(crate::locale::tr("OFFLINE · СВОБОДЕН").into());
            ui.set_multi_status_detail(crate::locale::formatted("Никто не хостит. Локальная ревизия #{} готова к запуску.", &[format!("{}", record.revision)], &[]).into());
        }
        ui.set_multi_sync_summary(if update_available {
            crate::locale::formatted("Доступна ревизия #{}; автоматическое слияние двух изменённых миров запрещено.", &[format!("{}", remote_revision)], &[]).into()
        } else if online {
            crate::locale::tr("Пока сервер запущен, мир не синхронизируется: сначала хост корректно остановит Java и опубликует новую ревизию.").into()
        } else {
            crate::locale::tr("Локальная копия синхронизирована. Перед стартом ImLauncher ещё раз проверит друзей в LAN.").into()
        });
    } else if let Some((address, _, nickname, advert)) = remote {
        ui.set_multi_selected_name(advert.name.clone().into());
        ui.set_multi_selected_meta(format!("Minecraft {} · {}{} · {}", advert.minecraft, advert.loader, if advert.loader_version.is_empty() { String::new() } else { format!(" {}", advert.loader_version) }, advert.instance_name).into());
        ui.set_multi_selected_instance_id("".into());
        ui.set_multi_local_copy(false);
        ui.set_multi_online(advert.active);
        ui.set_multi_local_host(false);
        ui.set_multi_ready(advert.ready);
        ui.set_multi_update_available(false);
        ui.set_multi_eula_accepted(false);
        ui.set_multi_local_revision(0);
        ui.set_multi_remote_revision(advert.revision.min(i32::MAX as u64) as i32);
        ui.set_multi_host_name(nickname.clone().into());
        ui.set_multi_port(advert.game_port as i32);
        ui.set_multi_max_players(advert.max_players as i32);
        ui.set_multi_players_online(advert.players_online as i32);
        ui.set_multi_uptime(format_duration(Duration::from_secs(advert.uptime_seconds)).into());
        ui.set_multi_status_label(if advert.active { if advert.ready { "ONLINE · LAN" } else { crate::locale::tr("ЗАПУСКАЕТСЯ · LAN") } } else { crate::locale::tr("ДОСТУПЕН В LAN") }.into());
        ui.set_multi_status_detail(if advert.active {
            crate::locale::formatted("Сервер жив у {nickname} на {address}:{}. Для собственной host-копии синхронизацию делай после остановки сервера.", &[format!("{}", advert.game_port)], &[("nickname", format!("{}", nickname)), ("address", format!("{}", address))]).into()
        } else {
            crate::locale::formatted("У {nickname} доступна стабильная ревизия #{}. Выбери совместимую локальную сборку и синхронизируй.", &[format!("{}", advert.revision)], &[("nickname", format!("{}", nickname))]).into()
        });
        ui.set_multi_sync_summary(crate::locale::tr("Мир будет получен напрямую с компьютера друга; EULA и объём RAM остаются локальными настройками этого ПК.").into());
    }
}

fn matches_friend(friend: &ImLinkFriend, peer: &crate::imlink::Peer) -> bool {
    friend.address == peer.address.ip().to_string() && (friend.profile_id.is_empty() || friend.profile_id == peer.presence.profile_id)
}

fn populate_friends(
    ui: &MainWindow,
    peers: &crate::imlink::PeerStore,
    config: &AppConfig,
    group_selection: &HashSet<String>,
) {
    let snapshot = peers.snapshot();
    let mut rows = Vec::new();
    let mut seen = HashSet::new();

    for peer in snapshot {
        let address = peer.address.ip().to_string();
        seen.insert(address.clone());
        let saved = config.imlink.friends.iter().find(|friend| matches_friend(friend, &peer));
        let pending = config.imlink.pending_friend_requests.iter().find(|request| request.address == address || (!request.profile_id.is_empty() && request.profile_id==peer.presence.profile_id));
        let is_friend = saved.is_some();
        let nickname = if peer.presence.nickname.trim().is_empty() {
            saved.map(|friend| friend.nickname.clone()).unwrap_or_else(|| address.clone())
        } else {
            peer.presence.nickname.clone()
        };
        let status = if is_friend && peer.presence.joinable {
            if peer.presence.playing { crate::locale::tr("Играет · можно подключиться") } else { crate::locale::tr("Сессия доступна") }
        } else if is_friend && peer.presence.playing {
            crate::locale::tr("Играет")
        } else if is_friend {
            crate::locale::tr("Друг онлайн")
        } else if pending.is_some_and(|r|r.delivered) {
            crate::locale::tr("Доставлено · ждёт принятия")
        } else if pending.is_some() {
            crate::locale::tr("Доставка проверяется…")
        } else {
            crate::locale::tr("ImLauncher в сети")
        };
        let mut detail = String::new();
        if !peer.presence.minecraft_version.is_empty() { detail.push_str(&format!("Minecraft {}", peer.presence.minecraft_version)); }
        if !peer.presence.loader.is_empty() {
            if !detail.is_empty() { detail.push_str(" · "); }
            detail.push_str(&peer.presence.loader);
        }
        if detail.is_empty() { detail = if is_friend { crate::locale::tr("Прямой контакт / LAN").into() } else if pending.is_some() { crate::locale::tr("Приглашение отправлено").into() } else { crate::locale::tr("Найден автоматически").into() }; }
        rows.push(FriendCard {
            address: address.clone().into(),
            nickname: nickname.into(),
            status: status.into(),
            detail: detail.into(),
            joinable: peer.presence.joinable && crate::imlink::safe_join_address(&peer).is_some(),
            is_friend,
            online: true,
            group_selected: group_selection.contains(&address),
        });
    }

    for friend in &config.imlink.friends {
        if seen.contains(&friend.address) { continue; }
        rows.push(FriendCard {
            address: friend.address.clone().into(),
            nickname: friend.nickname.clone().into(),
            status: crate::locale::tr("Оффлайн").into(),
            detail: crate::locale::formatted("Сохранённый друг · {}", &[format!("{}", friend.address)], &[]).into(),
            joinable: false,
            is_friend: true,
            online: false,
            group_selected: group_selection.contains(&friend.address),
        });
    }

    for pending in &config.imlink.pending_friend_requests {
        if seen.contains(&pending.address) || config.imlink.friends.iter().any(|friend| friend.address == pending.address) { continue; }
        rows.push(FriendCard {
            address: pending.address.clone().into(),
            nickname: if pending.nickname.is_empty() { pending.address.clone() } else { pending.nickname.clone() }.into(),
            status: crate::locale::tr("Ожидает подтверждения").into(),
            detail: crate::locale::formatted("Приглашение отправлено · {}", &[format!("{}", pending.address)], &[]).into(),
            joinable: false,
            is_friend: false,
            online: false,
            group_selected: false,
        });
    }

    rows.sort_by(|a, b| {
        b.is_friend.cmp(&a.is_friend)
            .then_with(|| b.online.cmp(&a.online))
            .then_with(|| a.nickname.as_str().to_lowercase().cmp(&b.nickname.as_str().to_lowercase()))
    });
    ui.set_panorama_friends_online(rows.iter().any(|row| row.is_friend && row.online));
    ui.set_friends(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn select_friend_in_ui(ui: &MainWindow, peers: &crate::imlink::PeerStore, config: &AppConfig, address: &str) {
    let saved = config.imlink.friends.iter().find(|friend| friend.address == address);
    let pending = config.imlink.pending_friend_requests.iter().find(|request| request.address == address);
    let Some(peer) = peers.snapshot().into_iter().find(|p| p.address.ip().to_string() == address) else {
        if let Some(friend) = saved {
            ui.set_friend_selected_address(address.into());
            ui.set_friend_selected_name(friend.nickname.clone().into());
            ui.set_friend_selected_status(crate::locale::tr("Оффлайн · ImLauncher сейчас не отвечает").into());
            ui.set_friend_selected_detail(crate::locale::tr("Контакт сохранён. Чат отправляет сообщения только когда друг онлайн; история текущего запуска остаётся локально.").into());
            ui.set_friend_selected_joinable(false);
            ui.set_friend_selected_is_friend(true);
            ui.set_friend_selected_minecraft("—".into());
            ui.set_friend_selected_loader("—".into());
            ui.set_friend_selected_pack("—".into());
            ui.set_friend_selected_mods("0".into());
            ui.set_friend_selected_session(crate::locale::tr("Оффлайн").into());
        } else if let Some(request) = pending {
            ui.set_friend_selected_address(address.into());
            ui.set_friend_selected_name(if request.nickname.is_empty() { address.into() } else { request.nickname.clone().into() });
            ui.set_friend_selected_status(crate::locale::tr("Ожидает подтверждения").into());
            ui.set_friend_selected_detail(crate::locale::tr("Приглашение уже отправлено. После принятия контакт автоматически станет другом.").into());
            ui.set_friend_selected_joinable(false);
            ui.set_friend_selected_is_friend(false);
            ui.set_friend_selected_minecraft("—".into());
            ui.set_friend_selected_loader("—".into());
            ui.set_friend_selected_pack("—".into());
            ui.set_friend_selected_mods("0".into());
            ui.set_friend_selected_session(crate::locale::tr("Ожидание").into());
        } else {
            ui.set_friend_selected_address("".into());
            ui.set_friend_selected_name(crate::locale::tr("Игрок недоступен").into());
            ui.set_friend_selected_status(crate::locale::tr("Устройство больше не отвечает.").into());
            ui.set_friend_selected_detail(crate::locale::tr("Нажми «Обновить», чтобы перечитать список.").into());
            ui.set_friend_selected_joinable(false);
            ui.set_friend_selected_is_friend(false);
            ui.set_friend_selected_minecraft("—".into());
            ui.set_friend_selected_loader("—".into());
            ui.set_friend_selected_pack("—".into());
            ui.set_friend_selected_mods("0".into());
            ui.set_friend_selected_session(crate::locale::tr("Закрыта").into());
        }
        return;
    };
    let is_friend = saved.is_some_and(|friend| matches_friend(friend, &peer));
    let p = &peer.presence;
    let status = if p.joinable { crate::locale::tr("Можно подключиться") } else if p.playing { crate::locale::tr("Сейчас играет") } else if is_friend { crate::locale::tr("Друг онлайн") } else { crate::locale::tr("Найден в LAN") };
    let pack = if p.pack_id.is_empty() { crate::locale::tr("Не указана").to_string() } else { p.pack_id.chars().take(24).collect() };
    let loader = if p.loader.is_empty() { "—".to_string() } else if p.loader_version.is_empty() { p.loader.clone() } else { format!("{} {}", p.loader, p.loader_version) };
    let version = if p.minecraft_version.is_empty() { "—" } else { p.minecraft_version.as_str() };
    let target = crate::imlink::safe_join_address(&peer).unwrap_or_else(|| crate::locale::tr("сессия закрыта").into());
    let session = if let Some(world) = p.world_name.as_deref() {
        crate::locale::formatted("Мир: {world}", &[], &[("world", format!("{}", world))])
    } else if let Some(server) = p.server_address.as_deref() {
        crate::locale::formatted("Сервер: {server}", &[], &[("server", format!("{}", server))])
    } else if p.joinable { crate::locale::tr("Открытая сессия").into() } else if p.playing { crate::locale::tr("Играет приватно").into() } else { crate::locale::tr("Закрыта").into() };
    ui.set_friend_selected_address(address.into());
    ui.set_friend_selected_name(p.nickname.clone().into());
    ui.set_friend_selected_status(status.into());
    ui.set_friend_selected_detail(crate::locale::formatted("Адрес: {address} · подключение: {target}", &[], &[("address", format!("{}", address)), ("target", format!("{}", target))]).into());
    ui.set_friend_selected_minecraft(version.into());
    ui.set_friend_selected_loader(loader.into());
    ui.set_friend_selected_pack(pack.into());
    ui.set_friend_selected_mods(p.mod_count.to_string().into());
    ui.set_friend_selected_session(session.into());
    ui.set_friend_selected_joinable(p.joinable && crate::imlink::safe_join_address(&peer).is_some());
    ui.set_friend_selected_is_friend(is_friend);
}

fn populate_groups(ui: &MainWindow, config: &AppConfig) {
    let rows: Vec<GroupCard> = config.imlink.groups.iter().map(|group| GroupCard {
        id: group.id.clone().into(),
        name: group.name.clone().into(),
        detail: crate::locale::formatted("{} участников · P2P", &[format!("{}", group.members.len() + 1)], &[]).into(),
    }).collect();
    ui.set_groups(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn populate_current_chat(ui: &MainWindow, social: &crate::imlink::social::SocialState) {
    let group_id = ui.get_selected_group_id().to_string();
    let friend = ui.get_friend_selected_address().to_string();
    let conversation = if !group_id.is_empty() {
        format!("group:{group_id}")
    } else if !friend.is_empty() && ui.get_friend_selected_is_friend() {
        format!("friend:{friend}")
    } else {
        String::new()
    };
    let rows: Vec<ChatLine> = if conversation.is_empty() {
        Vec::new()
    } else {
        social.chat_snapshot(&conversation).into_iter().map(|message| ChatLine {
            author: if message.outgoing { crate::locale::formatted("Вы · {}", &[format!("{}", message.delivery)], &[]).into() } else { message.sender_nickname.into() },
            text: message.text.into(),
            outgoing: message.outgoing,
        }).collect()
    };
    ui.set_chat_lines(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn populate_social_request(ui: &MainWindow, request: Option<&crate::imlink::social::IncomingSocialRequest>) {
    if let Some(request) = request {
        let new_request=ui.get_incoming_social_id().as_str()!=request.request_id;
        let visible=ui.get_social_snoozed_id().as_str()!=request.request_id;
        ui.set_incoming_social_visible(visible);
        if new_request&&visible{let _=ui.show();}
        ui.set_incoming_social_id(request.request_id.clone().into());
        ui.set_incoming_social_kind(request.kind.clone().into());
        ui.set_incoming_social_sender(request.sender_nickname.clone().into());
        ui.set_incoming_social_address(request.sender_ip.to_string().into());
        ui.set_incoming_social_detail(request.detail.clone().into());
        ui.set_incoming_social_group_id(request.group_id.clone().into());
        ui.set_incoming_social_group_name(request.group_name.clone().into());
    } else {
        ui.set_incoming_social_visible(false);
        ui.set_incoming_social_id("".into());
        ui.set_incoming_social_kind("".into());
        ui.set_incoming_social_sender("".into());
        ui.set_incoming_social_address("".into());
        ui.set_incoming_social_detail("".into());
        ui.set_incoming_social_group_id("".into());
        ui.set_incoming_social_group_name("".into());
    }
}

fn upsert_imlink_friend(config: &mut AppConfig, address: &str, nickname: &str, profile_id: &str) {
    let by_identity = !profile_id.is_empty();
    if let Some(friend) = config.imlink.friends.iter_mut().find(|friend| friend.address == address || (by_identity && friend.profile_id == profile_id)) {
        if friend.address != address {
            for group in &mut config.imlink.groups {
                for member in &mut group.members {
                    if member.address == friend.address { member.address = address.to_owned(); }
                }
            }
        }
        friend.address = address.to_string();
        friend.nickname = nickname.chars().take(48).collect();
        if by_identity { friend.profile_id = profile_id.to_string(); }
        return;
    }
    let added_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    config.imlink.friends.push(ImLinkFriend {
        address: address.to_string(),
        nickname: nickname.chars().take(48).collect(),
        profile_id: profile_id.to_string(),
        added_unix,
    });
}

fn reconcile_friend_addresses(
    config: &mut AppConfig,
    peers: &crate::imlink::PeerStore,
    social: &crate::imlink::social::SocialState,
    moved: &mut Vec<(String, String)>,
) -> bool {
    let mut changed = false;
    for peer in peers.verified_snapshot() {
        let profile_id = peer.presence.profile_id.trim();
        if profile_id.is_empty() { continue; }
        let address = peer.address.ip().to_string();
        if config.imlink.friends.iter().any(|f| f.address == address && f.profile_id != profile_id) {
            continue;
        }
        if let Some(friend) = config.imlink.friends.iter_mut().find(|friend| !friend.profile_id.is_empty() && friend.profile_id == profile_id) {
            if friend.address != address {
                let old = friend.address.clone();
                if let Ok(ip) = old.parse() { social.move_contact(ip, peer.address.ip()); }
                moved.push((old.clone(), address.clone()));
                friend.address = address.clone();
                for group in &mut config.imlink.groups {
                    for member in &mut group.members {
                        if member.address == old { member.address = address.clone(); }
                    }
                }
                changed = true;
            }
            if !peer.presence.nickname.trim().is_empty() && friend.nickname != peer.presence.nickname {
                friend.nickname = peer.presence.nickname.chars().take(48).collect();
                changed = true;
            }
        }
    }
    changed
}

#[test]
fn imlink_friend_address_and_trust_change_only_after_tcp_verification() {
    use crate::imlink::{Peer, PeerStore, Presence, social::SocialState};
    let mut cfg = AppConfig::default();
    let state = SocialState::default();
    let peers = PeerStore::default();
    let old = "26.1.2.3".parse().unwrap();
    let new = "100.80.1.2".parse().unwrap();
    state.trust_contact(old, "alice");
    upsert_imlink_friend(&mut cfg, &old.to_string(), "Alice", "alice");
    let presence = Presence { nickname: "Alice".into(), profile_id: "alice".into(), ..Default::default() };
    let mut moved = Vec::new();
    peers.upsert(Peer { address: std::net::SocketAddr::new(new, 48888), presence: presence.clone(), last_seen: std::time::Instant::now() });
    assert!(!reconcile_friend_addresses(&mut cfg, &peers, &state, &mut moved));
    assert!(state.is_trusted_peer(old) && !state.can_share_with(new));
    peers.upsert_direct(new, presence);
    assert!(reconcile_friend_addresses(&mut cfg, &peers, &state, &mut moved));
    assert!(!state.can_share_with(old) && state.is_trusted_peer(new));
    assert!(state.can_share_profile(new, "alice") && !state.can_share_profile(new, "wrong"));
    state.untrust_peer(new);
    assert!(!state.can_share_profile(new, "alice"));
    assert_eq!(cfg.imlink.friends[0].address, new.to_string());
    assert_eq!(moved, vec![(old.to_string(), new.to_string())]);
}

fn local_ip_for_peer(peer: std::net::IpAddr) -> Option<std::net::IpAddr> {
    let bind = match peer {
        std::net::IpAddr::V4(_) => "0.0.0.0:0",
        std::net::IpAddr::V6(_) => "[::]:0",
    };
    let socket = std::net::UdpSocket::bind(bind).ok()?;
    socket.connect(std::net::SocketAddr::new(peer, 9)).ok()?;
    socket.local_addr().ok().map(|addr| addr.ip())
}

fn populate_incoming_world_offer(
    ui: &MainWindow,
    offer: Option<&crate::imlink::world_share::IncomingWorldOffer>,
) {
    if let Some(offer) = offer {
        ui.set_incoming_world_offer_visible(true);
        ui.set_incoming_world_offer_id(offer.offer_id.clone().into());
        ui.set_incoming_world_offer_sender(offer.sender_nickname.clone().into());
        ui.set_incoming_world_offer_name(offer.world_name.clone().into());
        ui.set_incoming_world_offer_detail(
            crate::locale::formatted("{} · {} файлов · LAN", &[format!("{}", format_bytes(offer.total_size)), format!("{}", offer.file_count)], &[]).into(),
        );
    } else {
        ui.set_incoming_world_offer_visible(false);
        ui.set_incoming_world_offer_id("".into());
        ui.set_incoming_world_offer_sender("".into());
        ui.set_incoming_world_offer_name("".into());
        ui.set_incoming_world_offer_detail("".into());
    }
}

fn peer_join_target(peers: &crate::imlink::PeerStore, address: &str) -> Option<String> {
    peers.snapshot().into_iter()
        .find(|p| p.address.ip().to_string() == address)
        .and_then(|p| crate::imlink::safe_join_address(&p))
}


fn refresh_screenshot_gallery_async(weak: slint::Weak<MainWindow>, paths: AppPaths) {
    crate::gallery::refresh(weak,paths);
}

fn collect_screenshot_entries(paths: &AppPaths) -> Vec<ScreenshotEntry> {
    let mut rows = Vec::new();
    for instance in load_instances(paths).unwrap_or_default() {
        let screenshots_dir = instance.game_dir.join("screenshots");
        let Ok(entries) = fs::read_dir(&screenshots_dir) else { continue; };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || !is_supported_screenshot(&path) { continue; }
            let Ok(metadata) = entry.metadata() else { continue; };
            let modified = metadata.modified().ok();
            let modified_unix = modified
                .and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|value| value.as_secs())
                .unwrap_or_default();
            let date_label = modified
                .map(|value| chrono::DateTime::<chrono::Local>::from(value).format("%d.%m.%Y %H:%M").to_string())
                .unwrap_or_else(|| crate::locale::tr("дата неизвестна").into());
            let thumbnail_path = cache_screenshot_thumbnail(&paths.cache, &path);
            rows.push(ScreenshotEntry {
                title: entry.file_name().to_string_lossy().to_string(),
                instance_name: instance.name.clone(),
                detail: format!("{} • {}", date_label, format_bytes(metadata.len())),
                path,
                thumbnail_path,
                modified_unix,
            });
        }
    }
    rows.sort_by(|a, b| {
        b.modified_unix.cmp(&a.modified_unix)
            .then_with(|| a.instance_name.to_lowercase().cmp(&b.instance_name.to_lowercase()))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    rows
}

fn is_supported_screenshot(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|value| value.to_str()).map(|value| value.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp")
    )
}

fn cache_screenshot_thumbnail(cache_root: &Path, source: &Path) -> Option<PathBuf> {
    use sha1::{Digest, Sha1};

    let source_metadata = fs::metadata(source).ok()?;
    let source_modified = source_metadata.modified().ok();
    let thumb_dir = cache_root.join("screenshots");
    fs::create_dir_all(&thumb_dir).ok()?;

    let mut hasher = Sha1::new();
    hasher.update(source.to_string_lossy().as_bytes());
    let key = hex::encode(hasher.finalize());
    let destination = thumb_dir.join(format!("{key}.png"));

    let cached_is_fresh = destination.metadata().ok().and_then(|metadata| {
        let cached_modified = metadata.modified().ok()?;
        Some(match source_modified {
            Some(source_modified) => cached_modified >= source_modified,
            None => true,
        })
    }).unwrap_or(false);
    if cached_is_fresh { return Some(destination); }

    let image = crate::gallery::bounded_image(source).ok()?;
    let thumbnail = image.thumbnail(360, 202);
    let temporary = thumb_dir.join(format!("{key}-{}.tmp.png",uuid::Uuid::new_v4()));
    if thumbnail.save_with_format(&temporary, image::ImageFormat::Png).is_err() {
        let _ = fs::remove_file(&temporary);
        return None;
    }
    if fs::rename(&temporary, &destination).is_err() {
        let _ = fs::remove_file(&destination);
        if fs::rename(&temporary, &destination).is_err() {
            let _ = fs::remove_file(&temporary);
            return None;
        }
    }
    Some(destination)
}

fn focus_panorama(ui: &MainWindow, id: &str) {
    if let Some(index) = ui.get_library_all_items().iter().position(|row| row.id.as_str() == id) {
        ui.set_panorama_index(index as i32);
    }
}

fn library_meta(instance: &Instance) -> slint::SharedString {
    let ver = instance.loader_version.as_deref().map(str::trim)
        .filter(|v| !v.is_empty() && *v != "unknown")
        .map(|v| format!(" {v}")).unwrap_or_default();
    format!("Minecraft {} • {}{ver}", instance.minecraft_version, instance.loader.label()).into()
}

fn populate_instances(ui: &MainWindow, paths: &AppPaths) {
    let loaded=match crate::core::config::read_instances_report(paths){
        Ok(report)=>{ui.set_library_load_warning(if report.issues.is_empty(){"".into()}else{locale::message!("Не удалось прочитать записей: {}. Данные сохранены; проверь папку библиотеки.", "Could not read {} entries. Check the library folder.",report.issues.len()).into()});report.instances},
        Err(e)=>{ui.set_library_load_warning(locale::message!("Не удалось открыть папку библиотеки: {e}", "Could not open library folder: {e}"; e).into());vec![]}
    };
    let defaults=AppConfig::load_or_create(paths).map(|c|c.game).unwrap_or_default();
    let physical=crate::system_memory_mb();
    let mut rows: Vec<InstanceCard> = loaded.iter().map(|i| {
        let launch = crate::performance::effective_with_defaults(i,&defaults,physical);
        InstanceCard {
            id: i.id.to_string().into(),
            title: i.name.clone().into(),
            meta: library_meta(i),
            detail: locale::message!("{} МБ RAM • {} модов", "{} MB RAM • {} mods", launch.max_memory_mb, i.mods.len()).into(),
            accent: i.loader.accent().into(),
            icon: load_image_or_default(i.icon_path.as_deref()),
            cover: slint::Image::default(),
        }
    }).collect();
    crate::gallery::prepare_covers(paths, &mut rows);
    let mut selected = ui.get_panorama_id().to_string();
    if selected.is_empty() {
        selected = fs::read_to_string(paths.cache.join("last-played-id")).unwrap_or_default();
    }
    let position = rows.iter().position(|row| row.id.as_str() == selected)
        .or_else(|| rows.iter().position(|row| row.id == ui.get_active_instance_id()))
        .unwrap_or(0);
    if !loaded.iter().any(|i| i.id.to_string() == ui.get_active_instance_id().as_str()) {
        ui.set_active_instance_id("".into());
        ui.set_active_instance_name(locale::text("Сборка не выбрана", "No instance selected").into());
        ui.set_active_instance_meta("".into());
        ui.set_active_instance_cover(slint::Image::default());
        if let Some(first) = loaded.get(position) {
            ui.set_active_instance_id(first.id.to_string().into());
            ui.set_active_instance_name(first.name.clone().into());
            ui.set_active_instance_meta(locale::message!("Minecraft {} • {} • {} модов", "Minecraft {} • {} • {} mods", first.minecraft_version, first.loader.label(), first.mods.len()).into());
            ui.set_active_instance_cover(rows[position].cover.clone());
        }
    }
    let selector_names: Vec<slint::SharedString> = loaded.iter().map(|i| i.name.clone().into()).collect();
    ui.set_instance_selector_items(ModelRc::from(Rc::new(VecModel::from(selector_names))));
    ui.set_library_all_items(ModelRc::from(Rc::new(VecModel::from(rows))));
    ui.set_panorama_index(position as i32);
    ui.invoke_request_panorama(ui.get_panorama_id());
    populate_instances_filtered(ui,paths,ui.get_library_query().as_str(),ui.get_library_loader_filter().as_str());
}

fn populate_instance_detail(ui: &MainWindow, paths: &AppPaths, instance_id: &str) {
    let weak=ui.as_weak();let paths=paths.clone();let id=instance_id.to_string();
    thread::spawn(move || {
        let result=crate::instance_view::prepare(&paths,&id, |_|true);
        let _=slint::invoke_from_event_loop(move || {
            if let Some(ui)=weak.upgrade(){
                if ui.get_active_instance_id().as_str()!=id{return;}
                match result {Ok(detail)=>apply_instance_detail(&ui,&paths,detail),Err(error)=>ui.set_status_text(locale::message!("Не удалось обновить сборку: {error}", "Could not refresh instance: {error}"; error).into())}
            }
        });
    });
}

fn apply_instance_detail(ui:&MainWindow,paths:&AppPaths,detail:crate::instance_view::Detail) {
    let crate::instance_view::Detail{instance,launch,pending:pending_queue,mods:display_mods,resources,shaders,worlds,cover,profile_name,server}=detail;
    let old=ui.get_library_all_items();
    let rows=(0..old.row_count()).filter_map(|n|old.row_data(n)).map(|mut card|{if card.id.as_str()==instance.id.to_string(){card.title=instance.name.clone().into();card.meta=library_meta(&instance);card.detail=locale::message!("{} МБ RAM • {} модов", "{} MB RAM • {} mods",launch.max_memory_mb,instance.mods.len()).into();}card}).collect::<Vec<_>>();
    ui.set_library_all_items(ModelRc::from(Rc::new(VecModel::from(rows))));
    populate_instances_filtered(ui,paths,ui.get_library_query().as_str(),ui.get_library_loader_filter().as_str());
    let pending_count=pending_queue.items.len();
    crate::enhancements::set_performance_ui(ui,&launch,false);
    ui.set_launch_use_defaults(instance.launch.use_launcher_settings);
    let cover = crate::instance_view::image(cover);
    ui.set_active_instance_cover(if cover.size().width > 0 { cover } else {
        ui.get_library_all_items().iter().find(|row| row.id.as_str() == instance.id.to_string())
            .map(|row| row.cover).unwrap_or_default()
    });
    ui.set_active_instance_id(instance.id.to_string().into());
    ui.set_active_instance_name(instance.name.clone().into());
    ui.set_active_instance_meta(locale::message!(
        "Minecraft {} • {}{} • {} модов{} • {} МБ RAM", "Minecraft {} • {}{} • {} mods{} • {} MB RAM",
        instance.minecraft_version,
        instance.loader.label(),
        instance.loader_version.as_deref().map(|v| format!(" {v}")).unwrap_or_default(),
        instance.mods.len(),
        if pending_count > 0 { locale::message!(" • {pending_count} в очереди", " • {pending_count} queued"; pending_count) } else { String::new() },
        launch.max_memory_mb,
    ).into());
    ui.set_active_instance_path(instance.game_dir.to_string_lossy().to_string().into());
    ui.set_search_minecraft(instance.minecraft_version.clone().into());
    ui.set_search_loader(instance.loader.modrinth_slug().unwrap_or("").into());

    let mut mods = installed_mod_cards(display_mods);
    for item in pending_queue.items.iter().filter(|item| item.project_type == "mod") {
        mods.push(InstalledModCard {
            file_name: "".into(),
            disabled: false,
            title: item.title.clone().into(),
            version: crate::locale::tr("Скачается перед следующим запуском").into(),
            meta: crate::locale::tr("Ожидает в очереди контента").into(),
            project_id: item.project_id.clone().into(),
            pending: true,
            icon: load_image_or_default(cached_project_icon(&paths.cache, &catalog_icon_key(&item.project_id)).as_deref()),
        });
    }
    ui.set_installed_mods_all(ModelRc::from(Rc::new(VecModel::from(mods))));
    populate_installed_mods_filtered(ui,ui.get_installed_mod_query().as_str());

    let mut resourcepacks = crate::instance_view::file_cards(resources);
    for item in pending_queue.items.iter().filter(|item| item.project_type == "resourcepack") {
        resourcepacks.push(FileCard {
            name: item.title.clone().into(),
            detail: crate::locale::tr("В очереди • скачается перед следующим запуском").into(),
            project_id: item.project_id.clone().into(),
            pending: true,
            icon: load_image_or_default(cached_project_icon(&paths.cache, &item.project_id).as_deref()),
        });
    }
    ui.set_resourcepacks(ModelRc::from(Rc::new(VecModel::from(resourcepacks))));

    let mut shaderpacks = crate::instance_view::file_cards(shaders);
    for item in pending_queue.items.iter().filter(|item| item.project_type == "shader") {
        shaderpacks.push(FileCard {
            name: item.title.clone().into(),
            detail: crate::locale::tr("В очереди • скачается перед следующим запуском").into(),
            project_id: item.project_id.clone().into(),
            pending: true,
            icon: load_image_or_default(cached_project_icon(&paths.cache, &item.project_id).as_deref()),
        });
    }
    ui.set_shaderpacks(ModelRc::from(Rc::new(VecModel::from(shaderpacks))));
    refresh_catalog_states_for_instance(ui, &instance, &pending_queue);
    let world_rows = crate::instance_view::file_cards(worlds);
    let world_names: Vec<slint::SharedString> = world_rows.iter().map(|item| item.name.clone()).collect();
    ui.set_world_name_items(ModelRc::from(Rc::new(VecModel::from(world_names))));
    if ui.get_incoming_world_choice().is_empty() {
        if let Some(first) = world_rows.first() { ui.set_incoming_world_choice(first.name.clone()); }
    }
    ui.set_worlds(ModelRc::from(Rc::new(VecModel::from(world_rows))));

    ui.set_launch_min_memory(launch.min_memory_mb as i32);
    ui.set_launch_max_memory(launch.max_memory_mb as i32);
    ui.set_launch_ignore_memory_limit(launch.allow_unsafe_memory);
    ui.set_launch_width(launch.resolution_width as i32);
    ui.set_launch_height(launch.resolution_height as i32);
    ui.set_launch_fullscreen(launch.fullscreen);
    ui.set_launch_java_mode(launch.java_mode.into());
    ui.set_launch_java_path(launch.java_path.map(|p| p.to_string_lossy().to_string()).unwrap_or_default().into());
    let recommended_java = crate::runtime::java::recommended_major_for_minecraft(&instance.minecraft_version);
    ui.set_launch_java_recommendation(crate::locale::formatted("Для Minecraft {} рекомендуется Java {}. В режиме Авто ImLauncher хранит отдельный runtime и установит его при необходимости.", &[format!("{}", instance.minecraft_version), format!("{}", recommended_java)], &[]).into());
    ui.set_launch_gc_preset(launch.gc_preset.into());
    ui.set_launch_profile_name(profile_name.into());

    if let Some((server_dir,eula,settings))=server {
        ui.set_server_path(server_dir.to_string_lossy().to_string().into());
        ui.set_server_eula_accepted(eula);
        ui.set_server_memory(settings.memory_mb.max(1024) as i32);
        ui.set_server_port(settings.port as i32);
        ui.set_server_max_players(settings.max_players as i32);
    } else {
        ui.set_server_path("".into());
        ui.set_server_eula_accepted(false);
        ui.set_server_running(false);
        ui.set_server_log_tail("".into());
        ui.set_server_ready(false);
        ui.set_server_players_online(0);
        ui.set_server_player_list(crate::locale::tr("Никого нет").into());
        ui.set_server_player_names(crate::locale::tr("Нет игроков").into());
    }
}

fn scan_simple_dir(game_dir:&Path,dir:&Path,kind:&str,cache_root:&Path,namespace:&str)->Vec<FileCard> {
    crate::instance_view::file_cards(crate::instance_view::files(game_dir,dir,kind,cache_root,namespace))
}

fn registry_project_icon_for_path(
    registry: &ContentRegistry,
    game_dir: &Path,
    path: &Path,
    cache_root: &Path,
) -> Option<PathBuf> {
    let relative = path.strip_prefix(game_dir).ok()?.to_string_lossy().replace('\\', "/");
    registry.items.iter()
        .find(|item| item.files.iter().any(|file| file.eq_ignore_ascii_case(&relative)))
        .and_then(|item| cached_project_icon(cache_root, &item.project_id))
}

fn scan_worlds(dir:&Path,cache_root:&Path)->Vec<FileCard> {
    crate::instance_view::file_cards(crate::instance_view::worlds(dir,cache_root))
}


fn hydrate_external_pack_icons(
    paths: &AppPaths,
    content: crate::core::config::ContentSettings,
    instance_id: &str,
) -> Result<usize, String> {
    let instances = load_instances(paths).map_err(|e| e.to_string())?;
    let Some(instance) = instances.into_iter().find(|item| item.id.to_string() == instance_id) else {
        return Ok(0);
    };
    let provider = ModrinthProvider::new(content);
    let mut registry = ContentRegistry::load(&instance.game_dir);
    let mut updated = 0usize;

    for (project_type, folder, namespace) in [
        ("resourcepack", "resourcepacks", "resourcepack"),
        ("shader", "shaderpacks", "shader"),
    ] {
        let dir = instance.game_dir.join(folder);
        let Ok(entries) = fs::read_dir(&dir) else { continue; };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() { continue; }
            if cache_pack_icon(&path, &paths.cache, namespace).is_some() { continue; }
            let relative = path.strip_prefix(&instance.game_dir).ok()
                .map(|value| value.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if let Some(existing_project_id) = registry.items.iter()
                .find(|item| item.files.iter().any(|file| file.eq_ignore_ascii_case(&relative)))
                .map(|item| item.project_id.clone())
            {
                if cached_project_icon(&paths.cache, &existing_project_id).is_some() { continue; }
                if let Ok(project) = provider.project_info(&existing_project_id) {
                    if let Some(url) = project.icon_url.as_deref() {
                        if cache_catalog_icon(&provider, paths, &project.id, url).is_ok() { updated += 1; }
                    }
                }
                continue;
            }

            let hash = match ModrinthProvider::sha512_path(&path) {
                Ok(hash) => hash,
                Err(_) => continue,
            };
            let Some(version) = provider.version_from_sha512(&hash)? else { continue; };
            let project = match provider.project_info(&version.project_id) {
                Ok(project) => project,
                Err(_) => continue,
            };
            if let Some(url) = project.icon_url.as_deref() {
                let _ = cache_catalog_icon(&provider, paths, &project.id, url);
            }
            registry.record(
                &project.id,
                project_type,
                &project.title,
                vec![path.clone()],
                &instance.game_dir,
            );
            updated += 1;
        }
    }

    if updated > 0 { registry.save(&instance.game_dir)?; }
    Ok(updated)
}

fn populate_instances_filtered(ui: &MainWindow, _paths: &AppPaths, query: &str, loader_filter: &str) {
    let query=query.trim().to_lowercase();let filter=loader_filter.trim().to_lowercase();
    let rows=ui.get_library_all_items().iter().filter(|row|{
        let text=format!("{} {}",row.title,row.meta).to_lowercase();
        let loader=row.meta.split(['•', '·']).nth(1).and_then(|part| part.split_whitespace().next()).unwrap_or_default().to_ascii_lowercase();
        (query.is_empty()||text.contains(&query)) && (filter.is_empty()||filter=="all"||filter=="все"||loader==filter)
    }).collect::<Vec<_>>();
    ui.set_instances(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn populate_installed_mods_filtered(ui: &MainWindow, query: &str) {
    let needle = query.trim().to_lowercase();
    let rows = ui.get_installed_mods_all().iter().filter(|item| {
        needle.is_empty() || format!("{} {} {} {} {}", item.title, item.version, item.meta, item.file_name, item.project_id)
            .to_lowercase().contains(&needle)
    }).collect::<Vec<_>>();
    ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn populate_import_items(ui: &MainWindow, items: &[Instance], selected: &HashSet<String>) {
    ui.set_import_selected_count(items.iter().filter(|i|selected.contains(&i.id.to_string())).count() as i32);
    let rows: Vec<ImportInstanceCard> = items.iter().map(|instance| {
        let key = instance.id.to_string();
        ImportInstanceCard {
            key: key.clone().into(),
            title: instance.name.clone().into(),
            meta: format!(
                "Minecraft {} • {}{}{}",
                instance.minecraft_version,
                instance.loader.label(),
                instance.loader_version.as_deref().map(|v| format!(" {v}")).unwrap_or_default(),
                if instance.minecraft_version == "unknown" || instance.loader == LoaderKind::Unknown { " • проверь параметры" } else { locale::text(" • определено автоматически", " • detected automatically") },
            ).into(),
            path: instance.game_dir.to_string_lossy().to_string().into(),
            selected: selected.contains(&key),
            minecraft: instance.minecraft_version.clone().into(),
            loader: instance.loader.label().into(),
            loader_version: instance.loader_version.clone().unwrap_or_else(|| "auto".into()).into(),
        }
    }).collect();
    ui.set_import_items(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn format_migration_analysis(analysis: &crate::content::repair::MigrationAnalysis, target: &str) -> String {
    let mut lines = vec![crate::locale::formatted(
        "Minecraft {target}: переносимо {} из {} модов. Не переносимо: {}.",
        &[analysis.transferable().to_string(), analysis.items.len().to_string(), analysis.blocked().to_string()],
        &[("target", target.to_string())],
    )];
    if analysis.transferable() > 0 {
        lines.push("".into());
        lines.push(crate::locale::tr("✓ ПЕРЕНОСИМО:").into());
        for item in analysis.items.iter().filter(|item| item.compatible) {
            lines.push(format!("  ✓ {} → {}", item.name, item.target_version.as_deref().unwrap_or(crate::locale::tr("совместимая версия"))));
        }
    }
    if analysis.blocked() > 0 {
        lines.push("".into());
        lines.push(crate::locale::tr("✕ НЕ ПЕРЕНОСИМО:").into());
        for item in analysis.items.iter().filter(|item| !item.compatible) {
            lines.push(format!("  ✕ {} — {}", item.name, item.reason));
        }
    }
    lines.join("\n")
}

static CATALOG_GENERATION: AtomicU64 = AtomicU64::new(0);

fn catalog_is_installed(registry: &ContentRegistry, titles: &HashSet<String>, project: &str, title: &str, kind: &str) -> bool {
    use crate::content::curseforge::project_id;
    registry.contains(project, kind)
        || (kind == "mod" && project_id(project).is_none() && titles.contains(&title.to_ascii_lowercase())
            && !registry.items.iter().any(|entry| entry.title.eq_ignore_ascii_case(title) && project_id(&entry.project_id).is_some()))
}

fn fetch_catalog_async(
    weak: slint::Weak<MainWindow>,
    config: Arc<Mutex<AppConfig>>,
    paths: AppPaths,
    query: String,
    minecraft: String,
    loader: String,
    project_type: String,
    category: String,
    sort: String,
    environment: String,
    offset: u32,
    append: bool,
    active_instance_id: String,
) {
    use crate::content::{curseforge, modrinth::SearchResponse};
    const LIMIT: u32 = 30;
    let key = serde_json::to_string(&(&query,&minecraft,&loader,&project_type,&category,&sort,&environment,&active_instance_id)).unwrap_or_default();
    let Some(ui) = weak.upgrade() else { return; };
    if append && ui.get_catalog_request_key().as_str() != key { ui.set_catalog_loading(false); return; }
    let modrinth_enabled = !append || ui.get_catalog_modrinth_more();
    let curseforge_enabled = project_type == "mod" && (!append || ui.get_catalog_curseforge_more())
        && curseforge::supports_filters(&category, &environment);
    let cf_offset = if append { ui.get_catalog_curseforge_offset().max(0) as u32 } else { 0 };
    if !append {
        ui.set_catalog_request_key(key.clone().into());
        ui.set_catalog_items(ModelRc::default());
        ui.set_catalog_offset(0);
        ui.set_catalog_curseforge_offset(0);
        ui.set_catalog_has_more(false);
        ui.set_catalog_scroll_y(0.0);
    }
    ui.set_catalog_error("".into());
    ui.set_catalog_loading(true);
    let generation = if append { CATALOG_GENERATION.load(Ordering::SeqCst) } else { CATALOG_GENERATION.fetch_add(1, Ordering::SeqCst) + 1 };
    thread::spawn(move || {
        let content = config.lock().expect("config lock").content.clone();
        let cf_first = content.curseforge_first;
        let provider = ModrinthProvider::new(content);
        let installed_context = load_instances(&paths).unwrap_or_default().into_iter()
            .find(|instance| instance.id.to_string() == active_instance_id)
            .map(|instance| {
                let registry = ContentRegistry::load(&instance.game_dir);
                let queue = PendingContentQueue::load(&instance.game_dir);
                let mod_titles = instance.mods.iter().map(|m| m.display_name.to_ascii_lowercase()).collect::<HashSet<_>>();
                (registry, queue, mod_titles)
            });
        let (mr, cf) = thread::scope(|scope| {
            let other = scope.spawn(|| {
                if !curseforge_enabled { return None; }
                match curseforge::Provider::configured() {
                    Ok(Some(client)) => Some(client.search(&query, &minecraft, &loader, &category, &sort, cf_offset, LIMIT)),
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                }
            });
            let official = modrinth_enabled.then(|| provider.search_projects_page(
                &query, &minecraft, &loader, &project_type, &category, &sort, &environment, offset, LIMIT,
            ));
            (official, other.join().unwrap_or_else(|_| Some(Err("CurseForge: search worker failed.".into()))))
        });
        let next_page = |result: &Option<Result<SearchResponse, String>>, offset: u32| {
            result.as_ref().and_then(|result| result.as_ref().ok()).map_or((offset, false), |page| {
                let count = page.hits.len() as u32;
                let next = offset.saturating_add(count);
                (next, count > 0 && (if page.total_hits == 0 { count >= LIMIT } else { u64::from(next) < page.total_hits }))
            })
        };
        let (next_mr, mr_more) = next_page(&mr, offset);
        let (next_cf, cf_more) = next_page(&cf, cf_offset);
        let success = [&mr, &cf].into_iter().any(|page| matches!(page, Some(Ok(_))));
        let errors = [&mr, &cf].into_iter().flatten().filter_map(|result| result.as_ref().err())
            .cloned().collect::<Vec<_>>().join(" · ");
        let mut pages = [mr, cf];
        if cf_first { pages.swap(0, 1); }
        let projects = pages.into_iter().flatten().filter_map(Result::ok)
            .flat_map(|page| page.hits).collect::<Vec<_>>();
        let rows = projects.iter().map(|project| {
            let installed = installed_context.as_ref().is_some_and(|(registry, _, mod_titles)| {
                catalog_is_installed(registry, mod_titles, &project.project_id, &project.title, &project_type)
            });
            let pending = installed_context.as_ref().is_some_and(|(_, queue, _)| queue.contains(&project.project_id, &project_type));
            let source = if curseforge::project_id(&project.project_id).is_some() { "CurseForge" } else { "Modrinth" };
            let identity = if project.slug.trim().is_empty() || project.author.trim().is_empty() {
                String::new()
            } else {
                format!("{}\n{}", project.slug.trim().to_lowercase(), project.author.trim().to_lowercase())
            };
            let icon_key = catalog_icon_key(&project.project_id);
            CatalogCardData {
                title: project.title.clone(),
                description: project.description.clone(),
                meta: format!("{source} · {}", crate::locale::formatted(
                    "{} загрузок • {}", &[format_number(project.downloads), content_type_label(&project.project_type).into()], &[],
                )),
                project_id: project.project_id.clone(),
                project_type: project.project_type.clone(),
                icon_path: cached_project_icon(&paths.cache, &icon_key),
                installed, pending, identity, website: project.website.clone(), external_only: project.external_only,
            }
        }).collect::<Vec<_>>();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return; };
            if generation != CATALOG_GENERATION.load(Ordering::SeqCst) || ui.get_catalog_request_key().as_str() != key { return; }
            ui.set_catalog_loading(false);
            ui.set_catalog_offset(next_mr as i32);
            ui.set_catalog_curseforge_offset(next_cf as i32);
            ui.set_catalog_modrinth_more(mr_more);
            ui.set_catalog_curseforge_more(cf_more);
            ui.set_catalog_has_more(mr_more || cf_more);
            if !success && !errors.is_empty() {
                ui.set_catalog_error(errors.clone().into());
                let err = errors;
                ui.set_status_text(locale::message!("Каталог недоступен: {err}", "Catalog unavailable: {err}"; err).into());
                return;
            }
            let previous = if append { ui.get_catalog_items().iter().collect() } else { Vec::new() };
            let incoming = rows.into_iter().map(|row| CatalogCard {
                title: row.title.into(), description: row.description.into(), meta: row.meta.into(),
                project_id: row.project_id.into(), project_type: row.project_type.into(),
                icon: load_image_or_default(row.icon_path.as_deref()), installed: row.installed, pending: row.pending,
                identity: row.identity.into(), website: row.website.into(), external_only: row.external_only,
            });
            let rows = merge_catalog_rows(previous.into_iter().chain(incoming), cf_first);
            let next_offset = rows.len();
            ui.set_catalog_items(ModelRc::new(VecModel::from(rows)));
            ui.set_status_text(if errors.is_empty() {
                crate::locale::formatted("Каталог: загружено {next_offset} результатов.", &[], &[("next_offset", next_offset.to_string())]).into()
            } else { errors.into() });
            hydrate_catalog_icons_async(weak.clone(), provider, paths, projects, generation, key);
        });
    });
}

fn catalog_icon_key(project_id: &str) -> String {
    crate::content::curseforge::project_id(project_id).map_or_else(|| project_id.to_owned(), |id| format!("curseforge-{id}"))
}

fn merge_catalog_rows(rows: impl IntoIterator<Item = CatalogCard>, cf_first: bool) -> Vec<CatalogCard> {
    let mut ids = HashSet::new();
    let mut identities = std::collections::HashMap::<slint::SharedString, usize>::new();
    let mut merged = Vec::<CatalogCard>::new();
    let prefer = |row: &CatalogCard| {
        let cf = crate::content::curseforge::project_id(row.project_id.as_str()).is_some();
        (row.installed || row.pending, !row.external_only, cf == cf_first)
    };
    for row in rows {
        if !ids.insert(row.project_id.clone()) { continue; }
        if !row.identity.is_empty() {
            if let Some(&index) = identities.get(&row.identity) {
                let current = &mut merged[index];
                let kind = |row: &CatalogCard| crate::content::curseforge::project_id(row.project_id.as_str()).is_some();
                if kind(current) != kind(&row) {
                    if prefer(&row) > prefer(current) { *current = row; }
                    continue;
                }
            } else {
                identities.insert(row.identity.clone(), merged.len());
            }
        }
        merged.push(row);
    }
    merged
}

fn hydrate_catalog_icons_async(weak: slint::Weak<MainWindow>, provider: ModrinthProvider, paths: AppPaths,
    projects: Vec<crate::content::modrinth::SearchHit>, generation: u64, key: String) {
    thread::spawn(move || {
        for project in projects {
            if generation != CATALOG_GENERATION.load(Ordering::SeqCst) { return; }
            let Some(url) = project.icon_url.as_deref() else { continue; };
            let Ok(icon) = cache_catalog_icon(&provider,&paths,&catalog_icon_key(&project.project_id),url) else { continue; };
            let weak=weak.clone();let key=key.clone();
            let _=slint::invoke_from_event_loop(move || {
                let Some(ui)=weak.upgrade() else {return;};
                if generation!=CATALOG_GENERATION.load(Ordering::SeqCst)||ui.get_catalog_request_key().as_str()!=key{return;}
                let model=ui.get_catalog_items();
                for index in 0..model.row_count() {
                    if let Some(mut row)=model.row_data(index) {
                        if row.project_id.as_str()==project.project_id {
                            row.icon=load_image_or_default(Some(&icon));model.set_row_data(index,row);break;
                        }
                    }
                }
            });
        }
    });
}

fn refresh_catalog_states_for_instance(
    ui: &MainWindow,
    instance: &Instance,
    queue: &PendingContentQueue,
) {
    let registry = ContentRegistry::load(&instance.game_dir);
    let mod_titles = instance.mods.iter()
        .map(|item| item.display_name.to_ascii_lowercase())
        .collect::<HashSet<_>>();
    let current = ui.get_catalog_items();
    let mut rows = Vec::with_capacity(current.row_count());
    for index in 0..current.row_count() {
        if let Some(mut row) = current.row_data(index) {
            let project_id = row.project_id.as_str();
            let project_type = row.project_type.as_str();
            row.pending = queue.contains(project_id, project_type);
            row.installed = catalog_is_installed(&registry, &mod_titles, project_id, row.title.as_str(), project_type);
            rows.push(row);
        }
    }
    ui.set_catalog_items(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn mark_catalog_project_state(ui: &MainWindow, project: &str, installed: bool, pending: bool) {
    let model = ui.get_catalog_items();
    for (index, mut row) in model.iter().enumerate() {
        if row.project_id.as_str() == project && (row.installed != installed || row.pending != pending) {
            row.installed = installed;
            row.pending = pending;
            model.set_row_data(index, row);
        }
    }
}

fn content_queue_busy(ui: &MainWindow) -> bool {
    ui.get_project_install_busy() || !ui.get_content_operation_project().is_empty()
        || (ui.get_launch_busy() && !ui.get_minecraft_running())
}

fn update_queued_content_row(ui: &MainWindow, project: &str, kind: &str, title: Option<&str>) {
    mark_catalog_project_state(ui, project, false, title.is_some());
    if kind == "mod" {
        let mut model = ui.get_installed_mods_all();
        if model.as_any().downcast_ref::<VecModel<InstalledModCard>>().is_none() {
            model = ModelRc::new(VecModel::from(model.iter().collect::<Vec<_>>()));
            ui.set_installed_mods_all(model.clone());
        }
        let rows = model.as_any().downcast_ref::<VecModel<InstalledModCard>>().unwrap();
        if let Some(i) = model.iter().position(|row| row.pending && row.project_id.as_str() == project) {
            rows.remove(i);
        }
        if let Some(title) = title {
            let icon = ui.get_catalog_items().iter().find(|row| row.project_id.as_str() == project)
                .map(|row| row.icon).unwrap_or_default();
            rows.push(InstalledModCard {
                title: title.into(),
                version: locale::tr("Скачается перед следующим запуском").into(),
                meta: locale::tr("Ожидает в очереди контента").into(),
                project_id: project.into(), pending: true, icon,
                ..Default::default()
            });
        }
        populate_installed_mods_filtered(ui, ui.get_installed_mod_query().as_str());
    } else {
        let model = if kind == "shader" { ui.get_shaderpacks() } else { ui.get_resourcepacks() };
        if let Some(rows) = model.as_any().downcast_ref::<VecModel<FileCard>>() {
            if let Some(i) = model.iter().position(|row| row.pending && row.project_id.as_str() == project) {
                rows.remove(i);
            }
        }
    }
}

fn installed_mod_cards(rows: Vec<crate::instance_view::ModRow>) -> Vec<InstalledModCard> {
    rows.into_iter().map(|row| {
        let m=row.item;
        InstalledModCard {
            file_name: m.file_name.clone().into(),
            disabled: crate::content::toggle::is_disabled(&m.file_name),
            title: m.display_name.clone().into(),
            version: m.display_version.as_ref().map(|v| locale::message!("Версия {v}", "Version {v}"; v)).unwrap_or_else(|| locale::text("Версия из metadata не определена", "Version not found in metadata").into()).into(),
            meta: format!("{}{}{} • {}",if crate::content::toggle::is_disabled(&m.file_name){locale::text("Отключён · ", "Disabled · ")}else{""},if m.project_id.is_some(){"Modrinth · "}else{""},m.environment.label(),m.file_name).into(),
            project_id: m.project_id.clone().unwrap_or_default().into(),
            pending: false,
            icon: crate::instance_view::image(row.icon),
        }
    }).collect()
}

fn update_primary_profile_identity(paths: &AppPaths, nickname: &str, model: &str) -> Result<OfflineProfile, String> {
    let mut profile = crate::cosmetics::ensure_primary_profile(paths, nickname).map_err(|e| e.to_string())?;
    let changed = profile.name != nickname || profile.cosmetics.model != model;
    profile.name = nickname.to_string();
    profile.cosmetics.model = if model == "slim" { "slim".into() } else { "wide".into() };
    if changed { crate::cosmetics::touch_revision(&mut profile.cosmetics); }
    crate::cosmetics::save_primary_profile(paths, &profile).map_err(|e| e.to_string())?;
    Ok(profile)
}

fn refresh_profile_ui(ui: &MainWindow, paths: &AppPaths) {
    PROFILE_UI_REQUEST.fetch_add(1,Ordering::SeqCst);
    PROFILE_MODEL_REQUEST.fetch_add(1,Ordering::SeqCst);
    let profile = match crate::cosmetics::ensure_primary_profile(paths, "Player") {
        Ok(profile) => profile,
        Err(err) => {
            ui.set_status_text(locale::message!("Не удалось загрузить профиль: {err}", "Could not load profile: {err}"; err).into());
            return;
        }
    };
    ui.set_profile_model(profile.cosmetics.model.clone().into());
    ui.set_launch_profile_name(profile.name.clone().into());
    ui.set_imlink_network_name(profile.name.clone().into());

    if profile.cosmetics.skin_hash.is_empty() {
        ui.set_profile_skin_preview(slint::Image::default());
        ui.set_profile_head_preview(slint::Image::default());
        ui.set_profile_skin_summary(crate::locale::tr("Скин не выбран").into());
    } else {
        let preview = crate::cosmetics::generate_skin_preview(paths, &profile.cosmetics.skin_hash, profile.cosmetics.model == "slim").ok();
        let head = crate::cosmetics::generate_skin_head_preview(paths, &profile.cosmetics.skin_hash).ok();
        ui.set_profile_skin_preview(load_image_or_default(preview.as_deref()));
        ui.set_profile_head_preview(load_image_or_default(head.as_deref()));
        ui.set_profile_skin_summary(crate::locale::tr("Скин выбран").into());
    }

    let preview_options = crate::cosmetics::render3d::PreviewOptions {
        yaw: ui.get_profile_preview_yaw(),
        pitch: ui.get_profile_preview_pitch(),
        zoom_percent: ui.get_profile_preview_zoom(),
    };
    let model_preview = crate::cosmetics::render3d::render_profile_preview(paths, &profile, preview_options).ok();
    ui.set_profile_model_preview(load_image_or_default(model_preview.as_deref()));
}

fn refresh_profile_ui_async(ui:&MainWindow,paths:AppPaths) {
    let ticket=PROFILE_UI_REQUEST.fetch_add(1,Ordering::SeqCst)+1;
    let model_ticket=PROFILE_MODEL_REQUEST.fetch_add(1,Ordering::SeqCst)+1;
    let options=crate::cosmetics::render3d::PreviewOptions{yaw:ui.get_profile_preview_yaw(),pitch:ui.get_profile_preview_pitch(),zoom_percent:ui.get_profile_preview_zoom()};
    let weak=ui.as_weak();
    thread::spawn(move || {
        let result=(|| -> Result<_,String> {
            let profile=crate::cosmetics::ensure_primary_profile(&paths,"Player").map_err(|e|e.to_string())?;
            let skin=(!profile.cosmetics.skin_hash.is_empty()).then(||crate::cosmetics::generate_skin_preview(&paths,&profile.cosmetics.skin_hash,profile.cosmetics.model=="slim").ok()).flatten();
            let head=(!profile.cosmetics.skin_hash.is_empty()).then(||crate::cosmetics::generate_skin_head_preview(&paths,&profile.cosmetics.skin_hash).ok()).flatten();
            let model=crate::cosmetics::render3d::render_profile_preview(&paths,&profile,options).ok();
            Ok((profile,crate::instance_view::Pixels::read(skin.as_deref(),512),crate::instance_view::Pixels::read(head.as_deref(),128),crate::instance_view::Pixels::read(model.as_deref(),512)))
        })();
        let _=slint::invoke_from_event_loop(move || {
            if PROFILE_UI_REQUEST.load(Ordering::SeqCst)!=ticket{return;}
            if let Some(ui)=weak.upgrade(){
                match result {
                    Ok((profile,skin,head,model))=>{
                        ui.set_launch_profile_name(profile.name.clone().into());ui.set_imlink_network_name(profile.name.into());
                        ui.set_profile_model(profile.cosmetics.model.into());
                        ui.set_profile_skin_summary(if profile.cosmetics.skin_hash.is_empty(){crate::locale::tr("Скин не выбран")}else{crate::locale::tr("Скин выбран")}.into());
                        ui.set_profile_skin_preview(crate::instance_view::image(skin));ui.set_profile_head_preview(crate::instance_view::image(head));
                        if PROFILE_MODEL_REQUEST.load(Ordering::SeqCst)==model_ticket{ui.set_profile_model_preview(crate::instance_view::image(model));}
                    },
                    Err(error)=>ui.set_status_text(locale::message!("Профиль: {error}", "Profile: {error}"; error).into()),
                }
            }
        });
    });
}

fn load_image_or_default(path: Option<&Path>) -> slint::Image {
    path.filter(|path|path.is_file()).and_then(|path| slint::Image::load_from_path(path).ok()).unwrap_or_default()
}

fn cache_catalog_icons_parallel(
    provider: &ModrinthProvider,
    paths: &AppPaths,
    hits: &[crate::content::modrinth::SearchHit],
) -> Vec<Option<PathBuf>> {
    if hits.is_empty() { return Vec::new(); }
    let hits = Arc::new(hits.to_vec());
    let results = Arc::new(Mutex::new(vec![None; hits.len()]));
    let next = Arc::new(AtomicUsize::new(0));
    let workers = hits.len().min(8);
    thread::scope(|scope| {
        for _ in 0..workers {
            let hits = Arc::clone(&hits);
            let results = Arc::clone(&results);
            let next = Arc::clone(&next);
            let provider = provider.clone();
            let paths = paths.clone();
            scope.spawn(move || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= hits.len() { break; }
                let project = &hits[index];
                let path = project.icon_url.as_deref()
                    .and_then(|url| cache_catalog_icon(&provider, &paths, &project.project_id, url).ok());
                if let Ok(mut guard) = results.lock() { guard[index] = path; }
            });
        }
    });
    match Arc::try_unwrap(results) {
        Ok(mutex) => mutex.into_inner().unwrap_or_default(),
        Err(shared) => shared.lock().map(|items| items.clone()).unwrap_or_default(),
    }
}

fn cache_catalog_icon(
    provider: &ModrinthProvider,
    paths: &AppPaths,
    project_id: &str,
    url: &str,
) -> Result<PathBuf, String> {
    let icons = paths.cache.join("icons");
    fs::create_dir_all(&icons).map_err(|e| e.to_string())?;
    let clean_url = url.split('?').next().unwrap_or(url);
    let ext = Path::new(clean_url).extension().and_then(|v| v.to_str())
        .map(|v| v.to_ascii_lowercase())
        .filter(|v| matches!(v.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "ico" | "svg"))
        .unwrap_or_else(|| "png".into());
    let safe_id: String = project_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let destination = icons.join(format!("{safe_id}.{ext}"));
    if !destination.is_file() {
        provider.download_verified(url, None, None, &destination)?;
    }
    Ok(destination)
}

fn create_native_instance(
    paths: &AppPaths,
    name: &str,
    minecraft: &str,
    loader_text: &str,
    requested_loader_version: &str,
) -> Result<Instance, String> {
    validate_minecraft_version(minecraft)?;
    let loader = LoaderKind::from_text(loader_text);
    if loader == LoaderKind::Unknown {
        return Err(crate::locale::tr("Неизвестный загрузчик. Выбери Vanilla, Fabric, Quilt, Forge или NeoForge.").into());
    }
    let loader_version = resolve_created_loader_version(&loader, minecraft, requested_loader_version)?;
    let id = uuid::Uuid::new_v4();
    let game_dir = paths.instances.join(id.to_string()).join("game");
    for dir in ["mods", "config", "resourcepacks", "shaderpacks", "saves"] {
        fs::create_dir_all(game_dir.join(dir)).map_err(|e| e.to_string())?;
    }
    let mut launch = LaunchSettings::default();
    launch.max_memory_mb = 4096;
    let instance = Instance {
        id,
        name: name.to_string(),
        minecraft_version: minecraft.to_string(),
        loader,
        loader_version,
        game_dir,
        icon_path: None,
        java_path: None,
        memory_mb: 4096,
        launch,
        source: InstanceSource::Native,
        mods: Vec::new(),
    };
    save_instance(paths, &instance).map_err(|e| e.to_string())?;
    Ok(instance)
}

fn validate_minecraft_version(minecraft: &str) -> Result<(), String> {
    let client = crate::network::build_client(
        "ImLauncher/0.2.0-beta.13 ",
        Duration::from_secs(15),
        Duration::from_secs(45),
    )?;
    let manifest: serde_json::Value = client
        .get("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")
        .send().map_err(|e| crate::locale::formatted("Не удалось проверить manifest Mojang: {e}", &[], &[("e", format!("{}", e))]))?
        .error_for_status().map_err(|e| crate::locale::formatted("Manifest Mojang вернул ошибку: {e}", &[], &[("e", format!("{}", e))]))?
        .json().map_err(|e| e.to_string())?;
    let exists = manifest.get("versions").and_then(serde_json::Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.get("id").and_then(serde_json::Value::as_str) == Some(minecraft)));
    if exists { Ok(()) } else { Err(crate::locale::formatted("Minecraft {minecraft} не найден в официальном manifest", &[], &[("minecraft", format!("{}", minecraft))])) }
}

fn resolve_created_loader_version(loader: &LoaderKind, minecraft: &str, requested: &str) -> Result<Option<String>, String> {
    let requested = requested.trim();
    if *loader == LoaderKind::Vanilla {
        return Ok(None);
    }
    if !requested.is_empty() && !requested.eq_ignore_ascii_case("auto") {
        return Ok(Some(requested.to_string()));
    }
    match loader {
        LoaderKind::Fabric | LoaderKind::Quilt => Ok(None),
        LoaderKind::Forge => latest_forge_loader(minecraft).map(Some),
        LoaderKind::NeoForge => latest_neoforge_loader(minecraft).map(Some),
        _ => Err(crate::locale::tr("Невозможно подобрать loader для этой сборки").into()),
    }
}

fn metadata_client() -> Result<reqwest::blocking::Client, String> {
    crate::network::build_client(
        "ImLauncher/0.2.0-beta.13 ",
        Duration::from_secs(15),
        Duration::from_secs(60),
    )
}

fn fetch_loader_versions(loader: &LoaderKind, minecraft: &str) -> Result<Vec<String>, String> {
    let client = metadata_client()?;
    let mut versions: Vec<String> = match loader {
        LoaderKind::Fabric | LoaderKind::Quilt => {
            let base = if *loader == LoaderKind::Fabric {
                "https://meta.fabricmc.net/v2/versions/loader"
            } else {
                "https://meta.quiltmc.org/v3/versions/loader"
            };
            let url = format!("{base}/{}", urlencoding::encode(minecraft));
            let response: serde_json::Value = client.get(url).send().map_err(|e| e.to_string())?
                .error_for_status().map_err(|e| e.to_string())?
                .json().map_err(|e| e.to_string())?;
            response.as_array().ok_or_else(|| crate::locale::tr("Список версий загрузчика имеет неверный формат").to_string())?
                .iter().filter_map(|value| value.get("loader").and_then(|v| v.get("version"))
                    .or_else(|| value.get("version")).and_then(serde_json::Value::as_str).map(str::to_string))
                .collect()
        }
        LoaderKind::Forge => {
            let xml = metadata_get_text(&client, &[
                "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
                "https://files.minecraftforge.net/maven/net/minecraftforge/forge/maven-metadata.xml",
            ], crate::locale::tr("версии Forge"))?;
            let prefix = format!("{minecraft}-");
            extract_maven_versions(&xml).into_iter().rev()
                .filter_map(|value| value.strip_prefix(&prefix).map(str::to_string)).collect()
        }
        LoaderKind::NeoForge => {
            let xml = metadata_get_text(&client, &[
                "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml",
            ], crate::locale::tr("версии NeoForge"))?;
            let parts: Vec<&str> = minecraft.split('.').collect();
            if parts.first().copied() != Some("1") || parts.len() < 3 {
                return Err(crate::locale::formatted("Для Minecraft {minecraft} не определена ветка NeoForge", &[], &[("minecraft", format!("{}", minecraft))]));
            }
            let prefix = format!("{}.{}.", parts[1], parts[2]);
            extract_maven_versions(&xml).into_iter().rev()
                .filter(|value| value.starts_with(&prefix)).collect()
        }
        _ => return Err(crate::locale::tr("У этой сборки нет обновляемого загрузчика").into()),
    };
    let mut seen = std::collections::HashSet::new();
    versions.retain(|value| seen.insert(value.clone()));
    if versions.is_empty() { return Err(crate::locale::formatted("Не найдены версии {} для Minecraft {minecraft}", &[format!("{}", loader.label())], &[("minecraft", format!("{}", minecraft))])); }
    Ok(versions)
}

fn latest_forge_loader(minecraft: &str) -> Result<String, String> {
    let client = metadata_client()?;
    let text = metadata_get_text(
        &client,
        &[
            "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
            "https://files.minecraftforge.net/maven/net/minecraftforge/forge/maven-metadata.xml",
        ],
        crate::locale::tr("список Forge"),
    )?;
    let prefix = format!("{minecraft}-");
    let versions = extract_maven_versions(&text);
    versions.into_iter().rev().find_map(|value| value.strip_prefix(&prefix).map(str::to_string))
        .ok_or_else(|| crate::locale::formatted("Для Minecraft {minecraft} не найдена версия Forge", &[], &[("minecraft", format!("{}", minecraft))]))
}

fn latest_neoforge_loader(minecraft: &str) -> Result<String, String> {
    let client = metadata_client()?;
    let text = metadata_get_text(
        &client,
        &["https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml"],
        crate::locale::tr("список NeoForge"),
    )?;
    let parts: Vec<&str> = minecraft.split('.').collect();
    if parts.first().copied() != Some("1") || parts.len() < 2 {
        return Err(crate::locale::formatted("Не удалось сопоставить Minecraft {minecraft} с веткой NeoForge", &[], &[("minecraft", format!("{}", minecraft))]));
    }
    let prefix = if parts.len() >= 3 { format!("{}.{}.", parts[1], parts[2]) } else { format!("{}.", parts[1]) };
    extract_maven_versions(&text).into_iter().rev().find(|value| value.starts_with(&prefix))
        .ok_or_else(|| crate::locale::formatted("Для Minecraft {minecraft} не найдена совместимая ветка NeoForge", &[], &[("minecraft", format!("{}", minecraft))]))
}

fn metadata_get_text(_client: &reqwest::blocking::Client, urls: &[&str], label: &str) -> Result<String, String> {
    let mut errors=vec![];
    let sources=urls.iter().flat_map(|url|crate::network::metadata_sources(url)).collect::<Vec<_>>();
    for attempt in 0..2 {
        for url in &sources {
            crate::downloads::check()?;
            match crate::network::stream::bytes(url,"ImLauncher",&[],&[],None,16*1024*1024) {
                Ok(reply) if reply.status==200=>match String::from_utf8(reply.body){Ok(text)=>{crate::network::installer::record_success(url);return Ok(text)},Err(error)=>errors.push(error.to_string())},
                Ok(reply)=>errors.push(format!("{url}: HTTP {}",reply.status)),
                Err(error)=>{if crate::downloads::is_cancelled_error(&error){return Err(error);}errors.push(error);}
            }
        }
        if attempt==0 {thread::sleep(Duration::from_millis(500));}
    }
    Err(crate::locale::formatted("Не удалось получить {label}. {}", &[format!("{}", errors.join(" | "))], &[("label", format!("{}", label))]))
}

fn extract_maven_versions(xml: &str) -> Vec<String> {
    let Ok(re) = regex::Regex::new(r"<version>\s*([^<]+?)\s*</version>") else { return Vec::new(); };
    re.captures_iter(xml).filter_map(|c| c.get(1).map(|v| v.as_str().trim().to_string())).collect()
}

#[cfg(windows)]
fn system_memory_mb() -> u64 {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    unsafe {
        let mut state: MEMORYSTATUSEX = zeroed();
        state.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut state) != 0 {
            return (state.ullTotalPhys / (1024 * 1024)).max(4096);
        }
    }
    16 * 1024
}

#[cfg(not(windows))]
fn system_memory_mb() -> u64 {
    16 * 1024
}

fn format_duration(value: Duration) -> String {
    let total = value.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn parse_server_tps(log_tail: &str) -> Option<f32> {
    let patterns = [
        r"(?i)TPS(?: from last .*?)?:\s*\*?([0-9]+(?:\.[0-9]+)?)",
        r"(?i)TPS:\s*([0-9]+(?:\.[0-9]+)?)",
    ];
    for pattern in patterns {
        let Ok(re) = regex::Regex::new(pattern) else { continue; };
        if let Some(value) = re.captures_iter(log_tail).last()
            .and_then(|capture| capture.get(1))
            .and_then(|value| value.as_str().parse::<f32>().ok())
        {
            return Some(value.clamp(0.0, 1000.0));
        }
    }
    None
}

fn server_install_progress(message: &str) -> (i32, &'static str) {
    let lower = crate::locale::classification_text(message).to_lowercase();
    if lower.contains("java") && (lower.contains("скач") || lower.contains("download")) {
        (34, crate::locale::tr("Подготовка Java runtime"))
    } else if lower.contains("vanilla") || lower.contains("server.jar") {
        (48, crate::locale::tr("Подготовка Minecraft server"))
    } else if lower.contains("fabric") || lower.contains("quilt") {
        (62, crate::locale::tr("Установка loader server profile"))
    } else if lower.contains("forge") || lower.contains("neoforge") || lower.contains("installer") {
        (70, crate::locale::tr("Установка Forge / NeoForge server runtime"))
    } else if lower.contains("готов") || lower.contains("ready") {
        (92, crate::locale::tr("Финальная проверка server runtime"))
    } else {
        (42, crate::locale::tr("Подготовка server runtime"))
    }
}

fn launch_progress_for_message(message: &str, previous: i32) -> i32 {
    let lower = crate::locale::classification_text(message).to_lowercase();
    let base = if lower.contains("очередь контента") { (previous + 3).clamp(5, 24) }
        else if lower.contains("скачиваем ") && previous < 25 { (previous + 1).min(24) }
        else if lower.contains("проверяем minecraft") { 26 }
        else if lower.contains("java") && lower.contains("загрузка runtime") { 34 }
        else if lower.contains("java") && lower.contains("распаковываем runtime") { 38 }
        else if lower.contains("java") && lower.contains("установлена") { 40 }
        else if lower.contains("client.jar") { 32 }
        else if lower.contains("готовим fabric") || lower.contains("готовим quilt") { 44 }
        else if lower.contains("готовим forge") || lower.contains("готовим neoforge") { 46 }
        else if lower.contains("скачиваем installer") { 52 }
        else if lower.contains("запускаем официальный") { 60 }
        else if lower.contains(" installer:") { (previous + 2).min(74) }
        else if lower.contains("installer завершён") { 76 }
        else if lower.contains("библиотеки") || lower.contains("native") { 82 }
        else if lower.contains("assets") {
            let asset_percent = message.split('•').find_map(|part| {
                let trimmed = part.trim().trim_end_matches('%');
                trimmed.parse::<i32>().ok()
            });
            asset_percent.map(|value| 84 + value.clamp(0, 100) * 10 / 100).unwrap_or(86)
        }
        else if lower.contains("параметры запуска") { 96 }
        else { (previous + 1).min(95) };
    base.max(previous).min(99)
}

fn launch_stage_label(message: &str) -> String {
    let lower = crate::locale::classification_text(message).to_lowercase();
    if lower.contains("очередь контента") || (lower.contains("скачиваем ") && !lower.contains("installer")) { return crate::locale::tr("Очередь контента").into(); }
    if lower.starts_with("[launch]") { return crate::locale::tr("Проверка classpath / module-path").into(); }
    if lower.contains("installer:") { return "Forge/NeoForge Installer".into(); }
    if lower.contains("installer") { return crate::locale::tr("Подготовка загрузчика").into(); }
    if lower.contains("библиотеки") || lower.contains("native") { return crate::locale::tr("Библиотеки и native").into(); }
    if lower.contains("assets") { return crate::locale::tr("Игровые assets").into(); }
    if lower.contains("java") { return crate::locale::tr("Проверка Java").into(); }
    if lower.contains("minecraft") || lower.contains("client.jar") { return "Minecraft runtime".into(); }
    if lower.contains("параметры запуска") { return crate::locale::tr("Формирование запуска").into(); }
    message.chars().take(54).collect()
}

fn read_text_tail(path: &Path, max_bytes: usize) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        if let Some(pos) = text.find('\n') { text = text[pos + 1..].to_string(); }
    }
    Ok(text)
}

fn append_launch_log(log: &mut String, message: &str) {
    if !log.is_empty() { log.push('\n'); }
    log.push_str(message);
    const MAX_CHARS: usize = 2600;
    if log.chars().count() > MAX_CHARS {
        let keep: String = log.chars().rev().take(MAX_CHARS).collect::<String>().chars().rev().collect();
        *log = keep;
    }
}

fn select_or_create_profile(paths: &AppPaths, _instance: &Instance) -> Result<OfflineProfile, String> {
    // ImLauncher intentionally uses one stable local identity. Nick changes do
    // not create another Minecraft UUID; cosmetics and LAN identity stay bound
    // to the same profile.
    crate::cosmetics::ensure_primary_profile(paths, "Player").map_err(|e| e.to_string())
}

fn supports_quick_play(version: &str) -> bool {
    let clean = version.trim_start_matches(|c: char| !c.is_ascii_digit());
    let mut parts = clean.split('.').filter_map(|p| p.parse::<u32>().ok());
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    major > 1 || (major == 1 && minor >= 20)
}

fn is_valid_minecraft_username(value: &str) -> bool {
    let len = value.chars().count();
    (3..=16).contains(&len) && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn nonempty_path(value: &str) -> Option<PathBuf> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

fn content_type_label(value: &str) -> &'static str {
    match value {
        "resourcepack" => crate::locale::tr("ресурспак"),
        "shader" => crate::locale::tr("шейдер"),
        "modpack" => crate::locale::tr("модпак"),
        "plugin" => crate::locale::tr("плагин"),
        "datapack" => crate::locale::tr("датапак"),
        _ => crate::locale::tr("мод"),
    }
}

fn format_number(value: u64) -> String {
    let raw = value.to_string();
    let mut out = String::new();
    for (i, c) in raw.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 { out.push(' '); }
        out.push(c);
    }
    out.chars().rev().collect()
}

fn format_bytes(value: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value_f = value as f64;
    if value_f >= GB { crate::locale::formatted("{:.1} ГБ", &[format!("{:.1}", value_f / GB)], &[]) }
    else if value_f >= MB { crate::locale::formatted("{:.1} МБ", &[format!("{:.1}", value_f / MB)], &[]) }
    else if value_f >= KB { crate::locale::formatted("{:.0} КБ", &[format!("{:.0}", value_f / KB)], &[]) }
    else { crate::locale::formatted("{value} Б", &[], &[("value", format!("{}", value))]) }
}

fn read_log_preview(path: &Path) -> std::io::Result<String> {
    const MAX_PREVIEW_BYTES: u64 = 256 * 1024;
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(MAX_PREVIEW_BYTES);
    if start > 0 { file.seek(SeekFrom::Start(start))?; }
    let mut bytes = Vec::with_capacity((len - start).min(MAX_PREVIEW_BYTES) as usize);
    file.read_to_end(&mut bytes)?;
    let mut output = String::new();
    if start > 0 {
        output.push_str(crate::locale::tr("… показаны последние 256 КБ файла. Полный лог можно открыть отдельной кнопкой.\n\n"));
    }
    output.push_str(&String::from_utf8_lossy(&bytes));
    Ok(output)
}

fn open_file_default(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        // Use the Windows file association instead of forcing Notepad. This is
        // especially important for gallery screenshots, which should open in
        // the user's image viewer, while logs still open in the configured
        // text editor.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        Command::new("cmd.exe")
            .args(["/C", "start", ""])
            .arg(path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn()?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn()?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Ok(())
}

fn open_in_file_manager(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        if path.is_file() {
            Command::new("explorer.exe").arg("/select,").arg(path).spawn()?;
        } else {
            Command::new("explorer.exe").arg(path).spawn()?;
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn()?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn()?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Ok(())
}

fn write_import_report(
    paths: &AppPaths,
    launcher_name: &str,
    root: &Path,
    instances: &[Instance],
) -> std::io::Result<()> {
    let mut text = String::new();
    text.push_str("ImLauncher import discovery report\n");
    text.push_str(&format!("launcher: {launcher_name}\n"));
    text.push_str(&format!("root: {}\n", root.display()));
    text.push_str(&format!("instances: {}\n\n", instances.len()));
    for (index, instance) in instances.iter().enumerate() {
        text.push_str(&format!(
            "{}. {} | Minecraft {} | {} | {}\n",
            index + 1,
            instance.name,
            instance.minecraft_version,
            instance.loader.label(),
            instance.game_dir.display(),
        ));
    }
    fs::write(paths.logs.join("import-last.txt"), text)
}
