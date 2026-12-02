//! Gửi theo chat.py của Python; mọi transport đi qua ZaloHttp.
use std::{sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}},time::Duration};
use serde_json::{Value,json};
use super::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session};

pub const CHAT:&str="https://chat-wpa.zalo.me";
pub const GROUP:&str="https://group-wpa.zalo.me";
pub const FILES:&str="https://files-wpa.zalo.me";
pub const WEB_CALL_UNSUPPORTED_ERROR: &str = "goi_dien_can_dang_nhap_pc";
pub const WEB_CALL_UNSUPPORTED_HINT: &str = "Gọi điện cần đăng nhập kiểu PC";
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
pub struct Sent {pub data:Value,pub client_id:u64,pub file_url:Option<String>,pub thumb_url:Option<String>}

impl Chat {
    pub fn new(http:Arc<ZaloHttp>,endpoints:ZaloEndpoints,session:Session,identity:(i64,i64),valid:Arc<AtomicBool>,files:Arc<super::file_async::FileAsync>)->Self {
        Self {http,endpoints,session,identity,valid,files,file_timeout:Duration::from_secs(120),ttl_cache:tokio::sync::Mutex::new((None,std::collections::HashMap::new()))}
    }
    pub fn own(&self)->String {self.session.uid_text()}
    pub fn device(&self)->&str {&self.session.device_id}
    pub fn is_active(&self)->bool {self.valid.load(Ordering::Acquire)}
    pub fn client_kind(&self) -> super::qr_login::ClientKind {
        self.session
            .client()
            .unwrap_or_else(|| super::qr_login::ClientKind::from_identity(self.identity))
    }
    pub fn is_web_session(&self) -> bool {
        self.client_kind() == super::qr_login::ClientKind::Web
    }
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
        self.request_as_with_options(post,host,path,body,identity,None,true).await
    }
    pub async fn request_as_with_options(&self,post:bool,host:&str,path:&str,body:Value,identity:(i64,i64),user_agent:Option<&str>,send_origin:bool)->Result<Value,Error> {
        self.active()?;
        let mut url=self.url_with_identity(host,path,identity)?;
        let enc=crypto::session_encrypt(self.session.encryption_key(),&body)?;
        let (status,payload)=if post {
            let form=format!("params={}",percent_encoding::utf8_percent_encode(&enc,percent_encoding::NON_ALPHANUMERIC));
            self.http.post_body_with_options(url,"application/x-www-form-urlencoded".into(),form.into_bytes(),Duration::from_secs(30),user_agent,send_origin).await?
        }else{
            url.query_pairs_mut().append_pair("params",&enc);
            self.http.get_json_with_options(url,Duration::from_secs(30),user_agent,send_origin).await?
        };
        self.decode(status,payload)
    }
    pub fn msg_infos(&self,raws:&[Value],group:bool)->Vec<Value> { msg_infos(raws,group,&self.own()) }
    /// Báo người gửi «đã nhận» (POST /api/message/deliveredv2 hoặc /api/group/deliveredv2) — Zalo PC gửi ngay khi tin đến; Python gộp 150 ms.
    pub async fn send_delivered(&self,kind:&str,thread:&str,raws:&[Value])->Result<Value,Error> {
        let group=kind=="group";let mut infos=json!({"seen":0,"data":self.msg_infos(raws,group)});let mut body=json!({});
        if group{infos["grid"]=json!(thread);body["imei"]=json!(self.device());}
        body["msgInfos"]=json!(infos.to_string());
        self.request(true,if group{GROUP}else{CHAT},if group{"/api/group/deliveredv2"}else{"/api/message/deliveredv2"},body).await
    }
    /// Hỏi Zalo phiên còn sống không (zca-js auth/keepAlive: GET chat /keepalive, params AES {imei}); Python gọi mỗi 300 giây.
    pub async fn keep_alive(&self)->Result<Value,Error> {
        self.request(false,CHAT,"/keepalive",json!({"imei":self.session.device_id})).await
    }
    pub async fn voicecall(&self,path:&str,body:Value)->Result<Value,Error> {
        if self.is_web_session() {
            return Err(Error::Protocol(WEB_CALL_UNSUPPORTED_ERROR));
        }
        let kind=std::env::var("ZALO_PC_CALL_CLIENT").unwrap_or_else(|_|"pc".into());
        let version_override=std::env::var("ZALO_PC_CALL_VERSION").ok();
        let (ty,version,ua)=resolve_voicecall_identity(&kind,version_override.as_deref(),self.identity,self.session.saved_user_agent());
        self.request_as_with_options(false,"https://voicecall-wpa.zalo.me",&format!("/api/voicecall/{path}"),body,(ty,version),Some(&ua),false).await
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
        confirmed(&data)?;Ok(Sent {data,client_id,file_url:None,thumb_url:None})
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
        let data=self.request(true,host,path,body).await?;confirmed(&data)?;Ok(Sent {data,client_id,file_url:None,thumb_url:None})
    }
    pub async fn undo_message(&self,kind:&str,thread:&str,msg_id:&str,cli_msg_id:Option<u64>)->Result<Value,Error> {
        let client_id=new_client_id();
        let mut body=json!({"msgId":msg_id,"clientId":client_id});
        if let Some(cli)=cli_msg_id {body["cliMsgIdUndo"]=json!(cli);}
        let (host,path)=if kind=="group" {
            body["grid"]=json!(thread);body["visibility"]=json!(0);body["imei"]=json!(self.session.device_id);
            (GROUP,"/api/group/undomsg")
        } else {
            body["toid"]=json!(thread);
            (CHAT,"/api/message/undo")
        };
        self.request(true,host,path,body).await
    }
    pub async fn conversation_ttl(&self,id:&str)->u64 {
        let mut cache=self.ttl_cache.lock().await;
        if cache.0.is_none_or(|until|std::time::Instant::now()>=until){
            match self.request(false,"https://tt-convers-wpa.chat.zalo.me","/api/conv/autodelete/getConvers",json!({})).await {
                Ok(data)=>{cache.1=data["convers"].as_array().into_iter().flatten().filter_map(|v|Some((super::cursor::text(&v["destId"]),integer(&v["ttl"])?))).collect();cache.0=Some(std::time::Instant::now()+Duration::from_secs(600));}
                Err(_)=>cache.0=Some(std::time::Instant::now()+Duration::from_secs(30)),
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

pub(crate) fn resolve_voicecall_identity(
    kind: &str,
    version_override: Option<&str>,
    login_identity: (i64, i64),
    web_user_agent: Option<&str>,
) -> (i64, i64, String) {
    let (ty, default_ver, ua) = match kind.trim().to_ascii_lowercase().as_str() {
        "web" => (
            30,
            695,
            super::qr_login::ClientKind::Web.resolve_user_agent((30, 695), web_user_agent),
        ),
        "mobile" => (25, 693, super::qr_login::ClientKind::Pc.user_agent((24, 697))),
        "auto" => {
            let ua = super::qr_login::ClientKind::from_identity(login_identity)
                .resolve_user_agent(login_identity, web_user_agent);
            (login_identity.0, login_identity.1, ua)
        }
        _ => (24, 697, super::qr_login::ClientKind::Pc.user_agent((24, 697))),
    };
    let version = version_override
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| v.parse().ok())
        .unwrap_or(default_ver);
    (ty, version, ua)
}

/// Lỗi keepAlive báo PHIÊN HẾT HẠN (600/401/403, kể cả trong lớp ngoài/trong của phong bì mã hoá); mọi lỗi khác (mạng, 5xx, mã lạ) là tạm thời, không được xóa phiên.
/// `data` của msgInfos (deliveredv2/seenv2) như Zalo PC / bản Python `msg_infos`: mỗi tin {cmi,gmi,si,di,mt,st,at,cmd,ts}; tối đa 50 tin MỚI nhất.
pub fn msg_infos(raws:&[Value],group:bool,own:&str)->Vec<Value> {
    let missing=|v:&Value|if v.is_null()||v==""{json!(-1)}else{v.clone()};
    let skip=raws.len().saturating_sub(50);
    raws[skip..].iter().map(|raw|{
        let sender=crate::store::first(raw,&["uidFrom","fromUid"]);let dest=crate::store::first(raw,&["idTo","toUid"]);
        let dest=if group{dest.strip_prefix('g').unwrap_or(&dest).to_owned()}else{dest};
        json!({"cmi":raw["cliMsgId"],"gmi":raw["msgId"],"si":sender,"di":if group||(!dest.is_empty()&&dest!=own&&dest!=sender){dest}else{"0".into()},
            "mt":raw.get("originMsgType").unwrap_or(&raw["msgType"]),"st":missing(&raw["st"]),"at":missing(&raw["at"]),"cmd":missing(&raw["cmd"]),
            "ts":raw.get("ts").or_else(||raw.get("sendDttm")).cloned().unwrap_or(json!(-1))})
    }).collect()
}

pub fn keep_alive_auth_error(error:&Error)->bool {
    matches!(error,
        Error::Status(401|403)
        | Error::Crypto(crypto::Error::Outer(Some(600|401|403)) | crypto::Error::Inner(Some(600|401|403))))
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
    /// msgInfos của «đã nhận»: 1-1 tin của người khác gửi cho mình ⇒ di="0"; nhóm ⇒ di = mã nhóm bỏ tiền tố g; thiếu st/at/cmd ⇒ -1; tối đa 50 tin mới nhất.
    #[test]
    fn delivered_msg_infos_match_the_python_shape() {
        let raw=json!({"uidFrom":"fake-peer","idTo":"fake-own","msgId":"11","cliMsgId":"22","msgType":"webchat","ts":"1700000000"});
        let one=msg_infos(&[raw.clone()],false,"fake-own");
        assert_eq!(one[0],json!({"cmi":"22","gmi":"11","si":"fake-peer","di":"0","mt":"webchat","st":-1,"at":-1,"cmd":-1,"ts":"1700000000"}));
        let grp=json!({"uidFrom":"fake-peer","idTo":"gGRP9","msgId":"1","cliMsgId":"2","originMsgType":"chat.photo","msgType":"x","st":3,"at":0,"cmd":5});
        let g=msg_infos(&[grp],true,"fake-own");
        assert_eq!((g[0]["di"].as_str(),g[0]["mt"].as_str(),g[0]["st"].as_i64(),g[0]["at"].as_i64()),(Some("GRP9"),Some("chat.photo"),Some(3),Some(0)));
        let many:Vec<Value>=(0..60).map(|n|json!({"uidFrom":"p","idTo":"fake-own","msgId":n.to_string(),"cliMsgId":"c"})).collect();
        let out=msg_infos(&many,false,"fake-own");
        assert_eq!((out.len(),out[0]["gmi"].as_str(),out[49]["gmi"].as_str()),(50,Some("10"),Some("59")),"giữ 50 tin MỚI nhất");
    }
    /// keepAlive: chỉ 600/401/403 (kể cả trong phong bì mã hoá) là «phiên chết»; lỗi mạng/5xx/mã lạ là tạm thời (đúng bản Python _classify_keepalive_error).
    #[test]
    fn keep_alive_errors_classify_auth_versus_transient_like_python() {
        use super::super::crypto::Error as C;
        for auth in [Error::Status(401),Error::Status(403),Error::Crypto(C::Outer(Some(600))),Error::Crypto(C::Inner(Some(600))),Error::Crypto(C::Inner(Some(401))),Error::Crypto(C::Outer(Some(403)))] {
            assert!(keep_alive_auth_error(&auth),"{auth}");
        }
        for transient in [Error::Status(500),Error::Status(502),Error::Status(404),Error::Crypto(C::Inner(Some(112))),Error::Crypto(C::Inner(None)),Error::Crypto(C::Decrypt),
            Error::Http(super::super::http::Error::Network),Error::Http(super::super::http::Error::Timeout),Error::Protocol("x"),Error::LoggedOut] {
            assert!(!keep_alive_auth_error(&transient),"{transient}");
        }
    }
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
    /// Chủ máy xác nhận chữ «@All»; zca-js/apis/sendMessage.js:121 dùng uid "-1", type 1
    /// cho cả tin chữ và chú thích ảnh. len gồm dấu @; pos/len tính theo UTF-16.
    #[test]
    fn mention_all_is_at_all_type_1_for_text_and_photo_caption() {
        // Tin chữ: dò «@All» không cần name; pos/len theo UTF-16 (😀 = 2 đơn vị).
        assert_eq!(mentions("😀 @All cap nhat",&json!([{"uid":"-1"}])).unwrap(),vec![json!({"pos":3,"uid":"-1","len":4,"type":1})]);
        // Chú thích ảnh: người (type 0) + cả nhóm (type 1), dò theo tên.
        let caption="Anh 😀 @Tu @All";
        let expected=vec![json!({"pos":7,"uid":"u1","len":3,"type":0}),json!({"pos":11,"uid":"-1","len":4,"type":1})];
        assert_eq!(mentions(caption,&json!([{"uid":"u1","name":"Tu"},{"uid":"-1","name":"All"}])).unwrap(),expected);
        // pos/len trình duyệt gửi sẵn (chú thích ảnh): giữ nguyên, type theo uid.
        assert_eq!(mentions(caption,&json!([{"uid":"u1","pos":7,"len":3},{"uid":"-1","pos":11,"len":4}])).unwrap(),expected);
        // vượt độ dài chú thích (15 đơn vị UTF-16) ⇒ lỗi, không gửi thẻ sai.
        assert!(mentions(caption,&json!([{"uid":"-1","pos":12,"len":4}])).is_err());
        // «@Tất cả» không còn là thẻ cả nhóm: không có «@All» trong chú thích ⇒ lỗi.
        assert!(mentions("@Tat ca moi nguoi",&json!([{"uid":"-1"}])).is_err());
    }

    #[test]
    fn voicecall_identity_resolves_pc_mobile_web_and_auto() {
        let firefox_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:136.0) Gecko/20100101 Firefox/136.0";
        assert_eq!(
            resolve_voicecall_identity("pc", None, (30, 695), Some(firefox_ua)),
            (24, 697, "ZaloPC-win32-24v697".to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("mobile", None, (30, 695), Some(firefox_ua)),
            (25, 693, "ZaloPC-win32-24v697".to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("web", None, (24, 697), None),
            (30, 695, crate::zalo::qr_login::WEB_USER_AGENT.to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("web", None, (24, 697), Some(firefox_ua)),
            (30, 695, firefox_ua.to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("web", None, (24, 697), Some("curl/8.0\nBad: 1")),
            (30, 695, crate::zalo::qr_login::WEB_USER_AGENT.to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("auto", None, (30, 695), None),
            (30, 695, crate::zalo::qr_login::WEB_USER_AGENT.to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("auto", None, (30, 695), Some(firefox_ua)),
            (30, 695, firefox_ua.to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("auto", None, (30, 695), Some("Bad\r\nAgent")),
            (30, 695, crate::zalo::qr_login::WEB_USER_AGENT.to_owned())
        );
        assert_eq!(
            resolve_voicecall_identity("auto", Some("701"), (24, 697), Some(firefox_ua)),
            (24, 701, "ZaloPC-win32-24v697".to_owned())
        );
    }

    #[tokio::test]
    async fn conversation_ttl_error_sets_future_retry_deadline_without_instant_underflow() {
        let endpoints=ZaloEndpoints::default();
        let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
        let chat=Chat::new(http,endpoints,Session::default(),(24,697),Arc::new(AtomicBool::new(false)),Arc::new(crate::zalo::file_async::FileAsync::default()));
        let before=std::time::Instant::now();
        assert_eq!(chat.conversation_ttl("peer").await,0);
        let until=chat.ttl_cache.lock().await.0.unwrap();
        assert!(until>=before+Duration::from_secs(25));
    }

    #[tokio::test]
    async fn web_session_blocks_voicecall_without_sending_pc_request() {
        use std::sync::atomic::AtomicUsize;
        use axum::{Router, routing::any};
        use crate::test_support::FakeZalo;

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_handler = hits.clone();
        let server = FakeZalo::spawn(Router::new().route(
            "/api/voicecall/{*path}",
            any(move || {
                let hits_handler = hits_handler.clone();
                async move {
                    hits_handler.fetch_add(1, Ordering::Relaxed);
                    "{}"
                }
            }),
        ))
        .await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg==",
            "device_id": "synthetic-device",
            "uid": "fake-own",
            "client": "web"
        }))
        .unwrap();
        let chat = Chat::new(
            http.clone(),
            endpoints.clone(),
            session,
            (30, 695),
            Arc::new(AtomicBool::new(true)),
            Arc::new(crate::zalo::file_async::FileAsync::default()),
        );
        assert!(chat.is_web_session());
        let err = chat.voicecall("requestcall", json!({})).await.unwrap_err();
        assert!(matches!(err, Error::Protocol(msg) if msg == WEB_CALL_UNSUPPORTED_ERROR), "{err}");
        assert_eq!(hits.load(Ordering::Relaxed), 0);

        let pc_session: Session = serde_json::from_value(json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg==",
            "device_id": "synthetic-device",
            "uid": "fake-own",
            "client": "pc"
        }))
        .unwrap();
        let chat_pc = Chat::new(
            http,
            endpoints,
            pc_session,
            (24, 697),
            Arc::new(AtomicBool::new(true)),
            Arc::new(crate::zalo::file_async::FileAsync::default()),
        );
        assert!(!chat_pc.is_web_session());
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
