//! Authenticated loopback wake-up; the existing exclusive session handle remains the ownership lock.
use std::{fs,io::{self,BufRead,BufReader,Read,Write},net::{TcpListener,TcpStream,SocketAddr},path::{Path,PathBuf},sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},thread,time::Duration};
use serde::{Serialize,Deserialize};
use slint::ComponentHandle;
use crate::orbit_integration::Action;

type ActionHandler = Arc<dyn Fn(&crate::MainWindow, Action) + Send + Sync>;
type Target = (slint::Weak<crate::MainWindow>, ActionHandler);
#[derive(Serialize,Deserialize)]struct Endpoint{port:u16,nonce:String,pid:u32}
pub struct Activation{stop:Arc<AtomicBool>,ui:Arc<Mutex<Option<Target>>>,pending:Arc<AtomicBool>,file:PathBuf,nonce:String}
impl Activation{
    pub fn listen(root:&Path)->io::Result<Self>{
        let listener=TcpListener::bind((std::net::Ipv4Addr::LOCALHOST,0))?;listener.set_nonblocking(true)?;
        let nonce=uuid::Uuid::new_v4().simple().to_string();let file=root.join("launcher-activation.json");
        let endpoint=Endpoint{port:listener.local_addr()?.port(),nonce:nonce.clone(),pid:std::process::id()};
        super::files::atomic_write(&file,&serde_json::to_vec(&endpoint).map_err(io::Error::other)?)?;
        let stop=Arc::new(AtomicBool::new(false));let ui=Arc::new(Mutex::new(None::<Target>));let pending=Arc::new(AtomicBool::new(false));
        let quit=stop.clone();let target=ui.clone();let wake=pending.clone();let secret=nonce.clone();
        thread::spawn(move||while !quit.load(Ordering::SeqCst){
            match listener.accept(){Ok((mut stream,peer))=>{
                if !peer.ip().is_loopback(){continue}
                let _=stream.set_read_timeout(Some(Duration::from_millis(400)));let _=stream.set_write_timeout(Some(Duration::from_millis(400)));
                let mut line = String::new();
                if BufReader::new((&mut stream).take(112)).read_line(&mut line).is_err() || !line.ends_with('\n') { continue; }
                let mut fields = line.split_whitespace();
                if fields.next() != Some(secret.as_str()) { continue; }
                let action = match (fields.next(), fields.next(), fields.next()) {
                    (None, None, None) => None,
                    (Some(mode), Some(id), None) => match Action::parse(mode, id) { Some(action) => Some(action), None => continue },
                    _ => continue,
                };
                let binding = target.lock().unwrap();
                if let Some((weak, handler)) = binding.clone() {
                    if slint::invoke_from_event_loop(move || if let Some(ui) = weak.upgrade() {
                        reveal(&ui);
                        if let Some(action) = action { handler(&ui, action); }
                    }).is_err() { continue; }
                } else if action.is_none() {
                    wake.store(true, Ordering::SeqCst);
                } else {
                    continue;
                }
                let _ = stream.write_all(b"OK\n");
            },Err(e)if e.kind()==io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(50)),Err(_)=>break}
        });
        Ok(Self{stop,ui,pending,file,nonce})
    }
    pub fn attach(&self, ui: &crate::MainWindow, handler: impl Fn(&crate::MainWindow, Action) + Send + Sync + 'static) {
        *self.ui.lock().unwrap() = Some((ui.as_weak(), Arc::new(handler)));
        if self.pending.swap(false, Ordering::SeqCst) { reveal(ui); }
    }
    #[cfg(test)]pub fn requested(&self)->bool{self.pending.load(Ordering::SeqCst)}
}
impl Drop for Activation{fn drop(&mut self){self.stop.store(true,Ordering::SeqCst);if fs::read(&self.file).ok().and_then(|b|serde_json::from_slice::<Endpoint>(&b).ok()).is_some_and(|e|e.nonce==self.nonce){let _=fs::remove_file(&self.file);}}}
pub fn request(root:&Path, action: Option<Action>)->bool{
    for _ in 0..30{
        if let Some(endpoint)=fs::read(root.join("launcher-activation.json")).ok().filter(|b|b.len()<1024).and_then(|b|serde_json::from_slice::<Endpoint>(&b).ok()){
            let address=SocketAddr::from((std::net::Ipv4Addr::LOCALHOST,endpoint.port));
            if let Ok(mut stream)=TcpStream::connect_timeout(&address,Duration::from_millis(150)){
                let _=stream.set_read_timeout(Some(Duration::from_millis(400)));let _=stream.set_write_timeout(Some(Duration::from_millis(400)));
                #[cfg(windows)]unsafe{windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(endpoint.pid);}
                let sent = match action {
                    Some(action) => {
                        let (mode, id) = action.parts();
                        writeln!(stream, "{} {mode} {id}", endpoint.nonce)
                    }
                    None => writeln!(stream, "{}", endpoint.nonce),
                };
                let mut reply = [0; 3];
                if sent.is_ok() && stream.read_exact(&mut reply).is_ok() && reply == *b"OK\n" { return true; }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    // Older ImLauncher versions have the exclusive lock but no wake-up endpoint yet.
    action.is_none() && native_reveal(None)
}
pub fn reveal(ui:&crate::MainWindow){let _=ui.show();ui.window().set_minimized(false);native_reveal(Some(std::process::id()));ui.window().request_redraw();}
#[cfg(not(windows))]fn native_reveal(_pid:Option<u32>)->bool{false}
#[cfg(windows)]fn native_reveal(pid:Option<u32>)->bool{
    struct Search{pid:Option<u32>,found:bool}
    unsafe extern "system" fn visit(window:windows_sys::Win32::Foundation::HWND,result:isize)->i32{
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let search=unsafe{&mut *(result as *mut Search)};
        if let Some(expected)=search.pid {let mut actual=0;unsafe{GetWindowThreadProcessId(window,&mut actual);}if actual!=expected{return 1}}
        let mut title=[0u16;256];let length=unsafe{GetWindowTextW(window,title.as_mut_ptr(),title.len()as i32)};
        if length>0&&String::from_utf16_lossy(&title[..length as usize]).starts_with("ImLauncher"){
            unsafe{ShowWindow(window,if IsIconic(window)!=0{SW_RESTORE}else{SW_SHOW});SetForegroundWindow(window);search.found=true;}return 0
        }1
    }
    let mut search=Search{pid,found:false};unsafe{windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows(Some(visit),(&mut search as *mut Search)as isize);}search.found
}
#[cfg(test)]mod tests{use super::*;
    #[test]fn second_start_requests_reveal_instead_of_second_session(){let root=std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());fs::create_dir_all(&root).unwrap();let first=Activation::listen(&root).unwrap();assert!(request(&root, None));assert!(first.requested());drop(first);assert!(!root.join("launcher-activation.json").exists());fs::remove_dir_all(root).unwrap();}
}
