use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread,time::{Duration,SystemTime,UNIX_EPOCH}};
use crate::core::{config::AppConfig,paths::AppPaths};
use super::{PeerStore,Presence,social::{self,SocialState}};

pub fn start(paths:AppPaths,config:Arc<Mutex<AppConfig>>,peers:PeerStore,state:SocialState,presence:Arc<Mutex<Presence>>,enabled:Arc<AtomicBool>){
    thread::spawn(move||loop{
        thread::sleep(Duration::from_secs(4));if !enabled.load(Ordering::Relaxed){continue}
        let (pending,nickname)=match config.lock(){Ok(c)=>(c.imlink.pending_friend_requests.clone(),c.imlink.network_name.clone()),Err(_)=>continue};
        let local=presence.lock().map(|p|p.clone()).unwrap_or_default();
        let now=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        for batch in pending.chunks(8){thread::scope(|scope|{for request in batch{
            let config=config.clone();let paths=paths.clone();let peers=peers.clone();let state=state.clone();let local=&local;let nickname=&nickname;
            scope.spawn(move||{
                if now.saturating_sub(request.created_unix)>900{return}
                let Ok(ip)=request.address.parse()else{return};
                let Ok((endpoint,remote))=social::find_peer(peers.route_candidates(ip,request.social_port.unwrap_or(social::DEFAULT_SOCIAL_PORT),&request.profile_id),&request.profile_id,nickname)else{return};
                peers.upsert_direct(endpoint.ip(),remote.clone());
                let mut delivered=request.delivered;
                if remote.social_revision>=2{
                    match social::friend_status(endpoint,&request.request_id,&local.profile_id){
                        Ok(status)if status=="accepted"||status=="declined"=>{social::observe_friend_outcome(&state,endpoint.ip(),&request.request_id,&status,remote);return},
                        Ok(status)if status=="pending"=>delivered=true,
                        Ok(status)if status=="unknown"=>delivered=false,
                        _=>return,
                    }
                }
                if !delivered{
                    state.remember_friend_request(&request.request_id,endpoint.ip());
                    if social::send_friend_request_with_id(endpoint.ip(),endpoint.port(),nickname,local,&request.request_id).is_err(){return}delivered=true;
                }
                if let Ok(mut c)=config.lock(){if let Some(item)=c.imlink.pending_friend_requests.iter_mut().find(|r|r.request_id==request.request_id){
                    let changed=item.delivered!=delivered||item.address!=endpoint.ip().to_string()||item.profile_id!=remote.profile_id;
                    item.delivered=delivered;item.address=endpoint.ip().to_string();item.social_port=Some(endpoint.port());item.profile_id=remote.profile_id;
                    if changed{let _=c.save(&paths);}
                }}
            });
        }});}
    });
}
