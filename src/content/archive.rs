//! Bounded seekable HTTP reader: ZIP previews fetch the directory and index, not embedded worlds.
use std::{collections::BTreeMap,io::{self,Read,Seek,SeekFrom}};
use reqwest::blocking::Client;
const PAGE:u64=256*1024;
const BUDGET:usize=16*1024*1024;
const FALLBACK:usize=32*1024*1024;

pub struct RemoteArchive {
    url:String,length:u64,position:u64,etag:Option<String>,
    pages:BTreeMap<u64,Vec<u8>>,whole:Option<Vec<u8>>,fetched:usize,
}
impl RemoteArchive {
    pub fn open(_client:Client,url:&str,expected:u64)->Result<Self,String> {
        let reply=crate::network::stream::bytes(url,"ImLauncher",&[],&[("Range".into(),"bytes=0-0".into()),("Accept-Encoding".into(),"identity".into())],None,FALLBACK)?;
        let etag=reply.headers.get("etag").and_then(|v|v.to_str().ok()).map(str::to_string);
        let (length,whole)=if reply.status==206 {
            let(start,end,total)=content_range(reply.headers.get("content-range").and_then(|v|v.to_str().ok()).unwrap_or(""))?;
            if start!=0||end!=0||reply.body.len()!=1{return Err(crate::locale::tr("Сервер вернул некорректный диапазон архива").into());}(total,None)
        }else if reply.status==200{(reply.body.len()as u64,Some(reply.body))}else{return Err(crate::locale::formatted("HTTP {} при чтении архива", &[format!("{}", reply.status)], &[]))};
        if length==0||(expected>0&&expected!=length){return Err(crate::locale::tr("Размер архива не совпадает с выбранной версией").into());}
        Ok(Self{url:url.into(),length,position:0,etag,pages:BTreeMap::new(),whole,fetched:0})
    }
    fn page(&mut self,key:u64)->io::Result<&[u8]> {
        if !self.pages.contains_key(&key) {
            let end=(key+PAGE).min(self.length)-1;let size=(end-key+1) as usize;
            if self.fetched+size>BUDGET{return Err(io::Error::other(crate::locale::tr("Превышен лимит чтения предпросмотра архива")));}
            let mut headers=vec![("Range".into(),format!("bytes={key}-{end}")),("Accept-Encoding".into(),"identity".into())];
            if let Some(etag)=self.etag.as_ref().filter(|s|!s.starts_with("W/")){headers.push(("If-Range".into(),etag.clone()));}
            let reply=crate::network::stream::bytes(&self.url,"ImLauncher",&[],&headers,None,size).map_err(io::Error::other)?;
            if reply.status!=206{return Err(io::Error::other(crate::locale::tr("Архив изменился или сервер не поддерживает диапазоны")));}
            let range=content_range(reply.headers.get("content-range").and_then(|v|v.to_str().ok()).unwrap_or("")).map_err(io::Error::other)?;
            if range!=(key,end,self.length){return Err(io::Error::other(crate::locale::tr("Некорректный диапазон данных архива")));}
            if let Some(etag)=&self.etag{if reply.headers.get("etag").and_then(|v|v.to_str().ok()).is_some_and(|v|v!=etag){return Err(io::Error::other(crate::locale::tr("Архив изменился во время предпросмотра")));}}
            let data=reply.body;if data.len()!=size{return Err(io::Error::other(crate::locale::tr("Обрезанный диапазон архива")));}
            self.fetched+=size;self.pages.insert(key,data);
        }
        Ok(self.pages.get(&key).unwrap())
    }
}
impl Read for RemoteArchive {
    fn read(&mut self,target:&mut [u8])->io::Result<usize>{
        if target.is_empty()||self.position>=self.length{return Ok(0)}
        let remaining=(self.length-self.position).min(target.len() as u64) as usize;
        if let Some(whole)=&self.whole {target[..remaining].copy_from_slice(&whole[self.position as usize..self.position as usize+remaining]);self.position+=remaining as u64;return Ok(remaining)}
        let key=self.position/PAGE*PAGE;let offset=(self.position-key) as usize;let page=self.page(key)?;
        let amount=remaining.min(page.len()-offset);target[..amount].copy_from_slice(&page[offset..offset+amount]);self.position+=amount as u64;Ok(amount)
    }
}
impl Seek for RemoteArchive {
    fn seek(&mut self,from:SeekFrom)->io::Result<u64>{
        let next=match from {SeekFrom::Start(n)=>n as i128,SeekFrom::End(n)=>self.length as i128+n as i128,SeekFrom::Current(n)=>self.position as i128+n as i128};
        if next<0||next>self.length as i128{return Err(io::Error::other(crate::locale::tr("Выход за границы архива")));}
        self.position=next as u64;Ok(self.position)
    }
}
fn content_range(value:&str)->Result<(u64,u64,u64),String>{
    let value=value.strip_prefix("bytes ").ok_or(crate::locale::tr("Нет Content-Range"))?;
    let (range,total)=value.split_once('/').ok_or(crate::locale::tr("Некорректный Content-Range"))?;
    let (start,end)=range.split_once('-').ok_or(crate::locale::tr("Некорректный Content-Range"))?;
    let n=|s:&str|s.parse::<u64>().map_err(|_|crate::locale::tr("Некорректный Content-Range").to_string());
    let result=(n(start)?,n(end)?,n(total)?);
    if result.0>result.1||result.1>=result.2{return Err(crate::locale::tr("Некорректный Content-Range").into());}Ok(result)
}
#[cfg(test)] mod tests {use super::*;#[test]fn ranges_require_consistent_bounds(){assert_eq!(content_range("bytes 0-0/42").unwrap(),(0,0,42));for invalid in ["bytes 5-2/10","bytes 0-10/10","bytes 0-1/*","0-1/5"]{assert!(content_range(invalid).is_err());}}}
