use std::{future::Future,pin::Pin,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::Duration};
use reqwest::StatusCode;
use serde::Serialize;
use serde_json::Value;
use crate::ingress::{BatchStats, Ingress};
use super::{crypto, cursor::{Channel,Cursor,CursorStore}, health, http::{self,ZaloEndpoints,ZaloHttp}};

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
pub struct Status { pub state: &'static str,pub last_error:String,pub polls:u64,pub errors:usize,pub auth_failed:bool,pub kicked_out:bool,pub rotations:u64 }
impl Default for Status { fn default()->Self {Self {state:"idle",last_error:String::new(),polls:0,errors:0,auth_failed:false,kicked_out:false,rotations:0}} }

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BackfillSummary {
    pub batches: usize,
    pub messages: usize,
    pub markers: usize,
    pub decreased: usize,
}

fn batch_has_more(data: &Value) -> bool {
    let more = data["more"]
        .as_i64()
        .or_else(|| data["more"].as_str().and_then(|s| s.parse::<i64>().ok()))
        .or_else(|| data["more"].as_bool().map(|b| if b { 1 } else { 0 }))
        .unwrap_or(0);
    let reset = super::cursor::text(&data["resetLastActionId"]);
    let has_reset = !matches!(reset.as_str(), "" | "0" | "NaN");
    more > 0 || has_reset
}

type RevokeCallback = Arc<dyn Fn(&'static str) + Send + Sync>;
type ResetCallback = Arc<dyn Fn() + Send + Sync>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollBatchInfo {
    pub via: &'static str,
    pub stats: BatchStats,
    pub cursor_advanced: bool,
}
type BatchCallback = Arc<dyn Fn(PollBatchInfo) + Send + Sync>;
type FastPollCallback = Arc<dyn Fn() -> bool + Send + Sync>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthProbe {
    Alive,
    Dead,
}
type AuthProbeFuture = Pin<Box<dyn Future<Output = AuthProbe> + Send>>;
type AuthProbeCallback = Arc<dyn Fn() -> AuthProbeFuture + Send + Sync>;

pub struct Poller {
    pub cursor:Cursor, pub index:usize, urls:Vec<String>, timeout:Duration, endpoints:ZaloEndpoints,
    http:Arc<ZaloHttp>, key:String, identity:(i64,i64),
    base_backoff:Duration, max_backoff:Duration, poll_pause:Duration,
    fast_timeout: Duration, fast_poll_pause: Duration,
    on_revoke: Option<RevokeCallback>,
    on_reset: Option<ResetCallback>,
    on_batch: Option<BatchCallback>,
    auth_probe: Option<AuthProbeCallback>,
    fast_poll: Option<FastPollCallback>,
}
impl Poller {
    pub fn new(urls:Vec<String>,seconds:u64,endpoints:ZaloEndpoints,http:Arc<ZaloHttp>,key:String,identity:(i64,i64),cursor:Cursor)->Self {
        Self {cursor,index:0,urls,timeout:Duration::from_secs(seconds.clamp(1,3600)+5),endpoints,http,key,identity,
            base_backoff:Duration::from_secs(3),max_backoff:Duration::from_secs(60),poll_pause:Duration::from_secs(1),
            fast_timeout:Duration::from_secs(10),fast_poll_pause:Duration::from_millis(200),
            on_revoke:None,on_reset:None,on_batch:None,auth_probe:None,fast_poll:None}
    }
    pub fn with_on_revoke(mut self, callback: RevokeCallback) -> Self {
        self.on_revoke = Some(callback);
        self
    }
    pub fn with_on_reset(mut self, callback: ResetCallback) -> Self {
        self.on_reset = Some(callback);
        self
    }
    pub fn with_on_batch(mut self, callback: BatchCallback) -> Self {
        self.on_batch = Some(callback);
        self
    }
    pub fn with_auth_probe(mut self, callback: AuthProbeCallback) -> Self {
        self.auth_probe = Some(callback);
        self
    }
    pub fn with_backoff(mut self, base: Duration, max: Duration) -> Self {
        self.base_backoff = base;
        self.max_backoff = max.max(base);
        self
    }
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.max(Duration::from_millis(10));
        self
    }
    pub fn with_fast_poll(mut self, callback: FastPollCallback) -> Self {
        self.fast_poll = Some(callback);
        self
    }
    fn is_fast_poll(&self) -> bool {
        self.fast_poll.as_ref().is_some_and(|cb| cb())
    }
    fn effective_timeout(&self) -> Duration {
        if self.is_fast_poll() {
            self.timeout.min(self.fast_timeout)
        } else {
            self.timeout
        }
    }
    fn effective_pause(&self, had_call_event: bool) -> Duration {
        if had_call_event || self.is_fast_poll() {
            self.poll_pause.min(self.fast_poll_pause)
        } else {
            self.poll_pause
        }
    }

    /// Lượt «bù đã đọc» một lần bằng con trỏ tạm mới (`Cursor::default()`), tối đa `max_batches` lô theo `more`.
    /// KHÔNG ghi `sync_cursor.json`, nhưng mọi lô lấy về từ `lp_chat` đều đi qua
    /// `Ingress::handle_from_with_stats(data, "msg_poll_backfill")` để không bao giờ làm mất tin nhắn/sự kiện
    /// nếu máy chủ chỉ giao một lần, đồng thời vẫn áp toàn bộ mốc đã đọc (`clearUnreads`/`clearUnreadInfo`/`statusMap`).
    /// Lỗi mạng / giải mã ở lượt bù chỉ ghi nhật ký rồi bỏ qua, không làm hỏng phiên.
    pub async fn backfill_read_state(
        mut self,
        ingress: Arc<Ingress>,
        valid: Arc<AtomicBool>,
        max_batches: usize,
    ) -> BackfillSummary {
        let mut summary = BackfillSummary::default();
        if self.urls.is_empty() || max_batches == 0 || !valid.load(Ordering::Acquire) {
            return summary;
        }
        self.cursor = Cursor::default();
        for _ in 0..max_batches {
            if !valid.load(Ordering::Acquire) {
                break;
            }
            match self.once().await {
                Ok(Outcome::Batch(data)) => {
                    summary.batches += 1;
                    let has_more = batch_has_more(&data);
                    let mut next_cursor = self.cursor.clone();
                    next_cursor.update(&data);
                    let via = "msg_poll_backfill";
                    match ingress.handle_from_with_stats(data, via).await {
                        Ok(stats) => {
                            summary.messages += stats.messages;
                            summary.markers += stats.read_markers;
                            summary.decreased += stats.read_decreased;
                            if let Some(cb) = &self.on_batch {
                                // Con trỏ tạm có thể tiến qua các lô cũ đã xử lý.
                                cb(PollBatchInfo { via, stats, cursor_advanced: false });
                            }
                        }
                        Err(_) => {
                            eprintln!(
                                "[bu_da_doc] nguon=lp_chat lo={} tin={} moc={} giam={} loi=luu_tru",
                                summary.batches, summary.messages, summary.markers, summary.decreased
                            );
                            return summary;
                        }
                    }
                    self.cursor = next_cursor;
                    if !has_more {
                        break;
                    }
                }
                Ok(Outcome::Empty) | Ok(Outcome::Rotated) => break,
                Err(err) => {
                    eprintln!(
                        "[bu_da_doc] nguon=lp_chat lo={} tin={} moc={} giam={} loi={err}",
                        summary.batches, summary.messages, summary.markers, summary.decreased
                    );
                    return summary;
                }
            }
        }
        eprintln!(
            "[bu_da_doc] nguon=lp_chat lo={} tin={} moc={} giam={}",
            summary.batches, summary.messages, summary.markers, summary.decreased
        );
        summary
    }
    pub(crate) fn backoff_delay(base:Duration,max:Duration,errors:usize)->Duration {
        let shift=errors.saturating_sub(1).min(5) as u32;
        base.saturating_mul(1u32<<shift).min(max)
    }
    pub async fn once(&mut self)->Result<Outcome,Error> {
        let base=self.urls.get(self.index % self.urls.len().max(1)).ok_or(Error::Decode)?;
        let mut url=self.endpoints.server_url(base).map_err(Error::Http)?;
        let path=format!("{}/",url.path().trim_end_matches('/'));url.set_path(&path);
        let existing=url.query().map(|q|format!("{q}&")).unwrap_or_default();
        url.set_query(Some(&format!("{existing}zpw_ver={}&zpw_type={}&params={}&ts={}",self.identity.1,self.identity.0,self.cursor.param(),crate::auth::now() as u64)));
        let req_timeout = self.effective_timeout();
        let (status,payload)=match self.http.poll_json(url,req_timeout).await {
            Ok(reply)=>reply,
            Err(http::Error::Timeout)=>{self.index=self.index.wrapping_add(1);return Ok(Outcome::Rotated);}
            Err(error)=>return Err(Error::Http(error)),
        };
        if matches!(status,StatusCode::UNAUTHORIZED|StatusCode::FORBIDDEN){return Err(Error::Auth);}
        if status!=StatusCode::OK{return Err(Error::Code(i64::from(status.as_u16())));}
        if payload.is_null(){return Ok(Outcome::Empty);}
        match payload["error_code"].as_i64() {
            Some(-69)=>return Err(Error::Stop),Some(600)=>return Err(Error::Auth),Some(0)|None=>(),Some(code)=>return Err(Error::Code(code)),
        }
        let data = match crypto::postlogin(&payload, &self.key) {
            Ok(data) => data,
            Err(crypto::Error::Outer(Some(-69)) | crypto::Error::Inner(Some(-69))) => return Err(Error::Stop),
            Err(crypto::Error::Outer(Some(600)) | crypto::Error::Inner(Some(600))) => return Err(Error::Auth),
            Err(crypto::Error::Outer(Some(code)) | crypto::Error::Inner(Some(code))) => return Err(Error::Code(code)),
            Err(_) => return Err(Error::Decode),
        };
        if data.is_null(){Ok(Outcome::Empty)}else if data.is_object(){Ok(Outcome::Batch(data))}else{Err(Error::Decode)}
    }

    pub async fn run(mut self,channel:Channel,uid:String,cursors:Arc<CursorStore>,ingress:Arc<Ingress>,status:Arc<Mutex<Status>>,valid:Arc<AtomicBool>) {
        if self.urls.is_empty(){status.lock().unwrap().state="no_endpoints";return;}
        let mut auth_errors=0;
        {
            let mut st=status.lock().unwrap();
            if st.state=="idle"{st.state="running";}
        }
        loop {
            self.cursor.sync_from(&cursors.load(channel, &uid));
            let base_epoch = self.cursor.epoch();
            let mut result=self.once().await;
            let mut had_call_event = false;
            if let Ok(Outcome::Batch(data))=&result {
                let via = match channel { Channel::Msg => "msg_poll", Channel::Ctrl => "ctrl_poll" };
                match ingress.handle_from_with_stats(data.clone(), via).await {
                    Ok(stats) => {
                        had_call_event = stats.call_events > 0;
                        let mut cursor_advanced = false;
                        let mut next=self.cursor.clone();next.update(data);
                        if next!=self.cursor {
                            cursor_advanced = true;
                            let did_reset=next.epoch()>base_epoch;
                            let store=cursors.clone();let saved=next.clone();let own=uid.clone();
                            match tokio::task::spawn_blocking(move ||store.save_with_base(channel,&own,base_epoch,&saved)).await {
                                // 2-15: nạp lại từ store sau khi lưu để bản sao cục bộ không tụt dưới
                                // giá trị WS consumer vừa lưu (hai writer ghi cùng kênh).
                                Ok(Ok(()))=>{
                                    let reloaded=cursors.load(channel,&uid);
                                    let epoch_advanced=reloaded.epoch()>base_epoch;
                                    self.cursor=reloaded;
                                    if did_reset && epoch_advanced {
                                        if let Some(cb)=&self.on_reset { cb(); }
                                    }
                                }
                                _=>result=Err(Error::Storage),
                            }
                        } else {
                            self.cursor.sync_from(&cursors.load(channel, &uid));
                        }
                        if result.is_ok() {
                            if let Some(cb)=&self.on_batch {
                                cb(PollBatchInfo { via, stats, cursor_advanced });
                            }
                        }
                    }
                    Err(_) => {
                        result=Err(Error::Storage);
                    }
                }
            }
            if !valid.load(Ordering::Acquire){return;}
            let mut delay=self.effective_pause(had_call_event);
            let mut revoked_reason: Option<&'static str> = None;
            let mut needs_auth_probe = false;
            {
                let mut state=status.lock().unwrap();state.polls+=1;
                match result {
                    Ok(outcome)=>{
                        state.state="running";
                        if outcome==Outcome::Rotated{state.rotations+=1;}
                        state.errors=0;state.auth_failed=false;state.kicked_out=false;state.last_error.clear();auth_errors=0;
                    }
                    Err(error)=>{
                        state.errors+=1;state.last_error=error.to_string();
                        if error==Error::Stop {
                            state.state="kicked_out";state.kicked_out=true;state.auth_failed=false;
                            revoked_reason=Some(health::REASON_REMOTE_REVOKED);
                        } else if error==Error::Auth {
                            state.auth_failed=true;auth_errors+=1;
                            if auth_errors>=2 {
                                if self.auth_probe.is_some() {
                                    needs_auth_probe=true;
                                } else {
                                    state.state="auth_failed";
                                    revoked_reason=Some(health::REASON_SESSION_REJECTED);
                                }
                            } else {
                                self.index=self.index.wrapping_add(1);
                                state.state="backoff";delay=Self::backoff_delay(self.base_backoff,self.max_backoff,state.errors);
                            }
                        } else {
                            state.auth_failed=false;auth_errors=0;
                            self.index=self.index.wrapping_add(1);
                            state.state="backoff";delay=Self::backoff_delay(self.base_backoff,self.max_backoff,state.errors);
                        }
                    }
                }
            }
            if needs_auth_probe {
                if let Some(probe) = self.auth_probe.clone() {
                    let verdict = probe().await;
                    if !valid.load(Ordering::Acquire) {
                        return;
                    }
                    let mut state = status.lock().unwrap();
                    match verdict {
                        AuthProbe::Dead => {
                            state.state = "auth_failed";
                            state.auth_failed = true;
                            revoked_reason = Some(health::REASON_SESSION_REJECTED);
                        }
                        AuthProbe::Alive => {
                            auth_errors = 0;
                            self.index = self.index.wrapping_add(1);
                            state.state = "backoff";
                            state.auth_failed = false;
                            delay = Self::backoff_delay(self.base_backoff, self.max_backoff, state.errors);
                        }
                    }
                }
            }
            if let Some(reason)=revoked_reason {
                if let Some(cb)=&self.on_revoke { cb(reason); }
                valid.store(false,Ordering::Release);
                return;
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

    #[tokio::test]
    async fn poller_recovers_after_more_than_five_transient_errors_and_still_stops_on_auth_failed() {
        use std::sync::atomic::AtomicUsize;
        assert_eq!(Poller::backoff_delay(Duration::from_secs(3), Duration::from_secs(60), 1), Duration::from_secs(3));
        assert_eq!(Poller::backoff_delay(Duration::from_secs(3), Duration::from_secs(60), 10), Duration::from_secs(60));

        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/recover/", get(move || {
                let h = h.clone();
                async move {
                    let n = h.fetch_add(1, Ordering::Relaxed);
                    if n < 7 {
                        (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code":500})))
                    } else {
                        (StatusCode::OK, Json(json!({"error_code":0,"data":{"msgs":[],"lastActionId":"recovered"}})))
                    }
                }
            }))
            .route("/auth/", get(|| async { Json(json!({"error_code":600,"data":{}})) }))
            .route("/kick/", get(|| async { Json(json!({"error_code":-69,"data":{}})) }))
        ).await;

        let root = crate::test_support::Fixture::new();
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(store, Arc::new(crate::events::EventHub::default()), crate::webhooks::Webhooks::open(&root.0, &json!({})), "fake-own".into()));
        let cursors = Arc::new(CursorStore::open(&root.0));
        let mut poller = Poller::new(vec![format!("http://{}/recover", fake.addr)], 1, endpoints.clone(), http.clone(), String::new(), (30, 695), Cursor::default());
        poller.base_backoff = Duration::from_millis(2);
        poller.max_backoff = Duration::from_millis(10);
        poller.poll_pause = Duration::from_millis(2);
        let status = Arc::new(Mutex::new(Status::default()));
        let valid = Arc::new(AtomicBool::new(true));
        let task = tokio::spawn(poller.run(Channel::Msg, "fake-own".into(), cursors.clone(), ingress.clone(), status.clone(), valid.clone()));
        tokio::time::timeout(Duration::from_secs(3), async {
            while !(cursors.load(Channel::Msg, "fake-own").param().starts_with("recovered,") && status.lock().unwrap().errors == 0) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        valid.store(false, Ordering::Release);
        task.abort();
        assert!(hits.load(Ordering::Relaxed) >= 8);
        assert_eq!(status.lock().unwrap().errors, 0);

        let auth_reasons = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let ar = auth_reasons.clone();
        let mut auth_poller = Poller::new(vec![format!("http://{}/auth", fake.addr)], 1, endpoints.clone(), http.clone(), String::new(), (30, 695), Cursor::default())
            .with_on_revoke(Arc::new(move |r| ar.lock().unwrap().push(r)));
        auth_poller.base_backoff = Duration::from_millis(2);
        auth_poller.max_backoff = Duration::from_millis(10);
        let auth_status = Arc::new(Mutex::new(Status::default()));
        let auth_valid = Arc::new(AtomicBool::new(true));
        tokio::time::timeout(Duration::from_secs(2), auth_poller.run(Channel::Msg, "fake-own".into(), cursors.clone(), ingress.clone(), auth_status.clone(), auth_valid.clone())).await.unwrap();
        assert_eq!(auth_status.lock().unwrap().state, "auth_failed");
        assert!(!auth_valid.load(Ordering::Acquire));
        assert_eq!(*auth_reasons.lock().unwrap(), vec![health::REASON_SESSION_REJECTED]);

        let kick_reasons = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let kr = kick_reasons.clone();
        let kick_poller = Poller::new(vec![format!("http://{}/kick", fake.addr)], 1, endpoints.clone(), http.clone(), String::new(), (30, 695), Cursor::default())
            .with_on_revoke(Arc::new(move |r| kr.lock().unwrap().push(r)));
        let kick_status = Arc::new(Mutex::new(Status::default()));
        let kick_valid = Arc::new(AtomicBool::new(true));
        tokio::time::timeout(Duration::from_secs(2), kick_poller.run(Channel::Msg, "fake-own".into(), cursors.clone(), ingress.clone(), kick_status.clone(), kick_valid.clone())).await.unwrap();
        assert_eq!(kick_status.lock().unwrap().state, "kicked_out");
        assert!(kick_status.lock().unwrap().kicked_out);
        assert!(!kick_valid.load(Ordering::Acquire));
        assert_eq!(*kick_reasons.lock().unwrap(), vec![health::REASON_REMOTE_REVOKED]);

        let empty_poller = Poller::new(Vec::new(), 1, endpoints, http, String::new(), (30, 695), Cursor::default());
        let empty_status = Arc::new(Mutex::new(Status::default()));
        empty_poller.run(Channel::Msg, "fake-own".into(), cursors, ingress, empty_status.clone(), Arc::new(AtomicBool::new(true))).await;
        assert_eq!(empty_status.lock().unwrap().state, "no_endpoints");
    }

    #[tokio::test]
    async fn backfill_read_state_drains_clear_unreads_and_stores_messages_without_touching_cursor_store_or_rewinding() {
        use axum::http::Uri;

        let root = crate::test_support::Fixture::new();
        let cursors = CursorStore::open(&root.0);
        cursors
            .save(
                Channel::Msg,
                "fake-own",
                &Cursor::from_value(&json!({"lastActionId": "999000"})),
            )
            .unwrap();
        let cursor_bytes_before = std::fs::read(root.0.join("sync_cursor.json")).unwrap();

        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(crate::events::EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        let ingress = Arc::new(Ingress::new(
            store.clone(),
            hub,
            hooks,
            "fake-own".into(),
        ));

        ingress
            .handle(json!({
                "msgs": [
                    {"msgId": "u1", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin 1", "ts": 1700000010000i64},
                    {"msgId": "u2", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin 2", "ts": 1700000020000i64},
                    {"msgId": "k1", "uidFrom": "peer-keep", "idTo": "fake-own", "content": "giu 1", "ts": 1700000010000i64},
                    {"msgId": "k2", "uidFrom": "peer-keep", "idTo": "fake-own", "content": "giu 2", "ts": 1700000050000i64}
                ],
                "groupMsgs": [
                    {"msgId": "g1", "uidFrom": "peer-1", "idTo": "7953696368991176113", "content": "nhom 1", "ts": 1700000030000i64}
                ]
            }))
            .await
            .unwrap();
        for _ in 0..5 {
            assert_eq!(sub.next().await["type"], "message");
        }
        store
            .mark_read_up_to("user", "peer-keep", Some(1700000030.0), None)
            .unwrap();

        let seen_params = Arc::new(Mutex::new(Vec::<String>::new()));
        let sp = seen_params.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/lp/",
            get(move |uri: Uri| {
                let sp = sp.clone();
                async move {
                    let params = uri
                        .query()
                        .and_then(|q| q.split('&').find_map(|pair| pair.strip_prefix("params=")))
                        .unwrap_or("")
                        .to_owned();
                    let hit = {
                        let mut log = sp.lock().unwrap();
                        let idx = log.len();
                        log.push(params);
                        idx
                    };
                    if hit == 0 {
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "more": 1,
                                "lastActionId": "100",
                                "clearUnreads": [
                                    {"idTo": "peer-1", "isGroup": 0, "lastMsgId": "u2", "ts": 1700000020000i64, "type": 0},
                                    {"idTo": "peer-keep", "isGroup": 0, "lastMsgId": "999", "ts": 1700000099000i64, "type": 2, "sct": 1}
                                ],
                                "msgs": [
                                    {"msgId": "u2", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin 2", "ts": 1700000020000i64},
                                    {"msgId": "m-lp-new", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin moi qua lp", "ts": 1700000090000i64}
                                ]
                            }
                        }))
                    } else {
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "more": 0,
                                "lastActionId": "200",
                                "statusMap": {
                                    "clearUnreads": [
                                        {"idTo": "g7953696368991176113", "isGroup": 1, "lastMsgId": "g1", "ts": "1700000030000"}
                                    ]
                                },
                                "clearUnreadInfo": [
                                    {"idTo": "peer-keep", "isGroup": 0, "lastMsgId": "k1", "ts": 1700000010000i64}
                                ]
                            }
                        }))
                    }
                }
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let poller = Poller::new(
            vec![format!("http://{}/lp", fake.addr)],
            1,
            endpoints,
            http,
            String::new(),
            (30, 695),
            Cursor::from_value(&json!({"lastActionId": "999000"})),
        );
        let valid = Arc::new(AtomicBool::new(true));
        let summary = poller
            .backfill_read_state(ingress.clone(), valid.clone(), 5)
            .await;

        assert_eq!(
            summary,
            BackfillSummary {
                batches: 2,
                messages: 1,
                markers: 3,
                decreased: 2,
            }
        );

        let unread_of = |tid: &str| {
            store
                .threads()
                .unwrap()
                .into_iter()
                .find(|t| t["thread_id"] == tid)
                .unwrap()["unread"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(unread_of("peer-1"), 1);
        assert_eq!(unread_of("7953696368991176113"), 0);
        assert_eq!(unread_of("peer-keep"), 1);
        let (hist_p1, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(hist_p1.len(), 3);
        assert!(hist_p1.iter().any(|m| m["id"] == "m-lp-new"));

        let ev1 = sub.next().await;
        assert_eq!(ev1["type"], "message");
        assert_eq!(ev1["msg"]["id"], "m-lp-new");
        let ev2 = sub.next().await;
        assert_eq!(ev2["type"], "mark_seen");
        assert_eq!(ev2["thread_id"], "peer-1");
        assert_eq!(ev2["unread"], 1);
        let ev3 = sub.next().await;
        assert_eq!(ev3["type"], "mark_seen");
        assert_eq!(ev3["thread_id"], "7953696368991176113");
        assert_eq!(ev3["unread"], 0);
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());

        assert_eq!(
            std::fs::read(root.0.join("sync_cursor.json")).unwrap(),
            cursor_bytes_before
        );
        assert!(
            CursorStore::open(&root.0)
                .load(Channel::Msg, "fake-own")
                .param()
                .starts_with("999000,")
        );

        let recorded = seen_params.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded[0].starts_with("1,1,"), "{}", recorded[0]);
        assert!(recorded[1].starts_with("100,1,"), "{}", recorded[1]);
    }

    #[tokio::test]
    async fn backfill_read_state_caps_at_five_batches_and_ignores_network_or_decode_errors() {
        use std::sync::atomic::AtomicUsize;

        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/forever/",
                    get(move || {
                        let h = h.clone();
                        async move {
                            h.fetch_add(1, Ordering::Relaxed);
                            Json(json!({"error_code": 0, "data": {"msgs": [], "more": 1, "lastActionId": "10"}}))
                        }
                    }),
                )
                .route("/bad/", get(|| async { "fake-not-json" }))
                .route(
                    "/500/",
                    get(|| async { (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code": 500}))) }),
                ),
        )
        .await;

        let root = crate::test_support::Fixture::new();
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store,
            Arc::new(crate::events::EventHub::default()),
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let valid = Arc::new(AtomicBool::new(true));

        let forever_poller = Poller::new(
            vec![format!("http://{}/forever", fake.addr)],
            1,
            endpoints.clone(),
            http.clone(),
            String::new(),
            (30, 695),
            Cursor::default(),
        )
        .with_timeout(Duration::from_secs(2));
        let summary = forever_poller
            .backfill_read_state(ingress.clone(), valid.clone(), 5)
            .await;
        assert_eq!(hits.load(Ordering::Relaxed), 5);
        assert_eq!(summary.batches, 5);
        assert!(valid.load(Ordering::Acquire));

        for path in ["/bad", "/500"] {
            let err_poller = Poller::new(
                vec![format!("http://{}{path}", fake.addr)],
                1,
                endpoints.clone(),
                http.clone(),
                String::new(),
                (30, 695),
                Cursor::default(),
            )
            .with_timeout(Duration::from_secs(2));
            let err_summary = err_poller
                .backfill_read_state(ingress.clone(), valid.clone(), 5)
                .await;
            assert_eq!(err_summary, BackfillSummary::default());
            assert!(valid.load(Ordering::Acquire));
        }
    }

    #[tokio::test]
    async fn inner_encrypted_stop_and_auth_codes_map_to_stop_and_auth_and_invalid_json_rotates_even_urls() {
        use std::sync::atomic::AtomicUsize;
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let key = STANDARD.encode([7u8; 32]);
        let enc_stop = crypto::session_encrypt(&key, &json!({"error_code": -69})).unwrap();
        let enc_auth = crypto::session_encrypt(&key, &json!({"error_code": 600})).unwrap();
        let bad_hits = Arc::new(AtomicUsize::new(0));
        let bh = bad_hits.clone();
        let good_hits = Arc::new(AtomicUsize::new(0));
        let gh = good_hits.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/inner-stop/", get(move || {
                let enc_stop = enc_stop.clone();
                async move { Json(json!({"error_code": 0, "data": enc_stop})) }
            }))
            .route("/inner-auth/", get(move || {
                let enc_auth = enc_auth.clone();
                async move { Json(json!({"error_code": 0, "data": enc_auth})) }
            }))
            .route("/bad-json/", get(move || {
                let bh = bh.clone();
                async move {
                    bh.fetch_add(1, Ordering::Relaxed);
                    "not-json"
                }
            }))
            .route("/good/", get(move || {
                let gh = gh.clone();
                async move {
                    gh.fetch_add(1, Ordering::Relaxed);
                    Json(json!({"error_code": 0, "data": {"msgs": [], "lastActionId": "rotated-ok"}}))
                }
            }))
        ).await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let mut stop_poller = Poller::new(
            vec![format!("http://{}/inner-stop", fake.addr)],
            1, endpoints.clone(), http.clone(), key.clone(), (30, 695), Cursor::default(),
        );
        assert_eq!(stop_poller.once().await, Err(Error::Stop));

