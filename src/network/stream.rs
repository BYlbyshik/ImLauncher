//! Cancellable file/API transfers: short waits retain the same future and drop it on cancellation.
use std::{future::Future,io::Write,time::Duration};
use reqwest::{Client,Response};
struct HttpState { runtime:Option<tokio::runtime::Runtime>, client:Option<Client> }
impl Drop for HttpState {
    fn drop(&mut self) {
        // A cancelled OS DNS/TLS task must not hold the worker or app open forever.
        drop(self.client.take());
        if let Some(runtime)=self.runtime.take(){runtime.shutdown_timeout(Duration::from_millis(250));}
    }
}
// One process-wide executor/client avoids shutting a runtime down from
// Windows TLS destructors when short-lived download/probe workers exit.
static HTTP:std::sync::OnceLock<Result<HttpState,String>>=std::sync::OnceLock::new();
async fn wait<T>(future:impl Future<Output=T>)->Result<T,String>{
    let mut future=std::pin::pin!(future);
    loop{crate::downloads::check()?;match tokio::time::timeout(Duration::from_millis(80),future.as_mut()).await{Ok(value)=>return Ok(value),Err(_)=>{}}}
}
fn with_http<T>(action:impl FnOnce(&tokio::runtime::Runtime,&reqwest::Client)->Result<T,String>)->Result<T,String>{
    let state=HTTP.get_or_init(||{
        let runtime=tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e|e.to_string())?;
        let builder=reqwest::Client::builder().http1_only().pool_max_idle_per_host(4).connect_timeout(Duration::from_secs(12)).read_timeout(Duration::from_secs(30));
        #[cfg(windows)]let builder=if std::env::var("IMLAUNCHER_TLS_BACKEND").ok().as_deref()==Some("rustls"){builder.use_rustls_tls()}else{builder.use_native_tls().pool_max_idle_per_host(0)};
        #[cfg(not(windows))]let builder=builder.use_rustls_tls();
        let client=builder.build().map_err(|e|e.to_string())?;
        Ok(HttpState{runtime:Some(runtime),client:Some(client)})
    }).as_ref().map_err(Clone::clone)?;
    action(state.runtime.as_ref().unwrap(),state.client.as_ref().unwrap())
}
fn alternate_client() -> Result<Client,String> {
    let builder=Client::builder().http1_only().pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(12)).read_timeout(Duration::from_secs(30));
    #[cfg(windows)] let builder=if std::env::var("IMLAUNCHER_TLS_BACKEND").ok().as_deref()==Some("rustls") {builder.use_native_tls()}else{builder.use_rustls_tls()};
    builder.build().map_err(|e|e.to_string())
}
async fn send(client:&Client,url:&str,user_agent:&str,query:&[(String,String)],headers:&[(String,String)],body:Option<&serde_json::Value>)->Result<Response,String> {
    let mut errors=Vec::new();
    for attempt in 0..2 {
        crate::downloads::check()?;
        let alternative;
        let http=if attempt==1 {alternative=alternate_client()?;&alternative}else{client};
        let mut request=if let Some(body)=body{http.post(url).json(body)}else{http.get(url)}.header("User-Agent",user_agent).query(query);
        if url::Url::parse(url).is_ok_and(|u|u.host_str()==Some("bmclapi2.bangbang93.com")) {request=request.header("Cache-Control","no-cache");}
        for(key,value)in headers {request=request.header(key.as_str(),value.as_str());}
        match wait(request.send()).await? {
            Ok(response) => return Ok(response),
            Err(error) => errors.push(super::describe_reqwest_error(&error)),
        }
        wait(tokio::time::sleep(Duration::from_millis(300*(attempt+1)))).await?;
    }
    Err(format!("{url}: {}",errors.join(" | ")))
}

