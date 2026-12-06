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
        atomic::{AtomicBool, AtomicU64, Ordering},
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

struct NotificationQueue {
    session_gen: u64,
    items: VecDeque<Value>,
}

struct MobileRuntimeInner {
    store: MobileSessionStore,
    proxy_path: PathBuf,
    events: Arc<crate::events::EventHub>,
    account_uid_hint: Mutex<Option<String>>,
    session_gen: AtomicU64,
    store_lock: tokio::sync::Mutex<()>,
    state: Mutex<MobileStateFile>,
    pending_challenge: Mutex<Option<PendingLoginChallenge>>,
    trace: Arc<MobileTrace>,
    notifications: Mutex<NotificationQueue>,
    socket: tokio::sync::Mutex<Option<(u64, Arc<MobileSocket>)>>,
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
        let initial_gen = if state.session.is_some() { 1 } else { 0 };
        let normalized_hint = account_uid_hint
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        Self {
            inner: Arc::new(MobileRuntimeInner {
                store,
                proxy_path,
                events,
                account_uid_hint: Mutex::new(normalized_hint),
                session_gen: AtomicU64::new(initial_gen),
                store_lock: tokio::sync::Mutex::new(()),
                state: Mutex::new(state),
                pending_challenge: Mutex::new(None),
                trace: Arc::new(MobileTrace::new()),
                notifications: Mutex::new(NotificationQueue {
                    session_gen: initial_gen,
                    items: VecDeque::with_capacity(MAX_NOTIFICATIONS),
                }),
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

    pub fn set_account_uid_hint(&self, uid: Option<String>) {
        let cleaned = uid.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        *self.inner.account_uid_hint.lock().unwrap() = cleaned;
    }

    pub fn start_background(&self) {
        start_background_inner(&self.inner);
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
        if self.inner.state.lock().unwrap().session.is_none() {
            return Vec::new();
        }
        let cur_gen = self.inner.session_gen.load(Ordering::Acquire);
        let q = self.inner.notifications.lock().unwrap();
        if q.session_gen != cur_gen {
            return Vec::new();
        }
        q.items.iter().cloned().collect()
    }

    pub fn push_notification(&self, notif: Value, account_uid: Option<&str>) {
        push_notification_inner(&self.inner, notif, account_uid, None);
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

        let _store_guard = self.inner.store_lock.lock().await;
        let snapshot = {
            let mut state = self.inner.state.lock().unwrap();
            state.device = Some(device);
            state.updated_at_ms = now_ms();
            state.clone()
        };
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
        let logout_gen = self.inner.session_gen.fetch_add(1, Ordering::AcqRel) + 1;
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
        {
            let mut q = self.inner.notifications.lock().unwrap();
            q.session_gen = logout_gen;
            q.items.clear();
        }
        self.inner.connected_flag.store(false, Ordering::Release);
        *self.inner.pending_challenge.lock().unwrap() = None;
        *self.inner.last_error.lock().unwrap() = None;

        let _store_guard = self.inner.store_lock.lock().await;
        if self.inner.session_gen.load(Ordering::Acquire) == logout_gen {
            if let Some((_, sock)) = self.inner.socket.lock().await.take() {
                sock.close();
            }
            let cleared = self.inner.store.clear_session_keep_device_async().await?;
            *self.inner.state.lock().unwrap() = cleared;
        }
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
        let (sock_gen, sock) = self
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::Transport("Socket chưa sẵn sàng".into()))?;

        match sock.send_command(cmd, sub_cmd, &params, Duration::from_secs(15)).await {
            Ok(val) => Ok(val),
            Err(MobileError::SessionExpired { code, message }) => {
                mark_session_expired_inner(&self.inner, code, &message, Some(sock_gen));
                Err(MobileError::SessionExpired { code, message })
            }
            Err(MobileError::Server { code, message }) if code == ERR_INVALID_SESSION_KEY => {
                // Invalidate current socket, try one keySet refresh + reconnect + retry
                sock.close();
                {
                    let mut guard = self.inner.socket.lock().await;
                    if guard.as_ref().is_some_and(|(g, s)| *g == sock_gen && Arc::ptr_eq(s, &sock)) {
                        *guard = None;
                    }
                }
                if self.inner.session_gen.load(Ordering::Acquire) == sock_gen {
                    self.inner.connected_flag.store(false, Ordering::Release);
                }
                if try_refresh_session_key_set(&self.inner, sock_gen).await.is_ok() {
                    self.ensure_connected().await?;
                    let retry_sock = {
                        let guard = self.inner.socket.lock().await;
                        guard
                            .as_ref()
                            .filter(|(g, _)| *g == sock_gen)
                            .map(|(_, s)| Arc::clone(s))
                    };
                    if let Some(retry_sock) = retry_sock {
                        match retry_sock
                            .send_command(cmd, sub_cmd, &params, Duration::from_secs(15))
                            .await
                        {
                            Ok(val) => return Ok(val),
                            Err(MobileError::SessionExpired { code: c, message: m }) => {
                                mark_session_expired_inner(&self.inner, c, &m, Some(sock_gen));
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
        mark_session_expired_inner(&self.inner, code, reason, None);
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
        let is_authenticated = matches!(outcome, LoginOutcome::Authenticated { .. });
        {
            let _store_guard = self.inner.store_lock.lock().await;
            let old_sock = match outcome {
                LoginOutcome::Authenticated { session } => {
                    let new_gen = self.inner.session_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    self.inner.reconnect_stopped.store(false, Ordering::Release);
                    self.inner.reconnect_supervisor.lock().unwrap().reset();
                    *self.inner.last_error.lock().unwrap() = None;
                    *self.inner.pending_challenge.lock().unwrap() = None;
                    {
                        let mut q = self.inner.notifications.lock().unwrap();
                        q.session_gen = new_gen;
                        q.items.clear();
                    }
                    if let Some(h) = self.inner.reconnect_task.lock().unwrap().take() {
                        h.abort();
                    }
                    if let Some(h) = self.inner.push_task.lock().unwrap().take() {
                        h.abort();
                    }
                    self.inner.connected_flag.store(false, Ordering::Release);
                    let taken = self.inner.socket.lock().await.take().map(|(_, s)| s);
                    {
                        let mut state = self.inner.state.lock().unwrap();
                        state.device = Some(device);
                        state.session = Some(session.clone());
                        state.updated_at_ms = now_ms();
                    }
                    taken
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
            self.inner.store.save_async(&snapshot).await?;
        }
        if is_authenticated {
            self.start_background();
        }
        Ok(())
    }
}

fn push_notification_inner(
    inner: &MobileRuntimeInner,
    notif: Value,
    account_uid: Option<&str>,
    expected_gen: Option<u64>,
) {
    let cur_gen = inner.session_gen.load(Ordering::Acquire);
    if expected_gen.is_some_and(|g| g != cur_gen) {
        return;
    }
    {
        let mut q = inner.notifications.lock().unwrap();
        if q.session_gen != cur_gen {
            q.items.clear();
            q.session_gen = cur_gen;
        }
        if q.items.len() >= MAX_NOTIFICATIONS {
            q.items.pop_front();
        }
        q.items.push_back(notif.clone());
    }
    let resolved_uid = account_uid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| inner.account_uid_hint.lock().unwrap().clone())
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

fn mark_session_expired_inner(
    inner: &MobileRuntimeInner,
    code: i32,
    reason: &str,
    expected_gen: Option<u64>,
) {
    let cur_gen = inner.session_gen.load(Ordering::Acquire);
    if expected_gen.is_some_and(|g| g != cur_gen) {
        return;
    }
    if expected_gen.is_none() && inner.state.lock().unwrap().session.is_none() {
        return;
    }
    inner.reconnect_stopped.store(true, Ordering::Release);
    inner.connected_flag.store(false, Ordering::Release);
    {
        let mut sup = inner.reconnect_supervisor.lock().unwrap();
        sup.trip("session_expired");
    }
    let mut secrets: Vec<String> = Vec::new();
    let snapshot = {
        let mut state = inner.state.lock().unwrap();
        if expected_gen.is_some_and(|g| g != inner.session_gen.load(Ordering::Acquire)) {
            return;
        }
        let Some(ref mut s) = state.session else {
            return;
        };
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
        state.updated_at_ms = now_ms();
        state.clone()
    };
    if let Ok(_store_guard) = inner.store_lock.try_lock() {
        if expected_gen.is_some_and(|g| g != inner.session_gen.load(Ordering::Acquire)) {
            return;
        }
        let _ = inner.store.save(&snapshot);
    }
}

async fn try_refresh_session_key_set(
    inner: &Arc<MobileRuntimeInner>,
    expected_gen: u64,
) -> Result<MobileSession, MobileError> {
    let client = MobileLoginClient::new(Some(&inner.proxy_path))?;
    try_refresh_session_key_set_with_client(inner, expected_gen, &client).await
}

async fn try_refresh_session_key_set_with_client(
    inner: &Arc<MobileRuntimeInner>,
    expected_gen: u64,
    client: &MobileLoginClient,
) -> Result<MobileSession, MobileError> {
    if inner.session_gen.load(Ordering::Acquire) != expected_gen
        || inner.reconnect_stopped.load(Ordering::Acquire)
    {
        return Err(MobileError::SafetyGate(
            "Phiên mobile đã đăng xuất hoặc thay đổi trước khi làm mới".into(),
        ));
    }
    let mut session = {
        let state = inner.state.lock().unwrap();
        if inner.session_gen.load(Ordering::Acquire) != expected_gen
            || inner.reconnect_stopped.load(Ordering::Acquire)
        {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã đăng xuất hoặc thay đổi trước khi làm mới".into(),
            ));
        }
        state
            .session
            .clone()
            .ok_or_else(|| MobileError::SafetyGate("Chưa có phiên mobile".into()))?
    };

    client.refresh_key_set(&mut session).await?;

    let _store_guard = inner.store_lock.lock().await;
    if inner.session_gen.load(Ordering::Acquire) != expected_gen
        || inner.reconnect_stopped.load(Ordering::Acquire)
    {
        return Err(MobileError::SafetyGate(
            "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc làm mới".into(),
        ));
    }

    let snapshot = {
        let mut state = inner.state.lock().unwrap();
        if !state.session.as_ref().is_some_and(|s| s.uid == session.uid) {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã thay đổi người dùng trong lúc làm mới".into(),
            ));
        }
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
    let cur_gen = inner.session_gen.load(Ordering::Acquire);
    if let Some((sock_gen, existing)) = inner.socket.lock().await.as_ref() {
        if *sock_gen == cur_gen && !existing.is_closed() {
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
    let gen_check = inner.session_gen.load(Ordering::Acquire);
    if let Some((sock_gen, existing)) = inner.socket.lock().await.as_ref() {
        if *sock_gen == gen_check && !existing.is_closed() {
            inner.connected_flag.store(true, Ordering::Release);
            return Ok(());
        }
    }

    let (gen, mut session) = {
        let state = inner.state.lock().unwrap();
        if inner.reconnect_stopped.load(Ordering::Acquire) {
            return Err(MobileError::SafetyGate(
                "Kết nối mobile đã dừng (đăng xuất hoặc phiên hết hạn)".into(),
            ));
        }
        let gen = inner.session_gen.load(Ordering::Acquire);
        let sess = state
            .session
            .clone()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên iOS Native".into()))?;
        (gen, sess)
    };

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
            session = try_refresh_session_key_set(inner, gen).await?;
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
            session = try_refresh_session_key_set(inner, gen).await?;
            let retry_cfg = socket_config_from_session(&session)?;
            match MobileSocket::connect(retry_cfg, Some(Arc::clone(&inner.trace))).await {
                Ok(pair) => pair,
                Err(MobileError::SessionExpired { code, message }) => {
                    mark_session_expired_inner(inner, code, &message, Some(gen));
                    return Err(MobileError::SessionExpired { code, message });
                }
                Err(err) => {
                    if inner.session_gen.load(Ordering::Acquire) == gen {
                        let note = sanitize_log_note(&err.to_string(), &[&session.session_key]);
                        *inner.last_error.lock().unwrap() = Some(note);
                    }
                    return Err(err);
                }
            }
        }
        Err(MobileError::SessionExpired { code, message }) => {
            mark_session_expired_inner(inner, code, &message, Some(gen));
            return Err(MobileError::SessionExpired { code, message });
        }
        Err(err) => {
            if inner.session_gen.load(Ordering::Acquire) == gen {
                let note = sanitize_log_note(&err.to_string(), &[&session.session_key]);
                *inner.last_error.lock().unwrap() = Some(note);
            }
            return Err(err);
        }
    };

    let sock = Arc::new(sock);
    {
        let mut sock_guard = inner.socket.lock().await;
        if inner.session_gen.load(Ordering::Acquire) != gen
            || inner.reconnect_stopped.load(Ordering::Acquire)
        {
            drop(sock_guard);
            sock.close();
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã thay đổi trong lúc kết nối".into(),
            ));
        }
        *sock_guard = Some((gen, Arc::clone(&sock)));
        inner.connected_flag.store(true, Ordering::Release);
        inner.reconnect_supervisor.lock().unwrap().on_connected();
        *inner.last_error.lock().unwrap() = None;
    }

    spawn_push_listener(inner, sock, push_rx, gen);
    Ok(())
}

fn spawn_push_listener(
    inner: &Arc<MobileRuntimeInner>,
    sock: Arc<MobileSocket>,
    mut push_rx: tokio::sync::mpsc::Receiver<crate::mobile::transport::TimelinePushRaw>,
    gen: u64,
) {
    let weak = Arc::downgrade(inner);
    let handle = tokio::spawn(async move {
        while let Some(push) = push_rx.recv().await {
            let Some(rt) = weak.upgrade() else {
                break;
            };
            if rt.session_gen.load(Ordering::Acquire) != gen {
                sock.close();
                break;
            }
            let (notifs, ack_ids) = crate::mobile::timeline::parse_push_notifications(&push.body);
            for notif in notifs {
                if let Ok(val) = serde_json::to_value(&notif) {
                    push_notification_inner(&rt, val, None, Some(gen));
                }
            }
            if !ack_ids.is_empty() && rt.session_gen.load(Ordering::Acquire) == gen {
                let ack_params = crate::mobile::timeline::build_notification_ack_params(&ack_ids);
                let _ = sock.send_fire_and_forget(601, 0, 0, &ack_params).await;
            }
        }

        if let Some(rt) = weak.upgrade() {
            if rt.session_gen.load(Ordering::Acquire) == gen {
                {
                    let mut guard = rt.socket.lock().await;
                    if guard.as_ref().is_some_and(|(g, s)| *g == gen && Arc::ptr_eq(s, &sock)) {
                        *guard = None;
                    }
                }
                if rt.session_gen.load(Ordering::Acquire) == gen {
                    rt.connected_flag.store(false, Ordering::Release);
                    schedule_reconnect_if_allowed(&rt, gen);
                }
            }
        }
    });

    if let Some(prev) = inner.push_task.lock().unwrap().replace(handle) {
        prev.abort();
    }
}

fn start_background_inner(inner: &Arc<MobileRuntimeInner>) {
    if inner.reconnect_stopped.load(Ordering::Acquire) {
        return;
    }
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let gen = {
        let state = inner.state.lock().unwrap();
        let Some(ref s) = state.session else {
            return;
        };
        if s.is_expired() || !(s.has_valid_key_set() || s.can_refresh_key_set()) {
            return;
        }
        inner.session_gen.load(Ordering::Acquire)
    };
    if inner.reconnect_supervisor.lock().unwrap().is_tripped() {
        return;
    }

    let weak: Weak<MobileRuntimeInner> = Arc::downgrade(inner);
    let handle = tokio::spawn(async move {
        let Some(rt) = weak.upgrade() else {
            return;
        };
        if rt.reconnect_stopped.load(Ordering::Acquire)
            || rt.session_gen.load(Ordering::Acquire) != gen
        {
            return;
        }
        if let Err(err) = ensure_connected_inner(&rt).await {
            if rt.session_gen.load(Ordering::Acquire) != gen
                || rt.reconnect_stopped.load(Ordering::Acquire)
            {
                return;
            }
            let keep_going = rt.reconnect_supervisor.lock().unwrap().on_error(&err);
            if keep_going {
                schedule_reconnect_if_allowed(&rt, gen);
            }
        }
    });

    if let Some(prev) = inner.reconnect_task.lock().unwrap().replace(handle) {
        prev.abort();
    }
}

fn schedule_reconnect_if_allowed(inner: &Arc<MobileRuntimeInner>, expected_gen: u64) {
    if inner.reconnect_stopped.load(Ordering::Acquire)
        || inner.session_gen.load(Ordering::Acquire) != expected_gen
    {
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
                if rt.reconnect_stopped.load(Ordering::Acquire)
                    || rt.session_gen.load(Ordering::Acquire) != expected_gen
                {
                    return;
                }
                let mut sup = rt.reconnect_supervisor.lock().unwrap();
                sup.next_delay()
            };
            let Some(delay) = delay else { return };
            tokio::time::sleep(delay).await;
            let Some(rt) = weak.upgrade() else { return };
            if rt.reconnect_stopped.load(Ordering::Acquire)
                || rt.session_gen.load(Ordering::Acquire) != expected_gen
            {
                return;
            }
            match ensure_connected_inner(&rt).await {
                Ok(()) => return,
                Err(err) => {
                    if rt.session_gen.load(Ordering::Acquire) != expected_gen
                        || rt.reconnect_stopped.load(Ordering::Acquire)
                    {
                        return;
                    }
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use axum::{Json, Router, routing::post};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
        sync::Notify,
    };

    use super::*;
    use crate::{
        mobile::{
            crypto::{
                SocketCrypto, encrypt_zcid_params, pack_chat_element_frame,
                unpack_chat_element_frame,
            },
            session::SocketServerEntry,
            x25519::x25519_public_key,
        },
        test_support::Fixture,
    };

    fn test_session(uid: i64, zcid: &str) -> MobileSession {
        MobileSession {
            uid,
            session_key: format!("p-5E.{uid}.a1.SECRET"),
            crypt_key: vec![0x11_u8; 16],
            zcid: zcid.to_owned(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: format!("User {uid}"),
            avatar_url: String::new(),
            femc_host: DEFAULT_FEMC_HOST.into(),
            mfetch_host: DEFAULT_MFETCH_HOST.into(),
            group_api_host: DEFAULT_GROUP_API_HOST.into(),
            tapi_host: DEFAULT_TAPI_HOST.into(),
            friend_host: DEFAULT_FRIEND_HOST.into(),
            failover_url: DEFAULT_FAILOVER_HOST.into(),
            failover_url_e2ee: DEFAULT_FAILOVER_URL_E2EE.into(),
            send_to_me_id: DEFAULT_SEND_TO_ME_ID,
            group_ids: vec![],
            session_box_tokens: BTreeMap::new(),
            service_hosts: BTreeMap::new(),
            socket_servers: vec![],
            key_set_id: None,
            key_set_value: None,
            aes_public_id: None,
            aes_private_id: None,
            access_token: None,
            login_phone: None,
            expired_code: None,
            expired_reason: None,
        }
    }

    fn find_crlf_crlf(buf: &[u8]) -> Option<usize> {
        buf.windows(4).position(|w| w == b"\r\n\r\n")
    }

    #[tokio::test]
    async fn refresh_of_a_finishing_after_logout_does_not_resurrect_session() {
        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let zcid = dev.zcid.clone();

        let mut sess_a = test_session(100_000_001, &zcid);
        sess_a.access_token = Some("tok_a".into());
        sess_a.login_phone = Some("+84912345678".into());

        let store = MobileSessionStore::new(&root.0);
        store
            .save(&MobileStateFile {
                device: Some(dev),
                session: Some(sess_a),
                updated_at_ms: 1_700_000_000_000,
            })
            .unwrap();

        let arrived = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let app = Router::new().route(
            "/api/helper/getKeySet",
            post({
                let arrived = Arc::clone(&arrived);
                let release = Arc::clone(&release);
                let zcid = zcid.clone();
                move || {
                    let arrived = Arc::clone(&arrived);
                    let release = Arc::clone(&release);
                    let zcid = zcid.clone();
                    async move {
                        arrived.notify_one();
                        release.notified().await;
                        let payload = json!({
                            "keySet": {
                                "keySetId": "ks_refreshed_123456",
                                "keySetValue": STANDARD.encode([0x77_u8; 32]),
                            }
                        });
                        Json(json!({
                            "error_code": 0,
                            "data": encrypt_zcid_params(&payload, &zcid).unwrap(),
                        }))
                    }
                }
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        );
        let base = format!("http://{addr}");
        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();
        let inner = Arc::clone(&rt.inner);
        let expected_gen = inner.session_gen.load(Ordering::Acquire);

        let refresh_task = tokio::spawn(async move {
            try_refresh_session_key_set_with_client(&inner, expected_gen, &client).await
        });

        arrived.notified().await;
        rt.logout().await.unwrap();
        release.notify_one();

        let res = refresh_task.await.unwrap();
        assert!(
            matches!(res, Err(MobileError::SafetyGate(_))),
            "expected SafetyGate after logout, got {res:?}"
        );
        assert!(rt.session_snapshot().is_none());
        assert!(rt.inner.store.load().unwrap().session.is_none());

        srv_task.abort();
    }

    #[tokio::test]
    async fn connect_of_a_finishing_after_logout_does_not_install_socket() {
        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let key_set_id = "ks_connect_test_1";
        let key_32 = [0x61_u8; 32];

        let arrived = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let arrived_srv = Arc::clone(&arrived);
        let release_srv = Arc::clone(&release);
        let srv_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];

            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_crlf_crlf(&buf) {
                    buf.drain(..pos + 4);
                    break;
                }
            }

            while buf.len() < 4 {
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            while buf.len() < auth_len {
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_wire: Vec<u8> = buf.drain(..auth_len).collect();
            let (ce_auth, _, _) = SocketCrypto::open_authen_frame(&auth_wire, srv_priv, |id| {
                if id == key_set_id { Some(key_32) } else { None }
            })
            .unwrap();
            let unpacked_auth = unpack_chat_element_frame(&ce_auth, SOCKET_KEY_DATA).unwrap();

            arrived_srv.notify_one();
            release_srv.notified().await;

            let srv_crypto = SocketCrypto::new(key_set_id, &STANDARD.encode(key_32)).unwrap();
            let auth_ack_ce = pack_chat_element_frame(
                b"",
                100_000_101,
                3,
                3,
                1,
                5,
                unpacked_auth.seq_id,
                0,
                0,
                0,
                0,
                0,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            let auth_ack_wire = srv_crypto.seal_data_frame(&auth_ack_ce).unwrap();
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nServer: Zalo\r\n\r\n").await;
            let _ = sock.write_all(&auth_ack_wire).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let mut sess_a = test_session(100_000_101, &dev.zcid);
        sess_a.key_set_id = Some(key_set_id.into());
        sess_a.key_set_value = Some(STANDARD.encode(key_32));
        sess_a.socket_servers = vec![SocketServerEntry {
            host_name: "127.0.0.1".into(),
            host_port: addr.port(),
            key: 5,
            pub_key: srv_pub_b64,
            tag_name: String::new(),
            aes_key: String::new(),
        }];

        let store = MobileSessionStore::new(&root.0);
        store
            .save(&MobileStateFile {
                device: Some(dev),
                session: Some(sess_a),
                updated_at_ms: 1_700_000_000_000,
            })
            .unwrap();

        let events = Arc::new(crate::events::EventHub::default());
        let rt = Arc::new(MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        ));

        let rt_connect = Arc::clone(&rt);
        let connect_task = tokio::spawn(async move { rt_connect.ensure_connected().await });

        arrived.notified().await;
        rt.logout().await.unwrap();
        release.notify_one();

        let res = connect_task.await.unwrap();
        assert!(
            matches!(res, Err(MobileError::SafetyGate(_))),
            "expected SafetyGate when connect finishes after logout, got {res:?}"
        );
        assert!(rt.inner.socket.lock().await.is_none());
        assert!(!rt.status().connected);
        assert!(rt.session_snapshot().is_none());

        srv_task.abort();
    }

    #[tokio::test]
    async fn logout_isolates_notification_queue_across_sessions_a_to_b() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        );

        let dev_a = MobileDeviceIdentity::generate_new().unwrap();
        let sess_a = test_session(100_000_001, &dev_a.zcid);
        rt.persist_login_step(
            dev_a,
            &LoginOutcome::Authenticated { session: sess_a },
            None,
        )
        .await
        .unwrap();
        let gen_a = rt.inner.session_gen.load(Ordering::Acquire);

        rt.push_notification(
            json!({"id": 1, "fid": 9001, "body": "secret_for_A"}),
            None,
        );
        assert_eq!(rt.notifications_snapshot().len(), 1);
        assert_eq!(rt.notifications_snapshot()[0]["fid"], 9001);

        rt.logout().await.unwrap();
        assert!(rt.notifications_snapshot().is_empty());

        let dev_b = MobileDeviceIdentity::generate_new().unwrap();
        let sess_b = test_session(200_000_002, &dev_b.zcid);
        rt.persist_login_step(
            dev_b,
            &LoginOutcome::Authenticated { session: sess_b },
            None,
        )
        .await
        .unwrap();

        let snap_after_b = rt.notifications_snapshot();
        assert!(
            snap_after_b.is_empty(),
            "session B must not inherit A notifications: {snap_after_b:?}"
        );

        push_notification_inner(
            &rt.inner,
            json!({"id": 2, "fid": 9001, "body": "stale_A_push"}),
            None,
            Some(gen_a),
        );
        assert!(rt.notifications_snapshot().is_empty());

        rt.push_notification(
            json!({"id": 3, "fid": 9002, "body": "for_B_only"}),
            None,
        );
        let snap_b = rt.notifications_snapshot();
        assert_eq!(snap_b.len(), 1);
        assert_eq!(snap_b[0]["fid"], 9002);
        assert_eq!(snap_b[0]["body"], "for_B_only");
    }

    #[tokio::test]
    async fn background_receiver_delivers_push_before_first_feed_load() {
        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let key_set_id = "ks_bg_push_test1";
        let key_32 = [0x61_u8; 32];

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_task = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0_u8; 4096];

                    loop {
                        let Ok(n) = sock.read(&mut tmp).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = find_crlf_crlf(&buf) {
                            buf.drain(..pos + 4);
                            break;
                        }
                    }

                    while buf.len() < 4 {
                        let Ok(n) = sock.read(&mut tmp).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let auth_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                    while buf.len() < auth_len {
                        let Ok(n) = sock.read(&mut tmp).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let auth_wire: Vec<u8> = buf.drain(..auth_len).collect();
                    let (ce_auth, _, _) =
                        SocketCrypto::open_authen_frame(&auth_wire, srv_priv, |id| {
                            if id == key_set_id { Some(key_32) } else { None }
                        })
                        .unwrap();
                    let unpacked_auth =
                        unpack_chat_element_frame(&ce_auth, SOCKET_KEY_DATA).unwrap();

                    let srv_crypto =
                        SocketCrypto::new(key_set_id, &STANDARD.encode(key_32)).unwrap();
                    let auth_ack_ce = pack_chat_element_frame(
                        b"",
                        100_000_101,
                        3,
                        3,
                        1,
                        5,
                        unpacked_auth.seq_id,
                        0,
                        0,
                        0,
                        0,
                        0,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    );
                    let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nServer: Zalo\r\n\r\n").await;
                    let _ = sock
                        .write_all(&srv_crypto.seal_data_frame(&auth_ack_ce).unwrap())
                        .await;

                    // Send cmd=600 timeline push immediately without any cmd=189/1230 feed request
                    let push_body = br#"[{"item":{"tvb":"0 second ago","opType":1,"actId":105,"fei":"20964017079","body":"Alice reacted","uidFrom":555,"feedReactionId":2,"ts":1793897111619},"id":"9007199254740993","type":1}]"#;
                    let push_ce = pack_chat_element_frame(
                        push_body,
                        100_000_101,
                        3,
                        3,
                        600,
                        0,
                        77,
                        0,
                        0,
                        0,
                        0,
                        0,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    );
                    let _ = sock
                        .write_all(&srv_crypto.seal_data_frame(&push_ce).unwrap())
                        .await;

                    tokio::time::sleep(Duration::from_millis(500)).await;
                });
            }
        });

        // Case 1: Simulated restart via MobileRuntime::new + start_background
        let root1 = Fixture::new();
        let dev1 = MobileDeviceIdentity::generate_new().unwrap();
        let mut sess1 = test_session(100_000_101, &dev1.zcid);
        sess1.key_set_id = Some(key_set_id.into());
        sess1.key_set_value = Some(STANDARD.encode(key_32));
        sess1.socket_servers = vec![SocketServerEntry {
            host_name: "127.0.0.1".into(),
            host_port: addr.port(),
            key: 5,
            pub_key: srv_pub_b64.clone(),
            tag_name: String::new(),
            aes_key: String::new(),
        }];

        MobileSessionStore::new(&root1.0)
            .save(&MobileStateFile {
                device: Some(dev1),
                session: Some(sess1.clone()),
                updated_at_ms: 1_700_000_000_000,
            })
            .unwrap();

        let events1 = Arc::new(crate::events::EventHub::default());
        let sub1 = events1.subscribe(Some("100000101".into())).unwrap();
        let rt1 = MobileRuntime::new(
            root1.0.clone(),
            root1.0.join("proxy.json"),
            events1,
            Some("100000101".into()),
        );
        rt1.start_background();

        let ev1 = tokio::time::timeout(Duration::from_secs(3), sub1.next())
            .await
            .unwrap();
        assert_eq!(ev1["type"], "mobile_notification");
        assert_eq!(ev1["account"], "100000101");
        assert_eq!(ev1["data"]["feed_id"], 20_964_017_079_i64);
        assert_eq!(rt1.notifications_snapshot().len(), 1);
        assert_eq!(rt1.notifications_snapshot()[0]["feed_id"], 20_964_017_079_i64);
        rt1.logout().await.unwrap();

        // Case 2: Login completion via persist_login_step(Authenticated) starts background receiver
        let root2 = Fixture::new();
        let dev2 = MobileDeviceIdentity::generate_new().unwrap();
        let mut sess2 = sess1;
        sess2.zcid = dev2.zcid.clone();

        let events2 = Arc::new(crate::events::EventHub::default());
        let sub2 = events2.subscribe(None).unwrap();
        let rt2 = MobileRuntime::new(
            root2.0.clone(),
            root2.0.join("proxy.json"),
            events2,
            None,
        );
        rt2.persist_login_step(
            dev2,
            &LoginOutcome::Authenticated { session: sess2 },
            None,
        )
        .await
        .unwrap();

        let ev2 = tokio::time::timeout(Duration::from_secs(3), sub2.next())
            .await
            .unwrap();
        assert_eq!(ev2["type"], "mobile_notification");
        assert_eq!(ev2["data"]["feed_id"], 20_964_017_079_i64);
        assert_eq!(rt2.notifications_snapshot().len(), 1);
        rt2.logout().await.unwrap();

        srv_task.abort();
    }
}