        let mut auth_poller = Poller::new(
            vec![format!("http://{}/inner-auth", fake.addr)],
            1, endpoints.clone(), http.clone(), key.clone(), (30, 695), Cursor::default(),
        );
        assert_eq!(auth_poller.once().await, Err(Error::Auth));

        let root = crate::test_support::Fixture::new();
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store,
            Arc::new(crate::events::EventHub::default()),
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let cursors = Arc::new(CursorStore::open(&root.0));
        let mut rot_poller = Poller::new(
            vec![format!("http://{}/bad-json", fake.addr), format!("http://{}/good", fake.addr)],
            1, endpoints, http, key, (30, 695), Cursor::default(),
        );
        rot_poller.base_backoff = Duration::from_millis(2);
        rot_poller.max_backoff = Duration::from_millis(5);
        rot_poller.poll_pause = Duration::from_millis(2);
        let status = Arc::new(Mutex::new(Status::default()));
        let valid = Arc::new(AtomicBool::new(true));
        let task = tokio::spawn(rot_poller.run(Channel::Msg, "fake-own".into(), cursors.clone(), ingress, status.clone(), valid.clone()));
        tokio::time::timeout(Duration::from_secs(2), async {
            while !cursors.load(Channel::Msg, "fake-own").param().starts_with("rotated-ok,") {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        valid.store(false, Ordering::Release);
        let _ = tokio::time::timeout(Duration::from_secs(1), task).await;
        assert_eq!(bad_hits.load(Ordering::Relaxed), 1);
        assert!(good_hits.load(Ordering::Relaxed) >= 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_backfill_and_main_poller_never_lose_one_shot_message() {
        use axum::http::Uri;
        use std::sync::atomic::AtomicUsize;
        use tokio::sync::Notify;

        let root = crate::test_support::Fixture::new();
        let cursors = Arc::new(CursorStore::open(&root.0));
        let saved_cursor = Cursor::from_value(&json!({"lastActionId": "500000"}));
        cursors.save(Channel::Msg, "fake-own", &saved_cursor).unwrap();

        let delivered = Arc::new(AtomicBool::new(false));
        let backfill_served = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let hits = Arc::new(AtomicUsize::new(0));

        let d = delivered.clone();
        let bs = backfill_served.clone();
        let n = notify.clone();
        let h = hits.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/one-shot/",
            get(move |uri: Uri| {
                let d = d.clone();
                let bs = bs.clone();
                let n = n.clone();
                let h = h.clone();
                async move {
                    let params = uri
                        .query()
                        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("params=")))
                        .unwrap_or("");
                    let is_backfill = params.starts_with("1,1,");
                    if !is_backfill {
                        let wait = n.notified();
                        tokio::pin!(wait);
                        wait.as_mut().enable();
                        if !bs.load(Ordering::Acquire) {
                            let _ = tokio::time::timeout(Duration::from_millis(1000), wait).await;
                        }
                    }
                    h.fetch_add(1, Ordering::Relaxed);
                    let data = if !d.swap(true, Ordering::AcqRel) {
                        json!({
                            "lastActionId": "500001",
                            "more": 0,
                            "msgs": [
                                {"msgId": "m-one-shot", "uidFrom": "peer-race", "idTo": "fake-own", "content": "tin-mot-lan", "ts": 1700000100000i64}
                            ]
                        })
                    } else {
                        json!({"lastActionId": "500001", "more": 0, "msgs": []})
                    };
                    if is_backfill {
                        bs.store(true, Ordering::Release);
                        n.notify_waiters();
                    }
                    Json(json!({"error_code": 0, "data": data}))
                }
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store.clone(),
            Arc::new(crate::events::EventHub::default()),
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let valid = Arc::new(AtomicBool::new(true));
        let status = Arc::new(Mutex::new(Status::default()));

        let mut main_poller = Poller::new(
            vec![format!("http://{}/one-shot", fake.addr)],
            1,
            endpoints.clone(),
            http.clone(),
            String::new(),
            (30, 695),
            saved_cursor,
        );
        main_poller.poll_pause = Duration::from_millis(5);
        let backfill_poller = Poller::new(
            vec![format!("http://{}/one-shot", fake.addr)],
            1,
            endpoints,
            http,
            String::new(),
            (30, 695),
            Cursor::from_value(&json!({"lastActionId": "500000"})),
        );

        let main_task = tokio::spawn(main_poller.run(
            Channel::Msg,
            "fake-own".into(),
            cursors.clone(),
            ingress.clone(),
            status,
            valid.clone(),
        ));
        let backfill_task = tokio::spawn(backfill_poller.backfill_read_state(
            ingress,
            valid.clone(),
            5,
        ));

        let summary = backfill_task.await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !cursors.load(Channel::Msg, "fake-own").param().starts_with("500001,") {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        valid.store(false, Ordering::Release);
        main_task.abort();

        assert!(backfill_served.load(Ordering::Acquire));
        assert!(hits.load(Ordering::Relaxed) >= 2);
        assert_eq!(summary.batches, 1);
        assert_eq!(summary.messages, 1);
        let (hist, _) = store.history("user", "peer-race", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["id"], "m-one-shot");
        assert_eq!(hist[0]["text"], "tin-mot-lan");
    }

    #[tokio::test]
    async fn poller_run_persists_reset_and_adopts_external_reset_epoch() {
        use axum::http::Uri;

        let root = crate::test_support::Fixture::new();
        let cursors = Arc::new(CursorStore::open(&root.0));
        let mut initial = Cursor::default();
        initial.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        cursors.save(Channel::Msg, "fake-own", &initial).unwrap();
        let loaded_initial = cursors.load(Channel::Msg, "fake-own");

        let seen_params = Arc::new(Mutex::new(Vec::<String>::new()));
        let hit2_flag = Arc::new(AtomicBool::new(false));
        let sp = seen_params.clone();
        let cs = cursors.clone();
        let hf = hit2_flag.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/poll/",
            get(move |uri: Uri| {
                let sp = sp.clone();
                let cs = cs.clone();
                let hf = hf.clone();
                async move {
                    let params = uri
                        .query()
                        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("params=")))
                        .unwrap_or("")
                        .to_owned();
                    let hit = {
                        let mut log = sp.lock().unwrap();
                        let idx = log.len();
                        log.push(params);
                        idx
                    };
                    if hit == 0 {
                        Json(json!({"error_code": 0, "data": {"msgs": [], "resetLastActionId": "81"}}))
                    } else if hit == 1 {
                        let mut ws = cs.load(Channel::Msg, "fake-own");
                        ws.update(&json!({"resetLastActionId": "40"}));
                        cs.save(Channel::Msg, "fake-own", &ws).unwrap();
                        Json(json!({"error_code": 0, "data": {"msgs": []}}))
                    } else {
                        hf.store(true, Ordering::Release);
                        Json(json!({"error_code": 0, "data": {"msgs": []}}))
                    }
                }
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store,
            Arc::new(crate::events::EventHub::default()),
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let mut poller = Poller::new(
            vec![format!("http://{}/poll", fake.addr)],
            1,
            endpoints,
            http,
            String::new(),
            (30, 695),
            loaded_initial,
        );
        poller.poll_pause = Duration::from_millis(2);
        let status = Arc::new(Mutex::new(Status::default()));
        let valid = Arc::new(AtomicBool::new(true));
        let task = tokio::spawn(poller.run(
            Channel::Msg,
            "fake-own".into(),
            cursors.clone(),
            ingress,
            status,
            valid.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(3), async {
            while !hit2_flag.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        valid.store(false, Ordering::Release);
        let _ = tokio::time::timeout(Duration::from_secs(1), task).await;

        let recorded = seen_params.lock().unwrap();
        assert!(recorded.len() >= 3);
        assert!(recorded[0].starts_with("200,40,"), "{}", recorded[0]);
        assert!(recorded[1].starts_with("81,1,"), "{}", recorded[1]);
        assert!(recorded[2].starts_with("40,1,"), "{}", recorded[2]);

        let persisted = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert!(persisted.param().starts_with("40,1,"), "{}", persisted.param());
        assert_eq!(persisted.epoch(), 2);
    }

    #[tokio::test]
    async fn poller_delayed_reset_does_not_overwrite_newer_ws_reset() {
        use axum::http::Uri;

        let root = crate::test_support::Fixture::new();
        let cursors = Arc::new(CursorStore::open(&root.0));
        let mut initial = Cursor::default();
        initial.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        cursors.save(Channel::Msg, "fake-own", &initial).unwrap();
        let loaded_initial = cursors.load(Channel::Msg, "fake-own");

        let seen_params = Arc::new(Mutex::new(Vec::<String>::new()));
        let hit1_flag = Arc::new(AtomicBool::new(false));
        let sp = seen_params.clone();
        let cs = cursors.clone();
        let hf = hit1_flag.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/poll/",
            get(move |uri: Uri| {
                let sp = sp.clone();
                let cs = cs.clone();
                let hf = hf.clone();
                async move {
                    let params = uri
                        .query()
                        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("params=")))
                        .unwrap_or("")
                        .to_owned();
                    let hit = {
                        let mut log = sp.lock().unwrap();
                        let idx = log.len();
                        log.push(params);
                        idx
                    };
                    if hit == 0 {
                        let mut ws = cs.load(Channel::Msg, "fake-own");
                        ws.update(&json!({"resetLastActionId": "81"}));
                        cs.save(Channel::Msg, "fake-own", &ws).unwrap();
                        Json(json!({"error_code": 0, "data": {"msgs": [], "resetLastActionId": "180"}}))
                    } else {
                        hf.store(true, Ordering::Release);
                        Json(json!({"error_code": 0, "data": {"msgs": []}}))
                    }
                }
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store,
            Arc::new(crate::events::EventHub::default()),
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let mut poller = Poller::new(
            vec![format!("http://{}/poll", fake.addr)],
            1,
            endpoints,
            http,
            String::new(),
            (30, 695),
            loaded_initial,
        );
        poller.poll_pause = Duration::from_millis(2);
        let status = Arc::new(Mutex::new(Status::default()));
        let valid = Arc::new(AtomicBool::new(true));
        let task = tokio::spawn(poller.run(
            Channel::Msg,
            "fake-own".into(),
            cursors.clone(),
            ingress,
            status,
            valid.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(3), async {
            while !hit1_flag.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        valid.store(false, Ordering::Release);
        let _ = tokio::time::timeout(Duration::from_secs(1), task).await;

        let recorded = seen_params.lock().unwrap();
        assert!(recorded.len() >= 2);
        assert!(recorded[0].starts_with("200,40,"), "{}", recorded[0]);
        assert!(recorded[1].starts_with("81,1,"), "{}", recorded[1]);

        let persisted = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert_eq!(persisted.param(), "81,1,e30%3D%2C1");
    }

    #[tokio::test]
    async fn poller_adopts_reset_from_another_cursor_store_after_empty_response() {
        use axum::http::Uri;

        let root = crate::test_support::Fixture::new();
        let store_a = Arc::new(CursorStore::open(&root.0));
        let mut initial = Cursor::default();
        initial.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        store_a.save(Channel::Msg, "fake-own", &initial).unwrap();

        let store_b = Arc::new(CursorStore::open(&root.0));
        let loaded_b = store_b.load(Channel::Msg, "fake-own");

        let seen_params = Arc::new(Mutex::new(Vec::<String>::new()));
        let hit1_flag = Arc::new(AtomicBool::new(false));
        let sp = seen_params.clone();
        let sa = store_a.clone();
        let hf = hit1_flag.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/poll/",
            get(move |uri: Uri| {
                let sp = sp.clone();
                let sa = sa.clone();
                let hf = hf.clone();
                async move {
                    let params = uri
                        .query()
                        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("params=")))
                        .unwrap_or("")
                        .to_owned();
                    let hit = {
                        let mut log = sp.lock().unwrap();
                        let idx = log.len();
                        log.push(params);
                        idx
                    };
                    if hit == 0 {
                        let mut reset = sa.load(Channel::Msg, "fake-own");
                        reset.update(&json!({"resetLastActionId": "81"}));
                        sa.save(Channel::Msg, "fake-own", &reset).unwrap();
                        Json(json!({"error_code": 0, "data": ""}))
                    } else {
                        hf.store(true, Ordering::Release);
                        Json(json!({"error_code": 0, "data": ""}))
                    }
                }
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store,
            Arc::new(crate::events::EventHub::default()),
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let mut poller = Poller::new(
            vec![format!("http://{}/poll", fake.addr)],
            1,
            endpoints,
            http,
            String::new(),
            (30, 695),
            loaded_b,
        );
        poller.poll_pause = Duration::from_millis(2);
        let status = Arc::new(Mutex::new(Status::default()));
        let valid = Arc::new(AtomicBool::new(true));
        let task = tokio::spawn(poller.run(
            Channel::Msg,
            "fake-own".into(),
            store_b.clone(),
            ingress,
            status,
            valid.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(3), async {
            while !hit1_flag.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        valid.store(false, Ordering::Release);
        let _ = tokio::time::timeout(Duration::from_secs(1), task).await;

        let recorded = seen_params.lock().unwrap();
        assert!(recorded.len() >= 2);
        assert!(recorded[0].starts_with("200,40,"), "{}", recorded[0]);
        assert!(recorded[1].starts_with("81,1,"), "{}", recorded[1]);
    }

    #[tokio::test]
    async fn auth_probe_alive_avoids_revoke_and_dead_revokes() {
        use std::sync::atomic::AtomicUsize;

        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/flaky/",
                    get(move || {
                        let h = h.clone();
                        async move {
                            let n = h.fetch_add(1, Ordering::Relaxed);
                            if n < 2 {
                                (StatusCode::UNAUTHORIZED, Json(json!({})))
                            } else {
                                (StatusCode::OK, Json(json!({"error_code": 0, "data": ""})))
                            }
                        }
                    }),
                )
                .route("/auth/", get(|| async { StatusCode::UNAUTHORIZED })),
        )
        .await;

        let root = crate::test_support::Fixture::new();
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let store = Arc::new(crate::store::Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store,
            Arc::new(crate::events::EventHub::default()),
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let cursors = Arc::new(CursorStore::open(&root.0));

        // 1. 2 lần 401 liên tiếp nhưng probe trả AuthProbe::Alive, sau đó server hồi phục
        let probe_calls = Arc::new(AtomicUsize::new(0));
        let pc = probe_calls.clone();
        let revoke_reasons = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let rr = revoke_reasons.clone();
        let mut poller = Poller::new(
            vec![format!("http://{}/flaky", fake.addr)],
            1,
            endpoints.clone(),
            http.clone(),
            String::new(),
            (30, 695),
            Cursor::default(),
        )
        .with_backoff(Duration::from_millis(2), Duration::from_millis(10))
        .with_on_revoke(Arc::new(move |r| rr.lock().unwrap().push(r)))
        .with_auth_probe(Arc::new(move || {
            let pc = pc.clone();
            Box::pin(async move {
                pc.fetch_add(1, Ordering::Relaxed);
                AuthProbe::Alive
            })
        }));
        poller.poll_pause = Duration::from_millis(2);
        let status = Arc::new(Mutex::new(Status::default()));
        let valid = Arc::new(AtomicBool::new(true));
        let task = tokio::spawn(poller.run(
            Channel::Msg,
            "fake-own".into(),
            cursors.clone(),
            ingress.clone(),
            status.clone(),
            valid.clone(),
        ));

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(hits.load(Ordering::Relaxed) >= 3 && status.lock().unwrap().state == "running") {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(valid.load(Ordering::Acquire));
        valid.store(false, Ordering::Release);
        let _ = tokio::time::timeout(Duration::from_secs(1), task).await;

        assert!(probe_calls.load(Ordering::Relaxed) >= 1);
        assert!(revoke_reasons.lock().unwrap().is_empty());
        {
            let st = status.lock().unwrap();
            assert_eq!(st.state, "running");
            assert!(!st.auth_failed);
        }

        // 2. 2 lần 401 liên tiếp và probe trả AuthProbe::Dead => thu hồi phiên
        let dead_probe_calls = Arc::new(AtomicUsize::new(0));
        let dpc = dead_probe_calls.clone();
        let dead_reasons = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let dr = dead_reasons.clone();
        let dead_poller = Poller::new(
            vec![format!("http://{}/auth", fake.addr)],
            1,
            endpoints,
            http,
            String::new(),
            (30, 695),
            Cursor::default(),
        )
        .with_backoff(Duration::from_millis(2), Duration::from_millis(10))
        .with_on_revoke(Arc::new(move |r| dr.lock().unwrap().push(r)))
        .with_auth_probe(Arc::new(move || {
            let dpc = dpc.clone();
            Box::pin(async move {
                dpc.fetch_add(1, Ordering::Relaxed);
                AuthProbe::Dead
            })
        }));
        let dead_status = Arc::new(Mutex::new(Status::default()));
        let dead_valid = Arc::new(AtomicBool::new(true));
        tokio::time::timeout(
            Duration::from_secs(2),
            dead_poller.run(
                Channel::Msg,
                "fake-own".into(),
                cursors,
                ingress,
                dead_status.clone(),
                dead_valid.clone(),
            ),
        )
        .await
        .unwrap();

        assert_eq!(dead_probe_calls.load(Ordering::Relaxed), 1);
        assert!(!dead_valid.load(Ordering::Acquire));
        assert_eq!(dead_status.lock().unwrap().state, "auth_failed");
        assert_eq!(*dead_reasons.lock().unwrap(), vec![health::REASON_SESSION_REJECTED]);
    }

    #[tokio::test]
    async fn poller_fast_poll_caps_timeout_and_shortens_pause_when_ws_suspected_deaf() {
        let fake = FakeZalo::spawn(Router::new().route(
            "/slow/",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Json(json!({"error_code": 0, "data": ""}))
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let ws_deaf = Arc::new(AtomicBool::new(false));
        let flag = ws_deaf.clone();
        let poller = Poller::new(
            vec![format!("http://{}/slow", fake.addr)],
            30,
            endpoints.clone(),
            http.clone(),
            String::new(),
            (30, 695),
            Cursor::default(),
        )
        .with_fast_poll(Arc::new(move || flag.load(Ordering::Acquire)));

        assert_eq!(poller.effective_timeout(), poller.timeout);
        assert_eq!(poller.effective_pause(false), poller.poll_pause);
        assert_eq!(poller.effective_pause(true), poller.fast_poll_pause);

        ws_deaf.store(true, Ordering::Release);
        assert_eq!(poller.effective_timeout(), poller.timeout.min(poller.fast_timeout));
        assert_eq!(poller.effective_pause(false), poller.poll_pause.min(poller.fast_poll_pause));
        assert_eq!(poller.effective_pause(true), poller.poll_pause.min(poller.fast_poll_pause));

        let mut fast_poller = Poller::new(
            vec![format!("http://{}/slow", fake.addr)],
            1,
            endpoints,
            http,
            String::new(),
            (30, 695),
            Cursor::default(),
        )
        .with_timeout(Duration::from_secs(5))
        .with_fast_poll(Arc::new(|| true));
        fast_poller.fast_timeout = Duration::from_millis(25);

        let outcome = tokio::time::timeout(Duration::from_millis(500), fast_poller.once())
            .await
            .unwrap();
        assert_eq!(outcome, Ok(Outcome::Rotated));
        assert_eq!(fast_poller.index, 1);
    }
}
