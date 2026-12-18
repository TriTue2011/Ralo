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
    call_observation: std::sync::Mutex<(Option<Arc<crate::calls::trace::CallTrace>>, Option<(std::time::Instant, f64, u32)>)>,
    ttl_epoch: AtomicU64,
    ttl_cache:tokio::sync::Mutex<(Option<std::time::Instant>,u64,std::collections::HashMap<String,u64>)>,
}
#[derive(Debug)]
pub struct Sent {pub data:Value,pub client_id:u64,pub file_url:Option<String>,pub thumb_url:Option<String>}

/// Một đoạn tin chữ đã gửi: bản ghi Zalo trả về + nội dung/mention/style của riêng đoạn đó
/// (để handler lưu từng đoạn vào kho tin với pos/len đã dời về đầu đoạn).
#[derive(Debug)]
pub struct TextPart {pub sent:Sent,pub text:String,pub mentions:Vec<Value>,pub styles:Option<Value>}

impl Chat {
    pub fn new(http:Arc<ZaloHttp>,endpoints:ZaloEndpoints,session:Session,identity:(i64,i64),valid:Arc<AtomicBool>,files:Arc<super::file_async::FileAsync>)->Self {
        Self {http,endpoints,session,identity,valid,files,file_timeout:Duration::from_secs(120),call_observation:std::sync::Mutex::new((None,None)),ttl_epoch:AtomicU64::new(0),ttl_cache:tokio::sync::Mutex::new((None,0,std::collections::HashMap::new()))}
    }
    pub fn own(&self)->String {self.session.uid_text()}
    pub fn device(&self)->&str {&self.session.device_id}
    pub fn session_fingerprint(&self) -> String { self.session.session_fingerprint() }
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
    pub(crate) fn set_call_trace(&self, trace: Arc<crate::calls::trace::CallTrace>) {
        self.call_observation.lock().unwrap().0 = Some(trace);
    }
    /// Correlation only: a kick within 60 seconds is not proof of causation.
    pub(crate) fn trace_web_call_kick(&self) {
        let observation = self.call_observation.lock().unwrap();
        if let (Some(trace), Some((instant, sent_at, call_id))) = (&observation.0, observation.1) {
            if instant.elapsed() <= Duration::from_secs(60) {
                let detail = format!("web_call_kick_suspect=true sent_at={sent_at:.3} kick_at={:.3} elapsed_ms={} ws_code=3003", crate::auth::now(), instant.elapsed().as_millis());
                trace.note_general("web_call_kick", &format!("call_id={call_id} {detail}"));
            }
        }
    }
    pub async fn voicecall(&self,path:&str,body:Value)->Result<Value,Error> {
        let kind=std::env::var("ZALO_PC_CALL_CLIENT").unwrap_or_else(|_|"pc".into());
        let version_override=std::env::var("ZALO_PC_CALL_VERSION").ok();
        let (ty,version,ua)=resolve_voicecall_identity(&kind,version_override.as_deref(),self.identity,self.session.saved_user_agent());
        let call_id = body.get("callId").or_else(|| body.get("call_id")).and_then(Value::as_u64).unwrap_or(0) as u32;
        let sent_at = crate::auth::now();
        if self.is_web_session() {
            self.call_observation.lock().unwrap().1 = Some((std::time::Instant::now(), sent_at, call_id));
        }
        let result = self.request_as_with_options(false,"https://voicecall-wpa.zalo.me",&format!("/api/voicecall/{path}"),body,(ty,version),Some(&ua),false).await;
        if self.is_web_session() {
            if let Some(trace) = &self.call_observation.lock().unwrap().0 {
                let identity = if ty == 24 { "pc" } else if ty == 30 { "web" } else { "mobile" };
                let detail = format!("web_call_identity={identity} client_type={ty} client_version={version} sent_at={sent_at:.3} ok={} reason={} upstream_code={}", result.is_ok(), if result.is_ok() { "ok" } else { "loi_tin_hieu_zalo" }, result.as_ref().ok().and_then(|v| v.get("error_code")).and_then(Value::as_i64).unwrap_or(0));
                if call_id == 0 { trace.note_general("web_voicecall", &detail); }
                else { trace.note(call_id, "web_voicecall", &detail); }
            }
        }
        result
    }
    /// Gửi tin chữ, chia theo ngân sách 3.000 byte/tin của Zalo PC (P1-10): tin dài được gửi
    /// thành nhiều đoạn liên tiếp, mỗi đoạn ≤ 3000 byte, mention/style tính lại theo đoạn.
    /// Tin > 150.000 ký tự (UTF-16) thì lỗi trước khi gửi, không gửi đoạn nào.
    /// RALO-TRIEN-KHAI-2-4: trả kết quả từng phần — đoạn đã tới Zalo vẫn nằm trong `sent`
    /// khi đoạn sau lỗi, để handler lưu chúng rồi báo partial (retry chỉ gửi phần còn lại).
    pub async fn send_text(&self,kind:&str,id:&str,message:&str,ttl:u64,mentions:Vec<Value>,styles:Option<Value>)->SendTextOutcome {
        let chunks=split_text(message);
        let total=chunks.len();
        if message.encode_utf16().count()>SEND_TEXT_MAX_CHARS{return SendTextOutcome {sent:Vec::new(),error:Some(Error::Protocol("tin_vuot_150000_ky_tu")),total};}
        let mut out=Vec::new();
        for chunk in chunks {
            let end=chunk.start+chunk.text.encode_utf16().count();
            let chunk_mentions=mentions_for_range(&mentions,chunk.start,end);
            let chunk_styles=styles.as_ref().and_then(|s|s.as_array()).map(|a|Value::Array(styles_for_range(a,chunk.start,end))).filter(|v|!v.as_array().is_some_and(|a|a.is_empty()));
            match self.send_text_one(kind,id,&chunk.text,ttl,chunk_mentions.clone(),chunk_styles.clone()).await {
                Ok(sent)=>out.push(TextPart {sent,text:chunk.text,mentions:chunk_mentions,styles:chunk_styles}),
                Err(e)=>return SendTextOutcome {sent:out,error:Some(e),total},
            }
        }
        SendTextOutcome {sent:out,error:None,total}
    }
    async fn send_text_one(&self,kind:&str,id:&str,message:&str,ttl:u64,mentions:Vec<Value>,styles:Option<Value>)->Result<Sent,Error> {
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
    /// Gửi danh thiếp (P1-5) — Zalo PC `forwardContactOA`: nhóm POST /api/group/contact
    /// (cmd 11827), 1-1 POST /api/message/contact (cmd 11774). `qr_code_url`/`oa_short_link`
    /// lấy từ liên hệ khi có, không thì chuỗi rỗng; nhóm dùng `g_contact_id` khi có,
    /// không thì `contactId`. Grid nhóm bỏ tiền tố 'g' như PC (khác send_text truyền
    /// nguyên id — xem báo cáo).
    pub async fn send_contact(&self,kind:&str,id:&str,contact_id:&str,qr_code_url:&str,oa_short_link:&str,g_contact_id:Option<&str>,ttl:u64)->Result<Sent,Error> {
        let client_id=new_client_id();
        let mut body=json!({"qrCodeUrl":qr_code_url,"oaShortLink":oa_short_link,"clientId":client_id,"ttl":ttl});
        if let Some(g)=g_contact_id {body["gContactId"]=json!(g);} else {body["contactId"]=json!(contact_id);}
        let (host,path)=if kind=="group" {
            body["grid"]=json!(id.strip_prefix('g').unwrap_or(id));body["visibility"]=json!(0);body["imei"]=json!(self.session.device_id);
            (GROUP,"/api/group/contact")
        }else{body["toId"]=json!(id);(CHAT,"/api/message/contact")};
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
    pub fn invalidate_ttl_sync(&self) {
        self.ttl_epoch.fetch_add(1, Ordering::AcqRel);
    }
    pub async fn invalidate_ttl(&self) {
        self.ttl_epoch.fetch_add(1, Ordering::AcqRel);
        let mut cache = self.ttl_cache.lock().await;
        cache.0 = None;
        cache.1 = self.ttl_epoch.load(Ordering::Acquire);
        cache.2.clear();
    }
    pub async fn conversation_ttl(&self, id: &str) -> u64 {
        let mut cache = self.ttl_cache.lock().await;
        let epoch = self.ttl_epoch.load(Ordering::Acquire);
        if cache.0.is_none_or(|until| std::time::Instant::now() >= until) || cache.1 != epoch {
            match self.request(false, "https://tt-convers-wpa.chat.zalo.me", "/api/conv/autodelete/getConvers", json!({})).await {
                Ok(data) => {
                    cache.2 = data["convers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| Some((super::cursor::text(&v["destId"]), integer(&v["ttl"])?)))
                        .collect();
                    cache.0 = Some(std::time::Instant::now() + Duration::from_secs(600));
                    cache.1 = epoch;
                }
                Err(_) => {
                    cache.0 = Some(std::time::Instant::now() + Duration::from_secs(30));
                    cache.1 = epoch;
                }
            }
        }
        cache.2.get(id).copied().unwrap_or(0)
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

/// Ngân sách tin nhắn của Zalo PC: 3.000 byte/tin (limitMsgByte), kiểm tra ở 1.500 đơn vị UTF-16
/// (limitMsgCheckThreshold = limitMsgByte/2), tối đa 150.000 ký tự/lượt gửi (limitSendTextPerTurn,
/// đếm theo `String.length` của JS, tức đơn vị UTF-16).
pub const MSG_BYTE_LIMIT: usize = 3000;
pub const MSG_CHECK_THRESHOLD: usize = 1500;
pub const SEND_TEXT_MAX_CHARS: usize = 150000;

/// Độ dài byte UTF-8 trên đơn vị UTF-16 — đúng Zalo PC `getStringByteLength`:
/// ASCII=1, 128–2047=2, 2048–65535=3, cặp surrogate (low 0xDC00–0xDFFF bỏ qua 1 đơn vị)=4.
pub fn byte_len(text: &str) -> usize {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut len = units.len();
    let mut i = units.len();
    while i > 0 {
        i -= 1;
        let a = units[i];
        if (128..=2047).contains(&a) {
            len += 1;
        } else if a >= 2048 {
            len += 2;
        }
        if (0xDC00..=0xDFFF).contains(&a) && i > 0 {
            i -= 1; // bỏ qua high surrogate đi kèm low surrogate
        }
    }
    len
}

/// Một đoạn của tin đã chia, kèm vị trí bắt đầu (đơn vị UTF-16) trong tin gốc — để tính lại
/// pos/len mention/style theo đoạn.
pub struct TextChunk {
    pub text: String,
    pub start: usize,
}

/// Zalo PC `findIndexBreak(threshold, text, start, includeBreak, maxTraverse)`:
/// quét ngược từ ước lượng tối đa `max_traverse` ký tự; gặp newline trả ngay; không thì ký tự
/// ngắt tốt nhất trong " ,;)!?." mà ký tự sau là khoảng trắng hoặc cuối chuỗi.
/// Trả `None` khi không có điểm ngắt nào trong cửa sổ quét (PC trả threshold trong trường hợp
/// này — xem `first_chunk` vì sao Ralo không dùng điểm rơi đó).
fn find_index_break(threshold: usize, units: &[u16], start: usize, include_break: bool, max_traverse: usize) -> Option<usize> {
    const BREAKS: &[u8] = b" ,;)!?."; // thứ tự = mức ưu tiên trong PC (indexOf)
    let r = if start == 0 { threshold.saturating_sub(1) } else { start };
    let s = r.saturating_sub(max_traverse);
    let mut best_rank: i32 = -1;
    let mut cut: Option<usize> = None;
    let mut c = r;
    loop {
        if c < units.len() {
            let ch = units[c];
            if ch == b'\n' as u16 {
                return Some(c);
            }
            if let Some(rank) = BREAKS.iter().position(|&b| b as u16 == ch) {
                let next_is_space_or_end = ch == b' ' as u16 || c + 1 >= units.len() || units[c + 1] == b' ' as u16;
                if (rank as i32) > best_rank && next_is_space_or_end {
                    cut = Some(c + usize::from(include_break || ch != b' ' as u16));
                    best_rank = rank as i32;
                }
            }
        }
        if c == s {
            break;
        }
        c -= 1;
    }
    cut
}

/// Tiền tố dài nhất (số đơn vị UTF-16) có `byte_len` ≤ `budget`, không cắt đôi surrogate pair.
fn max_prefix_within_budget(text: &str, budget: usize) -> usize {
    let mut used = 0usize;
    let mut units = 0usize;
    for ch in text.chars() {
        let b = ch.len_utf8();
        if used + b > budget {
            break;
        }
        used += b;
        units += ch.len_utf16();
    }
    units
}

/// Một đoạn đầu theo Zalo PC `getTextToSend`: ước lượng điểm cắt rồi tìm điểm ngắt tốt.
/// Khác PC ở điểm rơi khi không có ký tự ngắt trong cửa sổ quét: PC trả threshold (1500 đơn vị
/// UTF-16) nên tin 3001 ASCII thành 1500+1501; Ralo cắt tại ngân sách byte (đoạn dài nhất
/// ≤ 3000 byte) để tin 3001 ASCII thành 3000+1 — vẫn đúng «3000 byte/đoạn» của phiếu.
fn first_chunk(text: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let n = byte_len(text);
    let a = units.len();
    let s = ((MSG_BYTE_LIMIT as f64 / n as f64) * a as f64).round() as usize;
    let max_traverse = s * 2 / 3;
    let budget = max_prefix_within_budget(text, MSG_BYTE_LIMIT);
    let mut cut = find_index_break(MSG_CHECK_THRESHOLD, &units, s, true, max_traverse).unwrap_or(budget);
    if cut > budget {
        cut = budget;
    }
    // Không cắt đôi surrogate pair: biên cắt nằm giữa high và low surrogate thì lùi 1 đơn vị.
    if cut > 0 && cut < units.len() && (0xDC00..=0xDFFF).contains(&units[cut]) {
        cut -= 1;
    }
    let mut byte_cut = text.len();
    let mut u = 0usize;
    for (i, ch) in text.char_indices() {
        if u >= cut {
            byte_cut = i;
            break;
        }
        u += ch.len_utf16();
    }
    text[..byte_cut].to_owned()
}

/// Kết quả gửi tin dài từng phần: các đoạn đã tới Zalo + lỗi đoạn dừng (nếu có) + tổng số đoạn.
/// Đoạn đã gửi không mất khi đoạn sau lỗi — handler lưu chúng rồi báo partial để retry
/// chỉ gửi phần còn lại, không gửi trùng (RALO-TRIEN-KHAI-2-4).
#[derive(Debug)]
pub struct SendTextOutcome {pub sent:Vec<TextPart>,pub error:Option<Error>,pub total:usize}

/// Hậu tố chưa gửi của tin dài sau khi đã gửi `sent` đoạn: bắt đầu từ vị trí (UTF-16)
/// của đoạn chưa gửi đầu tiên — retry gửi đúng phần còn lại, không gửi trùng đoạn đã tới Zalo.
pub fn unsent_text(message:&str,sent:usize)->&str {
    let chunks=split_text(message);
    let Some(chunk)=chunks.get(sent)else{return "";};
    let start=chunk.start;
    let mut units=0usize;
    for (i,ch) in message.char_indices() {
        if units>=start{return &message[i..];}
        units+=ch.len_utf16();
    }
    ""
}

/// Chia tin dài theo Zalo PC: mỗi đoạn ≤ 3000 byte, ngắt tại newline/dấu câu khi có;
/// phần còn lại được trim như `getRemainText` của PC. Mỗi đoạn kèm vị trí bắt đầu
/// (đơn vị UTF-16) trong tin gốc.
pub fn split_text(text: &str) -> Vec<TextChunk> {
    let mut out = Vec::new();
    let mut start_byte = 0usize;
    let mut rest = text;
    while byte_len(rest) > MSG_BYTE_LIMIT {
        let chunk = first_chunk(rest);
        let start = text[..start_byte].encode_utf16().count();
        if chunk.is_empty() {
            // Điểm ngắt ở 0 (newline đầu tin): PC trim phần còn lại nên vòng lặp vẫn tiến.
            let trimmed = rest.trim_start();
            if trimmed.len() == rest.len() {
                let n = rest.chars().next().map(|c| c.len_utf8()).unwrap_or(0);
                start_byte += n;
                rest = &text[start_byte..];
            } else {
                start_byte += rest.len() - trimmed.len();
                rest = trimmed;
            }
            continue;
        }
        out.push(TextChunk { text: chunk.clone(), start });
        start_byte += chunk.len();
        rest = &text[start_byte..];
        let trimmed = rest.trim_start();
        start_byte += rest.len() - trimmed.len();
        rest = trimmed;
    }
    if !rest.is_empty() {
        out.push(TextChunk { text: rest.to_string(), start: text[..start_byte].encode_utf16().count() });
    }
    out
}

/// Giữ lại mention nằm trọn trong đoạn [start, end) (đơn vị UTF-16), dời pos về đầu đoạn.
/// Mention vượt biên đoạn bị bỏ (không gửi thẻ sai sang đoạn khác).
pub fn mentions_for_range(mentions: &[Value], start: usize, end: usize) -> Vec<Value> {
    mentions
        .iter()
        .filter_map(|m| {
            let pos = m["pos"].as_u64()? as usize;
            let len = m["len"].as_u64()? as usize;
            if pos >= start && pos.checked_add(len).is_some_and(|e| e <= end) {
                let mut m = m.clone();
                m["pos"] = json!(pos - start);
                Some(m)
            } else {
                None
            }
        })
        .collect()
}

/// Cắt style theo biên đoạn [start, end) (đơn vị UTF-16), dời start về đầu đoạn; bỏ style ngoài đoạn.
pub fn styles_for_range(styles: &[Value], start: usize, end: usize) -> Vec<Value> {
    styles
        .iter()
        .filter_map(|s| {
            let style_start = s["start"].as_u64()? as usize;
            let len = s["len"].as_u64()? as usize;
            let seg_start = style_start.max(start);
            let seg_end = style_start.saturating_add(len).min(end);
            if seg_end > seg_start {
                let mut s = s.clone();
                s["start"] = json!(seg_start - start);
                s["len"] = json!(seg_end - seg_start);
                Some(s)
            } else {
                None
            }
        })
        .collect()
}

pub fn integer(value:&Value)->Option<u64> {value.as_u64().or_else(||value.as_str()?.trim().parse().ok())}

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
    async fn invalidate_ttl_sync_forces_refetch_even_within_cache_window() {
        use std::sync::atomic::AtomicUsize;
        use axum::{Router, routing::any};
        use crate::test_support::FakeZalo;

        const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_handler = hits.clone();
        let server = FakeZalo::spawn(Router::new().route(
            "/api/conv/autodelete/getConvers",
            any(move || {
                let hits_handler = hits_handler.clone();
                async move {
                    let n = hits_handler.fetch_add(1, Ordering::AcqRel);
                    let convers = if n == 0 {
                        json!([{"destId": "peer", "ttl": 86_400_000_u64}])
                    } else {
                        json!([])
                    };
                    let inner = json!({"error_code": 0, "data": {"convers": convers}});
                    axum::Json(json!({
                        "error_code": 0,
                        "data": crate::zalo::crypto::session_encrypt(KEY, &inner).unwrap()
                    }))
                }
            }),
        ))
        .await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-device",
            "uid": "fake-own",
            "client": "pc"
        }))
        .unwrap();
        let chat = Chat::new(
            http,
            endpoints,
            session,
            (24, 697),
            Arc::new(AtomicBool::new(true)),
            Arc::new(crate::zalo::file_async::FileAsync::default()),
        );

        assert_eq!(chat.conversation_ttl("peer").await, 86_400_000);
        assert_eq!(hits.load(Ordering::Acquire), 1);
        assert_eq!(chat.conversation_ttl("peer").await, 86_400_000);
        assert_eq!(hits.load(Ordering::Acquire), 1);

        chat.invalidate_ttl_sync();
        assert_eq!(chat.conversation_ttl("peer").await, 0);
        assert_eq!(hits.load(Ordering::Acquire), 2);
    }

    #[tokio::test]
    async fn web_session_sends_voicecall_with_pc_identity() {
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
        chat.voicecall("requestcall", json!({})).await.unwrap();
        assert_eq!(hits.load(Ordering::Relaxed), 1);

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

    /// RALO-TRIEN-KHAI-1-4 (P1-10): chia tin theo ngân sách 3.000 byte/tin của Zalo PC
    /// (getStringByteLength/getTextToSend/findIndexBreak, limitMsgByte=3000).
    #[test]
    fn split_text_uses_pc_byte_budget() {
        // byte_len theo đúng thuật toán PC trên đơn vị UTF-16 (ASCII=1, 128-2047=2, 2048-65535=3, surrogate pair=4).
        assert_eq!(byte_len(""), 0);
        assert_eq!(byte_len("a"), 1);
        assert_eq!(byte_len("à"), 2);
        assert_eq!(byte_len("ệ"), 3);
        assert_eq!(byte_len("😀"), 4);
        assert_eq!(byte_len("aàệ😀"), 10);
        // 3000 ASCII, 1500 'à', 1000 'ệ', 750 emoji — mỗi cái đúng 3000 byte → 1 đoạn.
        for text in ["a".repeat(3000), "à".repeat(1500), "ệ".repeat(1000), "😀".repeat(750)] {
            let parts = split_text(&text);
            assert_eq!(parts.len(), 1, "3000 byte phải là 1 đoạn");
            assert_eq!(byte_len(&parts[0].text), 3000);
            assert_eq!(parts[0].start, 0);
        }
        // 3001 ASCII → 2 đoạn (3000+1).
        let parts = split_text(&"a".repeat(3001));
        assert_eq!(parts.len(), 2);
        assert_eq!((byte_len(&parts[0].text), byte_len(&parts[1].text)), (3000, 1));
        assert_eq!(parts[1].text, "a");
        // Ngắt tại newline: đoạn đầu dừng ngay trước '\n', phần còn lại được trim.
        let parts = split_text(&("a".repeat(2000) + "\n" + &"a".repeat(2000)));
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, "a".repeat(2000));
        assert_eq!(parts[1].text, "a".repeat(2000));
        assert_eq!(parts[1].start, 2001, "vị trí đoạn 2 tính cả ký tự newline đã bỏ");
        // Ngắt tại dấu câu + khoảng trắng: đoạn đầu kết thúc bằng dấu phẩy, không vượt ngân sách.
        let text = "ab, ".repeat(1000);
        let parts = split_text(&text);
        assert!(parts.len() >= 2);
        assert!(parts.iter().all(|p| byte_len(&p.text) <= 3000), "mọi đoạn ≤ 3000 byte");
        assert!(parts[0].text.ends_with(','), "đoạn đầu ngắt tại dấu phẩy: {:?}", &parts[0].text[parts[0].text.len().saturating_sub(8)..]);
        // Emoji không bị cắt đôi surrogate pair; mọi đoạn ≤ 3000 byte.
        let parts = split_text(&"😀".repeat(1000));
        assert_eq!(parts.len(), 2);
        assert_eq!((byte_len(&parts[0].text), byte_len(&parts[1].text)), (3000, 1000));
        assert_eq!(parts[0].text.chars().count(), 750);
    }

    /// Mention/style chỉ nằm trong đoạn chứa nó, pos/len (UTF-16) đã dời về đầu đoạn.
    #[test]
    fn split_mentions_and_styles_rebase_per_chunk() {
        let text = "x".repeat(2995) + " @Tên" + &"y".repeat(100);
        let parts = split_text(&text);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, "x".repeat(2995) + " ");
        assert_eq!(parts[1].start, 2996);
        let all = mentions(&text, &json!([{"uid": "fake-peer", "name": "Tên"}])).unwrap();
        assert_eq!(all, vec![json!({"pos": 2996, "uid": "fake-peer", "len": 4, "type": 0})]);
        let first = mentions_for_range(&all, parts[0].start, parts[0].start + parts[0].text.encode_utf16().count());
        let second = mentions_for_range(&all, parts[1].start, parts[1].start + parts[1].text.encode_utf16().count());
        assert!(first.is_empty(), "mention nằm ở đoạn 2, không gửi kèm đoạn 1");
        assert_eq!(second, vec![json!({"pos": 0, "uid": "fake-peer", "len": 4, "type": 0})]);
        // Style vượt đoạn bị cắt theo biên đoạn, bỏ phần ngoài đoạn.
        let styles = vec![json!({"start": 2990, "len": 20, "st": "b"})];
        let first_styles = styles_for_range(&styles, parts[0].start, parts[0].start + parts[0].text.encode_utf16().count());
        let second_styles = styles_for_range(&styles, parts[1].start, parts[1].start + parts[1].text.encode_utf16().count());
        assert_eq!(first_styles, vec![json!({"start": 2990, "len": 6, "st": "b"})]);
        assert_eq!(second_styles, vec![json!({"start": 0, "len": 14, "st": "b"})]);
    }

