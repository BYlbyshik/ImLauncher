//! Cooperative cancellation shared by one operation and its asset worker threads.
use std::{cell::RefCell,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}}};
use slint::ComponentHandle;
pub const CANCELLED:&str="Загрузка отменена пользователем";
type Token=Arc<AtomicBool>;
thread_local!{static CURRENT:RefCell<Option<Token>>=const{RefCell::new(None)};}
static NEXT:AtomicU64=AtomicU64::new(1);
static JOBS:Mutex<Vec<(u64,Token,String)>>=Mutex::new(Vec::new());
static UI:Mutex<Option<slint::Weak<crate::MainWindow>>>=Mutex::new(None);
pub fn current()->Option<Token>{CURRENT.with(|c|c.borrow().clone())}
pub fn check()->Result<(),String>{if current().is_some_and(|c|c.load(Ordering::SeqCst)){Err(CANCELLED.into())}else{Ok(())}}
pub fn cancelled()->bool{check().is_err()}
pub fn is_cancelled_error(message:&str)->bool{message.contains(CANCELLED)}
pub fn cancel_all(){for(_,token,_)in JOBS.lock().unwrap().iter(){token.store(true,Ordering::SeqCst);}publish();}
pub fn register(ui:&crate::MainWindow){*UI.lock().unwrap()=Some(ui.as_weak());ui.on_cancel_downloads(cancel_all);}
fn publish(){
    let jobs=JOBS.lock().unwrap();let count=jobs.len();let cancelling=jobs.iter().any(|(_,t,_)|t.load(Ordering::SeqCst));
    let label=jobs.first().map(|(_,_,s)|s.clone()).unwrap_or_default();drop(jobs);
    let weak=UI.lock().unwrap().clone();
    if let Some(weak)=weak{let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_download_active(count>0);ui.set_download_cancelling(cancelling);ui.set_download_label(if cancelling{crate::locale::tr("Отменяем загрузку…").into()}else{label.into()});});}
}
pub struct Scope{previous:Option<Token>,id:Option<u64>}
impl Scope{
    pub fn new(label:&str)->Self{
        let previous=current();let token=previous.clone().unwrap_or_else(||Arc::new(AtomicBool::new(false)));
        CURRENT.with(|c|*c.borrow_mut()=Some(token.clone()));
        let id=if previous.is_none(){let id=NEXT.fetch_add(1,Ordering::Relaxed);JOBS.lock().unwrap().push((id,token,label.into()));publish();Some(id)}else{None};
        Self{previous,id}
    }
    pub fn inherit(token:Option<Token>)->Self{let previous=CURRENT.with(|c|c.replace(token));Self{previous,id:None}}
}
impl Drop for Scope{fn drop(&mut self){CURRENT.with(|c|*c.borrow_mut()=self.previous.take());if let Some(id)=self.id{JOBS.lock().unwrap().retain(|j|j.0!=id);publish();}}}
#[cfg(test)]mod tests{use super::*;
    #[test]fn cancelling_child_does_not_reset_token_or_poison_next_operation(){
        let token=Arc::new(AtomicBool::new(false));{let _scope=Scope::inherit(Some(token.clone()));token.store(true,Ordering::SeqCst);{let _nested=Scope::new("nested");assert!(check().is_err());}assert!(check().is_err());}assert!(check().is_ok());
    }
    #[test]fn asset_worker_inherits_cancellation(){let token=Arc::new(AtomicBool::new(true));std::thread::spawn(move||{let _scope=Scope::inherit(Some(token));assert!(check().is_err());}).join().unwrap();}
}
