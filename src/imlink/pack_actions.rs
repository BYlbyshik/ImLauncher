use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread};
use slint::ComponentHandle;
use crate::{MainWindow,core::{paths::AppPaths,config::{AppConfig,load_instances}}};

static MANUAL_SHARE: AtomicBool = AtomicBool::new(false);
pub fn manual_sharing() -> bool { MANUAL_SHARE.load(Ordering::SeqCst) }

pub fn register(ui:&MainWindow,paths:AppPaths,config:Arc<Mutex<AppConfig>>,peers:super::PeerStore,share:super::sync::SharedPackState,allowed:Arc<AtomicBool>,running:Arc<AtomicBool>){
    let weak=ui.as_weak();let p=paths.clone();let requests=crate::instance_view::Requests::default();
    ui.on_share_pack(move|id,enabled|{
        let ticket=requests.next();
        if !enabled{MANUAL_SHARE.store(false,Ordering::SeqCst);allowed.store(false,Ordering::SeqCst);if let Some(ui)=weak.upgrade(){ui.set_pack_sharing(false);ui.set_status_text(crate::locale::tr("Передача сборки выключена").into());}return;}
        let id=id.to_string();let p=p.clone();let w=weak.clone();let state=share.clone();let allowed=allowed.clone();let requests=requests.clone();
        allowed.store(false,Ordering::SeqCst);MANUAL_SHARE.store(false,Ordering::SeqCst);
        if let Some(ui)=weak.upgrade(){ui.set_status_text(crate::locale::tr("Готовим сборку для передачи друзьям…").into());}
        thread::spawn(move||{
            let result=load_instances(&p).and_then(|items|items.into_iter().find(|i|i.id.to_string()==id).ok_or_else(||std::io::Error::other(crate::locale::tr("Сначала выбери сборку в библиотеке")))).and_then(|i|super::sync::build_shared_pack(&i));
            let _=slint::invoke_from_event_loop(move||{
                if !requests.current(ticket){return}
                let Some(ui)=w.upgrade() else{return};
                let label=match result{Ok(pack)=>{let name=pack.manifest.name.clone();*state.lock().unwrap()=Some(pack);MANUAL_SHARE.store(true,Ordering::SeqCst);allowed.store(true,Ordering::SeqCst);crate::locale::formatted("Сборка «{name}» доступна друзьям. Миры передаются отдельно.", &[], &[("name", format!("{}", name))])},Err(e)=>crate::locale::formatted("Не удалось поделиться: {e}", &[], &[("e", format!("{}", e))])};
                ui.set_pack_sharing(allowed.load(Ordering::SeqCst));ui.set_status_text(label.into());
            });
        });
    });
    let weak=ui.as_weak();
    ui.on_copy_friend_pack(move|address|{
        if running.swap(true,Ordering::SeqCst){if let Some(ui)=weak.upgrade(){ui.set_status_text(crate::locale::tr("Закрой Minecraft и дождись завершения операций со сборкой").into());}return;}
        let address=address.to_string();let p=paths.clone();let cfg=config.clone();let peers=peers.clone();let running=running.clone();let w=weak.clone();
        if let Some(ui)=w.upgrade(){ui.set_world_share_busy(true);ui.set_world_share_stage(crate::locale::tr("Получаем сборку").into());}
        thread::spawn(move||{
            let result=(||->Result<crate::core::models::Instance,String>{
                let ip=address.parse().map_err(|_|crate::locale::tr("Некорректный IP"))?;
                let (nick, expected) = {
                    let settings = cfg.lock().unwrap();
                    let friend = settings.imlink.friends.iter().find(|f| f.address == address)
                        .ok_or(crate::locale::tr("Друг недоступен"))?;
                    (settings.imlink.network_name.clone(), friend.profile_id.clone())
                };
                let (route, presence) = peers.resolve_contact(ip, &expected, &nick).map_err(|e| e.to_string())?;
                let ip = route.ip();
                let port=presence.sync_port.ok_or(crate::locale::tr("У друга выключена передача сборок"))?;
                let manifest=super::sync::fetch_manifest(ip,port).map_err(|e|crate::locale::formatted("Попроси друга включить «Поделиться сборкой»: {e}", &[], &[("e", format!("{}", e))]))?;
                let progress=w.clone();super::sync::synchronize_pack(&p,ip,port,&manifest,move|stage,percent|{let w=progress.clone();let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_world_share_stage(stage.into());ui.set_world_share_progress(percent);});}).map_err(|e|e.to_string())
            })();
            running.store(false,Ordering::SeqCst);
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_world_share_busy(false);match result{Ok(instance)=>{crate::populate_instances(&ui,&p);crate::populate_instance_detail(&ui,&p,&instance.id.to_string());ui.set_status_text(crate::locale::tr("Сборка получена и проверена. Запусти её из библиотеки.").into());},Err(e)=>ui.set_status_text(e.into())}});
        });
    });
}
