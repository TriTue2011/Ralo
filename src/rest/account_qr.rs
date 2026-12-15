use std::{sync::{Arc, Mutex, Weak}, time::Duration};
use serde_json::{Value, json};
use crate::zalo::{http::ZaloEndpoints, qr_login::{self, ClientKind, LoginOptions, Progress, ServerFlags}, session::Session};

use super::AccountRuntime;

type Complete = Box<dyn FnOnce(Session, (i64, i64)) -> Result<Arc<AccountRuntime>, &'static str> + Send>;

struct Status {
    state: &'static str,
    error: String,
    wait_seconds: u64,
    flags: Option<ServerFlags>,
    image: Option<(String, u64)>,
    result: Option<(String, String)>,
    client: Option<ClientKind>,
    user_agent: Option<String>,
    generation: u64,
    worker: Option<tokio::task::JoinHandle<()>>,
    owner: Weak<AccountRuntime>,
    add: bool,
}

pub(super) struct AccountQr {
    state: Mutex<Status>,
    network: tokio::sync::Mutex<()>,
    endpoints: ZaloEndpoints,
}

impl AccountQr {
    pub(super) fn new(endpoints: ZaloEndpoints) -> Self {
        Self { state: Mutex::new(Status { state: "idle", error: String::new(), wait_seconds: 0,
            flags: None, image: None, result: None, client: None, user_agent: None, generation: 0, worker: None, owner: Weak::new(), add: false }),
            network: tokio::sync::Mutex::new(()), endpoints }
    }

    pub(super) fn start(self: &Arc<Self>, chosen: ClientKind, user_agent: Option<String>, source: &Arc<AccountRuntime>, add: bool, complete: Complete) {
        let normalized_ua = (chosen == ClientKind::Web)
            .then(|| {
                qr_login::sanitize_web_user_agent(user_agent.as_deref())
                    .filter(|ua| ua != qr_login::WEB_USER_AGENT)
            })
            .flatten();
        let mut state = self.state.lock().unwrap();
        if state.client == Some(chosen)
            && state.user_agent == normalized_ua
            && state.worker.is_some()
            && state.add == add
            && (add || state.owner.ptr_eq(&Arc::downgrade(source)))
        {
            return;
        }
        state.generation += 1;
        if let Some(worker) = state.worker.take() { worker.abort(); }
        state.state = "waiting";
        state.owner = if add { Weak::new() } else { Arc::downgrade(source) };
        state.add = add;
        state.error.clear(); state.wait_seconds = 0; state.flags = None; state.image = None; state.result = None;
        state.client = Some(chosen);
        state.user_agent = normalized_ua.clone();
        let options=match source.login_options(chosen, add, normalized_ua.as_deref()) {
            Ok(options)=>options,
            Err(error)=>{state.state="error";state.add=false;state.error=error.to_string();return;}
        };
        state.client = Some(options.client);
        let generation = state.generation;
        let qr = self.clone();
        state.worker = Some(tokio::spawn(async move { qr.run(generation, options, complete).await; }));
    }

