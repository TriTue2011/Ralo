//! Native iOS 261002 mobile runtime: login, encrypted socket lifecycle, push notifications, and HTTP transport.

pub mod biz_catalog;
pub mod cloud_sync;
pub mod board_ops;
pub mod constants;
pub mod call;
pub mod chat;
pub mod contacts;
pub mod conv_ops;
pub mod crypto;
pub mod group_ops;
pub mod id_map;
pub mod login;
pub mod msg_ops;
pub mod personal;
pub mod profile_friends;
pub mod redact;
pub mod service_map;
pub mod session;
pub mod sticker_ops;
pub mod svc_common;
pub mod timeline;
pub mod transport;
pub mod upload;
pub mod x25519;

use std::{
    collections::{HashMap, HashSet, VecDeque},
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
    session::{
        DeviceProfile, MobileDeviceIdentity, MobileSession, MobileSessionStore, MobileStateFile,
    },
    transport::{MobileSocket, MobileSocketConfig, ReconnectSupervisor},
};

const MAX_NOTIFICATIONS: usize = 256;
const MAX_GROUP_INFO_ENRICH: usize = 25;
const AUTO_RECONCILE_RETRY_BASE: Duration = Duration::from_secs(60);
const AUTO_RECONCILE_RETRY_MAX: Duration = Duration::from_secs(600);
const MAX_MSG_ID_GROUPS: usize = 30;
const MAX_MSG_ID_USERS: usize = 30;
const MAX_MSG_ID_PAGES_PER_GROUP: usize = 10;
const DEFAULT_MSG_ID_FETCH_DELAY: Duration = Duration::from_millis(150);

pub(super) fn now_ms_u64() -> u64 {
    (crate::auth::now().max(0.0) * 1000.0) as u64
}

pub(super) fn session_secrets(session: &MobileSession) -> Vec<String> {
    let mut out = Vec::new();
    if !session.session_key.is_empty() {
        out.push(session.session_key.clone());
    }
    let uid_str = session.uid.to_string();
    if !uid_str.is_empty() {
        out.push(uid_str);
    }
    if let Some(ref tok) = session.access_token {
        if !tok.is_empty() {
            out.push(tok.clone());
        }
    }
    if let Some(ref phone) = session.login_phone {
        if !phone.is_empty() {
            out.push(phone.clone());
        }
    }
    out
}

#[derive(Debug, Clone)]
pub(super) struct MobileTelemetry {
    pub started_at: f64,
    pub had_connected: bool,
    pub connected_at: Option<f64>,
    pub reconnects: u64,
    pub last_close_reason: Option<String>,
    pub last_close_at: Option<f64>,
    pub chat_frames_received: u64,
    pub chat_frames_ingested: u64,
    pub chat_messages_saved: u64,
    pub chat_messages_duplicate: u64,
    pub chat_frames_skipped: u64,
    pub chat_ingest_errors: u64,
    pub chat_ack_errors: u64,
    pub chat_pull_errors: u64,
    pub offline_pages_pulled: u64,
    pub voip_signals_received: u64,
    pub voip_signals_handled: u64,
    pub voip_signals_ignored: u64,
    pub voip_ack_errors: u64,
    pub cmd_counts: std::collections::BTreeMap<i16, u64>,
    pub last_event_at: Option<f64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<f64>,
}

