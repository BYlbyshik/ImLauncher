use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread,time::{Duration,SystemTime,UNIX_EPOCH}};
use crate::core::{config::AppConfig,paths::AppPaths};
use super::{PeerStore,Presence,social::{self,SocialState}};

pub const REQUEST_TTL: u64 = 15 * 60;

pub fn prune_expired(config: &mut AppConfig, state: &SocialState, now: u64) -> bool {
    let pending = &mut config.imlink.pending_friend_requests;
    let before = pending.len();
    pending.retain(|entry| {
        if now.saturating_sub(entry.created_unix) <= REQUEST_TTL { return true; }
        state.forget_friend_request(&entry.request_id);
        false
    });
    before != pending.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::ImLinkPendingFriendRequest;

    #[test]
    fn expired_invitation_no_longer_blocks_a_fresh_one_or_accepts_late_replies() {
        let mut cfg = AppConfig::default();
        let state = SocialState::default();
        let ip = "127.0.0.1".parse().unwrap();
        for (id, created) in [("expired", 9), ("fresh", 11)] {
            state.remember_friend_request(id, ip);
            cfg.imlink.pending_friend_requests.push(ImLinkPendingFriendRequest {
                request_id: id.into(), address: ip.to_string(), created_unix: created, ..Default::default()
            });
        }
        assert!(prune_expired(&mut cfg, &state, 10 + REQUEST_TTL));
        assert_eq!(cfg.imlink.pending_friend_requests.len(), 1);
        assert_eq!(cfg.imlink.pending_friend_requests[0].request_id, "fresh");
        for id in ["expired", "fresh"] {
            social::observe_friend_outcome(&state, ip, id, "accepted", Presence::default());
        }
        let events = state.drain_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].detail, "fresh");
    }
}

pub fn start(paths:AppPaths,config:Arc<Mutex<AppConfig>>,peers:PeerStore,state:SocialState,presence:Arc<Mutex<Presence>>,enabled:Arc<AtomicBool>){
    thread::spawn(move||loop{
        thread::sleep(Duration::from_secs(4));if !enabled.load(Ordering::Relaxed){continue}
        let now=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let (pending, nickname) = match config.lock() {
            Ok(mut c) => {
                if prune_expired(&mut c, &state, now) { let _ = c.save(&paths); }
                (c.imlink.pending_friend_requests.clone(), c.imlink.network_name.clone())
            }
            Err(_) => continue,
        };
        let local=presence.lock().map(|p|p.clone()).unwrap_or_default();
        for batch in pending.chunks(8){thread::scope(|scope|{for request in batch{
            let config=config.clone();let paths=paths.clone();let peers=peers.clone();let state=state.clone();let local=&local;let nickname=&nickname;let enabled=&enabled;
            scope.spawn(move||{
                if !enabled.load(Ordering::Relaxed) { return; }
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
                    if !enabled.load(Ordering::Relaxed) || !config.lock().is_ok_and(|c| c.imlink.pending_friend_requests.iter().any(|r| r.request_id == request.request_id)) { return; }
                    if social::send_friend_request_with_id(endpoint.ip(),endpoint.port(),nickname,local,&request.request_id).is_err(){return}delivered=true;
                }
                if let Ok(mut c)=config.lock(){if let Some(item)=c.imlink.pending_friend_requests.iter_mut().find(|r|r.request_id==request.request_id){
                    let changed=item.delivered!=delivered||item.address!=endpoint.ip().to_string()||item.profile_id!=remote.profile_id||item.social_port!=Some(endpoint.port());
                    item.delivered=delivered;item.address=endpoint.ip().to_string();item.social_port=Some(endpoint.port());item.profile_id=remote.profile_id;
                    if changed{let _=c.save(&paths);}
                }}
            });
        }});}
    });
}
