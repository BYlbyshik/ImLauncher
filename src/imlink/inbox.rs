//! Durable invitations and decisions. An ACK is sent only after an invitation
//! has been committed, so a restart cannot silently lose a delivered request.
use std::{fs,io,path::PathBuf,sync::{Arc,Mutex},time::{SystemTime,UNIX_EPOCH}};
use serde::{Serialize,Deserialize};
use super::social::IncomingSocialRequest;
const TTL:u64=15*60;
fn now()->u64{SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()}
#[derive(Debug,Clone,Default,Serialize,Deserialize)]struct Data{pending:Vec<IncomingSocialRequest>,decisions:Vec<Decision>}
#[derive(Debug,Clone,Serialize,Deserialize)]struct Decision{id:String,profile:String,outcome:String,at:u64}
#[derive(Debug,Clone,Default)]pub struct Inbox{data:Arc<Mutex<Data>>,path:Option<PathBuf>}
impl Inbox{
    pub fn load(path:PathBuf)->Self{
        let data=fs::read(&path).ok().and_then(|b|serde_json::from_slice(&b).ok()).unwrap_or_default();let inbox=Self{data:Arc::new(Mutex::new(data)),path:Some(path)};inbox
    }
    fn change<T>(&self,action:impl FnOnce(&mut Data)->T)->io::Result<T>{
        let mut guard=self.data.lock().map_err(|_|io::Error::other("Inbox lock"))?;let mut next=guard.clone();let time=now();next.pending.retain(|r|time.saturating_sub(r.received_unix)<=TTL);next.decisions.retain(|r|time.saturating_sub(r.at)<=TTL);
        let result=action(&mut next);if let Some(path)=&self.path{crate::core::files::atomic_write(path,&serde_json::to_vec(&next).map_err(io::Error::other)?)?;}*guard=next;Ok(result)
    }
    pub fn enqueue(&self,request:IncomingSocialRequest)->io::Result<()>{self.change(|d|{
        if d.decisions.iter().any(|r|r.id==request.request_id&&r.profile==request.sender_profile_id){return}
        d.pending.retain(|r|r.request_id!=request.request_id);if d.pending.len()>=64{d.pending.remove(0);}d.pending.push(request);
    })}
    pub fn peek(&self)->Option<IncomingSocialRequest>{self.data.lock().ok()?.pending.iter().find(|r|now().saturating_sub(r.received_unix)<=TTL).cloned()}
    pub fn get(&self,id:&str)->Option<IncomingSocialRequest>{self.data.lock().ok()?.pending.iter().find(|r|r.request_id==id&&now().saturating_sub(r.received_unix)<=TTL).cloned()}
    pub fn count(&self)->usize{self.data.lock().map(|d|d.pending.iter().filter(|r|now().saturating_sub(r.received_unix)<=TTL).count()).unwrap_or(0)}
    pub fn dismiss(&self,id:&str)->io::Result<bool>{self.change(|d|{let n=d.pending.len();d.pending.retain(|r|r.request_id!=id);n!=d.pending.len()})}
    pub fn decide(&self,id:&str,accepted:bool)->io::Result<()>{self.change(|d|{
        if let Some(request)=d.pending.iter().find(|r|r.request_id==id).cloned(){d.decisions.retain(|r|r.id!=id);if d.decisions.len()>=64{d.decisions.remove(0);}d.decisions.push(Decision{id:id.into(),profile:request.sender_profile_id,outcome:if accepted{"accepted"}else{"declined"}.into(),at:now()});d.pending.retain(|r|r.request_id!=id);}
    })}
    pub fn status(&self,id:&str,profile:&str)->String{
        let Ok(d)=self.data.lock()else{return "unknown".into()};let time=now();
        if let Some(r)=d.decisions.iter().find(|r|r.id==id&&r.profile==profile&&time.saturating_sub(r.at)<=TTL){return r.outcome.clone()}
        if d.pending.iter().any(|r|r.request_id==id&&r.sender_profile_id==profile&&time.saturating_sub(r.received_unix)<=TTL){"pending"}else{"unknown"}.into()
    }
}

#[cfg(test)]mod tests{
    use super::*;
    fn path()->PathBuf{PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(uuid::Uuid::new_v4().to_string()).join("social-inbox.json")}
    fn request()->IncomingSocialRequest{IncomingSocialRequest{request_id:uuid::Uuid::new_v4().to_string(),kind:"friend_request".into(),sender_nickname:"Alice".into(),sender_ip:"127.0.0.1".parse().unwrap(),sender_profile_id:uuid::Uuid::new_v4().to_string(),sender_social_port:Some(48891),detail:String::new(),group_id:String::new(),group_name:String::new(),group_members:vec![],received_unix:now()}}
    #[test]fn delivered_request_survives_restart_and_duplicate_retry(){let p=path();let i=Inbox::load(p.clone());let r=request();i.enqueue(r.clone()).unwrap();i.enqueue(r.clone()).unwrap();assert_eq!(i.count(),1);let restored=Inbox::load(p);assert_eq!(restored.peek().unwrap().request_id,r.request_id);assert_eq!(restored.status(&r.request_id,&r.sender_profile_id),"pending");assert_eq!(restored.status(&r.request_id,"different-profile"),"unknown");}
    #[test]fn acceptance_and_decline_survive_restart_and_cannot_be_undone_by_retries(){for accepted in [false,true]{let p=path();let i=Inbox::load(p.clone());let r=request();i.enqueue(r.clone()).unwrap();i.decide(&r.request_id,accepted).unwrap();let restored=Inbox::load(p);restored.enqueue(r.clone()).unwrap();assert_eq!(restored.count(),0);assert_eq!(restored.status(&r.request_id,&r.sender_profile_id),if accepted{"accepted"}else{"declined"});}}
    #[test]fn disk_failure_is_not_acknowledged_or_left_as_memory_only_delivery(){let p=path();fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(&p,b"file blocks directory").unwrap();let i=Inbox::load(p.join("inbox.json"));assert!(i.enqueue(request()).is_err());assert_eq!(i.count(),0);}
    #[test]fn expired_requests_do_not_reappear(){let p=path();let i=Inbox::load(p.clone());let mut r=request();r.received_unix=1;i.enqueue(r.clone()).unwrap();let restored=Inbox::load(p);assert_eq!(restored.count(),0);assert!(restored.peek().is_none());assert_eq!(restored.status(&r.request_id,&r.sender_profile_id),"unknown");}
}