impl MobileTelemetry {
    pub fn new() -> Self {
        Self {
            started_at: crate::auth::now(),
            had_connected: false,
            connected_at: None,
            reconnects: 0,
            last_close_reason: None,
            last_close_at: None,
            chat_frames_received: 0,
            chat_frames_ingested: 0,
            chat_messages_saved: 0,
            chat_messages_duplicate: 0,
            chat_frames_skipped: 0,
            chat_ingest_errors: 0,
            chat_ack_errors: 0,
            chat_pull_errors: 0,
            offline_pages_pulled: 0,
            voip_signals_received: 0,
            voip_signals_handled: 0,
            voip_signals_ignored: 0,
            voip_ack_errors: 0,
            cmd_counts: std::collections::BTreeMap::new(),
            last_event_at: None,
            last_error: None,
            last_error_at: None,
        }
    }
}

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
    /// "iphone" | "ipad" — hồ sơ thiết bị đã lưu (None nếu chưa có danh tính thiết bị).
    pub device_profile: Option<&'static str>,
    pub pending_otp: bool,
    pub reconnect_tripped: bool,
    pub last_error: Option<String>,
    pub reconnects: u64,
    pub last_close_reason: Option<String>,
    pub last_event_ago: Option<u64>,
    pub chat_frames_received: u64,
    pub chat_frames_ingested: u64,
    pub chat_messages_saved: u64,
    pub chat_messages_duplicate: u64,
    pub chat_frames_skipped: u64,
    pub chat_ingest_errors: u64,
    pub chat_ack_errors: u64,
    pub chat_pull_errors: u64,
    pub offline_pages_pulled: u64,
    pub voip_signals_received: u64,
    pub voip_signals_handled: u64,
    pub voip_ack_errors: u64,
    pub last_ingest_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct VerifyQrStatusView {
    pub status: &'static str,
    pub ten_ban: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct MobileCloudSyncSummary {
    pub fetched: usize,
    pub added: usize,
    pub enriched: usize,
    pub has_more: bool,
    pub last_msg_id: Option<String>,
    pub last_cli_msg_id: Option<String>,
    pub pages: usize,
    pub error: Option<String>,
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
    /// Keep a rejected on-disk session intact until a matching login succeeds.
    preserve_disk_session: bool,
    pending_challenge: Option<PendingLoginChallenge>,
    notifications: VecDeque<Value>,
    reconnect_stopped: bool,
    connected: bool,
    last_error: Option<String>,
    account_uid_hint: Option<String>,
    /// UID hệ Điện thoại đã ghi nhận của tài khoản này; chốt chặn chỉ so UID cùng hệ.
    expected_mobile_uid: Option<i64>,
    /// Đã gắn với một tài khoản cụ thể (có `expected_mobile_uid` hoặc `account_uid_hint`);
    /// khi `true` thì `logout()` giữ nguyên `expected_mobile_uid`.
    mobile_uid_pinned: bool,
    auto_reconciled_gen: Option<u64>,
    auto_reconcile_enabled: bool,
    auto_reconcile_retry_base: Duration,
    auto_reconcile_retry_max: Duration,
    msg_id_fetch_delay: Duration,
}

impl RuntimeCore {
    fn routing_uid(&self) -> Option<String> {
        self.account_uid_hint
            .clone()
            .or_else(|| self.file.session.as_ref().map(|s| s.uid.to_string()))
    }
}

#[derive(Default, Clone, Copy)]
struct AutoDeleteSyncState {
    session_gen: u64,
    last_synced_ms: i64,
    last_attempt_ms: i64,
}

pub(crate) struct MobileRuntimeInner {
    dir: PathBuf,
    store: MobileSessionStore,
    proxy_path: PathBuf,
    events: Arc<crate::events::EventHub>,
    store_lock: tokio::sync::Mutex<()>,
    core: Mutex<RuntimeCore>,
    trace: Arc<MobileTrace>,
    socket: tokio::sync::Mutex<Option<ActiveSocket>>,
    connect_lock: tokio::sync::Mutex<()>,
    push_task: Mutex<Option<JoinHandle<()>>>,
    chat_task: Mutex<Option<JoinHandle<()>>>,
    voip_task: Mutex<Option<JoinHandle<()>>>,
    chat_ingress: Mutex<Option<Arc<crate::ingress::Ingress>>>,
    chat_hooks: Mutex<Option<Arc<crate::webhooks::Webhooks>>>,
    chat_autoreply: Mutex<Option<tokio::sync::mpsc::Sender<crate::ai::autoreply::IncomingMessage>>>,
    chat_file_downloads: Mutex<Option<tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>>>,
    call_service: Mutex<Option<Arc<crate::calls::service::CallService>>>,
    contact_book: Arc<crate::zalo::contacts::ContactBook>,
    contacts_cache: Arc<contacts::MobileContacts>,
    id_map: Arc<id_map::IdMapStore>,
    id_map_reconcile_lock: tokio::sync::Mutex<()>,
    id_map_changed_hook: Mutex<Option<Arc<dyn Fn(&Arc<id_map::IdMapStore>) + Send + Sync>>>,
    file_inbox: Mutex<Option<(String, Arc<crate::zalo::file_inbox::FileInbox>)>>,
    chat_valid: Arc<std::sync::atomic::AtomicBool>,
    retention_task: Mutex<Option<JoinHandle<()>>>,
    file_download_task: Mutex<Option<JoinHandle<()>>>,
    recall: Arc<crate::zalo::recall::RecallQueue>,
    recall_task: Mutex<Option<JoinHandle<()>>>,
    reconnect_task: Mutex<Option<JoinHandle<()>>>,
    auto_reconcile_task: Mutex<Option<JoinHandle<()>>>,
    reconnect_supervisor: Mutex<ReconnectSupervisor>,
    telemetry: Mutex<MobileTelemetry>,
    /// Captcha kéo trượt đang chờ người dùng (mã 2060): trang + mã phiên + cookie Zalo đặt thêm khi proxy (14/12).
    captcha_pending: Mutex<Option<CaptchaPending>>,
    service_map_sync_lock: tokio::sync::Mutex<()>,
    last_service_map_attempt_ms: Mutex<i64>,
    auto_delete_sync_lock: tokio::sync::Mutex<()>,
    auto_delete_sync_state: Mutex<AutoDeleteSyncState>,
    #[cfg(test)]
    service_map_mirrors_override: Mutex<Option<Vec<String>>>,
}

/// Trạng thái Captcha chờ giải. `cookies` là cookie máy chủ zmcaptcha đặt thêm trong lúc proxy (tên → giá trị).
#[derive(Clone, Debug)]
pub struct CaptchaPending {
    pub challenge: login::CaptchaChallenge,
    pub cookies: Vec<(String, String)>,
    pub created_at: f64,
}

impl MobileRuntimeInner {
    pub(super) fn record_socket_connected(&self) {
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        if t.had_connected {
            t.reconnects = t.reconnects.saturating_add(1);
        } else {
            t.had_connected = true;
        }
        t.connected_at = Some(now);
    }

    pub(super) fn record_socket_closed(&self, reason: &str, secrets: &[&str]) {
        let clean = sanitize_log_note(reason, secrets);
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        t.connected_at = None;
        t.last_close_reason = Some(clean);
        t.last_close_at = Some(now);
    }

    pub(super) fn record_chat_frame(
        &self,
        cmd: i16,
        saved: u64,
        duplicate: u64,
        applied: bool,
        skipped: bool,
    ) {
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        t.chat_frames_received = t.chat_frames_received.saturating_add(1);
        if applied {
            t.chat_frames_ingested = t.chat_frames_ingested.saturating_add(1);
        }
        t.chat_messages_saved = t.chat_messages_saved.saturating_add(saved);
        t.chat_messages_duplicate = t.chat_messages_duplicate.saturating_add(duplicate);
        if skipped {
            t.chat_frames_skipped = t.chat_frames_skipped.saturating_add(1);
        }
        *t.cmd_counts.entry(cmd).or_insert(0) += 1;
        t.last_event_at = Some(now);
    }

    pub(super) fn record_chat_ingest_error(&self, cmd: Option<i16>, reason: &str, secrets: &[&str]) {
        let clean = sanitize_log_note(reason, secrets);
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        if let Some(c) = cmd {
            t.chat_frames_received = t.chat_frames_received.saturating_add(1);
            *t.cmd_counts.entry(c).or_insert(0) += 1;
        }
        t.chat_ingest_errors = t.chat_ingest_errors.saturating_add(1);
        t.last_event_at = Some(now);
        t.last_error = Some(clean);
        t.last_error_at = Some(now);
    }

    pub(super) fn record_chat_ack_error(&self, reason: &str, secrets: &[&str]) {
        let clean = sanitize_log_note(reason, secrets);
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        t.chat_ack_errors = t.chat_ack_errors.saturating_add(1);
        t.last_event_at = Some(now);
        t.last_error = Some(clean);
        t.last_error_at = Some(now);
    }

    pub(super) fn record_chat_pull_error(&self, reason: &str, secrets: &[&str]) {
        let clean = sanitize_log_note(reason, secrets);
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        t.chat_pull_errors = t.chat_pull_errors.saturating_add(1);
        t.last_event_at = Some(now);
        t.last_error = Some(clean);
        t.last_error_at = Some(now);
    }

    pub(super) fn record_offline_page_pulled(&self) {
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        t.offline_pages_pulled = t.offline_pages_pulled.saturating_add(1);
        t.last_event_at = Some(now);
    }

    pub(super) fn record_voip_signal(&self, cmd: i16, handled: bool) {
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        t.voip_signals_received = t.voip_signals_received.saturating_add(1);
        if handled {
            t.voip_signals_handled = t.voip_signals_handled.saturating_add(1);
        } else {
            t.voip_signals_ignored = t.voip_signals_ignored.saturating_add(1);
        }
        *t.cmd_counts.entry(cmd).or_insert(0) += 1;
        t.last_event_at = Some(now);
    }

    pub(super) fn record_voip_ack_error(&self, reason: &str, secrets: &[&str]) {
        let clean = sanitize_log_note(reason, secrets);
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        t.voip_ack_errors = t.voip_ack_errors.saturating_add(1);
        t.last_event_at = Some(now);
        t.last_error = Some(clean);
        t.last_error_at = Some(now);
    }

    pub(super) fn record_timeline_push(&self) {
        let now = crate::auth::now();
        let mut t = self.telemetry.lock().unwrap();
        *t.cmd_counts.entry(600).or_insert(0) += 1;
        t.last_event_at = Some(now);
    }
}

impl Drop for MobileRuntimeInner {
    fn drop(&mut self) {
        if let Some(calls) = self.call_service.lock().unwrap().take() {
            calls.shutdown();
        }
        if let Some(h) = self.chat_task.lock().unwrap().take() { h.abort(); }
        if let Some(h) = self.voip_task.lock().unwrap().take() { h.abort(); }
        if let Some(h) = self.retention_task.lock().unwrap().take() { h.abort(); }
        if let Some(h) = self.file_download_task.lock().unwrap().take() { h.abort(); }
        if let Some(h) = self.recall_task.lock().unwrap().take() { h.abort(); }
        if let Some(h) = self.push_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.reconnect_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some(h) = self.auto_reconcile_task.lock().unwrap().take() {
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
        Self::new_with_mobile_uid(dir, proxy_path, events, account_uid_hint, None)
    }

    /// Creates the mobile runtime from persisted state with an optional expected mobile UID guard.
    pub fn new_with_mobile_uid(
        dir: PathBuf,
        proxy_path: PathBuf,
        events: Arc<crate::events::EventHub>,
        account_uid_hint: Option<String>,
        expected_mobile_uid: Option<i64>,
    ) -> Self {
        let store = MobileSessionStore::new(&dir);
        let mut file = store.load().unwrap_or_default();
        let normalized_hint = account_uid_hint
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let mut expected_mobile_uid = expected_mobile_uid.filter(|&uid| uid > 0);
        let mobile_uid_pinned = expected_mobile_uid.is_some() || normalized_hint.is_some();
        let mut last_error = None;
        let mut preserve_disk_session = false;
        // Reject a copied/wrong-account session before any reconnect can start.
        if let Some(got) = file.session.as_ref().map(|s| s.uid) {
            if let Some(expected) = expected_mobile_uid {
                if got != expected {
                    let reason = format!(
                        "Phiên Điện thoại trên đĩa không khớp tài khoản đã ghi (UID tệp {got}, UID đã ghi {expected}). Đã bỏ qua phiên khi nạp và giữ nguyên tệp trên đĩa."
                    );
                    eprintln!(
                        "[mobile] từ chối nạp mobile_session.json không khớp UID (tệp {}, đã ghi {})",
                        mask_id(got),
                        mask_id(expected),
                    );
                    file.session = None;
                    preserve_disk_session = true;
                    last_error = Some(reason);
                }
            } else if got > 0 {
                expected_mobile_uid = Some(got);
            }
        }
        let initial_gen = if file.session.is_some() { 1 } else { 0 };
        let contact_book = Arc::new(crate::zalo::contacts::ContactBook::default());
        let id_map = Arc::new(id_map::IdMapStore::open(&dir));
        contact_book.set_id_map(Arc::clone(&id_map));
        if let Some(ref s) = file.session {
            if s.uid > 0 {
                contact_book.set_own_mobile_uid(&s.uid.to_string());
            }
            if s.send_to_me_id > 0 {
                let canon_s2m =
                    id_map.canonical_id(id_map::IdKind::User, &s.send_to_me_id.to_string());
                contact_book.set_send2me_id(&canon_s2m);
            }
        }
        let contacts_cache = Arc::new(contacts::MobileContacts::new(Arc::clone(&contact_book)));
        let recall = Arc::new(crate::zalo::recall::RecallQueue::open(
            dir.join("recall_queue.json"),
        ));
        Self {
            inner: Arc::new(MobileRuntimeInner {
                dir,
                store,
                proxy_path,
                events,
                store_lock: tokio::sync::Mutex::new(()),
                core: Mutex::new(RuntimeCore {
                    session_gen: initial_gen,
                    file,
                    preserve_disk_session,
                    pending_challenge: None,
                    notifications: VecDeque::with_capacity(MAX_NOTIFICATIONS),
                    reconnect_stopped: false,
                    connected: false,
                    last_error,
                    account_uid_hint: normalized_hint,
                    expected_mobile_uid,
                    mobile_uid_pinned,
                    auto_reconciled_gen: None,
                    auto_reconcile_enabled: true,
                    auto_reconcile_retry_base: AUTO_RECONCILE_RETRY_BASE,
                    auto_reconcile_retry_max: AUTO_RECONCILE_RETRY_MAX,
                    msg_id_fetch_delay: DEFAULT_MSG_ID_FETCH_DELAY,
                }),
                trace: Arc::new(MobileTrace::new()),
                socket: tokio::sync::Mutex::new(None),
                connect_lock: tokio::sync::Mutex::new(()),
                push_task: Mutex::new(None),
                chat_task: Mutex::new(None),
                voip_task: Mutex::new(None),
                chat_ingress: Mutex::new(None),
                chat_hooks: Mutex::new(None),
                chat_autoreply: Mutex::new(None),
                chat_file_downloads: Mutex::new(None),
                call_service: Mutex::new(None),
                contact_book,
                contacts_cache,
                id_map,
                id_map_reconcile_lock: tokio::sync::Mutex::new(()),
                id_map_changed_hook: Mutex::new(None),
                file_inbox: Mutex::new(None),
                chat_valid: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                retention_task: Mutex::new(None),
                file_download_task: Mutex::new(None),
                recall,
                recall_task: Mutex::new(None),
                reconnect_task: Mutex::new(None),
                auto_reconcile_task: Mutex::new(None),
                reconnect_supervisor: Mutex::new(ReconnectSupervisor::new()),
                captcha_pending: Mutex::new(None),
                telemetry: Mutex::new(MobileTelemetry::new()),
                service_map_sync_lock: tokio::sync::Mutex::new(()),
                last_service_map_attempt_ms: Mutex::new(0),
                auto_delete_sync_lock: tokio::sync::Mutex::new(()),
                auto_delete_sync_state: Mutex::new(AutoDeleteSyncState::default()),
                #[cfg(test)]
                service_map_mirrors_override: Mutex::new(None),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn background_task_count(&self) -> usize {
        usize::from(self.inner.chat_task.lock().unwrap().is_some())
            + usize::from(self.inner.voip_task.lock().unwrap().is_some())
            + usize::from(self.inner.retention_task.lock().unwrap().is_some())
            + usize::from(
                self.inner
                    .recall_task
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|h| !h.is_finished()),
            )
            + usize::from(self.inner.reconnect_task.lock().unwrap().is_some())
            + usize::from(self.inner.push_task.lock().unwrap().is_some())
            + usize::from(self.inner.auto_reconcile_task.lock().unwrap().is_some())
    }

    pub fn has_cached_contacts(&self) -> bool {
        self.inner.contacts_cache.cached_data().is_some()
    }

    pub fn set_auto_reconcile_enabled(&self, enabled: bool) {
        let mut core = self.inner.core.lock().unwrap();
        core.auto_reconcile_enabled = enabled;
        let prev = if !enabled {
            self.inner.auto_reconcile_task.lock().unwrap().take()
        } else {
            None
        };
        drop(core);
        if let Some(task) = prev {
            task.abort();
        }
    }

    pub fn auto_reconcile_enabled(&self) -> bool {
        self.inner.core.lock().unwrap().auto_reconcile_enabled
    }

    #[cfg(test)]
    pub(crate) fn set_auto_reconcile_backoff(&self, base: Duration, max: Duration) {
        let mut core = self.inner.core.lock().unwrap();
        core.auto_reconcile_retry_base = base;
        core.auto_reconcile_retry_max = max.max(base);
    }

    #[cfg(test)]
    pub(crate) fn set_msg_id_fetch_delay(&self, delay: Duration) {
        self.inner.core.lock().unwrap().msg_id_fetch_delay = delay;
    }

    pub async fn has_active_socket(&self) -> bool {
        self.inner.socket.lock().await.is_some()
    }

    pub fn canonical_group_rows(&self) -> HashMap<String, Value> {
        let mut out = HashMap::new();
        if let Some(raw) = self.inner.contacts_cache.cached_data() {
            let canon = id_map::canonicalize_contacts_value(raw, &self.inner.id_map);
            for row in canon["groups"]["rows"].as_array().into_iter().flatten() {
                if let Some(id) = row
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.insert(id.to_owned(), row.clone());
                }
            }
        }
        out
    }

    pub fn set_call_service(&self, calls: Arc<crate::calls::service::CallService>) {
        let calls_for_ingress = Arc::clone(&calls);
        let old = self.inner.call_service.lock().unwrap().replace(calls);
        let ingress = self.inner.chat_ingress.lock().unwrap().clone();
        if let Some(ing) = ingress {
            ing.set_call_service(calls_for_ingress);
        }
        if let Some(old_calls) = old {
            old_calls.shutdown();
        }
    }

    pub fn clear_call_service(&self) {
        let old = self.inner.call_service.lock().unwrap().take();
        let ingress = self.inner.chat_ingress.lock().unwrap().clone();
        if let Some(ing) = ingress {
            ing.clear_call_service();
        }
        if let Some(old_calls) = old {
            old_calls.shutdown();
        }
    }

    pub fn call_service(&self) -> Option<Arc<crate::calls::service::CallService>> {
        self.inner.call_service.lock().unwrap().clone()
    }

    pub fn is_session_active(&self) -> bool {
        let core = self.inner.core.lock().unwrap();
        !core.reconnect_stopped && core.file.session.as_ref().is_some_and(|s| !s.is_expired())
    }

    #[cfg(test)]
    pub(crate) async fn inject_test_socket(&self, session: MobileSession, sock: Arc<MobileSocket>) {
        {
            let mut sock_guard = self.inner.socket.lock().await;
            let mut core = self.inner.core.lock().unwrap();
            core.file.session = Some(session.clone());
            core.connected = true;
            core.reconnect_stopped = false;
            let session_gen = core.session_gen;
            *sock_guard = Some(ActiveSocket {
                session_gen,
                zcid: session.zcid.clone(),
                sock: Arc::clone(&sock),
            });
            call::spawn_voip_listener(&self.inner, &sock, &session, session_gen);
        }
        self.inner.record_socket_connected();
    }

    pub fn contact_book(&self) -> Arc<crate::zalo::contacts::ContactBook> {
        Arc::clone(&self.inner.contact_book)
    }

    pub fn id_map(&self) -> Arc<id_map::IdMapStore> {
        Arc::clone(&self.inner.id_map)
    }

    pub fn set_id_map_changed_hook(
        &self,
        hook: Arc<dyn Fn(&Arc<id_map::IdMapStore>) + Send + Sync>,
    ) {
        *self.inner.id_map_changed_hook.lock().unwrap() = Some(hook);
    }

    pub fn on_id_map_changed(&self) {
        if let Some(s) = self.session_snapshot() {
            if s.uid > 0 {
                self.inner.contact_book.set_own_mobile_uid(&s.uid.to_string());
            }
            if s.send_to_me_id > 0 {
                let canon_s2m = self
                    .inner
                    .id_map
                    .canonical_id(id_map::IdKind::User, &s.send_to_me_id.to_string());
                self.inner.contact_book.set_send2me_id(&canon_s2m);
                if let Some(ing) = self.inner.chat_ingress.lock().unwrap().clone() {
                    ing.set_send2me_id(&canon_s2m);
                }
            }
        }
        if let Some(raw) = self.inner.contacts_cache.cached_data() {
            let canon = id_map::canonicalize_contacts_value(raw, &self.inner.id_map);
            self.inner.contact_book.update_contacts(&canon);
            if let Some(ing) = self.inner.chat_ingress.lock().unwrap().clone() {
                let ids: HashSet<String> = canon["friends"]["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["id"].as_str().map(str::to_owned))
                    .collect();
                *ing.friends.lock().unwrap() = Some(ids);
            }
        }
        let hook = self.inner.id_map_changed_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(&self.inner.id_map);
        }
        if let Some(uid) = self.routing_uid() {
            self.inner.events.publish_for(
                &uid,
                serde_json::json!({
                    "type": "id_map_updated",
                    "at": crate::auth::now(),
                }),
            );
        }
    }

    pub async fn resolve_uids_to_global_ids(
        &self,
        uids: &[i32],
    ) -> Result<HashMap<String, String>, MobileError> {
        let mut seen = HashSet::new();
        let clean: Vec<i32> = uids
            .iter()
            .copied()
            .filter(|&uid| uid > 0 && seen.insert(uid))
            .collect();
        let mut out = HashMap::new();
        for chunk in clean.chunks(100) {
            let params = id_map::build_uid_to_global_id_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, chunk);
            let val = self
                .send_socket_command(
                    id_map::CMD_UID_TO_GLOBAL_ID,
                    id_map::SUBCMD_UID_TO_GLOBAL_ID,
                    params,
                )
                .await?;
            contacts::check_socket_json_error(&val)?;
            out.extend(id_map::parse_global_id_map_response(&val));
        }
        Ok(out)
    }

    pub async fn resolve_global_ids_to_uids(
        &self,
        global_ids: &[String],
    ) -> Result<HashMap<String, String>, MobileError> {
        let mut seen = HashSet::new();
        let mut clean = Vec::new();
        for raw in global_ids {
            if let Some(gid) = id_map::normalize_global_id(raw) {
                if seen.insert(gid.clone()) {
                    clean.push(gid);
                }
            }
        }
        let mut out = HashMap::new();
        for chunk in clean.chunks(100) {
            let params = id_map::build_global_id_to_uid_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, chunk);
            let val = self
                .send_socket_command(
                    id_map::CMD_GLOBAL_ID_TO_UID,
                    id_map::SUBCMD_GLOBAL_ID_TO_UID,
                    params,
                )
                .await?;
            contacts::check_socket_json_error(&val)?;
            out.extend(id_map::parse_global_id_map_response(&val));
        }
        Ok(out)
    }

    pub async fn reconcile_id_map(
        &self,
        store: &Arc<crate::store::Store>,
        contacts_data: Option<&Value>,
        allow_socket_lookup: bool,
    ) -> Result<Value, String> {
        let guard = self.inner.id_map_reconcile_lock.lock().await;
        self.reconcile_id_map_locked(&guard, store, contacts_data, allow_socket_lookup)
            .await
    }

    pub async fn try_reconcile_id_map_local(
        &self,
        store: &Arc<crate::store::Store>,
        contacts_data: Option<&Value>,
    ) -> Result<Value, String> {
        match self.inner.id_map_reconcile_lock.try_lock() {
            Ok(guard) => {
                self.reconcile_id_map_locked(&guard, store, contacts_data, false)
                    .await
            }
            Err(_) => Ok(self.inner.id_map.snapshot()),
        }
    }

    async fn reconcile_id_map_locked(
        &self,
        _reconcile_guard: &tokio::sync::MutexGuard<'_, ()>,
        store: &Arc<crate::store::Store>,
        contacts_data: Option<&Value>,
        allow_socket_lookup: bool,
    ) -> Result<Value, String> {
        let start_gen = self.inner.core.lock().unwrap().session_gen;
        let Some(contacts_val) = contacts_data
            .cloned()
            .or_else(|| self.inner.contacts_cache.cached_data())
        else {
            return Ok(self.inner.id_map.snapshot());
        };
        let send2me_id = self
            .session_snapshot()
            .filter(|s| s.send_to_me_id > 0)
            .map(|s| s.send_to_me_id.to_string())
            .unwrap_or_default();
        let (mut mobile_users, mut mobile_groups) =
            id_map::extract_mobile_candidates(&contacts_val, &send2me_id);
        if mobile_users.is_empty() && mobile_groups.is_empty() {
            return Ok(self.inner.id_map.snapshot());
        }

        let store_clone = Arc::clone(store);
        let dir = self.inner.dir.clone();
        let (pc_users, pc_groups, local_mobile_msg_ids) = tokio::task::spawn_blocking(move || {
            let evidences = store_clone
                .pc_thread_evidence(id_map::is_pc_id)
                .map_err(|e| format!("pc_thread_evidence failed: {e}"))?;
            let profile_sync = id_map::load_pc_profile_sync(&dir);
            let profile_names = id_map::load_pc_profile_names(&dir);
            let (pc_users, pc_groups) = id_map::build_pc_entities_from_evidence(
                &evidences,
                &profile_sync,
                &profile_names,
            );
            let local_mobile_msg_ids = store_clone
                .mobile_thread_msg_ids(id_map::is_mobile_id, 500)
                .unwrap_or_default();
            Ok::<_, String>((pc_users, pc_groups, local_mobile_msg_ids))
        })
        .await
        .map_err(|e| format!("reconcile spawn_blocking failed: {e}"))??;

        if self.inner.core.lock().unwrap().session_gen != start_gen {
            return Ok(self.inner.id_map.snapshot());
        }

        if allow_socket_lookup && !pc_groups.is_empty() && !mobile_groups.is_empty() {
            let mapped_group_mobile_ids: HashSet<String> = self
                .inner
                .id_map
                .snapshot()
                .get("entries")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|e| e.get("kind").and_then(Value::as_str) == Some("group"))
                .filter_map(|e| e.get("mobile_id").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let detail_gids = id_map::mobile_groups_needing_detail(
                &contacts_val,
                &mobile_groups,
                &mapped_group_mobile_ids,
                MAX_GROUP_INFO_ENRICH,
            );
            for gid in detail_gids {
                if self.inner.core.lock().unwrap().session_gen != start_gen {
                    return Ok(self.inner.id_map.snapshot());
                }
                match self.get_group_info(gid).await {
                    Ok(detail) => id_map::merge_mobile_group_detail(
                        &detail,
                        &send2me_id,
                        &mut mobile_users,
                        &mut mobile_groups,
                    ),
                    Err(err) if is_fatal_enrich_error(&err) => {
                        break;
                    }
                    Err(_) => {}
                }
            }
        }

        if self.inner.core.lock().unwrap().session_gen != start_gen {
            return Ok(self.inner.id_map.snapshot());
        }

        for mu in &mut mobile_users {
            if let Some(ids) = local_mobile_msg_ids.get(&("user".to_owned(), mu.mobile_id.trim().to_owned())) {
                merge_msg_ids_into(&mut mu.msg_ids, ids, None);
            }
        }
        for mg in &mut mobile_groups {
            if let Some(ids) = local_mobile_msg_ids.get(&("group".to_owned(), mg.mobile_id.trim().to_owned())) {
                merge_msg_ids_into(&mut mg.msg_ids, ids, None);
            }
        }

        let mut socket_gid_to_mobile = HashMap::new();
        if allow_socket_lookup && self.inner.socket.lock().await.is_some() {
            let manual = self.inner.id_map.manual_entries();
            let mobile_gids: HashSet<String> = mobile_users
                .iter()
                .filter_map(|m| m.global_id.as_deref().and_then(id_map::normalize_global_id))
                .collect();
            let mut lookup_gids = Vec::new();
            let mut seen_gids = HashSet::new();
            for pc in &pc_users {
                if manual
                    .iter()
                    .any(|e| e.kind == id_map::IdKind::User && e.pc_id == pc.pc_id)
                {
                    continue;
                }
                if let Some(gid) = pc.global_id.as_deref().and_then(id_map::normalize_global_id) {
                    if !mobile_gids.contains(&gid) && seen_gids.insert(gid.clone()) {
                        lookup_gids.push(gid);
                    }
                }
            }
            if !lookup_gids.is_empty() {
                if let Ok(resolved) = self.resolve_global_ids_to_uids(&lookup_gids).await {
                    socket_gid_to_mobile = resolved;
                    socket_gid_to_mobile.retain(|_, v| id_map::is_mobile_id(v));
                }
            }
        }

        if self.inner.core.lock().unwrap().session_gen != start_gen {
            return Ok(self.inner.id_map.snapshot());
        }

        let verified_entries = self.inner.id_map.verified_entries();
        let manual: Vec<id_map::MappingEntry> = verified_entries
            .iter()
            .filter(|e| e.manual)
            .cloned()
            .collect();
        let preserved_msg_ids: Vec<id_map::MappingEntry> = verified_entries
            .iter()
            .filter(|e| !e.manual && e.source == id_map::MatchSource::MessageIds)
            .cloned()
            .collect();
        let mut defer_user_msg_id_matches = false;
        let mut defer_group_msg_id_matches = false;

        if allow_socket_lookup {
            if !pc_users.is_empty() && !mobile_users.is_empty() {
                defer_user_msg_id_matches = self
                    .enrich_mobile_user_msg_ids(
                        start_gen,
                        &verified_entries,
                        &pc_users,
                        &mut mobile_users,
                        &socket_gid_to_mobile,
                    )
                    .await;
                if self.inner.core.lock().unwrap().session_gen != start_gen {
                    return Ok(self.inner.id_map.snapshot());
                }
            }
            if !pc_groups.is_empty() && !mobile_groups.is_empty() {
                let user_pc_to_mobile: HashMap<String, String> =
                    id_map::reconcile_candidates_with_options(
                        &manual,
                        &preserved_msg_ids,
                        &pc_users,
                        &mobile_users,
                        &[],
                        &[],
                        &socket_gid_to_mobile,
                        crate::auth::now(),
                        id_map::ReconcileOptions {
                            defer_user_msg_id_matches,
                            defer_group_msg_id_matches: false,
                        },
                    )
                    .entries
                    .into_iter()
                    .filter(|e| e.kind == id_map::IdKind::User)
                    .map(|e| (e.pc_id, e.mobile_id))
                    .collect();
                defer_group_msg_id_matches = self
                    .enrich_mobile_group_msg_ids(
                        start_gen,
                        &verified_entries,
                        &pc_groups,
                        &mut mobile_groups,
                        &user_pc_to_mobile,
                    )
                    .await;
                if self.inner.core.lock().unwrap().session_gen != start_gen {
                    return Ok(self.inner.id_map.snapshot());
                }
            }
        } else {
            let (_, user_cands, _) = id_map::select_user_msg_id_targets_capped(
                &verified_entries,
                &pc_users,
                &mobile_users,
                &socket_gid_to_mobile,
                1,
            );
            if !user_cands.is_empty() {
                defer_user_msg_id_matches = true;
            }
            if !pc_groups.is_empty() && !mobile_groups.is_empty() {
                let user_pc_to_mobile: HashMap<String, String> =
                    id_map::reconcile_candidates_with_options(
                        &manual,
                        &preserved_msg_ids,
                        &pc_users,
                        &mobile_users,
                        &[],
                        &[],
                        &socket_gid_to_mobile,
                        crate::auth::now(),
                        id_map::ReconcileOptions {
                            defer_user_msg_id_matches,
                            defer_group_msg_id_matches: false,
                        },
                    )
                    .entries
                    .into_iter()
                    .filter(|e| e.kind == id_map::IdKind::User)
                    .map(|e| (e.pc_id, e.mobile_id))
                    .collect();
                let (_, group_cands, _) = id_map::select_group_msg_id_targets_capped(
                    &verified_entries,
                    &pc_groups,
                    &mobile_groups,
                    &user_pc_to_mobile,
                    1,
                );
                if !group_cands.is_empty() {
                    defer_group_msg_id_matches = true;
                }
            }
        }

        let id_map_store = Arc::clone(&self.inner.id_map);
        let now = crate::auth::now();
        let reconcile_options = id_map::ReconcileOptions {
            defer_user_msg_id_matches,
            defer_group_msg_id_matches,
        };
        let snap = tokio::task::spawn_blocking(move || {
            id_map_store.reconcile_with_latest_manual_with_options(
                &pc_users,
                &mobile_users,
                &pc_groups,
                &mobile_groups,
                &socket_gid_to_mobile,
                now,
                reconcile_options,
            )
        })
        .await
        .map_err(|e| format!("reconcile save spawn_blocking failed: {e}"))??;
        self.on_id_map_changed();
        Ok(snap)
    }

    pub(crate) fn spawn_background_reconcile(
        &self,
        ingress: Arc<crate::ingress::Ingress>,
        data: Value,
    ) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let prev = {
            let core = self.inner.core.lock().unwrap();
            if core.reconnect_stopped
                || core.file.session.as_ref().is_none_or(|s| s.is_expired())
            {
                return;
            }
            if self
                .inner
                .auto_reconcile_task
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|h| !h.is_finished())
            {
                return;
            }
            let expected_gen = core.session_gen;
            let weak: Weak<MobileRuntimeInner> = Arc::downgrade(&self.inner);
            let handle = tokio::spawn(async move {
                let Some(rt_arc) = weak.upgrade() else {
                    return;
                };
                let rt = MobileRuntime { inner: rt_arc };
                let should_run = {
                    let core = rt.inner.core.lock().unwrap();
                    core.session_gen == expected_gen && !core.reconnect_stopped
                };
                if should_run {
                    let _ = rt.reconcile_id_map(&ingress.store, Some(&data), true).await;
                }
                let core = rt.inner.core.lock().unwrap();
                if core.session_gen == expected_gen {
                    *rt.inner.auto_reconcile_task.lock().unwrap() = None;
                }
            });
            self.inner.auto_reconcile_task.lock().unwrap().replace(handle)
        };
        if let Some(prev) = prev {
            prev.abort();
        }
    }

    pub(crate) fn file_inbox(
        &self,
        dir: &std::path::Path,
        endpoints: crate::zalo::http::ZaloEndpoints,
    ) -> Option<Arc<crate::zalo::file_inbox::FileInbox>> {
        let session = self.session_snapshot().filter(|s| !s.is_expired())?;
        let own = self.routing_uid().unwrap_or_else(|| session.uid.to_string());
        let mut slot = self.inner.file_inbox.lock().unwrap();
        if let Some((cached_own, inbox)) = slot.as_ref()
            && cached_own == &own
        {
            return Some(Arc::clone(inbox));
        }
        let raw_cookie = format!("session_key={}", session.session_key);
        let cookie = if raw_cookie.bytes().all(|b| b >= 0x20 && b != 0x7f) {
            raw_cookie
        } else {
            String::new()
        };
        let inbox = Arc::new(crate::zalo::file_inbox::FileInbox::new(
            dir,
            &own,
            endpoints,
            &cookie,
            UA_UX_HTTP,
            Arc::clone(&self.inner.chat_valid),
        ));
        *slot = Some((own, Arc::clone(&inbox)));
        Some(inbox)
    }

    pub(crate) fn start_retention_worker(
        &self,
        dir: &std::path::Path,
        endpoints: crate::zalo::http::ZaloEndpoints,
    ) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let expected_gen: u64 = {
            let core = self.inner.core.lock().unwrap();
            if core.reconnect_stopped || core.file.session.as_ref().is_none_or(|s| s.is_expired()) {
                return;
            }
            core.session_gen
        };
        if self
            .inner
            .retention_task
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|h| !h.is_finished())
        {
            return;
        }
        let hooks = self.inner.chat_hooks.lock().unwrap().clone();
        let Some(hooks) = hooks else { return; };
        let Ok(ingress) = self.configure_chat(dir, hooks) else { return; };
        let Some(inbox) = self.file_inbox(dir, endpoints) else { return; };
        let store = Arc::clone(&ingress.store);
        let valid = Arc::clone(&self.inner.chat_valid);
        let rt_weak: Weak<MobileRuntimeInner> = Arc::downgrade(&self.inner);
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut ticker = tokio::time::interval(Duration::from_secs(300));
            let mut tick_count: u64 = 0;
            loop {
                ticker.tick().await;
                if !valid.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let run_retention = tick_count % 12 == 0;
                tick_count = tick_count.wrapping_add(1);
                let st = Arc::clone(&store);
                let ib = Arc::clone(&inbox);
                let _ = tokio::task::spawn_blocking(move || {
                    let now = crate::auth::now();
                    let _ = st.purge_expired_zalo_ttl_if_enabled(now);
                    if run_retention {
                        let _ = st.prune(now);
                        ib.apply_policy(&st.retention());
                    }
                })
                .await;
                if !cfg!(test)
                    && let Some(rt_inner) = rt_weak.upgrade()
                {
                    let _ = sync_auto_delete_chat_inner(&rt_inner, expected_gen, false).await;
                }
            }
        });
        if let Some(prev) = self.inner.retention_task.lock().unwrap().replace(handle) {
            prev.abort();
        }
    }

    pub(crate) fn start_file_download_worker(
        &self,
        dir: &std::path::Path,
        endpoints: crate::zalo::http::ZaloEndpoints,
    ) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        {
            let core = self.inner.core.lock().unwrap();
            if core.reconnect_stopped || core.file.session.as_ref().is_none_or(|s| s.is_expired()) {
                return;
            }
        }
        let Some(inbox) = self.file_inbox(dir, endpoints) else { return; };
        let mut task_guard = self.inner.file_download_task.lock().unwrap();
        if task_guard
            .as_ref()
            .is_some_and(|h| !h.is_finished())
            && self.inner.chat_file_downloads.lock().unwrap().is_some()
        {
            return;
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel::<crate::zalo::file_inbox::Attachment>(32);
        self.set_chat_file_downloads(Some(tx));
        let valid = Arc::clone(&self.inner.chat_valid);
        let handle = tokio::spawn(async move {
            while let Some(file) = rx.recv().await {
                if !valid.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let _ = inbox.download(file).await;
            }
        });
        if let Some(prev) = task_guard.replace(handle) {
            prev.abort();
        }
    }

    pub fn recall_queue(&self) -> Arc<crate::zalo::recall::RecallQueue> {
        Arc::clone(&self.inner.recall)
    }

    pub(crate) fn start_recall_worker(&self, dir: &std::path::Path, poll_interval: Duration) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        {
            let core = self.inner.core.lock().unwrap();
            if core.reconnect_stopped || core.file.session.as_ref().is_none_or(|s| s.is_expired()) {
                return;
            }
        }
        if self
            .inner
            .recall_task
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|h| !h.is_finished())
        {
            return;
        }
        let needs_ingress = self.inner.chat_ingress.lock().unwrap().is_none();
        if needs_ingress {
            let hooks = self.inner.chat_hooks.lock().unwrap().clone();
            if let Some(hooks) = hooks {
                let _ = self.configure_chat(dir, hooks);
            }
        }
        let weak: Weak<MobileRuntimeInner> = Arc::downgrade(&self.inner);
        let recall = Arc::clone(&self.inner.recall);
        let valid = Arc::clone(&self.inner.chat_valid);
        let poll = if poll_interval.is_zero() {
            Duration::from_secs(1)
        } else {
            poll_interval
        };
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(poll);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                if !valid.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                if inner.core.lock().unwrap().reconnect_stopped {
                    break;
                }
                let rt = MobileRuntime { inner };
                let _ = recall
                    .run_due(move |item| {
                        let rt = MobileRuntime {
                            inner: Arc::clone(&rt.inner),
                        };
                        async move { execute_mobile_recall_undo(&rt, &item).await }
                    })
                    .await;
            }
        });
        if let Some(prev) = self.inner.recall_task.lock().unwrap().replace(handle) {
            prev.abort();
        }
    }

    pub fn expected_mobile_uid(&self) -> Option<i64> {
        self.inner.core.lock().unwrap().expected_mobile_uid
    }

    pub fn set_account_uid_hint(&self, uid: Option<String>) {
        let cleaned = uid.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let mut core = self.inner.core.lock().unwrap();
        if cleaned.is_some() {
            core.mobile_uid_pinned = true;
        }
        core.account_uid_hint = cleaned;
    }

    pub(crate) fn login_snapshot(&self) -> MobileStateFile {
        self.inner.core.lock().unwrap().file.clone()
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
        let (
            account_uid,
            pending_otp,
            reconnect_tripped,
            last_error,
            connected,
            device_ready,
            device_profile,
            session_fields,
        ) = {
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
            let device_profile = core.file.device.as_ref().map(|d| d.profile().as_str());
            let session_fields = core.file.session.as_ref().map(|s| {
                (
                    s.uid,
                    mask_id(s.uid),
                    s.display_name.clone(),
                    s.avatar_url.clone(),
                    s.expired_code,
                    s.expired_reason.clone(),
                    s.has_valid_key_set(),
                )
            });
            (
                account_uid,
                pending_otp,
                reconnect_tripped,
                last_error,
                connected,
                device_ready,
                device_profile,
                session_fields,
            )
        };
        let t = self.inner.telemetry.lock().unwrap().clone();
        let last_event_ago = t
            .last_event_at
            .map(|ts| (crate::auth::now() - ts).max(0.0) as u64);

        if let Some((
            uid,
            uid_masked,
            display_name,
            avatar_url,
            expired_code,
            expired_reason,
            has_key_set,
        )) = session_fields
        {
            MobileStatus {
                logged_in: true,
                connected,
                uid: Some(uid),
                uid_masked: Some(uid_masked),
                account_uid,
                display_name,
                avatar_url,
                expired_code,
                expired_reason,
                has_key_set,
                device_ready,
                device_profile,
                pending_otp,
                reconnect_tripped,
                last_error,
                reconnects: t.reconnects,
                last_close_reason: t.last_close_reason,
                last_event_ago,
                chat_frames_received: t.chat_frames_received,
                chat_frames_ingested: t.chat_frames_ingested,
                chat_messages_saved: t.chat_messages_saved,
                chat_messages_duplicate: t.chat_messages_duplicate,
                chat_frames_skipped: t.chat_frames_skipped,
                chat_ingest_errors: t.chat_ingest_errors,
                chat_ack_errors: t.chat_ack_errors,
                chat_pull_errors: t.chat_pull_errors,
                offline_pages_pulled: t.offline_pages_pulled,
                voip_signals_received: t.voip_signals_received,
                voip_signals_handled: t.voip_signals_handled,
                voip_ack_errors: t.voip_ack_errors,
                last_ingest_error: t.last_error,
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
                device_profile,
                pending_otp,
                reconnect_tripped,
                last_error,
                reconnects: t.reconnects,
                last_close_reason: t.last_close_reason,
                last_event_ago,
                chat_frames_received: t.chat_frames_received,
                chat_frames_ingested: t.chat_frames_ingested,
                chat_messages_saved: t.chat_messages_saved,
                chat_messages_duplicate: t.chat_messages_duplicate,
                chat_frames_skipped: t.chat_frames_skipped,
                chat_ingest_errors: t.chat_ingest_errors,
                chat_ack_errors: t.chat_ack_errors,
                chat_pull_errors: t.chat_pull_errors,
                offline_pages_pulled: t.offline_pages_pulled,
                voip_signals_received: t.voip_signals_received,
                voip_signals_handled: t.voip_signals_handled,
                voip_ack_errors: t.voip_ack_errors,
                last_ingest_error: t.last_error,
            }
        }
    }

    pub fn receive_status_json(&self, fallback_hooks: &crate::webhooks::Webhooks) -> Value {
        let st = self.status();
        let reconnect_stopped = self.inner.core.lock().unwrap().reconnect_stopped;
        let t = self.inner.telemetry.lock().unwrap().clone();
        let chat_ingress = self.chat_ingress();
        let chat_valid = self.inner.chat_valid.load(std::sync::atomic::Ordering::Acquire);
        let now = crate::auth::now();

        let hooks = chat_ingress
            .as_ref()
            .map(|i| Arc::clone(&i.hooks))
            .or_else(|| self.inner.chat_hooks.lock().unwrap().clone());
        let hooks_ref = hooks.as_deref().unwrap_or(fallback_hooks);
        let webhook_dropped = hooks_ref.dropped.load(std::sync::atomic::Ordering::Relaxed);
        let webhook_delivered = hooks_ref.delivered.load(std::sync::atomic::Ordering::Relaxed);
        let webhook_failed = hooks_ref.failed.load(std::sync::atomic::Ordering::Relaxed);
        let webhook_last_deliveries = hooks_ref.last_deliveries();

        let expired = st.expired_code.is_some();
        let logged_in_active = st.logged_in && !expired;
        let connected = logged_in_active && st.connected;
        let reconnecting =
            logged_in_active && !connected && !st.reconnect_tripped && !reconnect_stopped;
        let receive_valid =
            logged_in_active && chat_valid && (connected || chat_ingress.is_some());

        let sync_state = if connected {
            "running"
        } else if expired {
            "auth_failed"
        } else if reconnecting {
            "backoff"
        } else if logged_in_active && st.reconnect_tripped {
            "stopped"
        } else {
            "idle"
        };
        let ctrl_state = sync_state;

        let sync_error = if expired {
            st.expired_reason
                .clone()
                .or_else(|| st.last_error.clone())
                .unwrap_or_else(|| "session_expired".to_owned())
        } else if !connected {
            st.last_error
                .clone()
                .or_else(|| t.last_error.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let ctrl_error = if expired {
            sync_error.clone()
        } else {
            String::new()
        };

        let ws_state = if connected {
            "connected"
        } else if expired {
            "disabled"
        } else if reconnecting {
            "backoff"
        } else {
            "off"
        };

        let mut events_map = serde_json::Map::new();
        for (cmd, count) in &t.cmd_counts {
            events_map.insert(cmd.to_string(), json!(count));
        }
        let connected_for = if connected {
            t.connected_at
                .map(|c| (now - c).max(0.0) as u64)
                .unwrap_or(0_u64)
        } else {
            0_u64
        };
        let last_close = t
            .last_close_reason
            .as_ref()
            .map(|reason| json!({"code": 0, "reason": reason, "at": t.last_close_at}));

        let ws = json!({
            "state": ws_state,
            "active": connected,
            "connected_for": connected_for,
            "events": Value::Object(events_map),
            "events_total": t.chat_frames_received + t.voip_signals_received,
            "routed": { "sync": t.chat_frames_ingested, "ctrl": t.voip_signals_handled },
            "decode_errors": t.chat_ingest_errors,
            "reconnects": t.reconnects,
            "deaf_reconnects": 0_u64,
            "duplicates": t.chat_messages_duplicate,
            "kicked": false,
            "last_close": last_close,
            "last_error": sync_error,
            "last_event_ago": st.last_event_ago,
            "ping_seconds": 18.0_f64,
        });

        let last_session_end = if expired {
            Some(json!({
                "t": t.last_close_at.unwrap_or(now),
                "kind": "session_end",
                "detail": st.expired_reason.as_deref().unwrap_or("session_expired"),
            }))
        } else {
            None
        };
        let last_transport_end = t.last_close_reason.as_ref().map(|r| {
            json!({
                "t": t.last_close_at.unwrap_or(now),
                "kind": "session_transport",
                "detail": r,
            })
        });

        let health = json!({
            "started_at": t.started_at,
            "events": [],
            "counts": {
                "chat_frames_received": t.chat_frames_received,
                "chat_frames_ingested": t.chat_frames_ingested,
                "chat_messages_saved": t.chat_messages_saved,
                "chat_messages_duplicate": t.chat_messages_duplicate,
                "chat_frames_skipped": t.chat_frames_skipped,
                "chat_ingest_errors": t.chat_ingest_errors,
                "chat_ack_errors": t.chat_ack_errors,
                "chat_pull_errors": t.chat_pull_errors,
                "offline_pages_pulled": t.offline_pages_pulled,
                "voip_signals_received": t.voip_signals_received,
                "voip_signals_handled": t.voip_signals_handled,
                "voip_ack_errors": t.voip_ack_errors,
            },
            "last_session_end": last_session_end,
            "session_type": "mobile",
            "last_transport_end": last_transport_end,
            "last_login": Value::Null,
            "receive_valid": receive_valid,
            "webhook_dropped": webhook_dropped,
            "webhook_delivered": webhook_delivered,
            "webhook_failed": webhook_failed,
            "webhook_last_deliveries": webhook_last_deliveries,
            "chat_frames_received": t.chat_frames_received,
            "chat_frames_ingested": t.chat_frames_ingested,
            "chat_messages_saved": t.chat_messages_saved,
            "chat_messages_duplicate": t.chat_messages_duplicate,
            "chat_frames_skipped": t.chat_frames_skipped,
            "chat_ingest_errors": t.chat_ingest_errors,
            "chat_ack_errors": t.chat_ack_errors,
            "chat_pull_errors": t.chat_pull_errors,
            "offline_pages_pulled": t.offline_pages_pulled,
            "voip_signals_received": t.voip_signals_received,
            "voip_signals_handled": t.voip_signals_handled,
            "voip_ack_errors": t.voip_ack_errors,
            "last_ingest_error": t.last_error,
        });

        json!({
            "sync": sync_state,
            "sync_error": sync_error,
            "ctrl": ctrl_state,
            "ctrl_error": ctrl_error,
            "ws": ws,
            "health": health,
        })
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
        self.login_password_with_profile(phone, password, captcha_token, None)
            .await
    }

    /// Như `login_password` nhưng cho chọn hồ sơ thiết bị khai với Zalo. `None` = giữ nguyên
    /// danh tính thiết bị đã lưu (mặc định iPhone như trước đây).
    pub async fn login_password_with_profile(
        &self,
        phone: &str,
        password: &str,
        captcha_token: Option<&str>,
        profile: Option<DeviceProfile>,
    ) -> Result<LoginOutcome, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        self.login_password_with_client_profile(&client, phone, password, captcha_token, profile)
            .await
    }

    pub(crate) async fn login_password_with_client(
        &self,
        client: &MobileLoginClient,
        phone: &str,
        password: &str,
        captcha_token: Option<&str>,
    ) -> Result<LoginOutcome, MobileError> {
        self.login_password_with_client_profile(client, phone, password, captcha_token, None)
            .await
    }

    pub(crate) async fn login_password_with_client_profile(
        &self,
        client: &MobileLoginClient,
        phone: &str,
        password: &str,
        captcha_token: Option<&str>,
        profile: Option<DeviceProfile>,
    ) -> Result<LoginOutcome, MobileError> {
        let (start_gen, mut device) = self.ensure_or_init_device()?;
        if let Some(profile) = profile {
            device.apply_profile(profile, now_ms())?;
        }
        let (outcome, challenge) = client
            .login_password(&mut device, phone, password, captcha_token)
            .await?;
        *self.inner.captcha_pending.lock().unwrap() = match &outcome {
            LoginOutcome::CaptchaRequired { captcha, .. } => Some(CaptchaPending {
                challenge: captcha.clone(),
                cookies: Vec::new(),
                created_at: crate::auth::now(),
            }),
            _ => None,
        };

        self.persist_login_step(start_gen, device, &outcome, challenge, false)
            .await?;
        Ok(outcome)
    }

    /// Captcha đang chờ (còn hạn 15 phút — cookie app đặt max-age 900000 ms).
    pub fn captcha_pending(&self) -> Option<CaptchaPending> {
        let g = self.inner.captcha_pending.lock().unwrap();
        g.as_ref().filter(|c| crate::auth::now() - c.created_at < 900.0).cloned()
    }

    /// Ghi cookie máy chủ Captcha vừa đặt (proxy), để lượt sau gửi lại như webview.
    pub fn captcha_remember_cookies(&self, set: &[(String, String)]) {
        if let Some(c) = self.inner.captcha_pending.lock().unwrap().as_mut() {
            for (k, v) in set {
                c.cookies.retain(|(n, _)| n != k);
                if c.cookies.len() < 40 {
                    c.cookies.push((k.clone(), v.clone()));
                }
            }
        }
    }

    pub fn captcha_clear(&self) {
        *self.inner.captcha_pending.lock().unwrap() = None;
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

    /// Snapshot và so sánh toàn bộ challenge để không ghi token vào phiên thay thế.
    pub async fn secure_2fa(&self, method: Option<i32>, code: Option<&str>) -> Result<Value, MobileError> {
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        let (generation, mut challenge) = {
            let core = self.inner.core.lock().unwrap();
            (core.session_gen, core.pending_challenge.clone().ok_or_else(||
                MobileError::InvalidArgument("Không có phiên xác minh; hãy đăng nhập lại".into()))?)
        };
        let original = serde_json::to_value(&challenge).map_err(|e| MobileError::Storage(e.to_string()))?;
        let result = match (method, code) {
            (None, _) => json!({"methods": client.fetch_2fa_methods(&challenge).await?}),
            (Some(n), None) => {
                client.select_2fa_method(&challenge, n).await?;
                json!({"selected": true})
            }
            (Some(n), Some(code)) => {
                client.verify_2fa_code(&mut challenge, n, code).await?;
                json!({"verified": true})
            }
        };
        let mut core = self.inner.core.lock().unwrap();
        let current = core.pending_challenge.as_ref().and_then(|ch| serde_json::to_value(ch).ok());
        if core.session_gen != generation || current.as_ref() != Some(&original) {
            return Err(MobileError::SafetyGate("Phiên xác minh đã thay đổi; hãy thử lại".into()));
        }
        if code.is_some() { core.pending_challenge = Some(challenge); }
        Ok(result)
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
        let (start_gen, session, existing_token, client) = {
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
            (core.session_gen, sec, ch.verify_qr_token.clone(), client.for_challenge(ch)?)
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
        let (start_gen, session, qr_token, client) = {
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
            (core.session_gen, sec, tok, client.for_challenge(ch)?)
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
        let (start_gen, session, client) = {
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
            (core.session_gen, sec, client.for_challenge(ch)?)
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

        let (start_gen, session, question_type, client) = {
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
            (core.session_gen, sec, qtype, client.for_challenge(ch)?)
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
        let (snapshot, preserve_disk_session) = {
            let core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen || core.pending_challenge.is_none() {
                return Err(MobileError::SafetyGate(
                    "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc yêu cầu OTP".into(),
                ));
            }
            let mut snap = core.file.clone();
            snap.device = Some(device.clone());
            snap.updated_at_ms = now_ms();
            (snap, core.preserve_disk_session)
        };
        if !preserve_disk_session {
            self.inner.store.save_async(&snapshot).await?;
        }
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
            LoginOutcome::Authenticated { .. }
            | LoginOutcome::SecureVerification { .. }
            | LoginOutcome::CaptchaRequired { .. } => None,
            LoginOutcome::OtpRequired { .. } | LoginOutcome::Rejected { .. } => Some(challenge),
        };
        self.persist_login_step(start_gen, device, &outcome, next_challenge, true)
            .await?;
        Ok(outcome)
    }

    /// Stop socket, keepalive and reconnect without touching the saved session.
    pub async fn pause(&self) {
        let (old_sock, old_calls) = {
            let _store_guard = self.inner.store_lock.lock().await;
            let mut socket = self.inner.socket.lock().await;
            let mut core = self.inner.core.lock().unwrap();
            core.session_gen = core.session_gen.wrapping_add(1);
            core.reconnect_stopped = true;
            core.connected = false;
            core.auto_reconciled_gen = None;
            *self.inner.auto_delete_sync_state.lock().unwrap() = AutoDeleteSyncState::default();
            self.inner.chat_valid.store(false, std::sync::atomic::Ordering::Release);
            let old_calls = self.inner.call_service.lock().unwrap().take();
            if let Some(task) = self.inner.reconnect_task.lock().unwrap().take() { task.abort(); }
            if let Some(task) = self.inner.push_task.lock().unwrap().take() { task.abort(); }
            if let Some(task) = self.inner.chat_task.lock().unwrap().take() { task.abort(); }
            if let Some(task) = self.inner.voip_task.lock().unwrap().take() { task.abort(); }
            if let Some(task) = self.inner.retention_task.lock().unwrap().take() { task.abort(); }
            if let Some(task) = self.inner.file_download_task.lock().unwrap().take() { task.abort(); }
            if let Some(task) = self.inner.auto_reconcile_task.lock().unwrap().take() { task.abort(); }
            if let Some(task) = self.inner.recall_task.lock().unwrap().take() { task.abort(); }
            let old_sock = socket.take().map(|active| active.sock);
            (old_sock, old_calls)
        };
        *self.inner.chat_autoreply.lock().unwrap() = None;
        *self.inner.chat_file_downloads.lock().unwrap() = None;
        if let Some(ing) = self.chat_ingress() {
            ing.clear_autoreply();
            ing.set_file_downloads(None);
            ing.clear_call_service();
        }
        if let Some(calls) = old_calls {
            calls.shutdown();
        }
        if let Some(sock) = old_sock {
            sock.close_with_reason("paused");
            self.inner.record_socket_closed("paused", &[]);
        }
    }

    pub(crate) fn disable_background(&self) {
        let (voip_task, auto_reconcile_task) = {
            let mut core = self.inner.core.lock().unwrap();
            core.reconnect_stopped = true;
            let voip_task = self.inner.voip_task.lock().unwrap().take();
            let auto_reconcile_task = self.inner.auto_reconcile_task.lock().unwrap().take();
            (voip_task, auto_reconcile_task)
        };
        if let Some(task) = voip_task {
            task.abort();
        }
        if let Some(task) = auto_reconcile_task {
            task.abort();
        }
    }

    pub(crate) fn resume(&self) {
        self.inner.chat_valid.store(true, std::sync::atomic::Ordering::Release);
        self.inner.core.lock().unwrap().reconnect_stopped = false;
        self.start_background();
    }

    pub async fn logout(&self) -> Result<(), MobileError> {
        let _store_guard = self.inner.store_lock.lock().await;
        let (logout_gen, old_sock, old_calls) = {
            let mut sock_guard = self.inner.socket.lock().await;
            let mut core = self.inner.core.lock().unwrap();
            let logout_gen = core.session_gen.wrapping_add(1);
            core.session_gen = logout_gen;
            core.reconnect_stopped = true;
            core.connected = false;
            core.auto_reconciled_gen = None;
            *self.inner.auto_delete_sync_state.lock().unwrap() = AutoDeleteSyncState::default();
            core.notifications.clear();
            core.pending_challenge = None;
            core.last_error = None;
            let old_uid = core.file.session.as_ref().map(|s| s.uid);
            core.file.session = None;
            if let Some(uid) = old_uid {
                cloud_sync::clear_cloud_viewer_cache_for_uid(&uid.to_string());
                chat::clear_chat_theme_catalog_cache_for_uid(uid);
            }
            if !core.mobile_uid_pinned {
                core.expected_mobile_uid = None;
            }
            core.file.updated_at_ms = now_ms();
            self.inner.chat_valid.store(false, std::sync::atomic::Ordering::Release);
            *self.inner.chat_ingress.lock().unwrap() = None;
            let old_calls = self.inner.call_service.lock().unwrap().take();
            *self.inner.file_inbox.lock().unwrap() = None;
            self.inner.contacts_cache.clear();
            self.inner.contact_book.clear();
            *self.inner.captcha_pending.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *self.inner.last_service_map_attempt_ms.lock().unwrap_or_else(|e| e.into_inner()) = 0;
            self.inner.reconnect_supervisor.lock().unwrap().trip("logged_out");
            if let Some(h) = self.inner.reconnect_task.lock().unwrap().take() {
                h.abort();
            }
            if let Some(h) = self.inner.push_task.lock().unwrap().take() {
                h.abort();
            }
            if let Some(h) = self.inner.chat_task.lock().unwrap().take() { h.abort(); }
            if let Some(h) = self.inner.voip_task.lock().unwrap().take() { h.abort(); }
            if let Some(h) = self.inner.retention_task.lock().unwrap().take() { h.abort(); }
            if let Some(h) = self.inner.file_download_task.lock().unwrap().take() { h.abort(); }
            if let Some(h) = self.inner.auto_reconcile_task.lock().unwrap().take() { h.abort(); }
            if let Some(h) = self.inner.recall_task.lock().unwrap().take() { h.abort(); }
            let old_sock = sock_guard.take().map(|a| a.sock);
            (logout_gen, old_sock, old_calls)
        };
        *self.inner.chat_autoreply.lock().unwrap() = None;
        *self.inner.chat_file_downloads.lock().unwrap() = None;
        if let Some(calls) = old_calls {
            calls.shutdown();
        }
        if let Some(sock) = old_sock {
            sock.close_with_reason("logged_out");
            self.inner.record_socket_closed("logged_out", &[]);
        }
        let cleared = self.inner.store.clear_session_keep_device_async().await?;
        let _ = tokio::fs::remove_file(self.inner.dir.join("mobile_contacts_cache.json")).await;
        {
            let mut core = self.inner.core.lock().unwrap();
            if core.session_gen == logout_gen {
                core.file = cleared;
                core.preserve_disk_session = false;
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
        self.send_socket_command_with_meta_timeout(
            cmd,
            sub_cmd,
            params,
            Duration::from_secs(15),
        )
        .await
    }

    pub async fn send_socket_command_with_meta_timeout(
        &self,
        cmd: i16,
        sub_cmd: i8,
        params: Vec<u8>,
        timeout: Duration,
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

        match sock.send_command(cmd, sub_cmd, &params, timeout).await {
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
                sock.close_with_reason("invalid_session_key");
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
                self.inner.record_socket_closed("invalid_session_key", &[]);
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
                            .send_command(cmd, sub_cmd, &params, timeout)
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

    pub async fn send_heartbeat(&self) -> Result<u32, MobileError> {
        self.ensure_connected().await?;
        let active = self
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::Transport("Socket chưa sẵn sàng".into()))?;
        active.sock.send_heartbeat().await
    }

    pub fn http_client(&self) -> Result<reqwest::Client, MobileError> {
        build_http_client(Some(&self.inner.proxy_path))
    }

    pub fn streaming_http_client(&self) -> Result<reqwest::Client, MobileError> {
        login::build_streaming_http_client(Some(&self.inner.proxy_path))
    }

    #[cfg(test)]
    pub(crate) fn set_service_map_mirrors_for_test(&self, mirrors: Vec<String>) {
        *self.inner.service_map_mirrors_override.lock().unwrap() = Some(mirrors);
    }

    pub async fn sync_service_map(&self, force: bool) -> Result<bool, MobileError> {
        let (expected_gen, _) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        sync_service_map_inner(&self.inner, expected_gen, force).await
    }

    pub async fn sync_auto_delete_chat(&self, force: bool) -> Result<bool, MobileError> {
        let (expected_gen, _) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        sync_auto_delete_chat_inner(&self.inner, expected_gen, force).await
    }

    pub fn mark_auto_delete_synced(&self, expected_gen: u64) {
        let still_valid = {
            let core = self.inner.core.lock().unwrap();
            core.session_gen == expected_gen
                && !core.reconnect_stopped
                && core.file.session.as_ref().is_some_and(|s| !s.is_expired())
        };
        if !still_valid {
            return;
        }
        let now = now_ms();
        let mut st = self.inner.auto_delete_sync_state.lock().unwrap();
        st.session_gen = expected_gen;
        st.last_synced_ms = now;
        st.last_attempt_ms = now;
    }

    #[cfg(test)]
    pub(crate) fn set_auto_delete_sync_timestamps_for_test(
        &self,
        session_gen: u64,
        last_synced_ms: i64,
        last_attempt_ms: i64,
    ) {
        *self.inner.auto_delete_sync_state.lock().unwrap() = AutoDeleteSyncState {
            session_gen,
            last_synced_ms,
            last_attempt_ms,
        };
    }

    pub async fn ensure_service_map_ready(
        &self,
        expected_gen: u64,
        session: MobileSession,
    ) -> Result<MobileSession, MobileError> {
        let current_matching = || {
            self.session_with_gen()
                .filter(|(g, s)| *g == expected_gen && !s.is_expired())
                .map(|(_, s)| s)
                .ok_or_else(|| {
                    MobileError::SafetyGate(
                        "Phiên Điện thoại đã thay đổi trong lúc đồng bộ bảng máy chủ".into(),
                    )
                })
        };
        if !session.needs_service_map_sync(now_ms()) {
            return current_matching();
        }
        let latest = current_matching()?;
        if !latest.needs_service_map_sync(now_ms()) {
            return Ok(latest);
        }
        #[cfg(test)]
        {
            let has_override = self
                .inner
                .service_map_mirrors_override
                .lock()
                .unwrap()
                .is_some();
            let has_loopback_register = latest
                .resolved_service_hosts(&["register_talk_m_s", "register_talk_m", "register"], &[])
                .iter()
                .any(|u| service_map::is_loopback_http_url(u));
            if !has_override && !has_loopback_register {
                return Ok(latest);
            }
        }
        let sync_res = sync_service_map_inner(&self.inner, expected_gen, false).await;
        log_service_map_sync("trước khi tải lên", &sync_res);
        match sync_res {
            Err(MobileError::SessionExpired { code, message }) => {
                Err(MobileError::SessionExpired { code, message })
            }
            _ => current_matching(),
        }
    }

    pub async fn fetch_remote_settings(&self, keys_lv0: &[&str]) -> Result<Value, MobileError> {
        let (session_gen, session) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        match client.fetch_remote_settings(&session, keys_lv0).await {
            Ok(v) => Ok(v),
            Err(MobileError::SessionExpired { code, message }) => {
                mark_session_expired_inner(&self.inner, code, &message, Some(session_gen)).await;
                Err(MobileError::SessionExpired { code, message })
            }
            Err(e) => Err(e),
        }
    }

    pub async fn fetch_mobile_friends(&self) -> Result<Vec<Value>, MobileError> {
        let (session_gen, session) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        let client = MobileLoginClient::new(Some(&self.inner.proxy_path))?;
        match client.fetch_mobile_friends(&session).await {
            Ok(v) => Ok(v),
            Err(MobileError::SessionExpired { code, message }) => {
                mark_session_expired_inner(&self.inner, code, &message, Some(session_gen)).await;
                Err(MobileError::SessionExpired { code, message })
            }
            Err(e) => Err(e),
        }
    }

    fn active_session_with_gen(&self) -> Result<(u64, MobileSession), MobileError> {
        let (start_gen, session) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        if session.is_expired() {
            return Err(MobileError::SessionExpired {
                code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
                message: session
                    .expired_reason
                    .clone()
                    .unwrap_or_else(|| "Phiên Điện thoại đã hết hạn".into()),
            });
        }
        Ok((start_gen, session))
    }

    async fn post_mfetch_payload(
        &self,
        start_gen: u64,
        session: &MobileSession,
        device: Option<&MobileDeviceIdentity>,
        client: &reqwest::Client,
        hosts: &[String],
        path: &str,
        payload: &Value,
    ) -> Result<Value, MobileError> {
        match personal::http_post_encrypted_hosts(client, session, device, hosts, path, payload)
            .await
        {
            Ok(val) => Ok(val),
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired_for_gen(start_gen, code, &message)
                    .await;
                Err(MobileError::SessionExpired { code, message })
            }
            Err(e) => Err(e),
        }
    }

    pub async fn fetch_cloud_history_page(
        &self,
        target_id: i32,
        last_cli_msg_id: i64,
        last_global_msg_id: i64,
        user_type: u8,
        is_old: bool,
        load_type: u8,
        source: u8,
    ) -> Result<msg_ops::CloudHistoryPage, MobileError> {
        let params = msg_ops::build_group_cloud_msg_params(
            target_id,
            last_cli_msg_id,
            last_global_msg_id,
            user_type,
            load_type,
            source,
        )?;
        let cmd = if is_old {
            msg_ops::CMD_GROUP_CLOUD_MSG_OLD
        } else {
            msg_ops::CMD_GROUP_CLOUD_MSG
        };
        let resp = match self
            .send_socket_command_with_meta(cmd, msg_ops::SUBCMD_GROUP_CLOUD_MSG, params)
            .await
        {
            Ok(resp) => resp,
            Err(MobileError::Server { code: -69, .. }) => {
                return Ok(msg_ops::CloudHistoryPage {
                    has_more: false,
                    error_code: -69,
                    ..Default::default()
                });
            }
            Err(e) => return Err(e),
        };
        let val = resp.value;
        if val.get("e").and_then(|v| v.as_i64()) == Some(-69) {
            return Ok(msg_ops::CloudHistoryPage {
                has_more: false,
                error_code: -69,
                ..Default::default()
            });
        }
        match contacts::check_socket_json_error(&val) {
            Ok(()) => {}
            Err(MobileError::Server { code: -69, .. }) => {
                return Ok(msg_ops::CloudHistoryPage {
                    has_more: false,
                    error_code: -69,
                    ..Default::default()
                });
            }
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired_for_gen(resp.session_gen, code, &message)
                    .await;
                return Err(MobileError::SessionExpired { code, message });
            }
            Err(e) => return Err(e),
        }
        let mut page = msg_ops::parse_cloud_history_page(&val);
        if page.error_code == -69 {
            page.has_more = false;
        }
        Ok(page)
    }

    pub async fn fetch_group_cloud_history_page(
        &self,
        group_id: i32,
        last_cli_msg_id: i64,
        last_global_msg_id: i64,
        is_old: bool,
        load_type: u8,
        source: u8,
    ) -> Result<msg_ops::CloudHistoryPage, MobileError> {
        self.fetch_cloud_history_page(
            group_id,
            last_cli_msg_id,
            last_global_msg_id,
            msg_ops::CLOUD_USER_TYPE_GROUP,
            is_old,
            load_type,
            source,
        )
        .await
    }

    pub async fn fetch_group_mfetch_page(
        &self,
        range: &msg_ops::MfetchGroupRange,
    ) -> Result<Value, MobileError> {
        let (start_gen, session) = self.active_session_with_gen()?;
        let device = self.login_snapshot().device;
        let client = self.http_client()?;
        let hosts = svc_common::resolve_mfetch_hosts(&session)?;
        let payload = msg_ops::build_mfetch_payload(std::slice::from_ref(range))?;
        self.post_mfetch_payload(
            start_gen,
            &session,
            device.as_ref(),
            &client,
            &hosts,
            "/api/cm/mfetch",
            &payload,
        )
        .await
    }

    pub async fn fetch_groups_preload(&self, group_ids: &[i64]) -> Result<Value, MobileError> {
        let (start_gen, session) = self.active_session_with_gen()?;
        let device = self.login_snapshot().device;
        let client = self.http_client()?;
        let hosts = svc_common::resolve_mfetch_hosts(&session)?;
        let payload = msg_ops::build_preload_groups_payload(group_ids)?;
        self.post_mfetch_payload(
            start_gen,
            &session,
            device.as_ref(),
            &client,
            &hosts,
            "/api/preload",
            &payload,
        )
        .await
    }

    pub async fn fetch_my_cloud_history_page(
        &self,
        last_cli_msg_id: i64,
        last_global_msg_id: i64,
        tracking_source: i32,
    ) -> Result<msg_ops::CloudHistoryPage, MobileError> {
        let (start_gen, mut session) = self.active_session_with_gen()?;
        if !session.service_hosts.contains_key("fe_mc") && session.femc_host == DEFAULT_FEMC_HOST {
            session = self.ensure_service_map_ready(start_gen, session).await?;
        }
        let device = self.login_snapshot().device;
        let client = self.http_client()?;
        let hosts = svc_common::resolve_femc_hosts(&session)?;
        let payload = msg_ops::build_my_cloud_femc_payload(
            last_cli_msg_id,
            last_global_msg_id,
            tracking_source,
        );
        let val = self
            .post_mfetch_payload(
                start_gen,
                &session,
                device.as_ref(),
                &client,
                &hosts,
                msg_ops::MY_CLOUD_FEMC_PATH,
                &payload,
            )
            .await?;
        let page = msg_ops::parse_cloud_history_page(&val);
        if page.error_code != 0 {
            let err_msg = ["error_message", "message", "msg"]
                .iter()
                .find_map(|k| {
                    val.get(*k).and_then(Value::as_str).or_else(|| {
                        val.get("data")
                            .and_then(|d| d.get(*k))
                            .and_then(Value::as_str)
                    })
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Lỗi máy chủ Cloud (mã {})", page.error_code));
            if matches!(
                page.error_code,
                ERR_SESSION_EXPIRED | ERR_FEMC_INVALID_SESSION
            ) {
                self.mark_session_expired_for_gen(start_gen, page.error_code, &err_msg)
                    .await;
                return Err(MobileError::SessionExpired {
                    code: page.error_code,
                    message: err_msg,
                });
            }
            return Err(MobileError::Server {
                code: page.error_code,
                message: err_msg,
            });
        }
        Ok(page)
    }

    pub async fn sync_my_cloud_history(
        &self,
        ingress: &crate::ingress::Ingress,
        canonical_cloud_tid: &str,
        before_global_msg_id: Option<i64>,
        before_cli_msg_id: Option<i64>,
        max_pages: usize,
        tracking_source: i32,
    ) -> Result<MobileCloudSyncSummary, MobileError> {
        let tid = canonical_cloud_tid.trim();
        if tid.is_empty() {
            return Err(MobileError::InvalidArgument(
                "Thiếu mã hội thoại Cloud".into(),
            ));
        }
        let (_, session) = self.active_session_with_gen()?;
        let id_map = self.inner.id_map.clone();
        let own_uid = ingress.own_uid();

        let mut last_gmi = before_global_msg_id.unwrap_or(0_i64).max(0_i64);
        let mut last_cmi = before_cli_msg_id.unwrap_or(0_i64).max(0_i64);
        let mut seen_cursors: HashSet<(i64, i64)> = HashSet::new();
        seen_cursors.insert((last_cmi, last_gmi));

        let mut summary = MobileCloudSyncSummary::default();
        for page_idx in 0..max_pages {
            let page = match self
                .fetch_my_cloud_history_page(last_cmi, last_gmi, tracking_source)
                .await
            {
                Ok(page) => page,
                Err(err @ MobileError::SessionExpired { .. }) => return Err(err),
                Err(err) if page_idx == 0 => return Err(err),
                Err(err) => {
                    summary.error = Some(err.to_string());
                    break;
                }
            };

            let (raw_msgs, oldest_cursor) = chat::normalize_my_cloud_history_items(
                &page.messages,
                &session,
                own_uid,
                tid,
                Some(&id_map),
            );
            summary.pages += 1;
            summary.fetched += raw_msgs.len();

            if !raw_msgs.is_empty() {
                match ingress
                    .ingest_server_history(json!({ "msgs": raw_msgs }))
                    .await
                {
                    Ok(stats) => {
                        summary.added += stats.added;
                        summary.enriched += stats.enriched;
                    }
                    Err(err) => {
                        let msg = format!("Lỗi lưu lịch sử Cloud: {err}");
                        if page_idx == 0 {
                            return Err(MobileError::Storage(msg));
                        }
                        summary.error = Some(msg);
                        summary.has_more = page.has_more;
                        break;
                    }
                }
            }

            let (next_cmi, next_gmi) = if page.last_global_msg_id > 0 {
                let cmi = if page.last_cli_msg_id > 0 {
                    page.last_cli_msg_id
                } else {
                    oldest_cursor.map(|(c, _)| c).unwrap_or(0_i64)
                };
                (cmi.max(0_i64), page.last_global_msg_id)
            } else if let Some((old_cmi, old_gmi)) = oldest_cursor {
                (old_cmi.max(0_i64), old_gmi)
            } else {
                (0_i64, 0_i64)
            };

            if next_gmi > 0 {
                summary.last_msg_id = Some(next_gmi.to_string());
                summary.last_cli_msg_id = (next_cmi > 0).then(|| next_cmi.to_string());
            }

            if !page.has_more || next_gmi <= 0 || !seen_cursors.insert((next_cmi, next_gmi)) {
                summary.has_more = false;
                break;
            }

            summary.has_more = true;
            last_cmi = next_cmi;
            last_gmi = next_gmi;
        }

        Ok(summary)
    }

    async fn enrich_mobile_user_msg_ids(
        &self,
        start_gen: u64,
        verified_entries: &[id_map::MappingEntry],
        pc_users: &[id_map::PcEntity],
        mobile_users: &mut [id_map::MobileEntity],
        socket_gid_to_mobile: &HashMap<String, String>,
    ) -> bool {
        let (target_pc_msg_ids, cand_indices, truncated) =
            id_map::select_user_msg_id_targets_capped(
                verified_entries,
                pc_users,
                mobile_users,
                socket_gid_to_mobile,
                MAX_MSG_ID_USERS,
            );
        if target_pc_msg_ids.is_empty() || cand_indices.is_empty() {
            return false;
        }

        let socket_ready = self.has_active_socket().await
            || (self.is_session_active()
                && self.session_snapshot().is_some_and(|s| {
                    !s.is_expired()
                        && !s.socket_servers.is_empty()
                        && s.key_set_id.as_deref().is_some_and(|k| !k.trim().is_empty())
                        && s.key_set_value.as_deref().is_some_and(|v| !v.trim().is_empty())
                }));
        if !socket_ready {
            return true;
        }

        let delay = self.inner.core.lock().unwrap().msg_id_fetch_delay;
        let mut incomplete = truncated;
        let mut did_request = false;

        for idx in cand_indices {
            if self.current_gen() != start_gen {
                return true;
            }
            let Ok(uid_i32) = mobile_users[idx].mobile_id.trim().parse::<i32>() else {
                continue;
            };
            if uid_i32 <= 0 {
                continue;
            }
            if did_request && !delay.is_zero() {
                tokio::time::sleep(delay).await;
                if self.current_gen() != start_gen {
                    return true;
                }
            }
            did_request = true;

            let mut last_cmi = 0_i64;
            let mut last_gmi = 0_i64;
            let mut is_old = false;
            let mut seen_cursors: HashSet<(i64, i64, bool)> = HashSet::new();
            seen_cursors.insert((0, 0, false));

            for page_idx in 0..MAX_MSG_ID_PAGES_PER_GROUP {
                if self.current_gen() != start_gen {
                    return true;
                }
                if page_idx > 0 && !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                    if self.current_gen() != start_gen {
                        return true;
                    }
                }
                let source = if page_idx == 0 { 0 } else { 1 };
                let page = match self
                    .fetch_cloud_history_page(
                        uid_i32,
                        last_cmi,
                        last_gmi,
                        msg_ops::CLOUD_USER_TYPE_SINGLE,
                        is_old,
                        msg_ops::CLOUD_LOAD_BACKWARD,
                        source,
                    )
                    .await
                {
                    Ok(page) => page,
                    Err(ref err) if is_fatal_enrich_error(err) => return true,
                    Err(_) => {
                        incomplete = true;
                        break;
                    }
                };
                if merge_msg_ids_into(
                    &mut mobile_users[idx].msg_ids,
                    &page.msg_ids,
                    Some(&target_pc_msg_ids),
                ) {
                    break;
                }
                if !page.has_more || page.error_code == -69 {
                    break;
                }
                let next_cmi = page.last_cli_msg_id;
                let next_gmi = page.last_global_msg_id;
                let next_is_old = is_old || page.is_old;
                if !seen_cursors.insert((next_cmi, next_gmi, next_is_old)) {
                    break;
                }
                last_cmi = next_cmi;
                last_gmi = next_gmi;
                is_old = next_is_old;
            }
        }

        incomplete
    }

    async fn enrich_mobile_group_msg_ids(
        &self,
        start_gen: u64,
        verified_entries: &[id_map::MappingEntry],
        pc_groups: &[id_map::PcGroupEntity],
        mobile_groups: &mut [id_map::MobileGroupEntity],
        user_pc_to_mobile: &HashMap<String, String>,
    ) -> bool {
        let (target_pc_msg_ids, cand_indices, truncated) =
            id_map::select_group_msg_id_targets_capped(
                verified_entries,
                pc_groups,
                mobile_groups,
                user_pc_to_mobile,
                MAX_MSG_ID_GROUPS,
            );
        if target_pc_msg_ids.is_empty() || cand_indices.is_empty() {
            return false;
        }

        let delay = self.inner.core.lock().unwrap().msg_id_fetch_delay;
        let socket_ready = self.has_active_socket().await
            || (self.is_session_active()
                && self.session_snapshot().is_some_and(|s| {
                    !s.is_expired()
                        && !s.socket_servers.is_empty()
                        && s.key_set_id.as_deref().is_some_and(|k| !k.trim().is_empty())
                        && s.key_set_value.as_deref().is_some_and(|v| !v.trim().is_empty())
                }));
        let mut unresolved_for_preload: Vec<(usize, i64)> = Vec::new();
        let mut incomplete = truncated;
        let mut did_request = false;

        for idx in cand_indices {
            if self.current_gen() != start_gen {
                return true;
            }
            let Ok(gid_i64) = mobile_groups[idx].mobile_id.trim().parse::<i64>() else {
                continue;
            };
            if gid_i64 <= 0 {
                continue;
            }
            if did_request && !delay.is_zero() {
                tokio::time::sleep(delay).await;
                if self.current_gen() != start_gen {
                    return true;
                }
            }
            did_request = true;

            let mut matched_here = false;
            let mut path1_ok = false;
            let mut path2_ok = false;

            // Path 1: Socket 1853/2 -> 1854/2 when socket is active
            if socket_ready {
                if let Ok(gid_i32) = i32::try_from(gid_i64) {
                    let mut last_cmi = 0_i64;
                    let mut last_gmi = 0_i64;
                    let mut is_old = false;
                    let mut seen_cursors: HashSet<(i64, i64, bool)> = HashSet::new();
                    seen_cursors.insert((0, 0, false));
                    let mut saw_error = false;

                    for page_idx in 0..MAX_MSG_ID_PAGES_PER_GROUP {
                        if self.current_gen() != start_gen {
                            return true;
                        }
                        if page_idx > 0 && !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                            if self.current_gen() != start_gen {
                                return true;
                            }
                        }
                        let source = if page_idx == 0 { 0 } else { 1 };
                        let page = match self
                            .fetch_group_cloud_history_page(
                                gid_i32,
                                last_cmi,
                                last_gmi,
                                is_old,
                                msg_ops::CLOUD_LOAD_BACKWARD,
                                source,
                            )
                            .await
                        {
                            Ok(page) => page,
                            Err(MobileError::SafetyGate(_))
                                if self.active_session_with_gen().is_ok() =>
                            {
                                saw_error = true;
                                break;
                            }
                            Err(ref err) if is_fatal_enrich_error(err) => return true,
                            Err(_) => {
                                saw_error = true;
                                break;
                            }
                        };
                        if merge_msg_ids_into(
                            &mut mobile_groups[idx].msg_ids,
                            &page.msg_ids,
                            Some(&target_pc_msg_ids),
                        ) {
                            matched_here = true;
                            break;
                        }
                        if !page.has_more || page.error_code == -69 {
                            break;
                        }
                        let next_cmi = page.last_cli_msg_id;
                        let next_gmi = page.last_global_msg_id;
                        let next_is_old = is_old || page.is_old;
                        if !seen_cursors.insert((next_cmi, next_gmi, next_is_old)) {
                            break;
                        }
                        last_cmi = next_cmi;
                        last_gmi = next_gmi;
                        is_old = next_is_old;
                    }
                    if !saw_error {
                        path1_ok = true;
                    }
                }
            }

            // Path 2: HTTP /api/cm/mfetch pagination fallback when not yet matched
            if !matched_here {
                let mut from_gmi = 0_i64;
                let mut from_cmi = 0_i64;
                let mut seen_mfetch: HashSet<(i64, i64)> = HashSet::new();
                let mut saw_error = false;

                for page_idx in 0..MAX_MSG_ID_PAGES_PER_GROUP {
                    if self.current_gen() != start_gen {
                        return true;
                    }
                    if page_idx > 0 && !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                        if self.current_gen() != start_gen {
                            return true;
                        }
                    }
                    let range = msg_ops::MfetchGroupRange {
                        gid: gid_i64,
                        from_gmi,
                        from_cmi,
                        to_gmi: 0,
                        to_cmi: 0,
                        load: msg_ops::MFETCH_LOAD_BACKWARD,
                    };
                    let val = match self.fetch_group_mfetch_page(&range).await {
                        Ok(val) => val,
                        Err(ref err) if is_fatal_enrich_error(err) => return true,
                        Err(_) => {
                            saw_error = true;
                            incomplete = true;
                            break;
                        }
                    };
                    let (ids, has_more, next_gmi, next_cmi) =
                        msg_ops::parse_mfetch_group_page(&val, &mobile_groups[idx].mobile_id);
                    if merge_msg_ids_into(
                        &mut mobile_groups[idx].msg_ids,
                        &ids,
                        Some(&target_pc_msg_ids),
                    ) {
                        matched_here = true;
                        break;
                    }
                    if !has_more || next_gmi <= 0 || !seen_mfetch.insert((next_gmi, next_cmi)) {
                        break;
                    }
                    from_gmi = next_gmi;
                    from_cmi = next_cmi;
                }
                if !saw_error {
                    path2_ok = true;
                }
            }

            if !matched_here {
                if !(path1_ok || path2_ok) {
                    incomplete = true;
                }
                unresolved_for_preload.push((idx, gid_i64));
            }
        }

        if !unresolved_for_preload.is_empty() {
            for (chunk_idx, chunk) in unresolved_for_preload.chunks(8).enumerate() {
                if self.current_gen() != start_gen {
                    return true;
                }
                if chunk_idx > 0 && !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                    if self.current_gen() != start_gen {
                        return true;
                    }
                }
                let chunk_gids: Vec<i64> = chunk.iter().map(|&(_, gid)| gid).collect();
                let val = match self.fetch_groups_preload(&chunk_gids).await {
                    Ok(val) => val,
                    Err(ref err) if is_fatal_enrich_error(err) => return true,
                    Err(_) => {
                        incomplete = true;
                        continue;
                    }
                };
                for &(idx, gid_i64) in chunk {
                    let gid_str = gid_i64.to_string();
                    let ids = msg_ops::extract_msg_ids_from_history_value(&val, Some(&gid_str));
                    merge_msg_ids_into(
                        &mut mobile_groups[idx].msg_ids,
                        &ids,
                        Some(&target_pc_msg_ids),
                    );
                }
            }
        }

        incomplete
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
                    if let Some(expected) = core.expected_mobile_uid {
                        if expected != session.uid {
                            let reason = format!(
                                "Phiên Điện thoại vừa đăng nhập không khớp tài khoản đã ghi (UID mới {}, UID đã ghi {expected}). Đã chặn ghi đè phiên hiện có.",
                                session.uid,
                            );
                            eprintln!(
                                "[mobile] chặn lưu phiên mobile không khớp UID (mới {}, đã ghi {})",
                                mask_id(session.uid),
                                mask_id(expected),
                            );
                            core.last_error = Some(reason.clone());
                            return Err(MobileError::SafetyGate(reason));
                        }
                    } else if session.uid > 0 {
                        core.expected_mobile_uid = Some(session.uid);
                    }
                    let prev_uid = core.file.session.as_ref().map(|s| s.uid);
                    core.session_gen = core.session_gen.wrapping_add(1);
                    core.file.device = Some(device);
                    core.file.session = Some(session.clone());
                    core.preserve_disk_session = false;
                    core.file.updated_at_ms = now_ms();
                    core.reconnect_stopped = false;
                    core.connected = false;
                    core.auto_reconciled_gen = None;
                    *self.inner.auto_delete_sync_state.lock().unwrap() =
                        AutoDeleteSyncState::default();
                    core.last_error = None;
                    core.pending_challenge = None;
                    core.notifications.clear();
                    self.inner.chat_valid.store(true, std::sync::atomic::Ordering::Release);
                    *self.inner.file_inbox.lock().unwrap() = None;
                    if prev_uid.is_some_and(|u| u != session.uid) {
                        self.inner.contacts_cache.clear();
                        self.inner.contact_book.clear();
                    }
                    *self.inner.captcha_pending.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    *self.inner.last_service_map_attempt_ms.lock().unwrap_or_else(|e| e.into_inner()) = 0;
                    if session.uid > 0 {
                        self.inner.contact_book.set_own_mobile_uid(&session.uid.to_string());
                    }
                    if session.send_to_me_id > 0 {
                        let canon_s2m = self.inner.id_map.canonical_id(
                            id_map::IdKind::User,
                            &session.send_to_me_id.to_string(),
                        );
                        self.inner.contact_book.set_send2me_id(&canon_s2m);
                    }
                    self.inner.reconnect_supervisor.lock().unwrap().reset();
                    if let Some(h) = self.inner.reconnect_task.lock().unwrap().take() {
                        h.abort();
                    }
                    if let Some(h) = self.inner.push_task.lock().unwrap().take() {
                        h.abort();
                    }
                    if let Some(h) = self.inner.chat_task.lock().unwrap().take() { h.abort(); }
                    if let Some(h) = self.inner.voip_task.lock().unwrap().take() { h.abort(); }
                    if let Some(h) = self.inner.retention_task.lock().unwrap().take() { h.abort(); }
                    if let Some(h) = self.inner.file_download_task.lock().unwrap().take() { h.abort(); }
                    if let Some(h) = self.inner.recall_task.lock().unwrap().take() { h.abort(); }
                    if let Some(h) = self.inner.auto_reconcile_task.lock().unwrap().take() { h.abort(); }
                    let old_sock = sock_guard.take().map(|a| a.sock);
                    let snapshot = core.file.clone();
                    let new_gen = core.session_gen;
                    (old_sock, Some(snapshot), Some(new_gen))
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
                    let has_next_challenge = next_challenge.is_some();
                    core.pending_challenge = next_challenge;
                    let snapshot = if core.file.session.is_none() || has_next_challenge {
                        core.file.device = Some(device);
                        core.file.updated_at_ms = now_ms();
                        (!core.preserve_disk_session).then(|| core.file.clone())
                    } else {
                        None
                    };
                    (None, snapshot, None)
                }
            };
            if installed_gen.is_some() {
                *self.inner.chat_autoreply.lock().unwrap() = None;
                *self.inner.chat_file_downloads.lock().unwrap() = None;
                if let Some(ing) = self.chat_ingress() {
                    ing.clear_autoreply();
                    ing.set_file_downloads(None);
                }
            }
            if let Some(sock) = old_sock {
                sock.close();
            }
            if let Some(snapshot) = snapshot {
                self.inner.store.save_async(&snapshot).await?;
            }
            installed_gen
        };
        if let Some(new_gen) = installed_gen {
            start_background_for_gen(&self.inner, new_gen);
        }
        Ok(())
    }
}

