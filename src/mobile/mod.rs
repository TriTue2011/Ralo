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
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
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
        VerifyAnswerResult, VerifyQrData, VerifyQrStatus, VerifyQuestionResult, build_http_client,
    },
    redact::{MobileTrace, TraceEntry, mask_id, sanitize_log_note},
    session::{MobileDeviceIdentity, MobileSession, MobileSessionStore, MobileStateFile},
    transport::{MobileSocket, MobileSocketConfig, ReconnectSupervisor},
};

const MAX_NOTIFICATIONS: usize = 256;

#[derive(Debug, Clone)]
pub struct SocketCommandResponse {
    pub session_gen: u64,
    pub zcid: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MobileStatus {
    pub logged_in: bool,
    pub connected: bool,
    pub uid: Option<i64>,
    pub uid_masked: Option<String>,
    pub account_uid: Option<String>,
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

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct VerifyQrStatusView {
    pub status: &'static str,
    pub ten_ban: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Clone)]
struct ActiveSocket {
    session_gen: u64,
    zcid: String,
    sock: Arc<MobileSocket>,
}

struct RuntimeCore {
    session_gen: u64,
    file: MobileStateFile,
    pending_challenge: Option<PendingLoginChallenge>,
    notifications: VecDeque<Value>,
    reconnect_stopped: bool,
    connected: bool,
    last_error: Option<String>,
    account_uid_hint: Option<String>,
}

impl RuntimeCore {
    fn routing_uid(&self) -> Option<String> {
        self.account_uid_hint
            .clone()
            .or_else(|| self.file.session.as_ref().map(|s| s.uid.to_string()))
    }
}

struct MobileRuntimeInner {
    store: MobileSessionStore,
    proxy_path: PathBuf,
    events: Arc<crate::events::EventHub>,
    store_lock: tokio::sync::Mutex<()>,
    core: Mutex<RuntimeCore>,
    trace: Arc<MobileTrace>,
    socket: tokio::sync::Mutex<Option<ActiveSocket>>,
    connect_lock: tokio::sync::Mutex<()>,
    push_task: Mutex<Option<JoinHandle<()>>>,
    reconnect_task: Mutex<Option<JoinHandle<()>>>,
    reconnect_supervisor: Mutex<ReconnectSupervisor>,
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
        let file = store.load().unwrap_or_default();
        let initial_gen = if file.session.is_some() { 1 } else { 0 };
        let normalized_hint = account_uid_hint
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        Self {
            inner: Arc::new(MobileRuntimeInner {
                store,
                proxy_path,
                events,
                store_lock: tokio::sync::Mutex::new(()),
                core: Mutex::new(RuntimeCore {
                    session_gen: initial_gen,
                    file,
                    pending_challenge: None,
                    notifications: VecDeque::with_capacity(MAX_NOTIFICATIONS),
                    reconnect_stopped: false,
                    connected: false,
                    last_error: None,
                    account_uid_hint: normalized_hint,
                }),
                trace: Arc::new(MobileTrace::new()),
                socket: tokio::sync::Mutex::new(None),
                connect_lock: tokio::sync::Mutex::new(()),
                push_task: Mutex::new(None),
                reconnect_task: Mutex::new(None),
                reconnect_supervisor: Mutex::new(ReconnectSupervisor::new()),
            }),
        }
    }

    pub fn set_account_uid_hint(&self, uid: Option<String>) {
        let cleaned = uid.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        self.inner.core.lock().unwrap().account_uid_hint = cleaned;
    }

    pub fn routing_uid(&self) -> Option<String> {
        self.inner.core.lock().unwrap().routing_uid()
    }

    pub fn session_with_gen(&self) -> Option<(u64, MobileSession)> {
        let core = self.inner.core.lock().unwrap();
        core.file
            .session
            .as_ref()
            .map(|s| (core.session_gen, s.clone()))
    }

    fn current_gen(&self) -> u64 {
        self.inner.core.lock().unwrap().session_gen
    }

    pub fn start_background(&self) {
        start_background_inner(&self.inner);
    }

    pub fn status(&self) -> MobileStatus {
        let core = self.inner.core.lock().unwrap();
        let account_uid = core.routing_uid();
        let pending_otp = core
            .pending_challenge
            .as_ref()
            .is_some_and(|c| !c.is_expired((crate::auth::now() * 1000.0) as i64));
        let reconnect_tripped = self
            .inner
            .reconnect_supervisor
            .lock()
            .unwrap()
            .is_tripped();
        let last_error = core.last_error.clone();
        let connected = core.connected;
        let device_ready = core.file.device.is_some();

        if let Some(ref s) = core.file.session {
            MobileStatus {
                logged_in: true,
                connected,
                uid: Some(s.uid),
                uid_masked: Some(mask_id(s.uid)),
                account_uid,
                display_name: s.display_name.clone(),
                avatar_url: s.avatar_url.clone(),
                expired_code: s.expired_code,
                expired_reason: s.expired_reason.clone(),
                has_key_set: s.has_valid_key_set(),
                device_ready,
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
                account_uid,
                display_name: String::new(),
                avatar_url: String::new(),
                expired_code: None,
                expired_reason: None,
                has_key_set: false,
                device_ready,
                pending_otp,
                reconnect_tripped,
                last_error,
            }
        }
    }

    pub fn session_snapshot(&self) -> Option<MobileSession> {
        self.inner.core.lock().unwrap().file.session.clone()
    }

    pub fn trace_snapshot(&self) -> Vec<TraceEntry> {
        self.inner.trace.snapshot()
    }

    pub fn notifications_snapshot(&self) -> Vec<Value> {
        let core = self.inner.core.lock().unwrap();
        if core.file.session.is_none() {
            return Vec::new();
        }
        core.notifications.iter().cloned().collect()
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
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.login_password_with_client(&client, phone, password, captcha_token)
            .await
    }

    pub(crate) async fn login_password_with_client(
        &self,
        client: &MobileLoginClient,
        phone: &str,
        password: &str,
        captcha_token: Option<&str>,
    ) -> Result<LoginOutcome, MobileError> {
        let (start_gen, mut device) = self.ensure_or_init_device()?;
        let (outcome, challenge) = client
            .login_password(&mut device, phone, password, captcha_token)
            .await?;

        self.persist_login_step(start_gen, device, &outcome, challenge, false)
            .await?;
        Ok(outcome)
    }