/// Resume only when a server validator proves that this is the same file.
/// The caller still verifies the final hash before committing the file.
pub fn download_to_path(url:&str,user_agent:&str,path:&std::path::Path,limit:u64,progress:&mut dyn FnMut(u64,Option<u64>))->Result<u64,String> {
    with_http(|runtime,client|runtime.block_on(async {
        let mut done=0u64;
        let mut validator:Option<String>=None;
        let mut errors=vec![];
        for attempt in 0..4 {
            crate::downloads::check()?;
            if validator.is_none() {done=0;}
            let mut headers=vec![];
            if done>0 {
                headers.push(("Range".into(),format!("bytes={done}-")));
                headers.push(("If-Range".into(),validator.clone().unwrap()));
            }
            let result=async {
                let mut response=send(client,url,user_agent,&[],&headers,None).await?;
                if response.status().as_u16()==416 {done=0;validator=None;return Err(crate::locale::tr("Сервер отклонил продолжение загрузки; скачиваем файл заново").to_string());}
                response=response.error_for_status().map_err(|e|e.to_string())?;
                let partial=response.status().as_u16()==206;
                if partial {
                    let range=response.headers().get("content-range").and_then(|v|v.to_str().ok()).unwrap_or("");
                    let start=range.strip_prefix("bytes ").and_then(|v|v.split_once('-')).and_then(|(v,_)|v.parse::<u64>().ok());
                    if start!=Some(done) {done=0;validator=None;return Err(crate::locale::tr("Некорректный диапазон продолжения загрузки").into());}
                    if let Some(old)=validator.as_deref() {
                        let current=response.headers().get("etag").or_else(||response.headers().get("last-modified")).and_then(|v|v.to_str().ok());
                        if current.is_some_and(|value|value!=old) {done=0;validator=None;return Err(crate::locale::tr("Файл на сервере изменился; скачиваем заново").into());}
                    }
                } else {done=0;}
                validator=response.headers().get("etag").filter(|v|!v.as_bytes().starts_with(b"W/"))
                    .or_else(||response.headers().get("last-modified")).and_then(|v|v.to_str().ok()).map(str::to_string);
                let total=response.content_length().and_then(|n|done.checked_add(n));
                if total.is_some_and(|n|n>limit) {return Err(crate::locale::tr("Превышен допустимый размер загрузки").into());}
                let mut file=std::fs::OpenOptions::new().create(true).write(true).truncate(done==0).open(path).map_err(|e|e.to_string())?;
                if done>0 {use std::io::{Seek,SeekFrom};if file.metadata().map_err(|e|e.to_string())?.len()!=done {done=0;validator=None;return Err(crate::locale::tr("Локальная часть файла изменилась").into());}file.seek(SeekFrom::Start(done)).map_err(|e|e.to_string())?;}
                progress(done,total);
                while let Some(chunk)=wait(response.chunk()).await?.map_err(|e|super::describe_reqwest_error(&e))? {
                    crate::downloads::check()?;
                    if done.saturating_add(chunk.len() as u64)>limit {return Err(crate::locale::tr("Превышен допустимый размер загрузки").into());}
                    file.write_all(&chunk).map_err(|e|e.to_string())?;done+=chunk.len() as u64;
                    super::throttle_download(chunk.len());progress(done,total);
                }
                file.sync_all().map_err(|e|e.to_string())?;
                if total.is_some_and(|n|n!=done) {return Err(crate::locale::tr("Получен неполный файл").into());}
                Ok(done)
            }.await;
            match result {
                Ok(done)=>return Ok(done),
                Err(error)=>{
                    let canonical_error = crate::locale::classification_text(&error);
                    if crate::downloads::is_cancelled_error(&error)||canonical_error.contains("допустимый размер") {return Err(error);}
                    if done==0&&validator.is_none()&&(canonical_error.contains("сетевая ошибка")||canonical_error.contains("ошибка соединения")||canonical_error.contains("тайм-аут")||error.contains("404")||error.contains("403")) {return Err(error);}
                    errors.push(crate::locale::formatted("попытка {}/4: {error}", &[format!("{}", attempt+1)], &[("error", format!("{}", error))]));
                }
            }
            wait(tokio::time::sleep(Duration::from_millis(400*(attempt+1)))).await?;
        }
        Err(format!("{url}: {}",errors.join(" | ")))
    }))
}