fn is_fatal_enrich_error(err: &MobileError) -> bool {
    matches!(
        err,
        MobileError::SessionExpired { .. } | MobileError::SafetyGate(_)
    ) || err.code() == Some(429)
}

fn merge_msg_ids_into(
    dst: &mut Vec<String>,
    incoming: &[String],
    targets: Option<&HashSet<String>>,
) -> bool {
    let mut seen: HashSet<String> = dst.iter().cloned().collect();
    let mut matched = false;
    for raw in incoming {
        let Some(norm) = id_map::normalize_global_msg_id(raw) else {
            continue;
        };
        if targets.is_some_and(|t| t.contains(&norm)) {
            matched = true;
        }
        if seen.insert(norm.clone()) {
            dst.push(norm);
        }
    }
    matched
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
    let (
        old_sock,
        old_calls,
        reconnect_task,
        push_task,
        auto_reconcile_task,
        retention_task,
        file_download_task,
        recall_task,
        snapshot,
    ) = {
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
        core.auto_reconciled_gen = None;
        *inner.auto_delete_sync_state.lock().unwrap() = AutoDeleteSyncState::default();
        core.last_error = Some(clean_reason);
        core.file.updated_at_ms = now_ms();
        inner
            .reconnect_supervisor
            .lock()
            .unwrap()
            .trip("session_expired");
        inner.chat_valid.store(false, std::sync::atomic::Ordering::Release);
        let old_calls = inner.call_service.lock().unwrap().take();
        let reconnect_task = inner.reconnect_task.lock().unwrap().take();
        let push_task = inner.push_task.lock().unwrap().take();
        let auto_reconcile_task = inner.auto_reconcile_task.lock().unwrap().take();
        let retention_task = inner.retention_task.lock().unwrap().take();
        let file_download_task = inner.file_download_task.lock().unwrap().take();
        let recall_task = inner.recall_task.lock().unwrap().take();
        if let Some(h) = inner.chat_task.lock().unwrap().take() { h.abort(); }
        if let Some(h) = inner.voip_task.lock().unwrap().take() { h.abort(); }
        let cur_gen = core.session_gen;
        let old_sock = if sock_guard.as_ref().is_some_and(|a| a.session_gen == cur_gen) {
            sock_guard.take().map(|a| a.sock)
        } else {
            None
        };
        (
            old_sock,
            old_calls,
            reconnect_task,
            push_task,
            auto_reconcile_task,
            retention_task,
            file_download_task,
            recall_task,
            core.file.clone(),
        )
    };
    *inner.chat_autoreply.lock().unwrap() = None;
    *inner.chat_file_downloads.lock().unwrap() = None;
    if let Some(ing) = inner.chat_ingress.lock().unwrap().clone() {
        ing.clear_autoreply();
        ing.set_file_downloads(None);
        ing.clear_call_service();
    }
    if let Some(calls) = old_calls {
        calls.shutdown();
    }
    if let Some(sock) = old_sock {
        sock.close_with_reason("session_expired");
        inner.record_socket_closed("session_expired", &[]);
    }
    let _ = inner.store.save_async(&snapshot).await;
    if let Some(h) = reconnect_task {
        h.abort();
    }
    if let Some(h) = push_task {
        h.abort();
    }
    if let Some(h) = auto_reconcile_task {
        h.abort();
    }
    if let Some(h) = retention_task {
        h.abort();
    }
    if let Some(h) = file_download_task {
        h.abort();
    }
    if let Some(h) = recall_task {
        h.abort();
    }
}

