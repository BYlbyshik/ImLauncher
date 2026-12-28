use super::*;
use crate::{MainWindow,core::{paths::AppPaths,config::{AppConfig,load_instances}}};
use slint::{ComponentHandle,ModelRc,VecModel};
#[derive(Default)]
struct UiState { spool:Option<tempfile::TempDir>, prepared:Option<(PathBuf,Recipe)>, incoming:Option<Incoming>, outgoing:Option<String> }
fn message(ru:&'static str,en:&'static str)->String { crate::locale::text(ru,en).into() }
fn show(ui:&MainWindow,recipe:&Recipe) {
    ui.set_exchange_title(recipe.name.clone().into());
    ui.set_exchange_subtitle(format!("Minecraft {} · {} {} · {}",recipe.minecraft,recipe.loader.label(),recipe.loader_version.as_deref().unwrap_or(""),crate::locale::formatted("Количество файлов — {}", &[recipe.files.len().to_string()], &[])).into());
    ui.set_exchange_rows(ModelRc::new(VecModel::from(portable::rows(recipe))));
}
pub fn register(ui:&MainWindow,service:Exchange,paths:AppPaths,config:Arc<Mutex<AppConfig>>,peers:super::super::PeerStore,presence:Arc<Mutex<super::super::Presence>>) {
    let state=Arc::new(Mutex::new(UiState::default()));let cancelled=Arc::new(AtomicBool::new(false));
    let weak=ui.as_weak();let st=state.clone();let p=paths.clone();let cancel=cancelled.clone();let cfg=config.clone();
    ui.on_open_exchange(move|id|{
        let Some(ui)=weak.upgrade()else{return};if ui.get_exchange_busy(){return}
        cancel.store(false,Ordering::Relaxed);*st.lock().unwrap()=UiState::default();
        ui.set_exchange_title("".into());ui.set_exchange_subtitle("".into());ui.set_exchange_open(true);ui.set_exchange_busy(true);ui.set_exchange_mode("prepare".into());ui.set_exchange_rows(Default::default());ui.set_exchange_progress(0.0);ui.set_exchange_friend("".into());
        ui.set_exchange_status(message("Проверяем версии и готовим компактный пакет…","Checking versions and preparing a compact package…").into());
        let id=id.to_string();let p=p.clone();let st=st.clone();let w=weak.clone();let cancel=cancel.clone();let settings=cfg.lock().unwrap().content.clone();
        thread::spawn(move||{
            let _scope=crate::downloads::Scope::inherit(Some(cancel));
            let result=(||{let instance=load_instances(&p).map_err(|e|e.to_string())?.into_iter().find(|i|i.id.to_string()==id).ok_or("Instance not found")?;
                let spool=tempfile::Builder::new().prefix("imlauncher-lan-").tempdir_in(&p.cache).map_err(|e|e.to_string())?;
                let export=crate::pack_link::export(&p,&instance,&settings,spool.path(),|stage|{
                    let status=stage.to_owned();
                    let weak=w.clone();
                    let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_exchange_status(status.into());});
                })?;
                let file=portable::create(&export,&instance.game_dir)?;
                Ok::<_,String>((file,export.recipe,spool))})();
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_exchange_busy(false);match result{
                Ok((file,recipe,spool))=>{show(&ui,&recipe);ui.set_exchange_mode("send".into());ui.set_exchange_status(message("Выбери друга. Из Modrinth скачается доступное, остальное передадим по LAN после согласия.","Choose a friend. Available files download from Modrinth; the rest transfer over LAN after acceptance.").into());let mut state=st.lock().unwrap();state.spool=Some(spool);state.prepared=Some((file,recipe));},
                Err(e)=>{ui.set_exchange_mode("error".into());ui.set_exchange_status(crate::locale::display(&e).into());}}});
        });
    });
    let weak=ui.as_weak();let st=state.clone();let svc=service.clone();let pres=presence;let cancel=cancelled.clone();
    let contacts=config.clone();
    ui.on_send_exchange(move|address|{
        let Some(ui)=weak.upgrade()else{return};if ui.get_exchange_busy(){return}
        let Some((file,recipe))=st.lock().unwrap().prepared.clone()else{return};
        let address=address.to_string();
        let saved=contacts.lock().unwrap().imlink.friends.iter().find(|f| f.address == address).cloned();
        let Some(friend)=saved else { ui.set_exchange_status(explain("not_friends").into()); return; };
        let peers=peers.clone();
        let profile=pres.lock().unwrap().clone();let svc=svc.clone();let st=st.clone();let w=weak.clone();let cancel=cancel.clone();cancel.store(false,Ordering::Relaxed);
        ui.set_exchange_busy(true);ui.set_exchange_mode("waiting".into());
        ui.set_exchange_status(crate::locale::tr("Подключаемся к другу…").into());
        thread::spawn(move||{
            let _scope=crate::downloads::Scope::inherit(Some(cancel));
            let result=(||{
                let ip=friend.address.parse().map_err(|_|closed())?;
                let (route,remote)=peers.resolve_contact(ip,&friend.profile_id,&profile.nickname).map_err(|_|closed())?;
                let port=remote.exchange_port.ok_or_else(||explain("invalid"))?;
                crate::downloads::check()?;
                svc.send_offer(SocketAddr::new(route.ip(),port),&remote.profile_id,&profile.profile_id,&profile.nickname,file,recipe)
            })();
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_exchange_busy(false);match result{Ok(id)=>{st.lock().unwrap().outgoing=Some(id);ui.set_exchange_status(message("Приглашение доставлено. Ждём подтверждения друга.","Invitation delivered. Waiting for your friend to accept.").into());},Err(e)=>{ui.set_exchange_mode("send".into());ui.set_exchange_status(e.into());}}});
        });
    });
    let weak=ui.as_weak();let st=state.clone();let svc=service.clone();let cancel=cancelled.clone();
    ui.on_cancel_exchange(move||{cancel.store(true,Ordering::Relaxed);if let Some(id)=st.lock().unwrap().outgoing.as_ref(){svc.cancel(id);}if let Some(ui)=weak.upgrade(){if ui.get_exchange_busy(){ui.set_exchange_status(message("Останавливаем… Полученную часть можно будет продолжить.","Stopping… The received part can be resumed.").into());}else{
            let incoming=st.lock().unwrap().incoming.take();
            if let Some(incoming)=incoming {svc.remove(&incoming.offer.id);thread::spawn(move||{let _=Exchange::decide(&incoming,false);});}
            *st.lock().unwrap()=UiState::default();ui.set_exchange_open(false);
        }}});
    let weak=ui.as_weak();let st=state.clone();let svc=service.clone();
    ui.on_decline_exchange(move||{
        let incoming=st.lock().unwrap().incoming.take();let svc=svc.clone();if let Some(incoming)=incoming{svc.remove(&incoming.offer.id);thread::spawn(move||{let _=Exchange::decide(&incoming,false);});}
        if let Some(ui)=weak.upgrade(){ui.set_exchange_open(false);}
    });
    let weak=ui.as_weak();let st=state.clone();let svc=service.clone();let cancel=cancelled.clone();let p=paths.clone();
    ui.on_accept_exchange(move||{
        let Some(ui)=weak.upgrade()else{return};if ui.get_exchange_busy(){return}
        let Some(incoming)=st.lock().unwrap().incoming.clone()else{return};
        let st=st.clone();ui.set_exchange_busy(true);cancel.store(false,Ordering::Relaxed);let p=p.clone();let settings=config.lock().unwrap().content.clone();let w=weak.clone();let svc=svc.clone();let cancel=cancel.clone();
        thread::spawn(move||{let _scope=crate::downloads::Scope::inherit(Some(cancel.clone()));let mut last=Instant::now()-Duration::from_secs(1);
            let result=receive(&incoming,&p.cache.join("lan-packs"),&cancel,|done,total|{
                if last.elapsed()<Duration::from_millis(100)&&done!=total{return}last=Instant::now();let w=w.clone();let status=format!("{} / {}",crate::format_bytes(done),crate::format_bytes(total));
                let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_exchange_progress(done as f32/total.max(1)as f32);ui.set_exchange_status(if done==total {crate::locale::tr("Проверяем файлы и устанавливаем сборку…").into()}else{status.into()});});
            }).and_then(|file|portable::import(&p,&file,&settings,|stage|{let w=w.clone();let stage=stage.to_string();let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_exchange_status(stage.into());});}));
            let confirmed=if result.is_ok(){
                svc.remove(&incoming.offer.id);
                st.lock().unwrap().incoming=None;
                Exchange::complete(&incoming).is_ok()
            }else{false};
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_exchange_busy(false);match result{Ok(_)=>{crate::populate_instances(&ui,&p);ui.set_exchange_mode("done".into());ui.set_exchange_progress(1.0);ui.set_exchange_status(if confirmed {message("Готово! Сборка добавлена в библиотеку, все файлы проверены.","Done! The instance is in your library. All files verified.").into()}else{crate::locale::tr("Сборка установлена. Друг не получил подтверждение.").into()});},Err(e)=>{ui.set_exchange_mode("receive".into());ui.set_exchange_status(e.into());}}});
        });
    });
    let weak=ui.as_weak();let st=state;let svc=service;
    let timer=slint::Timer::default();timer.start(slint::TimerMode::Repeated,Duration::from_millis(650),move||{
        let Some(ui)=weak.upgrade()else{return};if ui.get_exchange_busy(){return}
        let outgoing=st.lock().unwrap().outgoing.clone();
        if let Some(id)=outgoing{if let Some(status)=svc.status(&id){match status.as_str(){
            "accepted"|"sending"=>{
                let progress=svc.progress(&id);
                ui.set_exchange_progress(progress);
                ui.set_exchange_status(if progress>=1.0{crate::locale::tr("Проверяем файлы и устанавливаем сборку…").into()}else{message("Друг принял приглашение. Передаём файлы…","Your friend accepted. Sending files…").into()});
            },
            "expired"=>{ui.set_exchange_status(explain("expired").into());ui.set_exchange_mode("send".into());st.lock().unwrap().outgoing=None;},
            "done"=>{ui.set_exchange_mode("done".into());ui.set_exchange_progress(1.0);ui.set_exchange_status(message("Друг получил и импортировал сборку.","Your friend received and imported the modpack.").into());},
            "declined"=>{ui.set_exchange_mode("send".into());st.lock().unwrap().outgoing=None;ui.set_exchange_status(message("Друг отклонил приглашение.","Your friend declined the invitation.").into());},
            "cancelled"=>ui.set_exchange_status(message("Передача отменена.","Transfer cancelled.").into()),_=>{}}}}
        if !ui.get_exchange_open()&&!ui.get_pack_dialog_open()&&!ui.get_setup_open(){if let Some(incoming)=svc.pending(){
            show(&ui,&incoming.offer.recipe);ui.set_exchange_open(true);ui.set_exchange_mode("receive".into());ui.set_exchange_progress(0.0);
            ui.set_exchange_subtitle(format!("{} · {} · {} · {}",ui.get_exchange_subtitle(),incoming.offer.nickname,incoming.address,crate::format_bytes(incoming.offer.size)).into());
            ui.set_exchange_status(message("Друг предлагает сборку. Проверь файлы из LAN и загрузки из Modrinth перед импортом.","A friend shared a modpack. Review LAN files and Modrinth downloads before accepting.").into());
            let mut state=st.lock().unwrap();state.incoming=Some(incoming);state.outgoing=None;
        }}
    });std::mem::forget(timer);
}