    /// Hoàn tất đăng nhập sau khi Zalo bắt xác minh thiết bị (mã 2048) và người dùng đã duyệt
    /// trên điện thoại. Poll phiên verify tới khi duyệt rồi làm bước mật khẩu. Cần phiên chờ
    /// (pending_challenge có secure_session) từ lần `login_password` trả về SecureVerification.
    pub async fn complete_secure_verification(
        &self,
        phone: &str,
        password: &str,
    ) -> Result<LoginOutcome, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.complete_secure_verification_with_client(&client, phone, password)
            .await
    }

    pub(crate) async fn complete_secure_verification_with_client(
        &self,
        client: &MobileLoginClient,
        phone: &str,
        password: &str,
    ) -> Result<LoginOutcome, MobileError> {
        let (start_gen, challenge, mut device) = {
            let mut core = self.inner.core.lock().unwrap();
            let ch = core.pending_challenge.clone().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên xác minh thiết bị đang chờ; hãy đăng nhập lại".into(),
                )
            })?;
            let dev = Self::ensure_or_init_device_from_core(&mut core)?;
            (core.session_gen, ch, dev)
        };
        let outcome = client
            .complete_secure_login(&mut device, phone, password, &challenge)
            .await?;
        let next_challenge = if matches!(outcome, LoginOutcome::Authenticated { .. }) {
            None
        } else {
            Some(challenge)
        };
        self.persist_login_step(start_gen, device, &outcome, next_challenge, false)
            .await?;
        Ok(outcome)
    }

    pub async fn start_secure_qr(&self, force_new: bool) -> Result<VerifyQrData, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.start_secure_qr_with_client(&client, force_new).await
    }

    pub(crate) async fn start_secure_qr_with_client(
        &self,
        client: &MobileLoginClient,
        force_new: bool,
    ) -> Result<VerifyQrData, MobileError> {
        let (start_gen, session, existing_token) = {
            let core = self.inner.core.lock().unwrap();
            let ch = core.pending_challenge.as_ref().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên xác minh thiết bị đang chờ; hãy đăng nhập lại".into(),
                )
            })?;
            let sec = ch
                .secure_session
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    MobileError::InvalidArgument(
                        "Phiên đăng nhập hiện tại không có secure_session để tạo QR xác minh"
                            .into(),
                    )
                })?;
            (core.session_gen, sec, ch.verify_qr_token.clone())
        };

        let qr = client
            .start_verify_qr(&session, force_new, existing_token.as_deref())
            .await?;

        {
            let mut core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen {
                return Err(MobileError::SafetyGate(
                    "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc tạo QR xác minh".into(),
                ));
            }
            let Some(ch) = core.pending_challenge.as_mut() else {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh thiết bị đã bị huỷ trong lúc tạo QR".into(),
                ));
            };
            if ch.secure_session.as_deref().map(str::trim) != Some(session.as_str()) {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh thiết bị đã thay đổi trong lúc tạo QR".into(),
                ));
            }
            ch.verify_qr_token = Some(qr.token.clone());
            if force_new {
                ch.verified_token = None;
            }
        }
        Ok(qr)
    }

    pub async fn check_secure_qr_status(&self) -> Result<VerifyQrStatusView, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.check_secure_qr_status_with_client(&client).await
    }

    pub(crate) async fn check_secure_qr_status_with_client(
        &self,
        client: &MobileLoginClient,
    ) -> Result<VerifyQrStatusView, MobileError> {
        let (start_gen, session, qr_token) = {
            let core = self.inner.core.lock().unwrap();
            let ch = core.pending_challenge.as_ref().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên xác minh thiết bị đang chờ; hãy đăng nhập lại".into(),
                )
            })?;
            let sec = ch
                .secure_session
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    MobileError::InvalidArgument("Phiên hiện tại không có secure_session".into())
                })?;
            let tok = ch
                .verify_qr_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    MobileError::InvalidArgument(
                        "Chưa khởi tạo mã QR xác minh; hãy lấy mã QR trước".into(),
                    )
                })?;
            (core.session_gen, sec, tok)
        };

        let status = client.check_verify_qr_status(&session, &qr_token).await?;

        let view = {
            let mut core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen {
                return Err(MobileError::SafetyGate(
                    "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc kiểm tra QR".into(),
                ));
            }
            let Some(ch) = core.pending_challenge.as_mut() else {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh thiết bị đã bị huỷ".into(),
                ));
            };
            if ch.secure_session.as_deref().map(str::trim) != Some(session.as_str())
                || ch.verify_qr_token.as_deref().map(str::trim) != Some(qr_token.as_str())
            {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh hoặc mã QR đã thay đổi trong lúc kiểm tra trạng thái".into(),
                ));
            }
            match status {
                VerifyQrStatus::Waiting => VerifyQrStatusView {
                    status: "waiting",
                    ten_ban: None,
                    error_message: None,
                },
                VerifyQrStatus::Scanned {
                    verify_token,
                    ten_ban,
                } => {
                    ch.verified_token = Some(verify_token);
                    VerifyQrStatusView {
                        status: "scanned",
                        ten_ban,
                        error_message: None,
                    }
                }
                VerifyQrStatus::Rejected {
                    ten_ban,
                    error_message,
                } => VerifyQrStatusView {
                    status: "rejected",
                    ten_ban,
                    error_message,
                },
                VerifyQrStatus::Expired { error_message } => {
                    ch.verify_qr_token = None;
                    VerifyQrStatusView {
                        status: "expired",
                        ten_ban: None,
                        error_message,
                    }
                }
            }
        };
        Ok(view)
    }

    pub async fn fetch_secure_question(&self) -> Result<VerifyQuestionResult, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.fetch_secure_question_with_client(&client).await
    }

    pub(crate) async fn fetch_secure_question_with_client(
        &self,
        client: &MobileLoginClient,
    ) -> Result<VerifyQuestionResult, MobileError> {
        let (start_gen, session) = {
            let core = self.inner.core.lock().unwrap();
            let ch = core.pending_challenge.as_ref().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên xác minh thiết bị đang chờ; hãy đăng nhập lại".into(),
                )
            })?;
            let sec = ch
                .secure_session
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    MobileError::InvalidArgument("Phiên hiện tại không có secure_session".into())
                })?;
            (core.session_gen, sec)
        };

        let res = client.fetch_verify_question(&session).await?;

        {
            let mut core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen {
                return Err(MobileError::SafetyGate(
                    "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc lấy câu hỏi".into(),
                ));
            }
            let Some(ch) = core.pending_challenge.as_mut() else {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh thiết bị đã bị huỷ".into(),
                ));
            };
            if ch.secure_session.as_deref().map(str::trim) != Some(session.as_str()) {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh thiết bị đã thay đổi trong lúc lấy câu hỏi".into(),
                ));
            }
            match &res {
                VerifyQuestionResult::AlreadyVerified { access_token } => {
                    ch.verified_token = Some(access_token.clone());
                }
                VerifyQuestionResult::Question {
                    question_type,
                    choices,
                } => {
                    ch.seq_question_type = Some(question_type.clone());
                    ch.seq_choices = choices.iter().map(|c| c.value.clone()).collect();
                }
                VerifyQuestionResult::Exhausted { .. } | VerifyQuestionResult::Error { .. } => {}
            }
        }
        Ok(res)
    }

    pub async fn submit_secure_answer(
        &self,
        answers: &[String],
    ) -> Result<VerifyAnswerResult, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.submit_secure_answer_with_client(&client, answers)
            .await
    }

    pub(crate) async fn submit_secure_answer_with_client(
        &self,
        client: &MobileLoginClient,
        answers: &[String],
    ) -> Result<VerifyAnswerResult, MobileError> {
        if answers.len() != 3 {
            return Err(MobileError::InvalidArgument(
                "Cần chọn đúng 3 người bạn để xác minh".into(),
            ));
        }
        let cleaned: Vec<String> = answers.iter().map(|s| s.trim().to_owned()).collect();
        if cleaned.iter().any(String::is_empty) {
            return Err(MobileError::InvalidArgument(
                "Danh sách câu trả lời không được chứa giá trị rỗng".into(),
            ));
        }
        let unique: HashSet<&str> = cleaned.iter().map(String::as_str).collect();
        if unique.len() != 3 {
            return Err(MobileError::InvalidArgument(
                "Cần chọn 3 người bạn khác nhau".into(),
            ));
        }

        let (start_gen, session, question_type) = {
            let core = self.inner.core.lock().unwrap();
            let ch = core.pending_challenge.as_ref().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên xác minh thiết bị đang chờ; hãy đăng nhập lại".into(),
                )
            })?;
            let sec = ch
                .secure_session
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    MobileError::InvalidArgument("Phiên hiện tại không có secure_session".into())
                })?;
            if ch.seq_choices.is_empty() {
                return Err(MobileError::InvalidArgument(
                    "Chưa lấy câu hỏi bảo mật; hãy tải danh sách bạn bè trước".into(),
                ));
            }
            if !cleaned
                .iter()
                .all(|a| ch.seq_choices.iter().any(|c| c == a))
            {
                return Err(MobileError::InvalidArgument(
                    "Lựa chọn không nằm trong danh sách bạn bè của câu hỏi hiện tại".into(),
                ));
            }
            let qtype = ch
                .seq_question_type
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("friend")
                .to_owned();
            (core.session_gen, sec, qtype)
        };

        let res = client
            .submit_verify_answer(&session, &question_type, &cleaned)
            .await?;

        {
            let mut core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen {
                return Err(MobileError::SafetyGate(
                    "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc gửi câu trả lời".into(),
                ));
            }
            let Some(ch) = core.pending_challenge.as_mut() else {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh thiết bị đã bị huỷ".into(),
                ));
            };
            if ch.secure_session.as_deref().map(str::trim) != Some(session.as_str()) {
                return Err(MobileError::SafetyGate(
                    "Phiên xác minh thiết bị đã thay đổi trong lúc gửi câu trả lời".into(),
                ));
            }
            if let VerifyAnswerResult::Verified { ref access_token } = res {
                ch.verified_token = Some(access_token.clone());
            }
        }
        Ok(res)
    }

    pub async fn request_otp(&self, method: &str) -> Result<OtpChallengeInfo, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.request_otp_with_client(&client, method).await
    }

    pub(crate) async fn request_otp_with_client(
        &self,
        client: &MobileLoginClient,
        method: &str,
    ) -> Result<OtpChallengeInfo, MobileError> {
        let (start_gen, mut challenge, mut device) = {
            let mut core = self.inner.core.lock().unwrap();
            let ch = core.pending_challenge.clone().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên đăng nhập chờ OTP; hãy đăng nhập mật khẩu trước".into(),
                )
            })?;
            let dev = Self::ensure_or_init_device_from_core(&mut core)?;
            (core.session_gen, ch, dev)
        };
        let info = client.request_otp(&mut device, &mut challenge, method).await?;

        let _store_guard = self.inner.store_lock.lock().await;
        let snapshot = {
            let core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen || core.pending_challenge.is_none() {
                return Err(MobileError::SafetyGate(
                    "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc yêu cầu OTP".into(),
                ));
            }
            let mut snap = core.file.clone();
            snap.device = Some(device.clone());
            snap.updated_at_ms = now_ms();
            snap
        };
        self.inner.store.save_async(&snapshot).await?;
        {
            let mut core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen || core.pending_challenge.is_none() {
                return Err(MobileError::SafetyGate(
                    "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc yêu cầu OTP".into(),
                ));
            }
            core.file.device = Some(device);
            core.file.updated_at_ms = snapshot.updated_at_ms;
            core.pending_challenge = Some(challenge);
        }
        Ok(info)
    }

    pub async fn verify_otp(&self, code: &str) -> Result<LoginOutcome, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.verify_otp_with_client(&client, code).await
    }

    pub(crate) async fn verify_otp_with_client(
        &self,
        client: &MobileLoginClient,
        code: &str,
    ) -> Result<LoginOutcome, MobileError> {
        let (start_gen, mut challenge, mut device) = {
            let mut core = self.inner.core.lock().unwrap();
            let ch = core.pending_challenge.clone().ok_or_else(|| {
                MobileError::InvalidArgument(
                    "Không có phiên đăng nhập chờ OTP; hãy đăng nhập mật khẩu trước".into(),
                )
            })?;
            let dev = Self::ensure_or_init_device_from_core(&mut core)?;
            (core.session_gen, ch, dev)
        };
        let outcome = client.verify_otp(&mut device, &mut challenge, code).await?;

        let next_challenge = match &outcome {
            LoginOutcome::Authenticated { .. } | LoginOutcome::SecureVerification { .. } => None,
            LoginOutcome::OtpRequired { .. } | LoginOutcome::Rejected { .. } => Some(challenge),
        };
        self.persist_login_step(start_gen, device, &outcome, next_challenge, true)
            .await?;
        Ok(outcome)
    }

    pub async fn logout(&self) -> Result<(), MobileError> {
        let _store_guard = self.inner.store_lock.lock().await;
        let (logout_gen, old_sock) = {
            let mut sock_guard = self.inner.socket.lock().await;
            let mut core = self.inner.core.lock().unwrap();
            let logout_gen = core.session_gen.wrapping_add(1);
            core.session_gen = logout_gen;
            core.reconnect_stopped = true;
            core.connected = false;
            core.notifications.clear();
            core.pending_challenge = None;
            core.last_error = None;
            core.file.session = None;
            core.file.updated_at_ms = now_ms();
            self.inner.reconnect_supervisor.lock().unwrap().trip("logged_out");
            if let Some(h) = self.inner.reconnect_task.lock().unwrap().take() {
                h.abort();
            }
            if let Some(h) = self.inner.push_task.lock().unwrap().take() {
                h.abort();
            }
            let old_sock = sock_guard.take().map(|a| a.sock);
            (logout_gen, old_sock)
        };
        if let Some(sock) = old_sock {
            sock.close();
        }
        let cleared = self.inner.store.clear_session_keep_device_async().await?;
        {
            let mut core = self.inner.core.lock().unwrap();
            if core.session_gen == logout_gen {
                core.file = cleared;
            }
        }
        Ok(())
    }

    pub async fn ensure_connected(&self) -> Result<(), MobileError> {
        ensure_connected_inner(&self.inner).await
    }

    pub async fn send_socket_command_with_meta(
        &self,
        cmd: i16,
        sub_cmd: i8,
        params: Vec<u8>,
    ) -> Result<SocketCommandResponse, MobileError> {
        self.ensure_connected().await?;
        let ActiveSocket {
            session_gen: sock_gen,
            zcid: sock_zcid,
            sock,
        } = self
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::Transport("Socket chưa sẵn sàng".into()))?;

        match sock.send_command(cmd, sub_cmd, &params, Duration::from_secs(15)).await {
            Ok(value) => Ok(SocketCommandResponse {
                session_gen: sock_gen,
                zcid: sock_zcid,
                value,
            }),
            Err(MobileError::SessionExpired { code, message }) => {
                mark_session_expired_inner(&self.inner, code, &message, Some(sock_gen)).await;
                Err(MobileError::SessionExpired { code, message })
            }
            Err(MobileError::Server { code, message }) if code == ERR_INVALID_SESSION_KEY => {
                // Invalidate current socket, try one keySet refresh + reconnect + retry
                sock.close();
                {
                    let mut sock_guard = self.inner.socket.lock().await;
                    let mut core = self.inner.core.lock().unwrap();
                    if sock_guard
                        .as_ref()
                        .is_some_and(|a| a.session_gen == sock_gen && Arc::ptr_eq(&a.sock, &sock))
                    {
                        *sock_guard = None;
                        if core.session_gen == sock_gen {
                            core.connected = false;
                        }
                    }
                }
                if try_refresh_session_key_set(&self.inner, sock_gen).await.is_ok() {
                    self.ensure_connected().await?;
                    let retry_active = {
                        let guard = self.inner.socket.lock().await;
                        guard
                            .as_ref()
                            .filter(|a| a.session_gen == sock_gen)
                            .cloned()
                    };
                    if let Some(ActiveSocket {
                        session_gen: retry_gen,
                        zcid: retry_zcid,
                        sock: retry_sock,
                    }) = retry_active
                    {
                        match retry_sock
                            .send_command(cmd, sub_cmd, &params, Duration::from_secs(15))
                            .await
                        {
                            Ok(value) => {
                                return Ok(SocketCommandResponse {
                                    session_gen: retry_gen,
                                    zcid: retry_zcid,
                                    value,
                                });
                            }
                            Err(MobileError::SessionExpired { code: c, message: m }) => {
                                mark_session_expired_inner(&self.inner, c, &m, Some(retry_gen))
                                    .await;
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

    pub async fn send_socket_command(
        &self,
        cmd: i16,
        sub_cmd: i8,
        params: Vec<u8>,
    ) -> Result<Value, MobileError> {
        self.send_socket_command_with_meta(cmd, sub_cmd, params)
            .await
            .map(|r| r.value)
    }

    pub fn http_client(&self) -> Result<reqwest::Client, MobileError> {
        build_http_client(Some(&self.inner.proxy_path))
    }

    pub async fn mark_session_expired(&self, code: i32, reason: &str) {
        mark_session_expired_inner(&self.inner, code, reason, None).await;
    }

    pub async fn mark_session_expired_for_gen(&self, expected_gen: u64, code: i32, reason: &str) {
        mark_session_expired_inner(&self.inner, code, reason, Some(expected_gen)).await;
    }

    fn ensure_or_init_device(&self) -> Result<(u64, MobileDeviceIdentity), MobileError> {
        let mut core = self.inner.core.lock().unwrap();
        let dev = Self::ensure_or_init_device_from_core(&mut core)?;
        Ok((core.session_gen, dev))
    }

    fn ensure_or_init_device_from_core(
        core: &mut RuntimeCore,
    ) -> Result<MobileDeviceIdentity, MobileError> {
        if let Some(ref dev) = core.file.device {
            return Ok(dev.clone());
        }
        let fresh = MobileDeviceIdentity::generate_new()?;
        core.file.device = Some(fresh.clone());
        core.file.updated_at_ms = now_ms();
        Ok(fresh)
    }

    async fn persist_login_step(
        &self,
        expected_gen: u64,
        device: MobileDeviceIdentity,
        outcome: &LoginOutcome,
        next_challenge: Option<PendingLoginChallenge>,
        require_pending_challenge: bool,
    ) -> Result<(), MobileError> {
        let installed_gen = {
            let _store_guard = self.inner.store_lock.lock().await;
            let (old_sock, snapshot, installed_gen) = match outcome {
                LoginOutcome::Authenticated { session } => {
                    let mut sock_guard = self.inner.socket.lock().await;
                    let mut core = self.inner.core.lock().unwrap();
                    if core.session_gen != expected_gen
                        || (require_pending_challenge && core.pending_challenge.is_none())
                    {
                        return Err(MobileError::SafetyGate(
                            "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc đăng nhập".into(),
                        ));
                    }
                    core.session_gen = core.session_gen.wrapping_add(1);
                    core.file.device = Some(device);
                    core.file.session = Some(session.clone());
                    core.file.updated_at_ms = now_ms();
                    core.reconnect_stopped = false;
                    core.connected = false;
                    core.last_error = None;
                    core.pending_challenge = None;
                    core.notifications.clear();
                    self.inner.reconnect_supervisor.lock().unwrap().reset();
                    if let Some(h) = self.inner.reconnect_task.lock().unwrap().take() {
                        h.abort();
                    }
                    if let Some(h) = self.inner.push_task.lock().unwrap().take() {
                        h.abort();
                    }
                    let old_sock = sock_guard.take().map(|a| a.sock);
                    let snapshot = core.file.clone();
                    let new_gen = core.session_gen;
                    (old_sock, snapshot, Some(new_gen))
                }
                _ => {
                    let mut core = self.inner.core.lock().unwrap();
                    if core.session_gen != expected_gen
                        || (require_pending_challenge && core.pending_challenge.is_none())
                    {
                        return Err(MobileError::SafetyGate(
                            "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc đăng nhập".into(),
                        ));
                    }
                    core.pending_challenge = next_challenge;
                    core.file.device = Some(device);
                    core.file.updated_at_ms = now_ms();
                    let snapshot = core.file.clone();
                    (None, snapshot, None)
                }
            };
            if let Some(sock) = old_sock {
                sock.close();
            }
            self.inner.store.save_async(&snapshot).await?;
            installed_gen
        };
        if let Some(new_gen) = installed_gen {
            start_background_for_gen(&self.inner, new_gen);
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
    let mut core = inner.core.lock().unwrap();
    if expected_gen.is_some_and(|g| g != core.session_gen) {
        return;
    }
    if core.notifications.len() >= MAX_NOTIFICATIONS {
        core.notifications.pop_front();
    }
    core.notifications.push_back(notif.clone());

    let resolved_uid = account_uid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| core.routing_uid())
        .unwrap_or_else(|| "mobile".to_owned());

    inner.events.publish_for(
        &resolved_uid,
        json!({
            "type": "mobile_notification",
            "data": notif,
        }),
    );
}

async fn mark_session_expired_inner(
    inner: &MobileRuntimeInner,
    code: i32,
    reason: &str,
    expected_gen: Option<u64>,
) {
    let _store_guard = inner.store_lock.lock().await;
    let (old_sock, reconnect_task, push_task, snapshot) = {
        let mut sock_guard = inner.socket.lock().await;
        let mut core = inner.core.lock().unwrap();
        if expected_gen.is_some_and(|g| g != core.session_gen) {
            return;
        }
        let Some(ref mut s) = core.file.session else {
            return;
        };
        let mut secrets: Vec<String> = Vec::new();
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
        core.reconnect_stopped = true;
        core.connected = false;
        core.last_error = Some(clean_reason);
        core.file.updated_at_ms = now_ms();
        inner
            .reconnect_supervisor
            .lock()
            .unwrap()
            .trip("session_expired");
        let reconnect_task = inner.reconnect_task.lock().unwrap().take();
        let push_task = inner.push_task.lock().unwrap().take();
        let cur_gen = core.session_gen;
        let old_sock = if sock_guard.as_ref().is_some_and(|a| a.session_gen == cur_gen) {
            sock_guard.take().map(|a| a.sock)
        } else {
            None
        };
        (old_sock, reconnect_task, push_task, core.file.clone())
    };
    if let Some(sock) = old_sock {
        sock.close();
    }
    let _ = inner.store.save_async(&snapshot).await;
    if let Some(h) = reconnect_task {
        h.abort();
    }
    if let Some(h) = push_task {
        h.abort();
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
    let mut session = {
        let core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã đăng xuất hoặc thay đổi trước khi làm mới".into(),
            ));
        }
        core.file
            .session
            .clone()
            .ok_or_else(|| MobileError::SafetyGate("Chưa có phiên mobile".into()))?
    };

    client.refresh_key_set(&mut session).await?;

    let _store_guard = inner.store_lock.lock().await;
    let snapshot = {
        let core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc làm mới".into(),
            ));
        }
        if !core.file.session.as_ref().is_some_and(|s| s.uid == session.uid) {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã thay đổi người dùng trong lúc làm mới".into(),
            ));
        }
        let mut snap = core.file.clone();
        snap.session = Some(session.clone());
        snap.updated_at_ms = now_ms();
        snap
    };
    inner.store.save_async(&snapshot).await?;
    {
        let mut core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc làm mới".into(),
            ));
        }
        if !core.file.session.as_ref().is_some_and(|s| s.uid == session.uid) {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã thay đổi người dùng trong lúc làm mới".into(),
            ));
        }
        core.file.session = Some(session.clone());
        core.file.updated_at_ms = snapshot.updated_at_ms;
    }
    Ok(session)
}

