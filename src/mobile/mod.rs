//! Native iOS 261002 mobile runtime: login, encrypted socket lifecycle, push notifications, and HTTP transport.

pub mod constants;
pub mod crypto;
pub mod login;
pub mod redact;
pub mod session;
pub mod timeline;
pub mod transport;
pub mod upload;
pub mod x25519;

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::mobile::{
    constants::*,
    crypto::extract_zcid_identity,
    login::{
        LoginOutcome, MobileError, MobileLoginClient, OtpChallengeInfo, PendingLoginChallenge,
        build_http_client,
    },
    redact::{MobileTrace, TraceEntry, mask_id, sanitize_log_note},
    session::{MobileDeviceIdentity, MobileSession, MobileSessionStore, MobileStateFile},
    transport::{MobileSocket, MobileSocketConfig, ReconnectSupervisor},
};

const MAX_NOTIFICATIONS: usize = 256;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MobileStatus {
    pub logged_in: bool,
    pub connected: bool,
    pub uid: Option<i64>,
    pub uid_masked: Option<String>,
    pub display_name: String,
    pub avatar_url: String,
    pub expired_code: Option<i32>,
    pub expired_reason: Option<String>,
    pub has_key_set: bool,
    pub device_ready: bool,
    pub pending_otp: bool,
    pub reconnect_tripped: bool,
    pub last_error: Option<String>,
}

struct MobileRuntimeInner {
    store: MobileSessionStore,
    proxy_path: PathBuf,
    events: Arc<crate::events::EventHub>,
    account_uid_hint: Option<String>,
    state: Mutex<MobileStateFile>,
    pending_challenge: Mutex<Option<PendingLoginChallenge>>,
    trace: Arc<MobileTrace>,
    notifications: Mutex<VecDeque<Value>>,
    socket: tokio::sync::Mutex<Option<Arc<MobileSocket>>>,
    connected_flag: AtomicBool,
    connect_lock: tokio::sync::Mutex<()>,
    push_task: Mutex<Option<JoinHandle<()>>>,
    reconnect_task: Mutex<Option<JoinHandle<()>>>,
    reconnect_supervisor: Mutex<ReconnectSupervisor>,
    reconnect_stopped: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl Drop for MobileRuntimeInner {
    fn drop(&mut self) {
        if let Some(h) = self.push_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.reconnect_task.lock().unwrap().take() {
            h.abort();
        }
    }
}

pub struct MobileRuntime {
    inner: Arc<MobileRuntimeInner>,
}

impl MobileRuntime {
    /// Creates the mobile runtime from persisted state without dialing any remote network endpoint.
    pub fn new(
        dir: PathBuf,
        proxy_path: PathBuf,
        events: Arc<crate::events::EventHub>,
        account_uid_hint: Option<String>,
    ) -> Self {
        let store = MobileSessionStore::new(&dir);
        let state = store.load().unwrap_or_default();
        Self {
            inner: Arc::new(MobileRuntimeInner {
                store,
                proxy_path,
                events,
                account_uid_hint,
                state: Mutex::new(state),
                pending_challenge: Mutex::new(None),
                trace: Arc::new(MobileTrace::new()),
                notifications: Mutex::new(VecDeque::with_capacity(MAX_NOTIFICATIONS)),
                socket: tokio::sync::Mutex::new(None),
                connected_flag: AtomicBool::new(false),
                connect_lock: tokio::sync::Mutex::new(()),
                push_task: Mutex::new(None),
                reconnect_task: Mutex::new(None),
                reconnect_supervisor: Mutex::new(ReconnectSupervisor::new()),
                reconnect_stopped: AtomicBool::new(false),
                last_error: Mutex::new(None),
            }),
        }
    }

    pub fn status(&self) -> MobileStatus {
        let state = self.inner.state.lock().unwrap();
        let pending_otp = self
            .inner
            .pending_challenge
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| !c.is_expired((crate::auth::now() * 1000.0) as i64));
        let reconnect_tripped = self
            .inner
            .reconnect_supervisor
            .lock()
            .unwrap()
            .is_tripped();
        let last_error = self.inner.last_error.lock().unwrap().clone();
        let connected = self.inner.connected_flag.load(Ordering::Acquire);

