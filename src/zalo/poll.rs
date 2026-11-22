use std::{sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::Duration};
use reqwest::StatusCode;
use serde::Serialize;
use serde_json::Value;
use crate::ingress::Ingress;
use super::{crypto, cursor::{Channel,Cursor,CursorStore},http::{self,ZaloEndpoints,ZaloHttp}};

#[derive(Debug,PartialEq)]
pub enum Outcome { Batch(Value), Empty, Rotated }
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Http(http::Error), Auth, Stop, Code(i64), Decode, Storage }
impl std::fmt::Display for Error {
    fn fmt(&self,f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {Self::Http(e)=>e.fmt(f),Self::Auth=>f.write_str("phien_zalo_het_han"),Self::Stop=>f.write_str("poll_dung_retry"),Self::Code(n)=>write!(f,"poll_error_code={n}"),Self::Decode=>f.write_str("khong_giai_ma_duoc_poll"),Self::Storage=>f.write_str("khong_luu_duoc_batch_poll")}
    }
}

#[derive(Serialize)]
pub struct Status { pub state: &'static str,pub last_error:String,pub polls:u64,pub errors:usize,pub auth_failed:bool,pub rotations:u64 }
impl Default for Status { fn default()->Self {Self {state:"idle",last_error:String::new(),polls:0,errors:0,auth_failed:false,rotations:0}} }

pub struct Poller {
    pub cursor:Cursor, pub index:usize, urls:Vec<String>, timeout:Duration, endpoints:ZaloEndpoints,
    http:Arc<ZaloHttp>, key:String, identity:(i64,i64),
}
impl Poller {
    pub fn new(urls:Vec<String>,seconds:u64,endpoints:ZaloEndpoints,http:Arc<ZaloHttp>,key:String,identity:(i64,i64),cursor:Cursor)->Self {
        Self {cursor,index:0,urls,timeout:Duration::from_secs(seconds.clamp(1,3600)+5),endpoints,http,key,identity}
    }
    pub async fn once(&mut self)->Result<Outcome,Error> {
        let base=self.urls.get(self.index % self.urls.len().max(1)).ok_or(Error::Decode)?;
        let mut url=self.endpoints.server_url(base).map_err(Error::Http)?;
        let path=format!("{}/",url.path().trim_end_matches('/'));url.set_path(&path);
        let existing=url.query().map(|q|format!("{q}&")).unwrap_or_default();
        url.set_query(Some(&format!("{existing}zpw_ver={}&zpw_type={}&params={}&ts={}",self.identity.1,self.identity.0,self.cursor.param(),crate::auth::now() as u64)));
        let (status,payload)=match self.http.poll_json(url,self.timeout).await {
            Ok(reply)=>reply,
            Err(http::Error::Timeout)=>{self.index+=1;return Ok(Outcome::Rotated);}
            Err(error)=>{if error==http::Error::InvalidJson {self.index+=1;}return Err(Error::Http(error));}
        };
        if matches!(status,StatusCode::UNAUTHORIZED|StatusCode::FORBIDDEN){return Err(Error::Auth);}
        if status!=StatusCode::OK{return Err(Error::Code(i64::from(status.as_u16())));}
        if payload.is_null(){return Ok(Outcome::Empty);}
        match payload["error_code"].as_i64() {
            Some(-69)=>return Err(Error::Stop),Some(600)=>return Err(Error::Auth),Some(0)|None=>(),Some(code)=>return Err(Error::Code(code)),
        }
        let data=crypto::postlogin(&payload,&self.key).map_err(|_|Error::Decode)?;
        if data.is_null(){Ok(Outcome::Empty)}else if data.is_object(){Ok(Outcome::Batch(data))}else{Err(Error::Decode)}
    }