async fn ensure_connected_inner(inner: &Arc<MobileRuntimeInner>) -> Result<(), MobileError> {
    {
        let sock_guard = inner.socket.lock().await;
        let mut core = inner.core.lock().unwrap();
        if core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Kết nối mobile đã dừng (đăng xuất hoặc phiên hết hạn)".into(),
            ));
        }
        if let Some(active) = sock_guard.as_ref() {
            if active.session_gen == core.session_gen && !active.sock.is_closed() {
                core.connected = true;
                return Ok(());
            }
        }
    }

    let _connect_guard = inner.connect_lock.lock().await;
    {
        let sock_guard = inner.socket.lock().await;
        let mut core = inner.core.lock().unwrap();
        if core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Kết nối mobile đã dừng (đăng xuất hoặc phiên hết hạn)".into(),
            ));
        }
        if let Some(active) = sock_guard.as_ref() {
            if active.session_gen == core.session_gen && !active.sock.is_closed() {
                core.connected = true;
                return Ok(());
            }
        }
    }

    let (session_gen, mut session) = {
        let core = inner.core.lock().unwrap();
        if core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Kết nối mobile đã dừng (đăng xuất hoặc phiên hết hạn)".into(),
            ));
        }
        let sess = core
            .file
            .session
            .clone()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên iOS Native".into()))?;
        (core.session_gen, sess)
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
            session = try_refresh_session_key_set(inner, session_gen).await?;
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
            session = try_refresh_session_key_set(inner, session_gen).await?;
            let retry_cfg = socket_config_from_session(&session)?;
            match MobileSocket::connect(retry_cfg, Some(Arc::clone(&inner.trace))).await {
                Ok(pair) => pair,
                Err(MobileError::SessionExpired { code, message }) => {
                    mark_session_expired_inner(inner, code, &message, Some(session_gen)).await;
                    return Err(MobileError::SessionExpired { code, message });
                }
                Err(err) => {
                    let mut core = inner.core.lock().unwrap();
                    if core.session_gen == session_gen {
                        let note = sanitize_log_note(&err.to_string(), &[&session.session_key]);
                        core.last_error = Some(note);
                    }
                    return Err(err);
                }
            }
        }
        Err(MobileError::SessionExpired { code, message }) => {
            mark_session_expired_inner(inner, code, &message, Some(session_gen)).await;
            return Err(MobileError::SessionExpired { code, message });
        }
        Err(err) => {
            let mut core = inner.core.lock().unwrap();
            if core.session_gen == session_gen {
                let note = sanitize_log_note(&err.to_string(), &[&session.session_key]);
                core.last_error = Some(note);
            }
            return Err(err);
        }
    };

    let sock = Arc::new(sock);
    {
        let mut sock_guard = inner.socket.lock().await;
        let mut core = inner.core.lock().unwrap();
        if core.session_gen != session_gen || core.reconnect_stopped {
            drop(core);
            drop(sock_guard);
            sock.close();
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã thay đổi trong lúc kết nối".into(),
            ));
        }
        *sock_guard = Some(ActiveSocket {
            session_gen,
            zcid: session.zcid.clone(),
            sock: Arc::clone(&sock),
        });
        core.connected = true;
        core.last_error = None;
        inner.reconnect_supervisor.lock().unwrap().on_connected();
        spawn_push_listener(inner, sock, push_rx, session_gen);
    }

    Ok(())
}