        if let Some(ref s) = state.session {
            MobileStatus {
                logged_in: true,
                connected,
                uid: Some(s.uid),
                uid_masked: Some(mask_id(s.uid)),
                display_name: s.display_name.clone(),
                avatar_url: s.avatar_url.clone(),
                expired_code: s.expired_code,
                expired_reason: s.expired_reason.clone(),
                has_key_set: s.has_valid_key_set(),
                device_ready: state.device.is_some(),
                pending_otp,
                reconnect_tripped,
                last_error,
            }
        } else {
            MobileStatus {
                logged_in: false,
                connected,
                uid: None,
                uid_masked: None,
                display_name: String::new(),
                avatar_url: String::new(),
                expired_code: None,
                expired_reason: None,
                has_key_set: false,
                device_ready: state.device.is_some(),
                pending_otp,
                reconnect_tripped,
                last_error,
            }
        }
    }

    pub fn session_snapshot(&self) -> Option<MobileSession> {
        self.inner.state.lock().unwrap().session.clone()
    }

    pub fn trace_snapshot(&self) -> Vec<TraceEntry> {
        self.inner.trace.snapshot()
    }

    pub fn notifications_snapshot(&self) -> Vec<Value> {
        self.inner
            .notifications
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect()
    }

    pub fn push_notification(&self, notif: Value, account_uid: Option<&str>) {
        push_notification_inner(&self.inner, notif, account_uid);
    }

    pub async fn login_password(
        &self,
        phone: &str,
        password: &str,
        captcha_token: Option<&str>,
    ) -> Result<LoginOutcome, MobileError> {
        let mut device = self.ensure_or_init_device()?;
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        let (outcome, challenge) = client
            .login_password(&mut device, phone, password, captcha_token)
            .await?;

        self.persist_login_step(device, &outcome, challenge).await?;
        Ok(outcome)
    }