/// Nhật ký đồng bộ bảng máy chủ (không in khoá; cắt phần `?…` của URL trong thông báo lỗi).
fn log_service_map_sync(noi: &str, r: &Result<bool, MobileError>) {
    match r {
        Ok(true) => eprintln!("[bang-may-chu] {noi}: đã đồng bộ"),
        Ok(false) => eprintln!("[bang-may-chu] {noi}: bỏ qua (chưa đến hạn / đang chờ lùi / phiên đổi)"),
        Err(e) => {
            let s = e.to_string();
            let s: String = s.split('?').next().unwrap_or("").chars().take(200).collect();
            eprintln!("[bang-may-chu] {noi}: hỏng: {s}");
        }
    }
}

async fn sync_service_map_inner(
    inner: &Arc<MobileRuntimeInner>,
    expected_gen: u64,
    force: bool,
) -> Result<bool, MobileError> {
    let _sync_guard = inner.service_map_sync_lock.lock().await;
    let session = {
        let core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Ok(false);
        }
        let Some(ref s) = core.file.session else {
            return Ok(false);
        };
        if s.is_expired() {
            return Ok(false);
        }
        s.clone()
    };
    let now = now_ms();
    if !force && !session.needs_service_map_sync(now) {
        return Ok(false);
    }
    {
        let mut last_attempt = inner.last_service_map_attempt_ms.lock().unwrap();
        if !force
            && *last_attempt > 0
            && now.saturating_sub(*last_attempt) < SERVICE_MAP_RETRY_BACKOFF_MS
        {
            return Ok(false);
        }
        *last_attempt = now;
    }

    let login_client = MobileLoginClient::new(Some(&inner.proxy_path))?;
    let http = login_client.http_client();

    #[cfg(test)]
    let mirrors = inner
        .service_map_mirrors_override
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_default();
    #[cfg(not(test))]
    let mirrors = service_map::service_map_mirror_urls(&session);

    let bin_res = if cfg!(test) && mirrors.is_empty() {
        Err(MobileError::Transport(
            "service_map disabled in offline test".into(),
        ))
    } else {
        service_map::fetch_service_map_bin(http, &mirrors).await
    };
    let mut merged_map: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut tmp_session = session.clone();
    let bin_err = match bin_res {
        Ok(bin_map) => {
            if !bin_map.is_empty() {
                tmp_session.apply_service_map(bin_map.clone(), 0);
                for (k, urls) in bin_map {
                    merged_map.insert(k, urls);
                }
            }
            None
        }
        Err(e) => Some(e),
    };

    let allow_remote_settings = if cfg!(test) {
        tmp_session.service_hosts.contains_key("register_talk_m_s")
            || tmp_session.service_hosts.contains_key("register_talk_m")
            || tmp_session.service_hosts.contains_key("register")
            || tmp_session
                .service_host_lists
                .contains_key("register_talk_m_s")
            || tmp_session
                .service_host_lists
                .contains_key("register_talk_m")
            || tmp_session.service_host_lists.contains_key("register")
    } else {
        true
    };
    let settings_res = if allow_remote_settings {
        login_client
            .fetch_remote_settings(&tmp_session, &["uploadConfig", "domain_config"])
            .await
    } else {
        Err(MobileError::Transport(
            "remote settings disabled in offline test".into(),
        ))
    };
    match settings_res {
        Ok(env) => {
            let upload_urls = service_map::extract_upload_config_urls(&env);
            if !upload_urls.is_empty() {
                merged_map.insert("upload_config".to_owned(), upload_urls);
            }
            let domain_hosts = service_map::extract_domain_config_hosts(&env);
            for (k, urls) in domain_hosts {
                merged_map.entry(k).or_insert(urls);
            }
        }
        Err(MobileError::SessionExpired { code, message }) => {
            mark_session_expired_inner(inner, code, &message, Some(expected_gen)).await;
            return Err(MobileError::SessionExpired { code, message });
        }
        Err(e) => {
            if merged_map.is_empty() {
                return Err(bin_err.unwrap_or(e));
            }
        }
    }

    if merged_map.is_empty() {
        return match bin_err {
            Some(err) => Err(err),
            None => Ok(false),
        };
    }

    {
        let _store_guard = inner.store_lock.lock().await;
        let synced_at = now_ms();
        let snapshot = {
            let core = inner.core.lock().unwrap();
            if core.session_gen != expected_gen || core.reconnect_stopped {
                return Ok(false);
            }
            let Some(ref s) = core.file.session else {
                return Ok(false);
            };
            if s.is_expired() {
                return Ok(false);
            }
            let mut snap_sess = s.clone();
            snap_sess.apply_service_map(merged_map.clone(), synced_at);
            let mut snap = core.file.clone();
            snap.session = Some(snap_sess);
            snap.updated_at_ms = synced_at;
            snap
        };
        inner.store.save_async(&snapshot).await?;
        {
            let mut core = inner.core.lock().unwrap();
            if core.session_gen != expected_gen || core.reconnect_stopped {
                return Ok(false);
            }
            let Some(ref mut s) = core.file.session else {
                return Ok(false);
            };
            if s.is_expired() {
                return Ok(false);
            }
            s.apply_service_map(merged_map, synced_at);
            core.file.updated_at_ms = synced_at;
        }
    }
    Ok(true)
}