fn spawn_push_listener(
    inner: &Arc<MobileRuntimeInner>,
    sock: Arc<MobileSocket>,
    mut push_rx: tokio::sync::mpsc::Receiver<crate::mobile::transport::TimelinePushRaw>,
    expected_gen: u64,
) {
    let weak = Arc::downgrade(inner);
    let handle = tokio::spawn(async move {
        while let Some(push) = push_rx.recv().await {
            let Some(rt) = weak.upgrade() else {
                break;
            };
            if rt.core.lock().unwrap().session_gen != expected_gen {
                sock.close();
                break;
            }
            let (notifs, ack_ids) = crate::mobile::timeline::parse_push_notifications(&push.body);
            for notif in notifs {
                if let Ok(val) = serde_json::to_value(&notif) {
                    push_notification_inner(&rt, val, None, Some(expected_gen));
                }
            }
            if !ack_ids.is_empty() && rt.core.lock().unwrap().session_gen == expected_gen {
                let ack_params = crate::mobile::timeline::build_notification_ack_params(&ack_ids);
                let _ = sock.send_fire_and_forget(601, 0, 0, &ack_params).await;
            }
        }

        if let Some(rt) = weak.upgrade() {
            let mut sock_guard = rt.socket.lock().await;
            let mut core = rt.core.lock().unwrap();
            if core.session_gen == expected_gen {
                let should_disconnect = match sock_guard.as_ref() {
                    Some(a) if a.session_gen == expected_gen && Arc::ptr_eq(&a.sock, &sock) => {
                        *sock_guard = None;
                        true
                    }
                    None => true,
                    Some(_) => false,
                };
                if should_disconnect {
                    core.connected = false;
                    schedule_reconnect_if_allowed_locked(&rt, &core, expected_gen);
                }
            }
        }
    });

    if let Some(prev) = inner.push_task.lock().unwrap().replace(handle) {
        prev.abort();
    }
}