    pub async fn request_otp(&self, method: &str) -> Result<OtpChallengeInfo, MobileError> {
        let mut challenge = {
            let guard = self.inner.pending_challenge.lock().unwrap();
            guard.clone().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên đăng nhập chờ OTP; hãy đăng nhập mật khẩu trước".into(),
                )
            })?
        };
        let mut device = self.ensure_or_init_device()?;
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        let info = client.request_otp(&mut device, &mut challenge, method).await?;

        {
            let mut state = self.inner.state.lock().unwrap();
            state.device = Some(device);
            state.updated_at_ms = now_ms();
        }
        let snapshot = self.inner.state.lock().unwrap().clone();
        self.inner.store.save_async(&snapshot).await?;
        *self.inner.pending_challenge.lock().unwrap() = Some(challenge);
        Ok(info)
    }

    pub async fn verify_otp(&self, code: &str) -> Result<LoginOutcome, MobileError> {
        let mut challenge = {
            let guard = self.inner.pending_challenge.lock().unwrap();
            guard.clone().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên đăng nhập chờ OTP; hãy đăng nhập mật khẩu trước".into(),
                )
            })?
        };
        let mut device = self.ensure_or_init_device()?;
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        let outcome = client.verify_otp(&mut device, &mut challenge, code).await?;

        let next_challenge = match &outcome {
            LoginOutcome::Authenticated { .. } | LoginOutcome::SecureVerification { .. } => None,
            LoginOutcome::OtpRequired { .. } | LoginOutcome::Rejected { .. } => Some(challenge),
        };
        self.persist_login_step(device, &outcome, next_challenge).await?;
        Ok(outcome)
    }

    pub async fn logout(&self) -> Result<(), MobileError> {
        self.inner.reconnect_stopped.store(true, Ordering::Release);
        {
            let mut sup = self.inner.reconnect_supervisor.lock().unwrap();
            sup.trip("logged_out");
        }
        if let Some(h) = self.inner.reconnect_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.inner.push_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(sock) = self.inner.socket.lock().await.take() {
            sock.close();
        }
        self.inner.connected_flag.store(false, Ordering::Release);
        *self.inner.pending_challenge.lock().unwrap() = None;
        *self.inner.last_error.lock().unwrap() = None;

        let cleared = self.inner.store.clear_session_keep_device_async().await?;
        *self.inner.state.lock().unwrap() = cleared;
        Ok(())
    }

    pub async fn ensure_connected(&self) -> Result<(), MobileError> {
        ensure_connected_inner(&self.inner).await
    }

    pub async fn send_socket_command(
        &self,
        cmd: i16,
        sub_cmd: i8,
        params: Vec<u8>,
    ) -> Result<Value, MobileError> {
        self.ensure_connected().await?;
        let sock = self
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::Transport("Socket chưa sẵn sàng".into()))?;

        match sock.send_command(cmd, sub_cmd, &params, Duration::from_secs(15)).await {
            Ok(val) => Ok(val),
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired(code, &message);
                Err(MobileError::SessionExpired { code, message })
            }
            Err(MobileError::Server { code, message }) if code == ERR_INVALID_SESSION_KEY => {
                // Invalidate current socket, try one keySet refresh + reconnect + retry
                sock.close();
                {
                    let mut guard = self.inner.socket.lock().await;
                    if guard.as_ref().is_some_and(|s| Arc::ptr_eq(s, &sock)) {
                        *guard = None;
                    }
                }
                self.inner.connected_flag.store(false, Ordering::Release);
                if try_refresh_session_key_set(&self.inner).await.is_ok() {
                    self.ensure_connected().await?;
                    if let Some(retry_sock) = self.inner.socket.lock().await.clone() {
                        match retry_sock
                            .send_command(cmd, sub_cmd, &params, Duration::from_secs(15))
                            .await
                        {
                            Ok(val) => return Ok(val),
                            Err(MobileError::SessionExpired { code: c, message: m }) => {
                                self.mark_session_expired(c, &m);
                                return Err(MobileError::SessionExpired { code: c, message: m });
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                Err(MobileError::Server { code, message })
            }
            Err(e) => Err(e),
        }
    }

    pub fn http_client(&self) -> Result<reqwest::Client, MobileError> {
        build_http_client(Some(&self.inner.proxy_path))
    }

    pub fn mark_session_expired(&self, code: i32, reason: &str) {
        mark_session_expired_inner(&self.inner, code, reason);
    }

    fn ensure_or_init_device(&self) -> Result<MobileDeviceIdentity, MobileError> {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(ref dev) = state.device {
            return Ok(dev.clone());
        }
        let fresh = MobileDeviceIdentity::generate_new()?;
        state.device = Some(fresh.clone());
        state.updated_at_ms = now_ms();
        Ok(fresh)
    }

    async fn persist_login_step(
        &self,
        device: MobileDeviceIdentity,
        outcome: &LoginOutcome,
        next_challenge: Option<PendingLoginChallenge>,
    ) -> Result<(), MobileError> {
        let old_sock = match outcome {
            LoginOutcome::Authenticated { session } => {
                self.inner.reconnect_stopped.store(false, Ordering::Release);
                self.inner.reconnect_supervisor.lock().unwrap().reset();
                *self.inner.last_error.lock().unwrap() = None;
                *self.inner.pending_challenge.lock().unwrap() = None;
                {
                    let mut state = self.inner.state.lock().unwrap();
                    state.device = Some(device);
                    state.session = Some(session.clone());
                    state.updated_at_ms = now_ms();
                }
                if let Some(h) = self.inner.reconnect_task.lock().unwrap().take() {
                    h.abort();
                }
                if let Some(h) = self.inner.push_task.lock().unwrap().take() {
                    h.abort();
                }
                self.inner.connected_flag.store(false, Ordering::Release);
                self.inner.socket.lock().await.take()
            }
            _ => {
                *self.inner.pending_challenge.lock().unwrap() = next_challenge;
                let mut state = self.inner.state.lock().unwrap();
                state.device = Some(device);
                state.updated_at_ms = now_ms();
                None
            }
        };
        if let Some(sock) = old_sock {
            sock.close();
        }
        let snapshot = self.inner.state.lock().unwrap().clone();
        self.inner.store.save_async(&snapshot).await
    }
}

fn push_notification_inner(
    inner: &MobileRuntimeInner,
    notif: Value,
    account_uid: Option<&str>,
) {
    {
        let mut q = inner.notifications.lock().unwrap();
        if q.len() >= MAX_NOTIFICATIONS {
            q.pop_front();
        }
        q.push_back(notif.clone());
    }
    let resolved_uid = account_uid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| inner.account_uid_hint.clone())
        .or_else(|| {
            inner
                .state
                .lock()
                .unwrap()
                .session
                .as_ref()
                .map(|s| s.uid.to_string())
        })
        .unwrap_or_else(|| "mobile".to_owned());

    inner.events.publish_for(
        &resolved_uid,
        json!({
            "type": "mobile_notification",
            "data": notif,
        }),
    );
}