pub fn download(url:&str,user_agent:&str,writer:&mut impl Write,progress:&mut dyn FnMut(u64,Option<u64>))->Result<u64,String>{download_limited(url,user_agent,writer,u64::MAX,progress)}
pub fn download_limited(url:&str,user_agent:&str,writer:&mut impl Write,limit:u64,progress:&mut dyn FnMut(u64,Option<u64>))->Result<u64,String>{
    with_http(|runtime,client|runtime.block_on(async{
        let mut response=send(client,url,user_agent,&[],&[],None).await?.error_for_status().map_err(|e|e.to_string())?;
        let total=response.content_length();if total.is_some_and(|n|n>limit){return Err(crate::locale::tr("Превышен допустимый размер загрузки").into());}let mut done=0u64;progress(done,total);
        while let Some(chunk)=wait(response.chunk()).await?.map_err(|e|super::describe_reqwest_error(&e))?{
            crate::downloads::check()?;if done.saturating_add(chunk.len()as u64)>limit{return Err(crate::locale::tr("Превышен допустимый размер загрузки").into());}
            writer.write_all(&chunk).map_err(|e|e.to_string())?;done+=chunk.len()as u64;super::throttle_download(chunk.len());progress(done,total);
        }
        crate::downloads::check()?;if total.is_some_and(|v|v!=done){return Err(crate::locale::tr("Получен неполный файл").into());}Ok(done)
    }))
}
pub struct Reply{pub status:u16,pub headers:reqwest::header::HeaderMap,pub body:Vec<u8>}
pub fn bytes(url:&str,user_agent:&str,query:&[(String,String)],headers:&[(String,String)],body:Option<&serde_json::Value>,limit:usize)->Result<Reply,String>{
    with_http(|runtime,client|runtime.block_on(async{
        let mut response=send(client,url,user_agent,query,headers,body).await?;
        let status=response.status().as_u16();let headers=response.headers().clone();
        if !(200..300).contains(&status){return Ok(Reply{status,headers,body:vec![]})}
        let total=response.content_length();if total.is_some_and(|n|n>limit as u64){return Err(crate::locale::tr("Ответ сервера больше лимита предпросмотра").into());}
        let mut data=Vec::new();while let Some(chunk)=wait(response.chunk()).await?.map_err(|e|super::describe_reqwest_error(&e))?{
            if data.len().saturating_add(chunk.len())>limit{return Err(crate::locale::tr("Ответ сервера больше лимита предпросмотра").into());}data.extend_from_slice(&chunk);
        }
        crate::downloads::check()?;if total.is_some_and(|v|v!=data.len()as u64){return Err(crate::locale::tr("Получен неполный ответ сервера").into());}Ok(Reply{status,headers,body:data})
    }))
}
pub fn json<T:serde::de::DeserializeOwned>(url:&str,user_agent:&str,query:&[(String,String)],body:Option<&serde_json::Value>)->Result<T,String>{
    let reply=bytes(url,user_agent,query,&[],body,32*1024*1024)?;
    if !(200..300).contains(&reply.status){return Err(crate::locale::formatted("HTTP {} при запросе каталога", &[format!("{}", reply.status)], &[]));}
    serde_json::from_slice(&reply.body).map_err(|e|crate::locale::formatted("Некорректный ответ каталога: {e}", &[], &[("e", format!("{}", e))]))
}

#[cfg(test)]
mod resume_tests {
    use std::{io::{Read,Write},net::TcpListener,sync::{Arc,Mutex},thread};
    fn transfer(mode:u8) {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let url=format!("http://{}/file",listener.local_addr().unwrap());
        let requests=Arc::new(Mutex::new(Vec::new()));let captured=requests.clone();
        let server=thread::spawn(move || {
            for step in 0..if mode==2 {3}else{2} {
                let (mut stream,_)=listener.accept().unwrap();stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
                let mut request=vec![];let mut byte=[0];
                while stream.read(&mut byte).unwrap_or(0)>0 {request.push(byte[0]);if request.ends_with(b"\r\n\r\n"){break;}}
                captured.lock().unwrap().push(String::from_utf8_lossy(&request).to_ascii_lowercase());
                let reply=if step==0 {"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"v1\"\r\nConnection: close\r\n\r\nabc"}
                    else if mode==0 {"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"v1\"\r\nConnection: close\r\n\r\ndef"}
                    else if mode==2&&step==1 {"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 1-3/6\r\nETag: \"v1\"\r\nConnection: close\r\n\r\nXYZ"}
                    else {"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"v2\"\r\nConnection: close\r\n\r\nuvwxyz"};
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        let path=std::env::temp_dir().join(format!("imlauncher-resume-{}.part",uuid::Uuid::new_v4()));
        let result=super::download_to_path(&url,"ImLauncher-test",&path,1024,&mut|_,_|{}).unwrap();
        assert_eq!(result,6);
        assert_eq!(std::fs::read(&path).unwrap(),if mode==0 {b"abcdef"}else{b"uvwxyz"});
        server.join().unwrap();
        let requests=requests.lock().unwrap();
        assert!(requests[1].contains("range: bytes=3-"));
        assert!(requests[1].contains("if-range:"));
        if mode==2 {assert!(!requests[2].contains("range:"));}
        let _=std::fs::remove_file(path);
    }
    #[test] fn goal_network_worker_shutdown_is_bounded(){
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (started_tx,started_rx)=std::sync::mpsc::channel();
        let (release_tx,release_rx)=std::sync::mpsc::channel();
        runtime.spawn_blocking(move||{started_tx.send(()).unwrap();let _=release_rx.recv();});
        started_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        let state=super::HttpState{runtime:Some(runtime),client:None};
        let started=std::time::Instant::now();drop(state);
        let elapsed=started.elapsed();let _=release_tx.send(());
        assert!(elapsed<std::time::Duration::from_millis(1500),"worker shutdown stalled: {elapsed:?}");
    }
    #[test] fn transfer_resumes_after_connection_closes(){transfer(0);}
    #[test] fn transfer_restarts_when_server_ignores_range(){transfer(1);}
    #[test] fn transfer_rejects_incorrect_content_range(){transfer(2);}
}