    pub async fn run(mut self,channel:Channel,uid:String,cursors:Arc<CursorStore>,ingress:Arc<Ingress>,status:Arc<Mutex<Status>>,valid:Arc<AtomicBool>) {
        if self.urls.is_empty(){status.lock().unwrap().state="disabled";return;}
        let mut auth_errors=0;
        loop {
            status.lock().unwrap().state="running";
            let mut result=self.once().await;
            if let Ok(Outcome::Batch(data))=&result {
                if ingress.handle(data.clone()).await.is_err(){result=Err(Error::Storage);}
                else {
                    let mut next=self.cursor.clone();next.update(data);
                    if next!=self.cursor {
                        let store=cursors.clone();let saved=next.clone();let own=uid.clone();
                        match tokio::task::spawn_blocking(move ||store.save(channel,&own,&saved)).await {
                            Ok(Ok(()))=>self.cursor=next,_=>result=Err(Error::Storage),
                        }
                    }
                }
            }
            let mut delay=Duration::from_secs(1);
            {
                let mut state=status.lock().unwrap();state.polls+=1;
                match result {
                    Ok(outcome)=>{if outcome==Outcome::Rotated{state.rotations+=1;}state.errors=0;state.auth_failed=false;state.last_error.clear();auth_errors=0;}
                    Err(error)=>{
                        state.errors+=1;state.auth_failed=error==Error::Auth;state.last_error=error.to_string();
                        auth_errors=if state.auth_failed{auth_errors+1}else{0};
                        if error==Error::Stop || auth_errors>=2{state.state="auth_failed";valid.store(false,Ordering::Release);return;}
                        if state.errors>=5 {state.state="persistent_errors";return;}
                        state.state="backoff";delay=Duration::from_secs((3<<((state.errors-1).min(5))).min(60));
                    }
                }
            }
            tokio::time::sleep(delay).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FakeZalo;
    use axum::{Router,Json,routing::get,response::Redirect};
    use serde_json::json;
    #[tokio::test]
    async fn fake_http_empty_auth_stop_codes_decode_redirect_and_timeout_rotate() {
        let fake=FakeZalo::spawn(Router::new()
            .route("/empty/",get(||async{" \n"}))
            .route("/401/",get(||async{StatusCode::UNAUTHORIZED}))
            .route("/403/",get(||async{StatusCode::FORBIDDEN}))
            .route("/stop/",get(||async{Json(json!({"error_code":-69,"data":{}}))}))
            .route("/600/",get(||async{Json(json!({"error_code":600,"data":{}}))}))
            .route("/data-empty/",get(||async{Json(json!({"error_code":0,"data":""}))}))
            .route("/batch/",get(||async{Json(json!({"error_code":0,"data":{"msgs":[],"lastActionId":"42"}}))}))
            .route("/bad/",get(||async{"fake-not-json"}))
            .route("/redirect/",get(||async{Redirect::temporary("http://169.254.169.254/latest/")}))
            .route("/timeout/",get(||async{tokio::time::sleep(Duration::from_secs(1)).await;Json(json!({}))}))).await;
        let endpoints=ZaloEndpoints::loopback(fake.addr);let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
        let make=|path:&str|Poller::new(vec![format!("http://{}{path}",fake.addr)],1,endpoints.clone(),http.clone(),String::new(),(30,695),Cursor::default());
        assert_eq!(make("/empty").once().await,Ok(Outcome::Empty));assert_eq!(make("/data-empty").once().await,Ok(Outcome::Empty));
        for path in ["/401","/403","/600"]{assert_eq!(make(path).once().await,Err(Error::Auth));}
        assert_eq!(make("/stop").once().await,Err(Error::Stop));
        assert!(matches!(make("/batch").once().await,Ok(Outcome::Batch(_))));
        assert_eq!(make("/bad").once().await,Err(Error::Http(http::Error::InvalidJson)));
        assert_eq!(make("/redirect").once().await,Err(Error::Http(http::Error::BlockedUrl)));
        let mut poll=make("/timeout");poll.timeout=Duration::from_millis(10);
        assert_eq!(poll.once().await,Ok(Outcome::Rotated));assert_eq!(poll.index,1);
        let mut poll=make("/batch");poll.urls=vec!["https://evil.invalid/".into()];
        assert_eq!(poll.once().await,Err(Error::Http(http::Error::BlockedUrl)));
    }
}