fn mark_session_expired_inner(inner: &MobileRuntimeInner, code: i32, reason: &str) {
    inner.reconnect_stopped.store(true, Ordering::Release);
    inner.connected_flag.store(false, Ordering::Release);
    {
        let mut sup = inner.reconnect_supervisor.lock().unwrap();
        sup.trip("session_expired");
    }
    let mut secrets: Vec<String> = Vec::new();
    let snapshot = {
        let mut state = inner.state.lock().unwrap();
        if let Some(ref mut s) = state.session {
            secrets.push(s.session_key.clone());
            if let Some(ref tok) = s.access_token {
                secrets.push(tok.clone());
            }
            if let Some(ref ph) = s.login_phone {
                secrets.push(ph.clone());
            }
            let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
            let clean_reason = sanitize_log_note(reason, &secret_refs);
            s.mark_expired(code, &clean_reason);
            *inner.last_error.lock().unwrap() = Some(clean_reason);
        }
        state.updated_at_ms = now_ms();
        state.clone()
    };
    let _ = inner.store.save(&snapshot);
}

async fn try_refresh_session_key_set(inner: &Arc<MobileRuntimeInner>) -> Result<MobileSession, MobileError> {
    let mut session = inner
        .state
        .lock()
        .unwrap()
        .session
        .clone()
        .ok_or_else(|| MobileError::SafetyGate("Chưa có phiên mobile".into()))?;
    let client = MobileLoginClient::new(Some(&inner.proxy_path))?;
    client.refresh_key_set(&mut session).await?;
    let snapshot = {
        let mut state = inner.state.lock().unwrap();
        state.session = Some(session.clone());
        state.updated_at_ms = now_ms();
        state.clone()
    };
    inner.store.save_async(&snapshot).await?;
    Ok(session)
}

async fn ensure_connected_inner(inner: &Arc<MobileRuntimeInner>) -> Result<(), MobileError> {
    if inner.reconnect_stopped.load(Ordering::Acquire) {
        return Err(MobileError::SafetyGate(
            "Kết nối mobile đã dừng (đăng xuất hoặc phiên hết hạn)".into(),
        ));
    }
    if let Some(existing) = inner.socket.lock().await.as_ref() {
        if !existing.is_closed() {
            inner.connected_flag.store(true, Ordering::Release);
            return Ok(());
        }
    }

    let _connect_guard = inner.connect_lock.lock().await;
    if inner.reconnect_stopped.load(Ordering::Acquire) {
        return Err(MobileError::SafetyGate(
            "Kết nối mobile đã dừng (đăng xuất hoặc phiên hết hạn)".into(),
        ));
    }
    if let Some(existing) = inner.socket.lock().await.as_ref() {
        if !existing.is_closed() {
            inner.connected_flag.store(true, Ordering::Release);
            return Ok(());
        }
    }

    let mut session = inner
        .state
        .lock()
        .unwrap()
        .session
        .clone()
        .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên iOS Native".into()))?;

    if session.is_expired() {
        return Err(MobileError::SessionExpired {
            code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
            message: session
                .expired_reason
                .unwrap_or_else(|| "Phiên Zalo đã hết hạn".into()),
        });
    }

    if !session.has_valid_key_set() {
        if session.can_refresh_key_set() {
            session = try_refresh_session_key_set(inner).await?;
        } else {
            return Err(MobileError::SafetyGate(
                "Phiên thiếu keySet (EncryptProtocolVer2) để mở socket".into(),
            ));
        }
    }

    let cfg = socket_config_from_session(&session)?;
    let first_attempt = MobileSocket::connect(cfg, Some(Arc::clone(&inner.trace))).await;
    let (sock, push_rx) = match first_attempt {
        Ok(pair) => pair,
        Err(MobileError::Server { code, .. })
            if code == ERR_INVALID_SESSION_KEY && session.can_refresh_key_set() =>
        {
            session = try_refresh_session_key_set(inner).await?;
            let retry_cfg = socket_config_from_session(&session)?;
            MobileSocket::connect(retry_cfg, Some(Arc::clone(&inner.trace))).await?
        }
        Err(MobileError::SessionExpired { code, message }) => {
            mark_session_expired_inner(inner, code, &message);
            return Err(MobileError::SessionExpired { code, message });
        }
        Err(err) => {
            let note = sanitize_log_note(&err.to_string(), &[&session.session_key]);
            *inner.last_error.lock().unwrap() = Some(note);
            return Err(err);
        }
    };

    let sock = Arc::new(sock);
    *inner.socket.lock().await = Some(Arc::clone(&sock));
    inner.connected_flag.store(true, Ordering::Release);
    inner.reconnect_supervisor.lock().unwrap().on_connected();
    *inner.last_error.lock().unwrap() = None;

    spawn_push_listener(inner, sock, push_rx);
    Ok(())
}