fn start_background_inner(inner: &Arc<MobileRuntimeInner>) {
    let expected_gen = {
        let core = inner.core.lock().unwrap();
        if core.reconnect_stopped {
            return;
        }
        let Some(ref s) = core.file.session else {
            return;
        };
        if s.is_expired() || !(s.has_valid_key_set() || s.can_refresh_key_set()) {
            return;
        }
        core.session_gen
    };
    start_background_for_gen(inner, expected_gen);
}

fn start_background_for_gen(inner: &Arc<MobileRuntimeInner>, expected_gen: u64) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let core = inner.core.lock().unwrap();
    if core.reconnect_stopped || core.session_gen != expected_gen {
        return;
    }
    let Some(ref s) = core.file.session else {
        return;
    };
    if s.is_expired() || !(s.has_valid_key_set() || s.can_refresh_key_set()) {
        return;
    }
    if inner.reconnect_supervisor.lock().unwrap().is_tripped() {
        return;
    }

    let weak: Weak<MobileRuntimeInner> = Arc::downgrade(inner);
    let handle = tokio::spawn(async move {
        let Some(rt) = weak.upgrade() else {
            return;
        };
        {
            let core = rt.core.lock().unwrap();
            if core.reconnect_stopped || core.session_gen != expected_gen {
                return;
            }
        }
        if let Err(err) = ensure_connected_inner(&rt).await {
            let core = rt.core.lock().unwrap();
            if core.session_gen != expected_gen || core.reconnect_stopped {
                return;
            }
            let keep_going = rt.reconnect_supervisor.lock().unwrap().on_error(&err);
            if keep_going {
                schedule_reconnect_if_allowed_locked(&rt, &core, expected_gen);
            }
        }
    });

    if let Some(prev) = inner.reconnect_task.lock().unwrap().replace(handle) {
        prev.abort();
    }
}