async fn sync_auto_delete_chat_inner(
    inner: &Arc<MobileRuntimeInner>,
    expected_gen: u64,
    force: bool,
) -> Result<bool, MobileError> {
    let _sync_guard = inner.auto_delete_sync_lock.lock().await;
    {
        let core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen
            || core.reconnect_stopped
            || !core.file.session.as_ref().is_some_and(|s| !s.is_expired())
        {
            return Ok(false);
        }
    }
    let existing_ingress = inner.chat_ingress.lock().unwrap().clone();
    let ingress = match existing_ingress {
        Some(ing) => ing,
        None => {
            let hooks = inner.chat_hooks.lock().unwrap().clone();
            let Some(hooks) = hooks else {
                return Ok(false);
            };
            match (MobileRuntime {
                inner: Arc::clone(inner),
            })
            .configure_chat(&inner.dir, hooks)
            {
                Ok(ing) => ing,
                Err(_) => return Ok(false),
            }
        }
    };
    let now = now_ms();
    {
        let mut st = inner.auto_delete_sync_state.lock().unwrap();
        if st.session_gen != expected_gen {
            *st = AutoDeleteSyncState {
                session_gen: expected_gen,
                last_synced_ms: 0,
                last_attempt_ms: 0,
            };
        }
        if !force {
            if st.last_synced_ms > 0
                && now.saturating_sub(st.last_synced_ms) < AUTO_DELETE_SYNC_TTL_MS
            {
                return Ok(false);
            }
            if st.last_attempt_ms > 0
                && now.saturating_sub(st.last_attempt_ms) < AUTO_DELETE_SYNC_RETRY_BACKOFF_MS
            {
                return Ok(false);
            }
        }
        st.last_attempt_ms = now;
    }

    let resp = MobileRuntime {
        inner: Arc::clone(inner),
    }
    .send_socket_command_with_meta(
        conv_ops::CMD_AUTO_DELETE_GET,
        conv_ops::SUBCMD_AUTO_DELETE_GET,
        conv_ops::build_get_auto_delete_chat_params(),
    )
    .await?;

    if resp.session_gen != expected_gen {
        return Ok(false);
    }
    {
        let core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Ok(false);
        }
    }

    let (_, has_container, sync_entries) =
        conv_ops::normalize_auto_delete_chat_response(resp.value, inner.id_map.as_ref());
    if !has_container {
        return Ok(false);
    }

    let store = Arc::clone(&ingress.store);
    let changed = tokio::task::spawn_blocking(move || {
        store.sync_conversation_ttl_snapshot(&sync_entries)
    })
    .await
    .map_err(|e| MobileError::Transport(format!("Lỗi tác vụ đồng bộ tự xoá: {e}")))?
    .map_err(|e| MobileError::Storage(format!("Lỗi lưu snapshot tự xoá: {e}")))?;

    {
        let core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Ok(false);
        }
    }

    let event_now = crate::auth::now();
    for (kind_str, canon_id, new_ttl) in changed {
        inner.events.publish_for(
            ingress.own_uid(),
            json!({
                "type": "auto_delete_ttl",
                "thread_type": kind_str,
                "thread_id": canon_id,
                "ttl": new_ttl,
                "at": event_now,
            }),
        );
    }

    {
        let mut st = inner.auto_delete_sync_state.lock().unwrap();
        if st.session_gen == expected_gen {
            st.last_synced_ms = now_ms();
        }
    }
    Ok(true)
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
    let (snapshot, merged_session) = {
        let core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc làm mới".into(),
            ));
        }
        let current = core
            .file
            .session
            .as_ref()
            .filter(|s| s.uid == session.uid)
            .ok_or_else(|| {
                MobileError::SafetyGate(
                    "Phiên mobile đã thay đổi người dùng trong lúc làm mới".into(),
                )
            })?;
        let mut merged = current.clone();
        merged.apply_refreshed_key_set(&session);
        let mut snap = core.file.clone();
        snap.session = Some(merged.clone());
        snap.updated_at_ms = now_ms();
        (snap, merged)
    };
    inner.store.save_async(&snapshot).await?;
    let updated_session = {
        let mut core = inner.core.lock().unwrap();
        if core.session_gen != expected_gen || core.reconnect_stopped {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã đăng xuất hoặc thay đổi trong lúc làm mới".into(),
            ));
        }
        let current = core
            .file
            .session
            .as_mut()
            .filter(|s| s.uid == session.uid)
            .ok_or_else(|| {
                MobileError::SafetyGate(
                    "Phiên mobile đã thay đổi người dùng trong lúc làm mới".into(),
                )
            })?;
        current.apply_refreshed_key_set(&merged_session);
        let ret = current.clone();
        core.file.updated_at_ms = snapshot.updated_at_ms;
        ret
    };
    Ok(updated_session)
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
                .unwrap_or_else(|| "Phiên Điện thoại đã hết hạn".into()),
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

    let runtime = MobileRuntime { inner: inner.clone() };
    let hooks = inner.chat_hooks.lock().unwrap().clone();
    if let Some(hooks) = hooks {
        runtime.configure_chat(inner.store.path().parent().unwrap(), hooks)?;
    }
    let cfg = socket_config_from_session(&session)?;
    let first_attempt = MobileSocket::connect_with_chat(cfg, Some(Arc::clone(&inner.trace))).await;
    let (sock, push_rx) = match first_attempt {
        Ok(pair) => pair,
        Err(MobileError::Server { code, .. })
            if code == ERR_INVALID_SESSION_KEY && session.can_refresh_key_set() =>
        {
            session = try_refresh_session_key_set(inner, session_gen).await?;
            let retry_cfg = socket_config_from_session(&session)?;
            match MobileSocket::connect_with_chat(retry_cfg, Some(Arc::clone(&inner.trace))).await {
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
        chat::spawn_listener(inner, &sock, &session, session_gen);
        call::spawn_voip_listener(inner, &sock, &session, session_gen);
        spawn_push_listener(inner, sock, push_rx, session_gen);
    }
    inner.record_socket_connected();

    drop(_connect_guard);
    Ok(())
}

fn maybe_spawn_initial_reconcile(inner: &Arc<MobileRuntimeInner>) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let Some(ingress) = inner.chat_ingress.lock().unwrap().clone() else {
        return;
    };
    let mut core = inner.core.lock().unwrap();
    if !core.auto_reconcile_enabled
        || core.reconnect_stopped
        || !core.connected
        || core.file.session.as_ref().is_none_or(|s| s.is_expired())
        || core.auto_reconciled_gen == Some(core.session_gen)
    {
        return;
    }
    let expected_gen = core.session_gen;
    let retry_base = core.auto_reconcile_retry_base.max(Duration::from_millis(1));
    let retry_max = core.auto_reconcile_retry_max.max(retry_base);
    core.auto_reconciled_gen = Some(expected_gen);

    let weak: Weak<MobileRuntimeInner> = Arc::downgrade(inner);
    let handle = tokio::spawn(async move {
        let mut delay = retry_base;
        loop {
            let should_continue = {
                let Some(rt_arc) = weak.upgrade() else {
                    return;
                };
                let rt = MobileRuntime { inner: rt_arc };
                let (still_valid, connected) = {
                    let core = rt.inner.core.lock().unwrap();
                    let still_valid = core.session_gen == expected_gen
                        && !core.reconnect_stopped
                        && core.auto_reconcile_enabled
                        && core.file.session.as_ref().is_some_and(|s| !s.is_expired());
                    (still_valid, core.connected)
                };
                if !still_valid {
                    false
                } else if connected {
                    match rt.get_contacts_inner(false, false).await {
                        Ok(data) => {
                            let still_same = {
                                let core = rt.inner.core.lock().unwrap();
                                core.session_gen == expected_gen
                                    && !core.reconnect_stopped
                                    && core.auto_reconcile_enabled
                            };
                            if still_same {
                                let _ = rt.reconcile_id_map(&ingress.store, Some(&data), true).await;
                            }
                            false
                        }
                        Err(MobileError::SessionExpired { .. }) => false,
                        Err(_) => {
                            let core = rt.inner.core.lock().unwrap();
                            core.session_gen == expected_gen
                                && !core.reconnect_stopped
                                && core.auto_reconcile_enabled
                                && core.file.session.as_ref().is_some_and(|s| !s.is_expired())
                        }
                    }
                } else {
                    true
                }
            };
            if !should_continue {
                break;
            }
            tokio::time::sleep(delay).await;
            delay = delay.saturating_mul(2_u32).min(retry_max);
        }
        if let Some(rt_arc) = weak.upgrade() {
            let core = rt_arc.core.lock().unwrap();
            if core.session_gen == expected_gen {
                *rt_arc.auto_reconcile_task.lock().unwrap() = None;
            }
        }
    });
    let prev = inner.auto_reconcile_task.lock().unwrap().replace(handle);
    drop(core);
    if let Some(prev) = prev {
        prev.abort();
    }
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
            rt.record_timeline_push();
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
            let disconnected = {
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
                    should_disconnect
                } else {
                    false
                }
            };
            if disconnected {
                let reason = sock.close_reason().unwrap_or_else(|| "socket_closed".into());
                rt.record_socket_closed(&reason, &[]);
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
        match ensure_connected_inner(&rt).await {
            Ok(()) => {
                let still_same = {
                    let core = rt.core.lock().unwrap();
                    core.session_gen == expected_gen && !core.reconnect_stopped
                };
                if still_same {
                    maybe_spawn_initial_reconcile(&rt);
                    if !cfg!(test) {
                        log_service_map_sync("nền", &sync_service_map_inner(&rt, expected_gen, false).await);
                        let _ = sync_auto_delete_chat_inner(&rt, expected_gen, false).await;
                    }
                }
            }
            Err(err) => {
                let core = rt.core.lock().unwrap();
                if core.session_gen != expected_gen || core.reconnect_stopped {
                    return;
                }
                let keep_going = rt.reconnect_supervisor.lock().unwrap().on_error(&err);
                if keep_going {
                    schedule_reconnect_if_allowed_locked(&rt, &core, expected_gen);
                }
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
                Ok(()) => {
                    let still_same = {
                        let core = rt.core.lock().unwrap();
                        core.session_gen == expected_gen && !core.reconnect_stopped
                    };
                    if still_same {
                        maybe_spawn_initial_reconcile(&rt);
                        if !cfg!(test) {
                            let _ = sync_auto_delete_chat_inner(&rt, expected_gen, false).await;
                        }
                    }
                    return;
                }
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

async fn execute_mobile_recall_undo(
    rt: &MobileRuntime,
    item: &crate::zalo::recall::RecallItem,
) -> Result<(), crate::zalo::recall::UndoError> {
    use crate::zalo::recall::UndoError;
    let Some(session) = rt.session_snapshot().filter(|s| !s.is_expired()) else {
        return Err(UndoError::NotReady);
    };
    if rt.inner.core.lock().unwrap().reconnect_stopped {
        return Err(UndoError::NotReady);
    }
    let is_group = item.thread_type == "group";
    let id_kind = if is_group {
        id_map::IdKind::Group
    } else {
        id_map::IdKind::User
    };
    let tid_str = item.thread_id.trim();
    let mobile_tid_str = rt.inner.id_map.wire_mobile_id(id_kind, tid_str);
    let Ok(tid) = mobile_tid_str
        .parse::<i64>()
        .or_else(|_| tid_str.parse::<i64>())
    else {
        return Err(UndoError::Failed("thread_id mobile khong hop le".into()));
    };
    let raw_gmi = item.msg_id.trim();
    let mut gmi = if raw_gmi.is_empty() {
        0
    } else {
        let Ok(parsed) = raw_gmi.parse::<i64>() else {
            return Err(UndoError::Failed("msg_id mobile khong hop le".into()));
        };
        parsed
    };
    let mut cmi = item.cli_msg_id.trim().parse::<i64>().unwrap_or(0);
    if tid <= 0 || (gmi <= 0 && cmi <= 0) {
        return Err(UndoError::Failed("id thu hoi khong hop le".into()));
    }
    let mut wire_mt = 0_i32;
    let mut sender_id = session.uid;
    let ingress_opt = rt.chat_ingress();
    let mut aliases = rt.inner.id_map.alias_ids(id_kind, tid_str);
    if aliases.is_empty() {
        aliases.push(tid_str.to_owned());
    }
    if let Some(ref ingress) = ingress_opt {
        let store = ingress.store.clone();
        let kind = item.thread_type.clone();
        let thr_aliases = aliases.clone();
        let target_gmi = item.msg_id.trim().to_owned();
        let target_cmi = item.cli_msg_id.trim().to_owned();
        if let Ok(Ok((history, _))) = tokio::task::spawn_blocking(move || {
            store.history_many(&kind, &thr_aliases, 100, 0, None)
        })
        .await
        {
            if let Some(found) = history.iter().rev().find(|m| {
                let id_match = !target_gmi.is_empty()
                    && (m.get("id").and_then(Value::as_str) == Some(target_gmi.as_str())
                        || crate::zalo::cursor::text(&m["raw"]["msgId"]).trim() == target_gmi);
                let cmi_match = !target_cmi.is_empty()
                    && (m.get("client_id").and_then(Value::as_str) == Some(target_cmi.as_str())
                        || crate::zalo::cursor::text(&m["raw"]["cliMsgId"]).trim() == target_cmi);
                id_match || cmi_match
            }) {
                if cmi <= 0 {
                    cmi = msg_ops::json_i64_field(&found["raw"], &["cliMsgId", "cmi"]);
                    if cmi <= 0 {
                        cmi = found["client_id"]
                            .as_str()
                            .and_then(|s| s.trim().parse::<i64>().ok())
                            .unwrap_or(0);
                    }
                }
                if let Ok(server_mid) = crate::zalo::cursor::text(&found["raw"]["msgId"])
                    .trim()
                    .parse::<i64>()
                    && server_mid > 0
                    && server_mid != cmi
                    && (gmi == cmi || gmi == 0)
                {
                    gmi = server_mid;
                }
                if let Some(mt) = found["raw"]["msgType"].as_str() {
                    wire_mt = chat::wire_server_msg_type(mt);
                }
                if found.get("is_self") != Some(&Value::Bool(true))
                    && found.get("direction").and_then(Value::as_str) != Some("out")
                {
                    let raw_sid = ["uidFrom", "fromUid", "si"]
                        .iter()
                        .map(|k| crate::zalo::cursor::text(&found["raw"][*k]))
                        .find(|s| !s.trim().is_empty() && s.trim() != "0");
                    if let Some(s) = raw_sid {
                        let mapped = rt.inner.id_map.wire_mobile_id(id_map::IdKind::User, s.trim());
                        if let Ok(parsed) = mapped.parse::<i64>()
                            && parsed > 0
                        {
                            sender_id = parsed;
                        }
                    }
                }
            }
        }
    }
    if gmi <= 0 {
        return Err(UndoError::Failed("id thu hoi khong hop le".into()));
    }
    if cmi <= 0 {
        cmi = gmi;
    }
    if wire_mt <= 0 {
        wire_mt = 1;
    }
    if sender_id <= 0 {
        return Err(UndoError::Failed("sender_id mobile khong hop le".into()));
    }
    let recall_tid = if !is_group && tid == session.uid && session.send_to_me_id > 0 {
        session.send_to_me_id
    } else {
        tid
    };
    match rt
        .recall_message(is_group, recall_tid, cmi, gmi, wire_mt, sender_id)
        .await
    {
        Ok(_) => {
            if let Some(ingress) = ingress_opt {
                let store = ingress.store.clone();
                let kind = item.thread_type.clone();
                let thr_aliases = aliases;
                let ids = json!({
                    "msgId": gmi.to_string(),
                    "cliMsgId": cmi.to_string(),
                });
                if let Ok(Ok(changed)) = tokio::task::spawn_blocking(move || {
                    store.change_message_many(&kind, &thr_aliases, &ids, false)
                })
                .await
                    && !changed.is_empty()
                {
                    let own = rt.routing_uid().unwrap_or_else(|| session.uid.to_string());
                    let canon_tid = rt.inner.id_map.canonical_id(id_kind, &item.thread_id);
                    ingress.events.publish_for(
                        &own,
                        json!({
                            "type": "recall",
                            "thread_type": item.thread_type,
                            "thread_id": canon_tid,
                            "msg_ids": changed,
                            "at": crate::auth::now(),
                        }),
                    );
                }
            }
            Ok(())
        }
        Err(MobileError::SessionExpired { .. } | MobileError::SafetyGate(_)) => {
            Err(UndoError::NotReady)
        }
        Err(err) => Err(UndoError::Failed(err.to_string())),
    }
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
            service_host_lists: BTreeMap::new(),
            service_map_synced_at_ms: 0,
            socket_servers: vec![],
            key_set_id: None,
            key_set_value: None,
            aes_public_id: None,
            aes_private_id: None,
            access_token: None,
            login_phone: None,
            expired_code: None,
            expired_reason: None,
            feed_reactions_json: None,
        }
    }

    fn find_crlf_crlf(buf: &[u8]) -> Option<usize> {
        buf.windows(4).position(|w| w == b"\r\n\r\n")
    }

    #[test]
    fn secure_2048_challenge_expiry_fixture() {
        let challenge = PendingLoginChallenge::new_secure("0900000000".into(), "https://accounts.zalo.me/verify?session=fixture", Some("fixture".into()), 1000);
        assert_eq!(challenge.error_code, Some(2048));
        assert!(!challenge.is_expired(1000));
        assert!(challenge.is_expired(i64::MAX));
    }

    #[tokio::test]
    async fn uid_guard_restore_and_logout_are_account_isolated() {
        let a = Fixture::new();
        let b = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let make = |dir: &std::path::Path, uid: i64| {
            MobileRuntime::new_with_mobile_uid(
                dir.to_path_buf(),
                dir.join("proxy.json"),
                events.clone(),
                Some(uid.to_string()),
                Some(uid),
            )
        };
        let ra = make(&a.0, 101);
        let rb = make(&b.0, 202);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        assert!(ra.persist_login_step(ra.current_gen(), dev.clone(),
            &LoginOutcome::Authenticated { session: test_session(202, &dev.zcid) }, None, false).await.is_err());
        assert!(!ra.status().logged_in);
        for (rt, uid) in [(&ra, 101), (&rb, 202)] {
            let mut session = test_session(uid, &dev.zcid);
            session.socket_servers.clear(); // fixture never connects to a live endpoint
            session.expired_code = Some(401);
            rt.persist_login_step(rt.current_gen(), dev.clone(),
                &LoginOutcome::Authenticated { session }, None, false).await.unwrap();
        }
        let restored = make(&a.0, 101);
        assert_eq!(restored.status().uid, Some(101));
        assert_eq!(restored.status().expired_code, Some(401));
        assert!(!make(&a.0, 202).status().logged_in);
        assert!(make(&a.0, 202).status().last_error.is_some());
        ra.logout().await.unwrap();
        assert!(!make(&a.0, 101).status().logged_in);
        assert_eq!(make(&b.0, 202).status().uid, Some(202));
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
    async fn refresh_key_set_preserves_concurrent_service_map_update() {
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
        {
            let _store_guard = rt.inner.store_lock.lock().await;
            let mut incoming = BTreeMap::new();
            incoming.insert(
                "upload_config".to_owned(),
                vec!["https://a-photo-stal-30.zdn.vn/upload-config".to_owned()],
            );
            let mut core = rt.inner.core.lock().unwrap();
            core.file
                .session
                .as_mut()
                .unwrap()
                .apply_service_map(incoming, 1_700_000_000_500);
            let snap = core.file.clone();
            drop(core);
            rt.inner.store.save_async(&snap).await.unwrap();
        }
        release.notify_one();

        let ret = refresh_task.await.unwrap().unwrap();
        assert_eq!(ret.key_set_id.as_deref(), Some("ks_refreshed_123456"));
        assert_eq!(
            ret.service_hosts.get("upload_config").map(String::as_str),
            Some("https://a-photo-stal-30.zdn.vn/upload-config")
        );

        let mem_sess = rt.session_with_gen().unwrap().1;
        assert_eq!(mem_sess.key_set_id.as_deref(), Some("ks_refreshed_123456"));
        assert_eq!(
            mem_sess
                .service_hosts
                .get("upload_config")
                .map(String::as_str),
            Some("https://a-photo-stal-30.zdn.vn/upload-config")
        );

        let persisted = MobileSessionStore::new(&root.0)
            .load()
            .unwrap()
            .session
            .unwrap();
        assert_eq!(persisted.key_set_id.as_deref(), Some("ks_refreshed_123456"));
        assert_eq!(
            persisted
                .service_hosts
                .get("upload_config")
                .map(String::as_str),
            Some("https://a-photo-stal-30.zdn.vn/upload-config")
        );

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
    async fn logout_clears_contact_book_and_session_caches_across_sessions_a_to_b() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        );

        let dev_a = MobileDeviceIdentity::generate_new().unwrap();
        let mut sess_a = test_session(100_000_001, &dev_a.zcid);
        sess_a.send_to_me_id = 100_000_901;
        rt.persist_login_step(
            rt.current_gen(),
            dev_a,
            &LoginOutcome::Authenticated { session: sess_a },
            None,
            false,
        )
        .await
        .unwrap();

        let book = rt.contact_book();
        book.update_contacts(&json!({
            "friends": {
                "rows": [
                    {
                        "id": "f_a1",
                        "name": "Bạn A",
                        "avatar": "https://example.invalid/a.png"
                    }
                ]
            },
            "groups": {
                "rows": [
                    {
                        "id": "g_a1",
                        "name": "Nhóm A"
                    }
                ]
            }
        }));
        book.remember_profile("u_a99", "Hồ sơ bí mật A");
        book.remember_meta("oa_a1", crate::zalo::contacts::ContactMeta::oa());
        *rt.inner.captcha_pending.lock().unwrap() = Some(CaptchaPending {
            challenge: login::CaptchaChallenge {
                url: "https://captcha.example.invalid/verify".into(),
                session_token: "cap_tok_a".into(),
            },
            cookies: vec![("c".into(), "v".into())],
            created_at: crate::auth::now(),
        });
        *rt.inner.last_service_map_attempt_ms.lock().unwrap() = 1_700_000_000_000;

        assert!(book.ready());
        assert_eq!(book.send2me_id(), "100000901");
        assert!(book.friend_ids().is_some_and(|s| s.contains("f_a1")));
        assert!(book.group_ids().is_some_and(|s| s.contains("g_a1")));
        assert_eq!(book.name("user", "f_a1").as_deref(), Some("Bạn A"));
        assert_eq!(book.name("group", "g_a1").as_deref(), Some("Nhóm A"));
        assert_eq!(book.name("user", "u_a99").as_deref(), Some("Hồ sơ bí mật A"));
        assert_eq!(
            book.avatar("f_a1").as_deref(),
            Some("https://example.invalid/a.png")
        );
        assert_eq!(
            book.meta("oa_a1"),
            Some(crate::zalo::contacts::ContactMeta::oa())
        );
        assert!(rt.captcha_pending().is_some());
        assert_eq!(
            *rt.inner.last_service_map_attempt_ms.lock().unwrap(),
            1_700_000_000_000
        );

        rt.logout().await.unwrap();

        assert!(!book.ready());
        assert!(book.friend_ids().is_none());
        assert!(book.group_ids().is_none());
        assert!(book.name("user", "f_a1").is_none());
        assert!(book.name("group", "g_a1").is_none());
        assert!(book.name("user", "u_a99").is_none());
        assert!(book.avatar("f_a1").is_none());
        assert!(book.meta("oa_a1").is_none());
        assert!(book.send2me_id().is_empty());
        assert!(rt.captcha_pending().is_none());
        assert_eq!(*rt.inner.last_service_map_attempt_ms.lock().unwrap(), 0);

        let dev_b = MobileDeviceIdentity::generate_new().unwrap();
        let mut sess_b = test_session(200_000_002, &dev_b.zcid);
        sess_b.send_to_me_id = 200_000_902;
        rt.persist_login_step(
            rt.current_gen(),
            dev_b,
            &LoginOutcome::Authenticated { session: sess_b },
            None,
            false,
        )
        .await
        .unwrap();

        assert_eq!(book.send2me_id(), "200000902");
        assert!(!book.ready());
        assert!(book.friend_ids().is_none());
        assert!(book.group_ids().is_none());
        assert!(book.name("user", "f_a1").is_none());
        assert!(book.name("group", "g_a1").is_none());
        assert!(book.name("user", "u_a99").is_none());
        assert!(book.avatar("f_a1").is_none());
        assert!(book.meta("oa_a1").is_none());
        assert!(book.meta("100000901").is_none());
        assert_eq!(
            book.canonicalize_user_id("100000001", "200000002"),
            "100000001"
        );
        assert!(rt.captcha_pending().is_none());
        assert_eq!(*rt.inner.last_service_map_attempt_ms.lock().unwrap(), 0);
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
    async fn device_profile_login_rejected_preserves_active_session_and_logout_keeps_profile() {
        let root = Fixture::new();
        let mode = Arc::new(Mutex::new("direct".to_owned()));

        async fn auth_handler(
            State(mode): State<Arc<Mutex<String>>>,
            uri: Uri,
            headers: axum::http::HeaderMap,
        ) -> Json<Value> {
            let zcid = headers
                .get("zcid")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let cur_mode = mode.lock().unwrap().clone();
            match uri.path() {
                "/sdk/mobile/ios" => Json(json!({
                    "error_code": 0,
                    "data": { "sdkId": "sdk_mock_1" },
                })),
                "/id/mobile/ios" => Json(json!({
                    "error_code": 0,
                    "data": { "deviceId": "2001.MOCK.DEV.1", "expire": 4_102_444_800_i64 },
                })),
                "/api/register/verifyClientInfo" => Json(json!({
                    "error_code": 0,
                    "data": encrypt_zcid_params(&json!({"session_token": "zk000.mock_tok"}), &zcid).unwrap(),
                })),
                "/api/register/activePasswordWithQuestion" => {
                    if cur_mode == "rejected" {
                        Json(json!({
                            "error_code": 2001,
                            "error_message": "Wrong password",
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
                                    "hostName": "127.0.0.1",
                                    "hostPort": 1,
                                    "key": 5,
                                    "pubKey": "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE=",
                                }],
                            }), &zcid).unwrap(),
                        }))
                    }
                }
                _ => Json(json!({"error_code": -1, "error_message": "unexpected path"})),
            }
        }

        let app = Router::new()
            .route("/sdk/mobile/ios", post(auth_handler))
            .route("/id/mobile/ios", post(auth_handler))
            .route("/api/register/verifyClientInfo", post(auth_handler))
            .route("/api/register/activePasswordWithQuestion", post(auth_handler))
            .with_state(Arc::clone(&mode));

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

        // a) Default login keeps status().device_profile == Some("iphone")
        let outcome = rt
            .login_password_with_client(&client, "0912345678", "secret_pw", None)
            .await
            .unwrap();
        assert!(matches!(outcome, LoginOutcome::Authenticated { .. }), "{outcome:?}");
        assert_eq!(rt.status().device_profile, Some("iphone"));
        assert_eq!(
            rt.inner.store.load().unwrap().device.unwrap().profile(),
            DeviceProfile::Iphone
        );

        // b) Rejected login (2001) with Ipad while iPhone session is active must NOT overwrite device profile
        *mode.lock().unwrap() = "rejected".to_owned();
        let rejected = rt
            .login_password_with_client_profile(
                &client,
                "0912345678",
                "wrong_pw",
                None,
                Some(DeviceProfile::Ipad),
            )
            .await
            .unwrap();
        assert!(
            matches!(rejected, LoginOutcome::Rejected { error_code: Some(2001), .. }),
            "{rejected:?}"
        );
        assert_eq!(rt.status().device_profile, Some("iphone"));
        assert_eq!(
            rt.inner.store.load().unwrap().device.unwrap().profile(),
            DeviceProfile::Iphone
        );

        // c) Logout, then login with Some(DeviceProfile::Ipad) -> persists on disk and in RAM
        rt.logout().await.unwrap();
        *mode.lock().unwrap() = "direct".to_owned();
        let ipad_outcome = rt
            .login_password_with_client_profile(
                &client,
                "0912345678",
                "secret_pw",
                None,
                Some(DeviceProfile::Ipad),
            )
            .await
            .unwrap();
        assert!(matches!(ipad_outcome, LoginOutcome::Authenticated { .. }), "{ipad_outcome:?}");
        assert_eq!(rt.status().device_profile, Some("ipad"));
        assert_eq!(
            rt.inner.store.load().unwrap().device.unwrap().profile(),
            DeviceProfile::Ipad
        );

        // d) Logout keeps device_profile == Some("ipad") in RAM and on disk
        rt.logout().await.unwrap();
        assert!(!rt.status().logged_in);
        assert_eq!(rt.status().device_profile, Some("ipad"));
        let disk_after_logout = rt.inner.store.load().unwrap();
        assert!(disk_after_logout.session.is_none());
        assert_eq!(disk_after_logout.device.unwrap().profile(), DeviceProfile::Ipad);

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

    #[test]
    fn keeps_valid_mobile_session_when_web_session_missing_and_hint_is_pc_uid() {
        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let mut session = test_session(900_005_311, &dev.zcid);
        session.key_set_id = Some("ks_ha200_live_16".into());
        session.key_set_value = Some(STANDARD.encode([0x55_u8; 32]));
        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev),
                session: Some(session),
                updated_at_ms: 1_700_000_000_000,
            })
            .unwrap();
        assert!(!root.0.join("session.json").exists());

        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            Some("710000000000001393".into()),
        );
        let status = rt.status();
        assert!(status.logged_in);
        assert_eq!(status.uid, Some(900_005_311));
        assert_eq!(status.account_uid.as_deref(), Some("710000000000001393"));
        assert!(status.has_key_set);
        assert!(status.last_error.is_none());
        assert_eq!(rt.expected_mobile_uid(), Some(900_005_311));
    }

    #[test]
    fn recorded_mobile_uid_mismatch_rejects_with_reason_and_keeps_disk_file() {
        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let store = MobileSessionStore::new(&root.0);
        store
            .save(&MobileStateFile {
                device: Some(dev.clone()),
                session: Some(test_session(999_000_111, &dev.zcid)),
                updated_at_ms: 1_700_000_000_000,
            })
            .unwrap();
        let disk_before = std::fs::read(root.0.join("mobile_session.json")).unwrap();

        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new_with_mobile_uid(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            Some("710000000000001393".into()),
            Some(900_005_311),
        );
        let status = rt.status();
        assert!(!status.logged_in);
        assert!(status.uid.is_none());
        assert_eq!(rt.expected_mobile_uid(), Some(900_005_311));
        let reason = status.last_error.expect("mismatch must populate last_error");
        assert!(reason.contains("999000111"));
        assert!(reason.contains("900005311"));

        assert_eq!(
            std::fs::read(root.0.join("mobile_session.json")).unwrap(),
            disk_before
        );
        assert_eq!(store.load().unwrap().session.unwrap().uid, 999_000_111);
    }

    #[tokio::test]
    async fn blocked_disk_session_survives_rejected_login_and_otp_until_matching_auth() {
        let root = Fixture::new();
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        dev.device_identifier = Some("2001.MOCK.DEV.1".into());
        dev.device_identifier_expires_at_ms = Some(4_102_444_800_000);
        let store = MobileSessionStore::new(&root.0);
        store.save(&MobileStateFile {
            device: Some(dev.clone()),
            session: Some(test_session(999_000_111, &dev.zcid)),
            updated_at_ms: 1_700_000_000_000,
        }).unwrap();
        let path = root.0.join("mobile_session.json");
        let disk_before = std::fs::read(&path).unwrap();
        let rt = MobileRuntime::new_with_mobile_uid(
            root.0.clone(), root.0.join("proxy.json"),
            Arc::new(crate::events::EventHub::default()),
            Some("710000000000001393".into()), Some(900_005_311),
        );
        let reason = rt.status().last_error.unwrap();
        for outcome in [
            LoginOutcome::Rejected {
                error_code: Some(2046), error_message: "Password is reset".into(),
            },
            LoginOutcome::OtpRequired {
                fields: vec!["otp".into()], error_code: Some(2012),
                error_message: None, otp_length: 6,
                sms_gateway: None, sms_content_hint: None,
            },
            LoginOutcome::SecureVerification {
                secure_url: "https://accounts.zalo.me/verify?session=fixture".into(),
                error_code: 2048,
            },
        ] {
            let challenge = PendingLoginChallenge::new_secure(
                "0900000000".into(),
                "https://accounts.zalo.me/verify?session=fixture",
                Some("fixture".into()), now_ms(),
            );
            rt.persist_login_step(rt.current_gen(), dev.clone(), &outcome,
                Some(challenge), false).await.unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), disk_before);
            assert!(!rt.status().logged_in);
            assert!(rt.status().pending_otp);
            assert_eq!(rt.status().last_error.as_deref(), Some(reason.as_str()));
        }

        // Exercise the separate disk-write path after requesting an OTP.
        async fn otp_handler(State(zcid): State<String>, uri: Uri) -> Json<Value> {
            let data = if uri.path().ends_with("verifyClientInfo") {
                json!({"session_token": "zk000.mock_tok"})
            } else {
                json!({"activation_token": "act_tok_refreshed",
                    "activation_type": 1, "activationNumber": 6})
            };
            Json(json!({"error_code": 0,
                "data": encrypt_zcid_params(&data, &zcid).unwrap()}))
        }
        let app = Router::new()
            .route("/api/register/verifyClientInfo", post(otp_handler))
            .route("/api/register/getActivationCode", post(otp_handler))
            .with_state(dev.zcid.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let srv_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        let client = MobileLoginClient::with_hosts(&base, &base, None).unwrap();
        assert!(rt.request_otp_with_client(&client, "sms").await.unwrap().sent);
        srv_task.abort();
        assert_eq!(std::fs::read(&path).unwrap(), disk_before);
        assert!(rt.status().pending_otp);
        assert!(!rt.status().logged_in);

        let mut wrong = test_session(888_000_222, &dev.zcid);
        wrong.socket_servers.clear();
        assert!(matches!(rt.persist_login_step(rt.current_gen(), dev.clone(),
            &LoginOutcome::Authenticated { session: wrong }, None, true).await,
            Err(MobileError::SafetyGate(_))));
        assert_eq!(std::fs::read(&path).unwrap(), disk_before);

        let mut matching = test_session(900_005_311, &dev.zcid);
        matching.socket_servers.clear();
        rt.persist_login_step(rt.current_gen(), dev.clone(),
            &LoginOutcome::Authenticated { session: matching }, None, true).await.unwrap();
        assert_eq!(store.load().unwrap().session.unwrap().uid, 900_005_311);
        assert!(rt.status().logged_in);
        assert!(!rt.status().pending_otp);
        assert!(rt.status().last_error.is_none());
        // Plain Rejected while an active session exists must NOT overwrite device on disk,
        // while ordinary unauthenticated challenge saves resume after a matching login.
        let next_device = MobileDeviceIdentity::generate_new().unwrap();
        rt.persist_login_step(rt.current_gen(), next_device.clone(),
            &LoginOutcome::Rejected { error_code: Some(2046),
                error_message: "Password is reset".into() }, None, false).await.unwrap();
        let after_rejected = store.load().unwrap();
        assert_eq!(after_rejected.device.unwrap(), dev);
        assert_eq!(after_rejected.session.unwrap().uid, 900_005_311);

        let next_challenge = PendingLoginChallenge::new_secure(
            "0900000000".into(),
            "https://accounts.zalo.me/verify?session=fixture2",
            Some("fixture2".into()),
            now_ms(),
        );
        rt.persist_login_step(
            rt.current_gen(),
            next_device.clone(),
            &LoginOutcome::OtpRequired {
                fields: vec!["otp".into()],
                error_code: Some(2012),
                error_message: None,
                otp_length: 6,
                sms_gateway: None,
                sms_content_hint: None,
            },
            Some(next_challenge),
            false,
        )
        .await
        .unwrap();
        let saved = store.load().unwrap();
        assert_eq!(saved.device.unwrap(), next_device);
        assert_eq!(saved.session.unwrap().uid, 900_005_311);
        rt.logout().await.unwrap();
        assert!(store.load().unwrap().session.is_none());
    }

    #[tokio::test]
    async fn persist_login_step_pins_first_mobile_uid_and_rejects_mismatch() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events.clone(),
            Some("710000000000001393".into()),
        );
        assert_eq!(rt.expected_mobile_uid(), None);

        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let mut s1 = test_session(900_005_311, &dev.zcid);
        s1.socket_servers.clear();
        rt.persist_login_step(
            rt.current_gen(),
            dev.clone(),
            &LoginOutcome::Authenticated { session: s1 },
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(rt.expected_mobile_uid(), Some(900_005_311));
        assert_eq!(rt.status().uid, Some(900_005_311));

        let mut s2 = test_session(888_000_222, &dev.zcid);
        s2.socket_servers.clear();
        let err = rt
            .persist_login_step(
                rt.current_gen(),
                dev.clone(),
                &LoginOutcome::Authenticated { session: s2.clone() },
                None,
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, MobileError::SafetyGate(_)));
        assert_eq!(rt.status().uid, Some(900_005_311));
        let reason = rt.status().last_error.expect("mismatch must set last_error");
        assert!(reason.contains("888000222"));
        assert!(reason.contains("900005311"));

        rt.logout().await.unwrap();
        assert_eq!(rt.expected_mobile_uid(), Some(900_005_311));
        let err_after_logout = rt
            .persist_login_step(
                rt.current_gen(),
                dev.clone(),
                &LoginOutcome::Authenticated { session: s2 },
                None,
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(err_after_logout, MobileError::SafetyGate(_)));
        assert!(!rt.status().logged_in);

        // Unpinned runtime clears expected_mobile_uid on logout().
        let unpinned_root = Fixture::new();
        let unpinned = MobileRuntime::new(
            unpinned_root.0.clone(),
            unpinned_root.0.join("proxy.json"),
            events,
            None,
        );
        let mut u1 = test_session(111, &dev.zcid);
        u1.socket_servers.clear();
        unpinned
            .persist_login_step(
                unpinned.current_gen(),
                dev.clone(),
                &LoginOutcome::Authenticated { session: u1 },
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(unpinned.expected_mobile_uid(), Some(111));
        unpinned.logout().await.unwrap();
        assert_eq!(unpinned.expected_mobile_uid(), None);
        let mut u2 = test_session(222, &dev.zcid);
        u2.socket_servers.clear();
        unpinned
            .persist_login_step(
                unpinned.current_gen(),
                dev,
                &LoginOutcome::Authenticated { session: u2 },
                None,
                false,
            )
            .await
            .unwrap();
        assert_eq!(unpinned.expected_mobile_uid(), Some(222));
        assert_eq!(unpinned.status().uid, Some(222));
    }

    #[tokio::test]
    async fn start_recall_worker_configures_ingress_without_deadlock_and_restarts_finished() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(root.0.clone(), root.0.join("proxy.json"), events, None);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let mut session = test_session(100, &dev.zcid);
        session.socket_servers.clear();
        rt.persist_login_step(
            rt.current_gen(),
            dev,
            &LoginOutcome::Authenticated { session },
            None,
            false,
        )
        .await
        .unwrap();

        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        rt.set_chat_hooks(hooks);
        let finished = tokio::spawn(async {});
        while !finished.is_finished() {
            tokio::task::yield_now().await;
        }
        *rt.inner.recall_task.lock().unwrap() = Some(finished);
        assert_eq!(rt.background_task_count(), 0);

        rt.start_recall_worker(&root.0, Duration::from_secs(1));
        assert!(rt.chat_ingress().is_some());
        assert_eq!(rt.background_task_count(), 1);
        if let Some(h) = rt.inner.recall_task.lock().unwrap().take() {
            h.abort();
        }
    }

    #[tokio::test]
    async fn sync_service_map_fetches_bin_and_upload_config_and_persists() {
        use axum::routing::get;

        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(root.0.clone(), root.0.join("proxy.json"), events, None);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let session = test_session(100, &dev.zcid);
        let zcid = dev.zcid.clone();

        rt.persist_login_step(
            rt.current_gen(),
            dev,
            &LoginOutcome::Authenticated { session },
            None,
            false,
        )
        .await
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let bin_payload = json!({
            "photo_talk": [
                "https://photo.api.zaloapp.com",
                "https://photo2.api.zaloapp.com"
            ],
            "group_api": ["https://group.api.zaloapp.com"],
            "register_talk_m_s": [&base_url]
        });
        let bin_hex = service_map::encrypt_service_map_bin(&bin_payload);
        let settings_enc = encrypt_zcid_params(
            &json!({
                "settings": {
                    "uploadConfig": {
                        "api_url": "https://uploadcfg.zaloapp.com/api/v1/video/upload-config"
                    }
                }
            }),
            &zcid,
        )
        .unwrap();

        let app = Router::new()
            .route(
                "/service_map_all.bin",
                get(move || {
                    let body = bin_hex.clone();
                    async move { body }
                }),
            )
            .route(
                "/api/settings/getListZaloSettings",
                post(move || {
                    let data = settings_enc.clone();
                    async move { Json(json!({ "error_code": 0, "data": data })) }
                }),
            );

        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        rt.set_service_map_mirrors_for_test(vec![format!("{base_url}/service_map_all.bin")]);
        let synced = rt.sync_service_map(true).await.unwrap();
        assert!(synced);

        let (_, mem_sess) = rt.session_with_gen().unwrap();
        assert_eq!(
            mem_sess.service_hosts.get("photo_talk").map(String::as_str),
            Some("https://photo.api.zaloapp.com")
        );
        assert_eq!(
            mem_sess.service_host_lists.get("photo_talk"),
            Some(&vec![
                "https://photo.api.zaloapp.com".to_owned(),
                "https://photo2.api.zaloapp.com".to_owned(),
            ])
        );
        assert_eq!(
            mem_sess.service_hosts.get("group_api").map(String::as_str),
            Some("https://group.api.zaloapp.com")
        );
        assert_eq!(
            mem_sess.service_hosts.get("upload_config").map(String::as_str),
            Some("https://uploadcfg.zaloapp.com/api/v1/video/upload-config")
        );
        assert_eq!(
            mem_sess.service_host_lists.get("upload_config"),
            Some(&vec![
                "https://uploadcfg.zaloapp.com/api/v1/video/upload-config".to_owned()
            ])
        );
        assert!(mem_sess.service_map_synced_at_ms > 0);

        let persisted = MobileSessionStore::new(&root.0)
            .load()
            .unwrap()
            .session
            .unwrap();
        assert_eq!(
            persisted.service_hosts.get("photo_talk").map(String::as_str),
            Some("https://photo.api.zaloapp.com")
        );
        assert_eq!(
            persisted.service_hosts.get("group_api").map(String::as_str),
            Some("https://group.api.zaloapp.com")
        );
        assert_eq!(
            persisted.service_hosts.get("upload_config").map(String::as_str),
            Some("https://uploadcfg.zaloapp.com/api/v1/video/upload-config")
        );
        assert!(persisted.service_map_synced_at_ms > 0);

        srv.abort();
    }

    #[tokio::test]
    async fn ensure_service_map_ready_refreshes_expired_table_even_when_upload_config_present() {
        use axum::routing::get;

        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(root.0.clone(), root.0.join("proxy.json"), events, None);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let zcid = dev.zcid.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let mut sess = test_session(100, &zcid);
        let expired_ts = now_ms() - DEFAULT_SERVICE_MAP_SYNC_TTL_MS - 1_000;
        sess.service_hosts.insert(
            "upload_config".to_owned(),
            "https://old-uploadcfg.example/old".to_owned(),
        );
        sess.service_host_lists.insert(
            "upload_config".to_owned(),
            vec!["https://old-uploadcfg.example/old".to_owned()],
        );
        sess.service_hosts
            .insert("register_talk_m_s".to_owned(), base_url.clone());
        sess.service_host_lists
            .insert("register_talk_m_s".to_owned(), vec![base_url.clone()]);
        sess.service_map_synced_at_ms = expired_ts;

        rt.persist_login_step(
            rt.current_gen(),
            dev,
            &LoginOutcome::Authenticated {
                session: sess.clone(),
            },
            None,
            false,
        )
        .await
        .unwrap();
        let (session_gen, stored_sess) = rt.session_with_gen().unwrap();

        let bin_payload = json!({
            "photo_talk": ["https://photo-new.example"],
            "register_talk_m_s": [&base_url]
        });
        let bin_hex = service_map::encrypt_service_map_bin(&bin_payload);
        let settings_enc = encrypt_zcid_params(
            &json!({
                "settings": {
                    "uploadConfig": {
                        "api_url": "https://new-uploadcfg.example/api/v1/video/upload-config"
                    }
                }
            }),
            &zcid,
        )
        .unwrap();

        let app = Router::new()
            .route(
                "/service_map_all.bin",
                get(move || {
                    let body = bin_hex.clone();
                    async move { body }
                }),
            )
            .route(
                "/api/settings/getListZaloSettings",
                post(move || {
                    let data = settings_enc.clone();
                    async move { Json(json!({ "error_code": 0, "data": data })) }
                }),
            );

        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        rt.set_service_map_mirrors_for_test(vec![format!("{base_url}/service_map_all.bin")]);
        let refreshed = rt
            .ensure_service_map_ready(session_gen, stored_sess)
            .await
            .unwrap();
        assert_eq!(
            refreshed.service_hosts.get("upload_config").map(String::as_str),
            Some("https://new-uploadcfg.example/api/v1/video/upload-config")
        );
        assert!(refreshed.service_map_synced_at_ms > expired_ts);

        srv.abort();
    }

    #[tokio::test]
    async fn ensure_service_map_ready_aborts_when_session_gen_changes_during_sync() {
        use axum::routing::get;

        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(root.0.clone(), root.0.join("proxy.json"), events, None);
        let dev1 = MobileDeviceIdentity::generate_new().unwrap();
        let sess1 = test_session(100, &dev1.zcid);

        rt.persist_login_step(
            rt.current_gen(),
            dev1,
            &LoginOutcome::Authenticated { session: sess1 },
            None,
            false,
        )
        .await
        .unwrap();
        let (gen1, stored_sess1) = rt.session_with_gen().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let bin_hex = service_map::encrypt_service_map_bin(&json!({
            "photo_talk": ["https://photo.example"]
        }));

        let app = Router::new().route(
            "/service_map_all.bin",
            get({
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                let body = bin_hex.clone();
                move || {
                    let entered = Arc::clone(&entered);
                    let release = Arc::clone(&release);
                    let body = body.clone();
                    async move {
                        entered.notify_one();
                        release.notified().await;
                        body
                    }
                }
            }),
        );

        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        rt.set_service_map_mirrors_for_test(vec![format!("{base_url}/service_map_all.bin")]);

        let ensure_fut = rt.ensure_service_map_ready(gen1, stored_sess1);
        let switch_fut = async {
            entered.notified().await;
            let dev2 = MobileDeviceIdentity::generate_new().unwrap();
            let sess2 = test_session(100, &dev2.zcid);
            rt.persist_login_step(
                gen1,
                dev2,
                &LoginOutcome::Authenticated { session: sess2 },
                None,
                false,
            )
            .await
            .unwrap();
            release.notify_one();
        };

        let (res, ()) = tokio::join!(ensure_fut, switch_fut);
        assert!(matches!(res, Err(MobileError::SafetyGate(_))));

        srv.abort();
    }

    #[tokio::test]
    async fn ensure_service_map_ready_aborts_when_session_logs_out_during_sync() {
        use axum::routing::get;

        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(root.0.clone(), root.0.join("proxy.json"), events, None);
        let dev1 = MobileDeviceIdentity::generate_new().unwrap();
        let sess1 = test_session(100, &dev1.zcid);

        rt.persist_login_step(
            rt.current_gen(),
            dev1,
            &LoginOutcome::Authenticated { session: sess1 },
            None,
            false,
        )
        .await
        .unwrap();
        let (gen1, stored_sess1) = rt.session_with_gen().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let bin_hex = service_map::encrypt_service_map_bin(&json!({
            "photo_talk": ["https://photo.example"]
        }));

        let app = Router::new().route(
            "/service_map_all.bin",
            get({
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                let body = bin_hex.clone();
                move || {
                    let entered = Arc::clone(&entered);
                    let release = Arc::clone(&release);
                    let body = body.clone();
                    async move {
                        entered.notify_one();
                        release.notified().await;
                        body
                    }
                }
            }),
        );

        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        rt.set_service_map_mirrors_for_test(vec![format!("{base_url}/service_map_all.bin")]);

        let ensure_fut = rt.ensure_service_map_ready(gen1, stored_sess1);
        let logout_fut = async {
            entered.notified().await;
            rt.logout().await.unwrap();
            release.notify_one();
        };

        let (res, ()) = tokio::join!(ensure_fut, logout_fut);
        assert!(matches!(res, Err(MobileError::SafetyGate(_))));
        assert!(rt.session_with_gen().is_none());

        srv.abort();
    }

    #[tokio::test]
    async fn sync_my_cloud_history_paginates_ingests_and_stops_on_repeated_cursor() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(root.0.clone(), root.0.join("proxy.json"), events.clone(), None);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let zcid = dev.zcid.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let mut session = test_session(100, &zcid);
        session.femc_host = base_url.clone();
        session.service_hosts.insert("fe_mc".into(), base_url);

        rt.persist_login_step(
            rt.current_gen(),
            dev,
            &LoginOutcome::Authenticated { session },
            None,
            false,
        )
        .await
        .unwrap();

        let call_count = Arc::new(AtomicUsize::new(0));
        let call_count_srv = call_count.clone();
        let zcid_srv = zcid.clone();
        let app = Router::new().route(
            "/api/cm/femc",
            post(move || {
                let n = call_count_srv.fetch_add(1, Ordering::SeqCst);
                let z = zcid_srv.clone();
                async move {
                    let payload = match n {
                        0 => json!({
                            "hasMore": true,
                            "lastClientMsgId": 100,
                            "lastGlobalMsgId": 900,
                            "msg": [
                                { "globalMsgId": 902, "cliMsgId": 102, "fromU": 100, "ts": 1_730_538_920_000_i64, "msgType": "webchat", "msg": "Trang 1 tin A" },
                                { "globalMsgId": 901, "cliMsgId": 101, "fromU": 23683521, "ts": 1_730_538_919_000_i64, "msgType": "chat.file", "attach": { "fileName": "tep.pdf" } }
                            ]
                        }),
                        1 => json!({
                            "hasMore": true,
                            "lastClientMsgId": 100,
                            "lastGlobalMsgId": 900,
                            "msg": [
                                { "globalMsgId": 899, "cliMsgId": 99, "fromU": 100, "ts": 1_730_538_918_000_i64, "msgType": "webchat", "msg": "Trang 2 lap cursor" }
                            ]
                        }),
                        _ => json!({ "hasMore": false, "msg": [] }),
                    };
                    let enc = encrypt_zcid_params(&payload, &z).unwrap();
                    Json(json!({ "error_code": 0, "data": enc }))
                }
            }),
        );
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        let store = Arc::new(crate::store::Store::open(&root.0, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());

        let summary = rt
            .sync_my_cloud_history(
                &ingress,
                "23683521",
                None,
                None,
                5,
                msg_ops::MY_CLOUD_TRACKING_MANUAL,
            )
            .await
            .unwrap();

        assert_eq!(summary.pages, 2);
        assert_eq!(summary.fetched, 3);
        assert_eq!(summary.added, 3);
        assert!(!summary.has_more);
        assert_eq!(summary.last_msg_id.as_deref(), Some("900"));
        assert_eq!(summary.last_cli_msg_id.as_deref(), Some("100"));
        assert!(summary.error.is_none());

        let (hist, _) = store.history("user", "23683521", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 3);
        assert!(hist.iter().any(|m| m["id"] == "901" && m["kind"] == "file"));
        assert!(hist.iter().any(|m| m["id"] == "899" && m["global_msg_id"] == "899"));

        srv.abort();
    }

    #[tokio::test]
    async fn fetch_my_cloud_history_page_marks_session_expired_on_femc_invalid_session() {
        let root = Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = MobileRuntime::new(root.0.clone(), root.0.join("proxy.json"), events, None);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let zcid = dev.zcid.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let mut session = test_session(100, &zcid);
        session.femc_host = base_url.clone();
        session.service_hosts.insert("fe_mc".into(), base_url);

        rt.persist_login_step(
            rt.current_gen(),
            dev,
            &LoginOutcome::Authenticated { session },
            None,
            false,
        )
        .await
        .unwrap();

        let app = Router::new().route(
            "/api/cm/femc",
            post(|| async {
                Json(json!({
                    "error_code": ERR_FEMC_INVALID_SESSION,
                    "error_message": "Phien het han"
                }))
            }),
        );
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let err = rt
            .fetch_my_cloud_history_page(0, 0, msg_ops::MY_CLOUD_TRACKING_MANUAL)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            MobileError::SessionExpired {
                code: ERR_FEMC_INVALID_SESSION,
                ..
            }
        ));
        assert!(rt.session_with_gen().unwrap().1.is_expired());

        srv.abort();
    }
}