fn spawn_push_listener(
    inner: &Arc<MobileRuntimeInner>,
    sock: Arc<MobileSocket>,
    mut push_rx: tokio::sync::mpsc::Receiver<crate::mobile::transport::TimelinePushRaw>,
) {
    let weak = Arc::downgrade(inner);
    let handle = tokio::spawn(async move {
        while let Some(push) = push_rx.recv().await {
            let Some(rt) = weak.upgrade() else {
                break;
            };
            let (notifs, ack_ids) = crate::mobile::timeline::parse_push_notifications(&push.body);
            for notif in notifs {
                if let Ok(val) = serde_json::to_value(&notif) {
                    push_notification_inner(&rt, val, None);
                }
            }
            if !ack_ids.is_empty() {
                let ack_params = crate::mobile::timeline::build_notification_ack_params(&ack_ids);
                let _ = sock.send_fire_and_forget(601, 0, 0, &ack_params).await;
            }
        }

        if let Some(rt) = weak.upgrade() {
            {
                let mut guard = rt.socket.lock().await;
                if guard.as_ref().is_some_and(|s| Arc::ptr_eq(s, &sock)) {
                    *guard = None;
                }
            }
            rt.connected_flag.store(false, Ordering::Release);
            schedule_reconnect_if_allowed(&rt);
        }
    });

    if let Some(prev) = inner.push_task.lock().unwrap().replace(handle) {
        prev.abort();
    }
}

fn schedule_reconnect_if_allowed(inner: &Arc<MobileRuntimeInner>) {
    if inner.reconnect_stopped.load(Ordering::Acquire) {
        return;
    }
    let has_active_session = {
        let state = inner.state.lock().unwrap();
        state.session.as_ref().is_some_and(|s| !s.is_expired())
    };
    if !has_active_session {
        return;
    }
    if inner.reconnect_supervisor.lock().unwrap().is_tripped() {
        return;
    }

    let weak: Weak<MobileRuntimeInner> = Arc::downgrade(inner);
    let handle = tokio::spawn(async move {
        loop {
            let delay = {
                let Some(rt) = weak.upgrade() else { return };
                if rt.reconnect_stopped.load(Ordering::Acquire) {
                    return;
                }
                let mut sup = rt.reconnect_supervisor.lock().unwrap();
                sup.next_delay()
            };
            let Some(delay) = delay else { return };
            tokio::time::sleep(delay).await;
            let Some(rt) = weak.upgrade() else { return };
            match ensure_connected_inner(&rt).await {
                Ok(()) => return,
                Err(err) => {
                    let keep_going = rt.reconnect_supervisor.lock().unwrap().on_error(&err);
                    if !keep_going {
                        return;
                    }
                }
            }
        }
    });

    if let Some(prev) = inner.reconnect_task.lock().unwrap().replace(handle) {
        prev.abort();
    }
}

fn socket_config_from_session(session: &MobileSession) -> Result<MobileSocketConfig, MobileError> {
    let ks_id = session
        .key_set_id
        .clone()
        .ok_or_else(|| MobileError::SafetyGate("Missing key_set_id".into()))?;
    let ks_val = session
        .key_set_value
        .clone()
        .ok_or_else(|| MobileError::SafetyGate("Missing key_set_value".into()))?;
    let (imei, device_model) = extract_zcid_identity(&session.zcid);
    Ok(MobileSocketConfig {
        uid: session.uid,
        session_key: session.session_key.clone(),
        zcid: session.zcid.clone(),
        device_model,
        imei,
        key_set_id: ks_id,
        key_set_value: ks_val,
        previous_key_set_value: None,
        endpoints: session.effective_socket_endpoints(),
        heartbeat_interval: Duration::from_secs(18),
        per_endpoint_timeout: Duration::from_millis(3500),
    })
}

fn now_ms() -> i64 {
    (crate::auth::now() * 1000.0) as i64
}