    /// Tin > 150.000 ký tự (UTF-16) thì lỗi trước khi gửi, không chạm mạng (P1-10, limitSendTextPerTurn của PC).
    #[tokio::test]
    async fn send_text_over_150000_chars_fails_before_any_request() {
        use std::sync::atomic::AtomicUsize;
        use axum::{Router, routing::any};
        use crate::test_support::FakeZalo;
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_handler = hits.clone();
        let server = FakeZalo::spawn(Router::new().route(
            "/{*path}",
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
            "device_id": "fake-device",
            "uid": "fake-own",
            "client": "pc"
        }))
        .unwrap();
        let chat = Chat::new(
            http,
            endpoints,
            session,
            (24, 697),
            Arc::new(AtomicBool::new(true)),
            Arc::new(crate::zalo::file_async::FileAsync::default()),
        );
        let outcome = chat.send_text("user", "fake-peer", &"c".repeat(150001), 0, Vec::new(), None).await;
        assert!(outcome.sent.is_empty());
        let err = outcome.error.expect("tin quá dài phải lỗi");
        assert!(matches!(err, Error::Protocol(msg) if msg == "tin_vuot_150000_ky_tu"), "{err}");
        assert_eq!(hits.load(Ordering::Relaxed), 0);
        // Đúng 150.000 ký tự thì được gửi (máy giả trả "{}" nên decode lỗi — chỉ cần chứng minh đã chạm mạng).
        let outcome = chat.send_text("user", "fake-peer", &"c".repeat(150000), 0, Vec::new(), None).await;
        assert!(!matches!(outcome.error, Some(Error::Protocol(msg)) if msg == "tin_vuot_150000_ky_tu"), "{:?}", outcome.error);
        assert!(outcome.error.is_some());
        assert!(hits.load(Ordering::Relaxed) > 0);
    }

    /// RALO-TRIEN-KHAI-2-4: đoạn 1 tới Zalo, đoạn 2 lỗi (503) → vẫn trả đoạn 1 kèm lỗi,
    /// không mất bản ghi đoạn đã gửi; retry chỉ gửi phần còn lại (unsent_text).
    #[tokio::test]
    async fn send_text_returns_sent_parts_when_a_later_part_fails() {
        use std::sync::atomic::AtomicUsize;
        use axum::{Router, routing::any};
        use axum::response::IntoResponse;
        use crate::test_support::FakeZalo;
        const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_handler = hits.clone();
        let server = FakeZalo::spawn(Router::new().route(
            "/{*path}",
            any(move |req: axum::extract::Request| {
                let hits_handler = hits_handler.clone();
                async move {
                    let n = hits_handler.fetch_add(1, Ordering::Relaxed);
                    if n > 0 {
                        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "{}").into_response();
                    }
                    let query = reqwest::Url::parse(&format!("http://fake.invalid{}", req.uri())).unwrap();
                    let q: std::collections::HashMap<_, _> = query.query_pairs().into_owned().collect();
                    let body = crate::zalo::crypto::postlogin(&json!({"data": q["params"]}), KEY).unwrap();
                    let resp = json!({"msgId": format!("fake-msg-{}", body["clientId"])});
                    axum::Json(json!({"error_code": 0, "data": crate::zalo::crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": resp})).unwrap()})).into_response()
                }
            }),
        ))
        .await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-device",
            "uid": "fake-own",
            "client": "pc"
        }))
        .unwrap();
        let chat = Chat::new(
            http,
            endpoints,
            session,
            (24, 697),
            Arc::new(AtomicBool::new(true)),
            Arc::new(crate::zalo::file_async::FileAsync::default()),
        );
        let message = "a".repeat(3001);
        let outcome = chat.send_text("user", "fake-peer", &message, 0, Vec::new(), None).await;
        assert_eq!(hits.load(Ordering::Relaxed), 2);
        assert_eq!(outcome.total, 2);
        assert_eq!(outcome.sent.len(), 1, "đoạn 1 đã tới Zalo phải được trả về, không được mất");
        assert_eq!(outcome.sent[0].text.len(), 3000);
        assert!(outcome.sent[0].sent.data["msgId"].as_str().is_some_and(|s| s.starts_with("fake-msg-")));
        assert!(matches!(outcome.error, Some(Error::Status(503))), "lỗi đoạn 2: {:?}", outcome.error);
        assert_eq!(super::unsent_text(&message, outcome.sent.len()), "a", "retry chỉ gửi đoạn 2");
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
