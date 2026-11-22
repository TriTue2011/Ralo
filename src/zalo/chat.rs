//! Gửi theo chat.py của Python; mọi transport đi qua ZaloHttp.
use std::{sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}},time::Duration};
use serde_json::{Value,json};
use super::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session};

pub const CHAT:&str="https://chat-wpa.zalo.me";
pub const GROUP:&str="https://group-wpa.zalo.me";
pub const FILES:&str="https://files-wpa.zalo.me";
static LAST_ID:AtomicU64=AtomicU64::new(0);

pub fn new_client_id()->u64 { next_id(&LAST_ID,(crate::auth::now()*1000.0) as u64) }
fn next_id(last:&AtomicU64,now:u64)->u64 {
    let old=last.fetch_update(Ordering::SeqCst,Ordering::SeqCst,|old|Some(now.max(old+1))).unwrap();
    now.max(old+1)
}

#[derive(Debug)]
pub enum Error { Http(super::http::Error),Crypto(crypto::Error),Status(u16),Protocol(&'static str),LoggedOut }
impl std::fmt::Display for Error {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        match self {Self::Http(e)=>e.fmt(f),Self::Crypto(e)=>e.fmt(f),Self::Status(s)=>write!(f,"zalo_http_status={s}"),
            Self::Protocol(s)=>f.write_str(s),Self::LoggedOut=>f.write_str("chua_dang_nhap")}
    }
}
impl From<super::http::Error> for Error {fn from(e:super::http::Error)->Self{Self::Http(e)}}
impl From<crypto::Error> for Error {fn from(e:crypto::Error)->Self{Self::Crypto(e)}}

pub struct Chat {
    pub(super) http:Arc<ZaloHttp>,pub(super) endpoints:ZaloEndpoints,pub(super) session:Session,
    pub(super) identity:(i64,i64),pub(super) valid:Arc<AtomicBool>,
    pub(super) files:Arc<super::file_async::FileAsync>,
    pub file_timeout:Duration,
    ttl_cache:tokio::sync::Mutex<(Option<std::time::Instant>,std::collections::HashMap<String,u64>)>,
}
pub struct Sent {pub data:Value,pub client_id:u64}

impl Chat {
    pub fn new(http:Arc<ZaloHttp>,endpoints:ZaloEndpoints,session:Session,identity:(i64,i64),valid:Arc<AtomicBool>,files:Arc<super::file_async::FileAsync>)->Self {
        Self {http,endpoints,session,identity,valid,files,file_timeout:Duration::from_secs(120),ttl_cache:tokio::sync::Mutex::new((None,std::collections::HashMap::new()))}
    }
    pub fn own(&self)->String {self.session.uid_text()}
    pub fn device(&self)->&str {&self.session.device_id}
    pub fn is_active(&self)->bool {self.valid.load(Ordering::Acquire)}
    pub fn reaction_host(&self)->Result<String,Error>{
        let Some(raw)=self.session.service("reaction").filter(|s|!s.trim().is_empty())else{return Ok("https://reaction.chat.zalo.me".into());};
        let host=if raw.contains("://"){raw.trim().to_owned()}else{format!("https://{}",raw.trim())};
        let url=self.endpoints.server_url(&host)?;
        if url.path()!="/"||url.query().is_some()||url.fragment().is_some(){return Err(Error::Http(super::http::Error::BlockedUrl));}
        Ok(host.trim_end_matches('/').into())
    }
    pub(super) fn url(&self,host:&str,path:&str)->Result<reqwest::Url,Error> { self.url_with_identity(host,path,self.identity) }
    fn url_with_identity(&self,host:&str,path:&str,identity:(i64,i64))->Result<reqwest::Url,Error> {
        let mut url=self.endpoints.service_url(host,path)?;
        url.query_pairs_mut().append_pair("zpw_ver",&identity.1.to_string()).append_pair("zpw_type",&identity.0.to_string());Ok(url)
    }
    pub(super) fn active(&self)->Result<(),Error> {
        if !self.valid.load(Ordering::Acquire){return Err(Error::LoggedOut);}Ok(())
    }
    pub(super) fn decode(&self,status:reqwest::StatusCode,payload:Value)->Result<Value,Error> {
        if status!=reqwest::StatusCode::OK{return Err(Error::Status(status.as_u16()));}
        Ok(crypto::postlogin(&payload,self.session.encryption_key())?)
    }
    pub async fn request(&self,post:bool,host:&str,path:&str,body:Value)->Result<Value,Error> {
        self.request_as(post,host,path,body,self.identity).await
    }
    pub async fn request_as(&self,post:bool,host:&str,path:&str,body:Value,identity:(i64,i64))->Result<Value,Error> {
        self.active()?;
        let mut url=self.url_with_identity(host,path,identity)?;
        let enc=crypto::session_encrypt(self.session.encryption_key(),&body)?;
        let (status,payload)=if post {
            let form=format!("params={}",percent_encoding::utf8_percent_encode(&enc,percent_encoding::NON_ALPHANUMERIC));
            self.http.post_form(url,form,Duration::from_secs(30)).await?
        }else{
            url.query_pairs_mut().append_pair("params",&enc);
            self.http.get_json(url,Duration::from_secs(30)).await?
        };
        self.decode(status,payload)
    }
    pub async fn voicecall(&self,path:&str,body:Value)->Result<Value,Error> {
        let kind=std::env::var("ZALO_PC_CALL_CLIENT").unwrap_or_else(|_|"pc".into());
        let (ty,version)=match kind.as_str(){"web"=>(30,695),"mobile"=>(25,693),"auto"=>self.identity,_=>(24,697)};
        let version=std::env::var("ZALO_PC_CALL_VERSION").ok().and_then(|v|v.parse().ok()).unwrap_or(version);
        self.request_as(false,"https://voicecall-wpa.zalo.me",&format!("/api/voicecall/{path}"),body,(ty,version)).await
    }
    pub async fn send_text(&self,kind:&str,id:&str,message:&str,ttl:u64,mentions:Vec<Value>,styles:Option<Value>)->Result<Sent,Error> {
        let client_id=new_client_id();
        let mut body=json!({"message":message,"clientId":client_id,"ttl":ttl});
        let (host,path,post)=if kind=="group" {
            body["grid"]=json!(id);body["visibility"]=json!(0);
            if !mentions.is_empty(){
                body["mentionInfo"]=json!(serde_json::to_string(&mentions).unwrap());body["language"]=json!("vi");
                (GROUP,"/api/group/mention",true)
            }else{body["imei"]=json!(self.session.device_id);(GROUP,"/api/group/sendmsg",false)}
        }else{body["toid"]=json!(id);body["imei"]=json!(self.session.device_id);(CHAT,"/api/message/sms",false)};
        if let Some(styles)=styles {body["textProperties"]=json!(json!({"styles":styles,"ver":0}).to_string());}
        let data=self.request(post,host,path,body).await?;
        confirmed(&data)?;Ok(Sent {data,client_id})
    }
    pub async fn send_link(&self,kind:&str,id:&str,input:&Value,ttl:u64)->Result<Sent,Error> {
        let client_id=new_client_id();
        let mut body=json!({"msg":input["message"].as_str().unwrap_or(""),"href":input["link"].as_str().unwrap().trim(),
            "title":input["title"].as_str().unwrap_or(""),"desc":input["desc"].as_str().unwrap_or(""),
            "language":"vi","clientId":client_id,"ttl":ttl});
        let thumb=input["thumbnail"].as_str().filter(|s|!s.is_empty()).or_else(||input["thumb"].as_str()).unwrap_or("");
        if !thumb.is_empty(){body["thumb"]=json!(thumb);}
        let (host,path)=if kind=="group"{
            body["grid"]=json!(id);body["mentionInfo"]=json!("[]");body["visibility"]=json!(0);body["imei"]=json!(self.session.device_id);
            (GROUP,"/api/group/sendlink")
        }else{body["toId"]=json!(id);body["mentionInfo"]=json!("");(CHAT,"/api/message/link")};
        let data=self.request(true,host,path,body).await?;confirmed(&data)?;Ok(Sent {data,client_id})
    }
    pub async fn conversation_ttl(&self,id:&str)->u64 {
        let mut cache=self.ttl_cache.lock().await;
        if cache.0.is_none_or(|at|at.elapsed()>=Duration::from_secs(600)){
            match self.request(false,"https://tt-convers-wpa.chat.zalo.me","/api/conv/autodelete/getConvers",json!({})).await {
                Ok(data)=>{cache.1=data["convers"].as_array().into_iter().flatten().filter_map(|v|Some((super::cursor::text(&v["destId"]),integer(&v["ttl"])?))).collect();cache.0=Some(std::time::Instant::now());}
                Err(_)=>cache.0=Some(std::time::Instant::now()-Duration::from_secs(570)),
            }
        }cache.1.get(id).copied().unwrap_or(0)
    }
    pub(super) async fn post_retry(&self,host:&str,path:&str,body:Value)->Result<Value,Error>{
        for attempt in 0..3 {
            let result=self.request(true,host,path,body.clone()).await;
            if attempt<2&&matches!(result,Err(Error::Crypto(crypto::Error::Inner(Some(112))|crypto::Error::Outer(Some(112))))){tokio::time::sleep(Duration::from_secs(2)).await;}else{return result;}
        }unreachable!()
    }
}

pub fn confirmed(data:&Value)->Result<(),Error> {
    if crate::store::first(data,&["msgId","msgID","messageId"]).is_empty(){return Err(Error::Protocol("zalo_khong_tra_ma_tin"));}Ok(())
}

pub fn mentions(message:&str,input:&Value)->Result<Vec<Value>,&'static str> {
    if input.is_null(){return Ok(Vec::new());}
    let list=input.as_array().ok_or("chat: mentions phai la danh sach")?;
    let total=message.encode_utf16().count();let mut cursor=0;let mut out=Vec::new();
    for item in list {
        let uid=super::cursor::text(&item["uid"]);let uid=uid.trim();
        if !item.is_object()||uid.is_empty(){return Err("chat: moi mention can uid");}
        let (pos,len)=if !item["pos"].is_null()&&!item["len"].is_null(){
            (integer(&item["pos"]).ok_or("chat: mention pos/len phai la so")?,integer(&item["len"]).ok_or("chat: mention pos/len phai la so")?)
        }else{
            let name=item["name"].as_str().unwrap_or(if uid=="-1"{"All"}else{""}).trim();
            if name.is_empty(){return Err("chat: mention can pos+len hoac name");}
            let needle=format!("@{}",name.trim_start_matches('@'));
            let at=message[cursor..].find(&needle).ok_or("chat: khong thay ten trong tin de mention")?+cursor;
            cursor=at+needle.len();(message[..at].encode_utf16().count() as u64,needle.encode_utf16().count() as u64)
        };
        if len==0||pos.checked_add(len).is_none_or(|n|n>total as u64){return Err("chat: mention vuot do dai tin");}
        out.push(json!({"pos":pos,"uid":uid,"len":len,"type":if uid=="-1"{1}else{0}}));
    }Ok(out)
}
pub fn integer(value:&Value)->Option<u64> {value.as_u64().or_else(||value.as_str()?.parse().ok())}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_are_monotonic_in_same_millisecond_and_clock_rollback() {
        let last=AtomicU64::new(0);assert_eq!(next_id(&last,100),100);
        for id in 101..1001{assert_eq!(next_id(&last,100),id);}assert_eq!(next_id(&last,1),1001);
        let mut threads=Vec::new();let ids=Arc::new(AtomicU64::new(0));
        for _ in 0..8 {let ids=ids.clone();threads.push(std::thread::spawn(move ||(0..1000).map(|_|next_id(&ids,100)).collect::<Vec<_>>()));}
        let mut all:Vec<_>=threads.into_iter().flat_map(|t|t.join().unwrap()).collect();all.sort_unstable();all.dedup();assert_eq!(all.len(),8000);
    }
    #[test]
    fn utf16_mentions_and_invalid_ranges() {
        assert_eq!(mentions("😀 @Tên",&json!([{"uid":"fake-peer","name":"Tên"}])).unwrap(),vec![json!({"uid":"fake-peer","pos":3,"len":4,"type":0})]);
        for input in [json!({}),json!([{}]),json!([{"uid":"fake","pos":100,"len":1}]),json!([{"uid":"fake","name":"absent"}])]{assert!(mentions("test",&input).is_err());}
    }
}

// M7
impl Chat {
    pub(crate) async fn get_without_params(&self, host: &str, path: &str) -> Result<Value, Error> {
        self.active()?;
        let url = self.url(host, path)?;
        let (status, payload) = self.http.get_json(url, Duration::from_secs(30)).await?;
        self.decode(status, payload)
    }

    pub(crate) async fn request_voice2text(&self, url: &str) -> Result<Value, Error> {
        let raw = self.session.service("ai_features").map(str::trim).filter(|value| !value.is_empty())
            .unwrap_or("https://tt-ai-features-wpa.chat.zalo.me");
        let host = if raw.contains("://") { raw.to_owned() } else { format!("https://{raw}") };
        let parsed = reqwest::Url::parse(&host).map_err(|_| super::http::Error::BlockedUrl)?;
        if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(super::http::Error::BlockedUrl.into());
        }
        self.request(true, host.trim_end_matches('/'), "/api/aifeatures/voice2text", json!({"url":url})).await
    }
}