fn schedule_reconnect_if_allowed_locked(
    inner: &Arc<MobileRuntimeInner>,
    core: &RuntimeCore,
    expected_gen: u64,
) {
    if core.reconnect_stopped || core.session_gen != expected_gen {
        return;
    }
    let has_active_session = core.file.session.as_ref().is_some_and(|s| !s.is_expired());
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
                let core = rt.core.lock().unwrap();
                if core.reconnect_stopped || core.session_gen != expected_gen {
                    return;
                }
                let mut sup = rt.reconnect_supervisor.lock().unwrap();
                sup.next_delay()
            };
            let Some(delay) = delay else { return };
            tokio::time::sleep(delay).await;
            let Some(rt) = weak.upgrade() else { return };
            {
                let core = rt.core.lock().unwrap();
                if core.reconnect_stopped || core.session_gen != expected_gen {
                    return;
                }
            }
            match ensure_connected_inner(&rt).await {
                Ok(()) => return,
                Err(err) => {
                    let core = rt.core.lock().unwrap();
                    if core.session_gen != expected_gen || core.reconnect_stopped {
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

    use axum::{Json, Router, extract::State, http::Uri, routing::post};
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
        let expected_gen = rt.current_gen();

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
            rt.current_gen(),
            dev_a,
            &LoginOutcome::Authenticated { session: sess_a },
            None,
            false,
        )
        .await
        .unwrap();
        let gen_a = rt.current_gen();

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
            rt.current_gen(),
            dev_b,
            &LoginOutcome::Authenticated { session: sess_b },
            None,
            false,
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
            rt2.current_gen(),
            dev2,
            &LoginOutcome::Authenticated { session: sess2 },
            None,
            false,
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

    #[tokio::test]
    async fn session_swap_a_to_b_never_installs_socket_a_for_b() {
        let root = Fixture::new();
        let dev_a = MobileDeviceIdentity::generate_new().unwrap();
        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let key_set_id = "ks_swap_a_to_b_1";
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

        let mut sess_a = test_session(100_000_101, &dev_a.zcid);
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

        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev_a),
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

        let dev_b = MobileDeviceIdentity::generate_new().unwrap();
        let sess_b = test_session(200_000_202, &dev_b.zcid);
        rt.persist_login_step(
            rt.current_gen(),
            dev_b,
            &LoginOutcome::Authenticated { session: sess_b },
            None,
            false,
        )
        .await
        .unwrap();

        release.notify_one();

        let res = connect_task.await.unwrap();
        assert!(
            matches!(res, Err(MobileError::SafetyGate(_))),
            "expected SafetyGate for stale connect A after swap to B, got {res:?}"
        );
        assert!(rt.inner.socket.lock().await.is_none());
        assert!(!rt.status().connected);
        assert_eq!(rt.session_snapshot().unwrap().uid, 200_000_202);

        srv_task.abort();
    }

    #[tokio::test]
    async fn stale_push_a_after_swap_to_b_never_clears_b_or_emits_sse() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let sub_all = events.subscribe(None).unwrap();
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        );

        let dev_a = MobileDeviceIdentity::generate_new().unwrap();
        let sess_a = test_session(100_000_101, &dev_a.zcid);
        rt.persist_login_step(
            rt.current_gen(),
            dev_a,
            &LoginOutcome::Authenticated { session: sess_a },
            None,
            false,
        )
        .await
        .unwrap();
        let gen_a = rt.current_gen();

        rt.push_notification(json!({"id": 1, "body": "notif_a"}), None);
        let ev_a = tokio::time::timeout(Duration::from_secs(1), sub_all.next())
            .await
            .unwrap();
        assert_eq!(ev_a["account"], "100000101");

        rt.logout().await.unwrap();

        let dev_b = MobileDeviceIdentity::generate_new().unwrap();
        let sess_b = test_session(200_000_202, &dev_b.zcid);
        rt.persist_login_step(
            rt.current_gen(),
            dev_b,
            &LoginOutcome::Authenticated { session: sess_b },
            None,
            false,
        )
        .await
        .unwrap();
        let gen_b = rt.current_gen();
        assert_ne!(gen_a, gen_b);

        rt.push_notification(json!({"id": 2, "body": "notif_b"}), None);
        let ev_b = tokio::time::timeout(Duration::from_secs(1), sub_all.next())
            .await
            .unwrap();
        assert_eq!(ev_b["account"], "200000202");
        assert_eq!(ev_b["data"]["id"], 2);

        push_notification_inner(
            &rt.inner,
            json!({"id": 3, "body": "stale_a_after_swap"}),
            None,
            Some(gen_a),
        );

        let snap_b = rt.notifications_snapshot();
        assert_eq!(snap_b.len(), 1);
        assert_eq!(snap_b[0]["id"], 2);
        assert_eq!(snap_b[0]["body"], "notif_b");
        assert!(
            tokio::time::timeout(Duration::from_millis(80), sub_all.next())
                .await
                .is_err(),
            "stale push from session A must not emit SSE event for B"
        );
    }

    #[tokio::test]
    async fn mark_session_expired_waits_for_store_lock_and_ignores_stale_gen() {
        let root = Fixture::new();
        let dev_a = MobileDeviceIdentity::generate_new().unwrap();
        let sess_a = test_session(100_000_101, &dev_a.zcid);
        let store = MobileSessionStore::new(&root.0);
        store
            .save(&MobileStateFile {
                device: Some(dev_a),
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
        let gen_a = rt.current_gen();

        let store_guard = rt.inner.store_lock.lock().await;
        let rt_expire = Arc::clone(&rt);
        let expire_task = tokio::spawn(async move {
            rt_expire
                .mark_session_expired_for_gen(gen_a, 102, "expired_with_secret_p-5E.100000101.a1.SECRET")
                .await;
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(
            !expire_task.is_finished(),
            "mark_session_expired_for_gen must wait for store_lock"
        );
        drop(store_guard);
        expire_task.await.unwrap();

        let snap_a = rt.session_snapshot().unwrap();
        assert_eq!(snap_a.expired_code, Some(102));
        assert!(!snap_a.expired_reason.as_deref().unwrap().contains("p-5E.100000101.a1.SECRET"));
        assert_eq!(
            rt.inner.store.load().unwrap().session.unwrap().expired_code,
            Some(102)
        );

        rt.logout().await.unwrap();
        let dev_b = MobileDeviceIdentity::generate_new().unwrap();
        let sess_b = test_session(200_000_202, &dev_b.zcid);
        rt.persist_login_step(
            rt.current_gen(),
            dev_b,
            &LoginOutcome::Authenticated { session: sess_b },
            None,
            false,
        )
        .await
        .unwrap();
        let gen_b = rt.current_gen();

        rt.mark_session_expired_for_gen(gen_a, 102, "stale_expire_for_a")
            .await;
        assert_eq!(rt.session_snapshot().unwrap().uid, 200_000_202);
        assert!(rt.session_snapshot().unwrap().expired_code.is_none());
        assert!(rt.inner.store.load().unwrap().session.unwrap().expired_code.is_none());

        rt.mark_session_expired_for_gen(gen_b, 102, "real_expire_for_b")
            .await;
        assert_eq!(rt.session_snapshot().unwrap().expired_code, Some(102));
        assert_eq!(
            rt.inner.store.load().unwrap().session.unwrap().expired_code,
            Some(102)
        );
    }

    #[tokio::test]
    async fn logout_during_in_flight_password_and_otp_blocks_stale_writes() {
        struct MockAuthGate {
            zcid: String,
            mode: String,
            gate_path: String,
            arrived: Arc<Notify>,
            release: Arc<Notify>,
        }

        let root = Fixture::new();
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        dev.device_identifier = Some("2001.MOCK.DEV.1".into());
        dev.device_identifier_expires_at_ms = Some(4_102_444_800_000);
        let zcid = dev.zcid.clone();

        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev),
                session: None,
                updated_at_ms: 1_700_000_000_000,
            })
            .unwrap();

        let state = Arc::new(Mutex::new(MockAuthGate {
            zcid: zcid.clone(),
            mode: "password_auth".into(),
            gate_path: "/api/register/activePasswordWithQuestion".into(),
            arrived: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
        }));

        async fn auth_handler(
            State(st): State<Arc<Mutex<MockAuthGate>>>,
            uri: Uri,
        ) -> Json<Value> {
            let path = uri.path().to_owned();
            let (zcid, mode, gate_path, arrived, release) = {
                let g = st.lock().unwrap();
                (
                    g.zcid.clone(),
                    g.mode.clone(),
                    g.gate_path.clone(),
                    Arc::clone(&g.arrived),
                    Arc::clone(&g.release),
                )
            };
            if path == gate_path {
                arrived.notify_one();
                release.notified().await;
            }
            match path.as_str() {
                "/api/register/verifyClientInfo" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_zcid_params(&json!({"session_token": "zk000.mock_tok"}), &zcid).unwrap(),
                })),
                "/api/register/activePasswordWithQuestion" => {
                    if mode == "password_otp" {
                        Json(json!({
                            "error_code": 2012,
                            "error_message": "OTP required",
                            "data": encrypt_zcid_params(&json!({
                                "verify_methods": ["sms"],
                                "pwd_token": "pwd_tok_1",
                                "activation_token": "act_tok_1",
                            }), &zcid).unwrap(),
                        }))
                    } else {
                        Json(json!({
                            "error_code": 0,
                            "data": encrypt_zcid_params(&json!({
                                "user_id": 100_000_101_i64,
                                "session_key": "p-5E.100000101.a1.PW_SK",
                                "CrypKey": STANDARD.encode([0x44_u8; 16]),
                                "token": "tok_pw",
                                "keySet": {
                                    "keySetId": "ks_16_chars_live",
                                    "keySetValue": STANDARD.encode([0x55_u8; 32]),
                                },
                                "socketServers": [{
                                    "hostName": "49.213.95.89",
                                    "hostPort": 443,
                                    "key": 5,
                                    "pubKey": "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE=",
                                }],
                            }), &zcid).unwrap(),
                        }))
                    }
                }
                "/api/register/getActivationCode" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_zcid_params(&json!({
                        "activation_token": "act_tok_refreshed",
                        "activation_type": 1,
                        "activationNumber": 6,
                    }), &zcid).unwrap(),
                })),
                "/api/register/activeAccountByActivationCode" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_zcid_params(&json!({
                        "verificationToken": "verif_tok_1",
                        "pwd_token": "pwd_tok_1",
                    }), &zcid).unwrap(),
                })),
                "/api/register/verifyAccount" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_zcid_params(&json!({
                        "user_id": 100_000_101_i64,
                        "session_key": "p-5E.100000101.a1.OTP_SK",
                        "CrypKey": STANDARD.encode([0x44_u8; 16]),
                        "token": "tok_otp",
                        "keySet": {
                            "keySetId": "ks_16_chars_live",
                            "keySetValue": STANDARD.encode([0x55_u8; 32]),
                        },
                        "socketServers": [{
                            "hostName": "49.213.95.89",
                            "hostPort": 443,
                            "key": 5,
                            "pubKey": "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE=",
                        }],
                    }), &zcid).unwrap(),
                })),
                _ => Json(json!({"error_code": -1, "error_message": "unexpected path"})),
            }
        }

        let app = Router::new()
            .route("/api/register/verifyClientInfo", post(auth_handler))
            .route("/api/register/activePasswordWithQuestion", post(auth_handler))
            .route("/api/register/getActivationCode", post(auth_handler))
            .route("/api/register/activeAccountByActivationCode", post(auth_handler))
            .route("/api/register/verifyAccount", post(auth_handler))
            .with_state(Arc::clone(&state));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let events = Arc::new(crate::events::EventHub::default());
        let rt = Arc::new(MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        ));
        let base = format!("http://{addr}");
        let client = Arc::new(MobileLoginClient::with_hosts(&base, &base, None).unwrap());

        // 1. Logout during in-flight login_password
        let (arrived, release) = {
            let g = state.lock().unwrap();
            (Arc::clone(&g.arrived), Arc::clone(&g.release))
        };
        let rt_pw = Arc::clone(&rt);
        let client_pw = Arc::clone(&client);
        let pw_task = tokio::spawn(async move {
            rt_pw
                .login_password_with_client(&client_pw, "0912345678", "secret_pw", None)
                .await
        });
        arrived.notified().await;
        rt.logout().await.unwrap();
        release.notify_one();
        let pw_res = pw_task.await.unwrap();
        assert!(matches!(pw_res, Err(MobileError::SafetyGate(_))));
        assert!(rt.session_snapshot().is_none());
        assert!(rt.inner.store.load().unwrap().session.is_none());

        // 2. Logout during in-flight request_otp
        {
            let mut g = state.lock().unwrap();
            g.mode = "password_otp".into();
            g.gate_path.clear();
        }
        let otp_outcome = rt
            .login_password_with_client(&client, "0912345678", "secret_pw", None)
            .await
            .unwrap();
        assert!(matches!(otp_outcome, LoginOutcome::OtpRequired { .. }));
        assert!(rt.status().pending_otp);

        {
            let mut g = state.lock().unwrap();
            g.gate_path = "/api/register/getActivationCode".into();
        }
        let rt_req = Arc::clone(&rt);
        let client_req = Arc::clone(&client);
        let req_task = tokio::spawn(async move {
            rt_req.request_otp_with_client(&client_req, "sms").await
        });
        arrived.notified().await;
        rt.logout().await.unwrap();
        release.notify_one();
        let req_res = req_task.await.unwrap();
        assert!(matches!(req_res, Err(MobileError::SafetyGate(_))));
        assert!(!rt.status().pending_otp);
        assert!(rt.inner.core.lock().unwrap().pending_challenge.is_none());

        // 3. Logout during in-flight verify_otp
        {
            let mut g = state.lock().unwrap();
            g.gate_path.clear();
        }
        let otp_outcome_2 = rt
            .login_password_with_client(&client, "0912345678", "secret_pw", None)
            .await
            .unwrap();
        assert!(matches!(otp_outcome_2, LoginOutcome::OtpRequired { .. }));

        {
            let mut g = state.lock().unwrap();
            g.gate_path = "/api/register/verifyAccount".into();
        }
        let rt_ver = Arc::clone(&rt);
        let client_ver = Arc::clone(&client);
        let ver_task = tokio::spawn(async move {
            rt_ver.verify_otp_with_client(&client_ver, "123456").await
        });
        arrived.notified().await;
        rt.logout().await.unwrap();
        release.notify_one();
        let ver_res = ver_task.await.unwrap();
        assert!(matches!(ver_res, Err(MobileError::SafetyGate(_))));
        assert!(rt.session_snapshot().is_none());
        assert!(rt.inner.store.load().unwrap().session.is_none());
        assert!(!rt.status().pending_otp);

        srv_task.abort();
    }

    #[tokio::test]
    async fn background_reconnect_session_expired_persists_before_aborting_self() {
        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let key_set_id = "ks_bg_expire_1";
        let key_32 = [0x61_u8; 32];

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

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
                ERR_SESSION_EXPIRED,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            let auth_ack_wire = srv_crypto.seal_data_frame(&auth_ack_ce).unwrap();
            let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nServer: Zalo\r\n\r\n").await;
            let _ = sock.write_all(&auth_ack_wire).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let mut sess = test_session(100_000_101, &dev.zcid);
        sess.key_set_id = Some(key_set_id.into());
        sess.key_set_value = Some(STANDARD.encode(key_32));
        sess.socket_servers = vec![SocketServerEntry {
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
                session: Some(sess),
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
        rt.start_background();

        tokio::time::timeout(Duration::from_secs(3), async {
            while rt.status().expired_code != Some(ERR_SESSION_EXPIRED) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let _g = rt.inner.store_lock.lock().await;
        drop(_g);

        assert_eq!(rt.status().expired_code, Some(ERR_SESSION_EXPIRED));
        assert!(rt.inner.core.lock().unwrap().reconnect_stopped);
        assert!(rt.inner.reconnect_supervisor.lock().unwrap().is_tripped());
        assert!(rt.inner.reconnect_task.lock().unwrap().is_none());

        let persisted = rt.inner.store.load().unwrap().session.unwrap();
        assert_eq!(persisted.expired_code, Some(ERR_SESSION_EXPIRED));
        assert!(persisted.expired_reason.as_deref().is_some_and(|r| !r.is_empty()));

        let rt_restarted = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            Arc::new(crate::events::EventHub::default()),
            None,
        );
        assert_eq!(rt_restarted.status().expired_code, Some(ERR_SESSION_EXPIRED));
        assert!(rt_restarted.session_snapshot().unwrap().is_expired());

        srv_task.abort();
    }

    #[tokio::test]
    async fn submit_secure_answer_rejects_invalid_count_duplicates_and_unknown_ids() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        );
        {
            let mut ch = PendingLoginChallenge::new_secure(
                "+84912345678".into(),
                "https://accounts.zalo.me/verify/v3/seq?session=S_SEQ",
                None,
                now_ms(),
            );
            ch.seq_question_type = Some("friend".into());
            ch.seq_choices = vec!["111".into(), "222".into(), "333".into(), "444".into()];
            rt.inner.core.lock().unwrap().pending_challenge = Some(ch);
        }

        let client = MobileLoginClient::with_hosts("http://127.0.0.1:1", "http://127.0.0.1:1", None)
            .unwrap();

        let err_too_few = rt
            .submit_secure_answer_with_client(&client, &["111".into(), "222".into()])
            .await
            .unwrap_err();
        assert!(matches!(err_too_few, MobileError::InvalidArgument(_)));

        let err_too_many = rt
            .submit_secure_answer_with_client(
                &client,
                &["111".into(), "222".into(), "333".into(), "444".into()],
            )
            .await
            .unwrap_err();
        assert!(matches!(err_too_many, MobileError::InvalidArgument(_)));

        let err_dup = rt
            .submit_secure_answer_with_client(&client, &["111".into(), "111".into(), "222".into()])
            .await
            .unwrap_err();
        assert!(matches!(err_dup, MobileError::InvalidArgument(_)));

        let err_unknown = rt
            .submit_secure_answer_with_client(&client, &["111".into(), "222".into(), "999".into()])
            .await
            .unwrap_err();
        assert!(matches!(err_unknown, MobileError::InvalidArgument(_)));

        let err_empty = rt
            .submit_secure_answer_with_client(&client, &["111".into(), "".into(), "222".into()])
            .await
            .unwrap_err();
        assert!(matches!(err_empty, MobileError::InvalidArgument(_)));
    }

    #[tokio::test]
    async fn start_secure_qr_stores_token_and_excludes_it_from_serialized_json() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        );
        {
            let ch = PendingLoginChallenge::new_secure(
                "+84912345678".into(),
                "https://accounts.zalo.me/verify/v3/seq?session=S_QR",
                None,
                now_ms(),
            );
            rt.inner.core.lock().unwrap().pending_challenge = Some(ch);
        }

        let app = Router::new()
            .route(
                "/verify/v3/api/check-session",
                post(|| async { Json(json!({ "error_code": 0 })) }),
            )
            .route(
                "/verify/v3/api/qr/get-qr-info",
                post(|| async {
                    Json(json!({
                        "token": "SECRET_QR_TOK",
                        "qr_image": "https://qr.zalo.me/test.png",
                        "remain_secs": 110
                    }))
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = MobileLoginClient::with_hosts("http://unused", "http://unused", None)
            .unwrap()
            .with_verify_host(format!("http://{addr}"));
        let qr = rt.start_secure_qr_with_client(&client, false).await.unwrap();
        assert_eq!(qr.token, "SECRET_QR_TOK");
        assert_eq!(
            rt.inner
                .core
                .lock()
                .unwrap()
                .pending_challenge
                .as_ref()
                .unwrap()
                .verify_qr_token
                .as_deref(),
            Some("SECRET_QR_TOK")
        );

        let serialized_val = serde_json::to_value(&qr).unwrap();
        assert!(serialized_val.get("token").is_none());
        assert_eq!(serialized_val["qr_image"], "https://qr.zalo.me/test.png");
        assert_eq!(serialized_val["remain_secs"], 110);
        assert!(!serde_json::to_string(&qr).unwrap().contains("SECRET_QR_TOK"));

        srv_task.abort();
    }
}