    async fn run(self: Arc<Self>, generation: u64, options: LoginOptions, complete: Complete) {
        let _network = self.network.lock().await;
        if self.state.lock().unwrap().generation != generation { return; }
        let login = qr_login::login(&self.endpoints, options, |progress| {
            let mut state = self.state.lock().unwrap();
            if state.generation != generation { return; }
            match progress {
                Progress::Flags(flags) => state.flags = Some(flags),
                Progress::Image { data_url, countdown } => state.image = Some((data_url, countdown)),
                Progress::Scanned => state.state = "scanned",
            }
        });
        let result = tokio::time::timeout(Duration::from_secs(15 * 60), login).await
            .unwrap_or(Err(qr_login::Error::Expired));
        let mut state = self.state.lock().unwrap();
        if state.generation != generation { return; }
        state.worker = None; state.image = None; state.add = false;
        let result = result.and_then(|login| {
            if let Some(uid) = login.config.get("uid") {
                let uid_text = |uid: &Value| match uid {
                    Value::String(value) => value.clone(),
                    Value::Number(value) => value.to_string(),
                    _ => String::new(),
                };
                if uid_text(uid) != uid_text(&login.grant["uid"]) {
                    return Err(qr_login::Error::Protocol("uid_khong_khop"));
                }
            }
            let protocol = login.options.identity;
            let session = Session::from_login(login, state.flags.as_ref());
            let identity = (session.uid_text(), session.phonenum.clone());
            let target = complete(session, protocol).map_err(qr_login::Error::Protocol)?;
            state.owner = Arc::downgrade(&target);
            Ok(identity)
        });
        match result {
            Ok(identity) => { state.result = Some(identity); state.state = "done"; }
            Err(error) => {
                state.state = if matches!(error, qr_login::Error::Expired) { "expired" } else { "error" };
                state.error = error.to_string();
                if let qr_login::Error::RateLimited(wait) = error { state.wait_seconds = wait; }
            }
        }
    }

    pub(super) fn cancel_for(&self, runtime: &Arc<AccountRuntime>) {
        let mut state = self.state.lock().unwrap();
        if !state.owner.ptr_eq(&Arc::downgrade(runtime)) { return; }
        state.generation += 1;
        if let Some(worker) = state.worker.take() { worker.abort(); }
        state.state = "idle"; state.error.clear(); state.wait_seconds = 0;
        state.flags = None; state.image = None; state.result = None; state.client = None; state.user_agent = None;
        state.owner = Weak::new(); state.add = false;
    }

    pub(super) fn cancel_all(&self) {
        let mut state = self.state.lock().unwrap();
        state.generation += 1;
        if let Some(worker) = state.worker.take() { worker.abort(); }
        state.state = "idle"; state.error.clear(); state.wait_seconds = 0;
        state.flags = None; state.image = None; state.result = None; state.client = None; state.user_agent = None;
        state.owner = Weak::new(); state.add = false;
    }

    pub(super) fn is_adding(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.add && matches!(state.state, "waiting" | "scanned")
    }

    pub(super) fn status(&self, selected: &AccountRuntime) -> Value {
        let state = self.state.lock().unwrap();
        let (_, uid, phone, client) = selected.summary();
        let active_client = state.client.map(ClientKind::name).unwrap_or(client);
        let mut value = json!({"state": state.state, "error": state.error, "wait_seconds": state.wait_seconds,
            "client": if state.state == "idle" { client } else { active_client }});
        if state.state == "idle" && state.error.is_empty() && !selected.has_session() {
            let notice = selected.session_end_notice();
            if !notice.is_empty() {
                value["error"] = json!(notice);
            }
        }
        if let Some(flags) = &state.flags {
            let text = if !flags.known { "Chưa đọc được cờ máy chủ. App dùng QR loại cũ." }
                else if flags.trusted { "Máy chủ bật QR thiết bị tin cậy." }
                else if flags.self_generated { "Phiên PC tự dựng mã QR." }
                else { "Máy chủ cấp ảnh QR loại cũ." };
            value["server_flags"] = json!({"known":flags.known,"qr_format_trust_device":flags.trusted,
                "self_g":flags.self_generated,"logo_qr":flags.logo,"detail":flags.detail,"text":text});
            if let Some(warning) = flags.warning() { value["warning"] = json!(warning); }
        }
        if let Some((image, countdown)) = &state.image {
            value["qr_image"] = json!(image); value["countdown"] = json!(countdown);
        }
        if let Some((uid, phone)) = &state.result {
            value["uid"] = json!(uid); value["phonenum"] = json!(phone);
        } else if !uid.is_empty() {
            value["uid"] = json!(uid); value["phonenum"] = json!(phone);
        }
        value
    }
}
