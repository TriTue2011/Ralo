use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::task::JoinHandle;

use crate::{
    config::Config,
    receive::{Receive, Settings},
    webhooks::Webhooks,
    zalo::{
        health::{self, AccountHealth},
        http::ZaloEndpoints,
        qr_login::{self, ClientKind, LoginOptions},
        session::{Session, SessionStore},
        ws,
    },
};
use super::account_registry::AccountRegistry;

struct State {
    session: Option<Session>,
    client: ClientKind,
    identity: (i64, i64),
    receive: Option<Arc<Receive>>,
    receive_error: String,
    monitor: Option<JoinHandle<()>>,
    last_sync: &'static str,
    last_ctrl: &'static str,
    last_sync_error: String,
    last_ctrl_error: String,
    last_ws: Option<Value>,
    session_end_reason: &'static str,
    /// Chế độ tài khoản không khớp kiểu phiên đã lưu (PC/Web) — báo thay cho lý do kết thúc phiên.
    mode_mismatch_notice: Option<String>,
    keepalive_state: &'static str,
}

fn notice_for_end_reason(
    reason: &str,
    client: ClientKind,
    last_transport: Option<&health::Event>,
    phone_logged_in: bool,
) -> String {
    let label = match client {
        ClientKind::Web => "Phiên Web",
        ClientKind::Pc => "Phiên PC",
    };
    let is_3003 = last_transport
        .is_some_and(|e| e.detail.contains("3003") || e.detail.contains("KICKOUT"));
    match reason {
        health::REASON_REMOTE_REVOKED if is_3003 => {
            if phone_logged_in {
                format!(
                    "{label} bị máy chủ đăng xuất ({reason}) vì tài khoản vừa đăng nhập kiểu Điện thoại (cùng lúc chỉ giữ được một)."
                )
            } else {
                format!(
                    "{label} bị máy chủ đăng xuất (3003 KICKOUT_BY_WORKER, {reason}) vì tài khoản vừa đăng nhập kiểu Điện thoại hoặc ở nơi khác (cùng lúc chỉ giữ được một)."
                )
            }
        }
        health::REASON_REMOTE_REVOKED => {
            format!(
                "{label} đã bị đá hoặc đăng nhập ở nơi khác ({reason}). App đã dừng tự nối lại; hãy quét mã QR để đăng nhập lại."
            )
        }
        health::REASON_SESSION_REJECTED => {
            format!(
                "{label} đã hết hạn hoặc bị máy chủ từ chối ({reason}). Hãy quét mã QR để đăng nhập lại."
            )
        }
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoreplyWorkerKey {
    Pc(usize),
    Mobile(u64),
}

struct ActiveAutoreplyWorker {
    key: AutoreplyWorkerKey,
    handle: JoinHandle<()>,
}

enum AutoreplyTarget {
    Pc(Arc<Receive>),
    Mobile { expected_gen: u64 },
}

pub(super) struct AccountRuntime {
    state: Mutex<State>,
    session_mode: Mutex<crate::accounts::SessionMode>,
    pub(super) mode_switch: Arc<tokio::sync::RwLock<()>>,
    store: SessionStore,
    endpoints: ZaloEndpoints,
    computer: String,
    cookie_name: String,
    cipher_key: Option<Vec<u8>>,
    settings: Settings,
    pub(super) health: Arc<AccountHealth>,
    pub(super) hooks: Arc<Webhooks>,
    pub(super) events: Arc<crate::events::EventHub>,
    media: Option<Arc<dyn crate::calls::MediaTransport>>,
    media_slot: Arc<tokio::sync::Semaphore>,
    sync_retry_at: Mutex<Option<Instant>>,
    mobile_call_init: Mutex<()>,
    mobile_deletion_task: Mutex<Option<(u64, JoinHandle<()>)>>,
    mobile_backup_task: Mutex<Option<(u64, JoinHandle<()>)>>,
    kb_online_sync_task: Mutex<Option<JoinHandle<()>>>,
    autoreply_worker: Mutex<Option<ActiveAutoreplyWorker>>,
    pub(super) dir: std::path::PathBuf,
    pub(super) devices: Arc<crate::calls::devices::Devices>,
    pub(super) trace: Arc<crate::calls::trace::CallTrace>,
    pub(super) feed_cache: Arc<super::feed::FeedCache>,
    pub(super) feed_history: Arc<super::feed::FeedHistory>,
    pub(super) ai: Arc<crate::ai::AiStore>,
    pub(super) autoreply: Arc<crate::ai::autoreply::AutoReplyService>,
    pub(super) deletion: Arc<crate::auto_delete::Scheduler>,
    pub(super) mobile: Arc<crate::mobile::MobileRuntime>,
}

impl AccountRuntime {
    pub(super) fn load(
        config: &Config,
        dir: &std::path::Path,
        expected_uid: Option<&str>,
        endpoints: ZaloEndpoints,
        media: Option<Arc<dyn crate::calls::MediaTransport>>,
        media_slot: Arc<tokio::sync::Semaphore>,
        events: Arc<crate::events::EventHub>,
    ) -> Self {
        Self::load_with_mobile_uid(config, dir, expected_uid, None, endpoints, media, media_slot, events)
    }

    pub(super) fn load_with_mobile_uid(
        config: &Config,
        dir: &std::path::Path,
        expected_uid: Option<&str>,
        expected_mobile_uid: Option<i64>,
        endpoints: ZaloEndpoints,
        media: Option<Arc<dyn crate::calls::MediaTransport>>,
        media_slot: Arc<tokio::sync::Semaphore>,
        events: Arc<crate::events::EventHub>,
    ) -> Self {
        let store = SessionStore::new(dir);
        let saved_session = if let Some(uid) = expected_uid {
            crate::accounts::Accounts::load_session(dir, uid)
        } else {
            store.load()
        }
        .filter(|session| crate::accounts::valid_uid(&session.uid_text()));
        let health = AccountHealth::open(dir);
        let metadata = crate::accounts::Accounts::open(&config.data_dir, if dir == config.data_dir { saved_session.as_ref() } else { None });
        let saved_uid = saved_session.as_ref().map(Session::uid_text);
        let mode_key = expected_uid.or(saved_uid.as_deref()).unwrap_or(metadata.root_uid()).to_owned();
        // Chưa từng ghi chế độ (dữ liệu trước khi có chế độ) ⇒ kiểu phiên đã lưu là sự thật; không coi mặc định PC.
        let mode = if metadata.has_mode(&mode_key) {
            metadata.mode(&mode_key)
        } else if saved_session.as_ref().and_then(Session::client) == Some(ClientKind::Web) {
            crate::accounts::SessionMode::Web
        } else {
            crate::accounts::SessionMode::Pc
        };
        let pc_enabled = mode != crate::accounts::SessionMode::Mobile;
        let expected_client = if mode == crate::accounts::SessionMode::Web { ClientKind::Web } else { ClientKind::Pc };
        let mismatch = saved_session.as_ref().filter(|s| pc_enabled && s.client().unwrap_or(ClientKind::Pc) != expected_client)
            .map(|s| format!("Phiên đã lưu là kiểu {}, tài khoản đang ở chế độ {}", s.client().unwrap_or(ClientKind::Pc).name(), expected_client.name()));
        let session = saved_session.filter(|s| pc_enabled && s.client().unwrap_or(ClientKind::Pc) == expected_client);
        let saved_client = session.as_ref().and_then(Session::client);
        let identity = saved_client.unwrap_or(expected_client).identity();
        let client = expected_client;
        let mut settings = Settings::from_config(config);
        settings.dir = dir.into();
        health.record("start", if session.is_some() { "restored" } else { "idle" });
        let (last_sync, last_ctrl, last_sync_error, keepalive_state, session_end_reason) = if session.is_some() {
            ("idle", "idle", String::new(), "unknown", "")
        } else {
            match health.last("session_end").map(|ev| ev.detail).as_deref() {
                Some(health::REASON_REMOTE_REVOKED) => (
                    "kicked_out",
                    "kicked_out",
                    health::REASON_REMOTE_REVOKED.to_owned(),
                    "expired",
                    health::REASON_REMOTE_REVOKED,
                ),
                Some(health::REASON_SESSION_REJECTED) => (
                    "auth_failed",
                    "auth_failed",
                    health::REASON_SESSION_REJECTED.to_owned(),
                    "expired",
                    health::REASON_SESSION_REJECTED,
                ),
                Some(health::REASON_LOCAL_LOGOUT) => (
                    "logged_out",
                    "logged_out",
                    String::new(),
                    "unknown",
                    "",
                ),
                _ => ("idle", "idle", String::new(), "unknown", ""),
            }
        };
        let mobile = Arc::new(crate::mobile::MobileRuntime::new_with_mobile_uid(
            dir.to_path_buf(),
            config.data_dir.join("proxy.json"),
            events.clone(),
            expected_uid
                .map(str::to_owned)
                .or_else(|| session.as_ref().map(Session::uid_text)),
            expected_mobile_uid,
        ));
        let hooks = Webhooks::open(dir, &config.webhook_seed);
        mobile.set_chat_hooks(hooks.clone());
        mobile.set_auto_reconcile_enabled(config.mobile_auto_reconcile);
        let autoreply = Arc::new(crate::ai::autoreply::AutoReplyService::new(dir));
        let deletion = Arc::new(crate::auto_delete::Scheduler::open_resilient(dir.join("auto_delete.json")));
        mobile.set_id_map_changed_hook(Arc::new({
            let autoreply = Arc::clone(&autoreply);
            let deletion = Arc::clone(&deletion);
            move |id_map| {
                autoreply.consolidate_ids(id_map);
                deletion.consolidate_ids(id_map);
            }
        }));
        if !pc_enabled {
            let map = mobile.id_map();
            autoreply.consolidate_ids(&map);
            deletion.consolidate_ids(&map);
        }
        if pc_enabled { mobile.disable_background(); }
        if !pc_enabled && mobile.session_snapshot().is_some() {
            let _ = mobile.configure_chat(dir, hooks.clone());
        }
        Self {
            session_mode: Mutex::new(mode),
            mode_switch: Arc::new(tokio::sync::RwLock::new(())),
            state: Mutex::new(State {
                session,
                client,
                identity,
                receive: None,
                receive_error: String::new(),
                monitor: None,
                last_sync,
                last_ctrl,
                last_sync_error,
                last_ctrl_error: String::new(),
                last_ws: None,
                session_end_reason,
                mode_mismatch_notice: mismatch,
                keepalive_state,
            }),
            store,
            endpoints,
            computer: config.zalo_computer.clone(),
            cookie_name: config.zalo_cookie_name.clone(),
            cipher_key: config.zalo_cipher_key.clone(),
            settings,
            health,
            hooks,
            events,
            media,
            media_slot,
            sync_retry_at: Mutex::new(None),
            mobile_call_init: Mutex::new(()),
            mobile_deletion_task: Mutex::new(None),
            mobile_backup_task: Mutex::new(None),
            kb_online_sync_task: Mutex::new(None),
            autoreply_worker: Mutex::new(None),
            dir: dir.into(),
            devices: Arc::new(crate::calls::devices::Devices::open_mode(dir, config.personal_mode)),
            trace: Arc::new(crate::calls::trace::CallTrace::new(dir)),
            feed_cache: Arc::new(super::feed::FeedCache::new()),
            feed_history: Arc::new(super::feed::FeedHistory::new(dir)),
            autoreply,
            ai: Arc::new(crate::ai::AiStore::open_for_account(dir, Some(&config.data_dir), config.port, config.ingress)),
            deletion,
            mobile,
        }
    }

    pub(super) fn start_receiving(self: &Arc<Self>, accounts: Weak<Mutex<AccountRegistry>>) {
        let mut started_receive: Option<Arc<Receive>> = None;
        {
            let mut state = self.state.lock().unwrap();
            if !self.pc_enabled() { return; }
            if state.receive.is_some() {
                return;
            }
            let Some(session) = &state.session else {
                return;
            };
            let media = self.media.as_ref().map(|media| {
                Arc::new(crate::calls::account_media::AccountMedia::new(media.clone(), self.media_slot.clone()))
                    as Arc<dyn crate::calls::MediaTransport>
            });
            match Receive::start_with_health_trace_and_deletion(
                &self.settings,
                session,
                self.endpoints.clone(),
                state.identity,
                self.hooks.clone(),
                self.events.clone(),
                media,
                self.health.clone(),
                self.trace.clone(),
                Some(self.deletion.clone()),
            ) {
                Ok(receive) => {
                    let receive = Arc::new(receive);
                    receive.calls.set_devices(self.devices.clone(), state.client.name());
                    let valid = receive.valid.clone();
                    let revoked = receive.revoked_notifier();
                    state.receive = Some(receive.clone());
                    started_receive = Some(receive.clone());
                    state.receive_error.clear();
                    let weak = Arc::downgrade(self);
                    let receiver = Arc::downgrade(&receive);
                    state.monitor = Some(tokio::spawn(async move {
                        loop {
                            tokio::select! {
                                _ = revoked.notified() => (),
                                _ = tokio::time::sleep(Duration::from_secs(1)) => (),
                            }
                            if valid.load(std::sync::atomic::Ordering::Acquire) {
                                continue;
                            }
                            let (Some(runtime), Some(receive), Some(accounts)) =
                                (weak.upgrade(), receiver.upgrade(), accounts.upgrade())
                            else {
                                return;
                            };
                            let final_status = receive.status();
                            let reason = receive.end_reason().unwrap_or(health::REASON_SESSION_REJECTED);
                            let mut recorded = false;
                            {
                                let mut accounts = accounts.lock().unwrap();
                                let mut state = runtime.state.lock().unwrap();
                                if state.receive.as_ref().is_some_and(|current| Arc::ptr_eq(current, &receive)) {
                                    // A legacy root may have no accounts.json yet. Keep its ownership
                                    // recoverable after removing a revoked session, including after restart.
                                    let saved = if Arc::ptr_eq(&runtime, &accounts.root) {
                                        accounts.metadata.remember_root(&state.session.as_ref().unwrap().uid_text())
                                    } else {
                                        Ok(())
                                    };
                                    if saved.is_err() {
                                        state.receive_error = "khong_luu_duoc_tai_khoan".into();
                                    } else if runtime.store.clear().is_err() {
                                        state.receive_error = "khong_xoa_duoc_phien_zalo".into();
                                    }
                                    let end_state = if reason == health::REASON_REMOTE_REVOKED {
                                        "kicked_out"
                                    } else {
                                        "auth_failed"
                                    };
                                    state.last_sync = end_state;
                                    state.last_ctrl = end_state;
                                    state.last_sync_error = final_status["sync_error"].as_str().filter(|s| !s.is_empty()).unwrap_or(reason).to_owned();
                                    state.last_ctrl_error = final_status["ctrl_error"].as_str().unwrap_or("").to_owned();
                                    state.last_ws = Some(final_status["ws"].clone());
                                    state.keepalive_state = "expired";
                                    state.session_end_reason = reason;
                                    receive.stop();
                                    state.receive = None;
                                    state.session = None;
                                    recorded = true;
                                }
                            }
                            if recorded {
                                runtime.stop_autoreply_worker_if(AutoreplyWorkerKey::Pc(
                                    Arc::as_ptr(&receive) as usize,
                                ));
                                runtime.feed_cache.clear();
                                runtime.health.record("session_end", reason);
                            }
                            return;
                        }
                    }));
                }
                Err(error) => state.receive_error = error.into(),
            }
        }
        if let Some(recv) = started_receive {
            self.start_autoreply_worker(AutoreplyTarget::Pc(recv));
        }
    }

    pub(super) fn mode(&self) -> crate::accounts::SessionMode {
        *self.session_mode.lock().unwrap()
    }

    pub(super) fn pc_enabled(&self) -> bool {
        super::account_mode::supports(self.mode(), "pc")
    }

    pub(super) fn set_mode(&self, mode: crate::accounts::SessionMode) {
        *self.session_mode.lock().unwrap() = mode;
        if mode != crate::accounts::SessionMode::Mobile {
            self.stop_mobile_local_workers();
            let mut state = self.state.lock().unwrap();
            state.client = if mode == crate::accounts::SessionMode::Web { ClientKind::Web } else { ClientKind::Pc };
            state.identity = state.client.identity();
        }
    }

    pub(super) fn receive(&self) -> Option<Arc<Receive>> {
        if !self.pc_enabled() { return None; }
        self.state
            .lock()
            .unwrap()
            .receive
            .as_ref()
            .filter(|r| r.valid.load(std::sync::atomic::Ordering::Acquire))
            .cloned()
    }

    pub(super) fn call_service(&self) -> Option<Arc<crate::calls::service::CallService>> {
        if self.pc_enabled() {
            return self.receive().map(|r| r.calls.clone());
        }
        if !self.is_logged_in() {
            return None;
        }
        let uid = self.active_uid()?;
        let _guard = self.mobile_call_init.lock().unwrap();
        if let Some(existing) = self.mobile.call_service() {
            if existing.mobile_signaling().is_some_and(|s| s.effective_own() == uid) {
                return Some(existing);
            }
        }
        let media = self.media.as_ref().map(|media| {
            Arc::new(crate::calls::account_media::AccountMedia::new(
                media.clone(),
                self.media_slot.clone(),
            )) as Arc<dyn crate::calls::MediaTransport>
        });
        let sig = Arc::new(crate::mobile::call::MobileCallSignaling::new(
            self.mobile.clone(),
            uid,
        ));
        let calls = crate::calls::service::CallService::new_mobile(
            sig,
            self.hooks.clone(),
            self.events.clone(),
            media,
            &self.dir,
            self.trace.clone(),
        );
        calls.set_contacts(self.mobile.contact_book());
        calls.set_id_map(self.mobile.id_map());
        let client_key = self.state.lock().unwrap().client.name();
        calls.set_devices(self.devices.clone(), client_key);
        self.mobile.set_call_service(calls.clone());
        Some(calls)
    }

    pub(super) fn is_logged_in(&self) -> bool {
        if self.mode() == crate::accounts::SessionMode::Mobile {
            self.mobile.session_snapshot().is_some_and(|s| !s.is_expired())
        } else {
            self.has_session()
        }
    }

    pub(super) fn active_uid(&self) -> Option<String> {
        if self.mode() == crate::accounts::SessionMode::Mobile {
            self.mobile.routing_uid()
        } else {
            self.uid()
        }
    }

    pub(super) fn local_ingress(&self) -> Option<Arc<crate::ingress::Ingress>> {
        if self.pc_enabled() {
            self.receive().map(|r| r.ingress.clone())
        } else {
            self.mobile.configure_chat(&self.dir, self.hooks.clone()).ok()
        }
    }

    pub(super) fn local_file_inbox(&self) -> Option<Arc<crate::zalo::file_inbox::FileInbox>> {
        if self.pc_enabled() {
            self.receive().map(|r| r.file_inbox.clone())
        } else {
            self.mobile.file_inbox(&self.dir, self.endpoints.clone())
        }
    }

    pub(super) fn local_contact_book(&self) -> Arc<crate::zalo::contacts::ContactBook> {
        if self.pc_enabled() {
            self.receive().map(|r| r.contacts.book()).unwrap_or_default()
        } else {
            self.mobile.contact_book()
        }
    }

    pub(super) fn send2me_id_any(&self) -> String {
        if self.pc_enabled() {
            self.send2me_id()
        } else {
            self.mobile
                .session_snapshot()
                .filter(|s| s.send_to_me_id > 0)
                .map(|s| {
                    let raw = s.send_to_me_id.to_string();
                    self.mobile
                        .id_map()
                        .canonical_id(crate::mobile::id_map::IdKind::User, &raw)
                })
                .unwrap_or_default()
        }
    }

    pub(super) fn start_mobile_local_workers(&self) {
        if !self.pc_enabled() && self.mobile.session_snapshot().is_some() {
            let _ = self.mobile.configure_chat(&self.dir, self.hooks.clone());
            self.mobile.start_retention_worker(&self.dir, self.endpoints.clone());
            self.mobile.start_recall_worker(&self.dir, self.settings.recall_poll);
            self.mobile.start_file_download_worker(&self.dir, self.endpoints.clone());
            let _ = self.call_service();
            self.start_mobile_deletion_worker();
            self.start_mobile_backup_worker();
            self.start_mobile_autoreply_worker();
        }
    }

    fn start_autoreply_worker(&self, target: AutoreplyTarget) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let key = match &target {
            AutoreplyTarget::Pc(recv) => AutoreplyWorkerKey::Pc(Arc::as_ptr(recv) as usize),
            AutoreplyTarget::Mobile { expected_gen } => AutoreplyWorkerKey::Mobile(*expected_gen),
        };
        let mut guard = self.autoreply_worker.lock().unwrap();
        match &target {
            AutoreplyTarget::Pc(recv) => {
                if !recv.valid.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
            }
            AutoreplyTarget::Mobile { expected_gen } => {
                if !self.mobile.session_with_gen().is_some_and(|(cur_gen, sess)| {
                    cur_gen == *expected_gen
                        && !sess.is_expired()
                        && self.mobile.is_session_active()
                }) {
                    return;
                }
                let same_active = guard
                    .as_ref()
                    .is_some_and(|w| w.key == key && !w.handle.is_finished());
                if same_active && self.mobile.has_chat_autoreply() {
                    return;
                }
            }
        }
        if matches!(target, AutoreplyTarget::Pc(_)) {
            self.mobile.set_chat_autoreply(None);
        }
        let (ar_tx, mut ar_rx) =
            tokio::sync::mpsc::channel::<crate::ai::autoreply::IncomingMessage>(64);
        match &target {
            AutoreplyTarget::Pc(recv) => recv.ingress.set_autoreply(ar_tx),
            AutoreplyTarget::Mobile { .. } => self.mobile.set_chat_autoreply(Some(ar_tx)),
        }
        let ar_svc = Arc::clone(&self.autoreply);
        let ar_ai = Arc::clone(&self.ai);
        let handle = match target {
            AutoreplyTarget::Pc(recv) => {
                let ar_valid = recv.valid.clone();
                let ar_recv = Arc::downgrade(&recv);
                tokio::spawn(async move {
                    while let Some(incoming) = ar_rx.recv().await {
                        if !ar_valid.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        if let Some(recv) = ar_recv.upgrade() {
                            let svc = Arc::clone(&ar_svc);
                            let ai_store = Arc::clone(&ar_ai);
                            tokio::spawn(async move {
                                svc.handle_incoming_with_receive(&ai_store, &recv, incoming)
                                    .await;
                            });
                        } else {
                            break;
                        }
                    }
                })
            }
            AutoreplyTarget::Mobile { expected_gen } => {
                let mobile = Arc::clone(&self.mobile);
                let dir = self.dir.clone();
                let hooks = Arc::clone(&self.hooks);
                tokio::spawn(async move {
                    while let Some(incoming) = ar_rx.recv().await {
                        let Some((cur_gen, sess)) = mobile.session_with_gen() else {
                            break;
                        };
                        if cur_gen != expected_gen
                            || sess.is_expired()
                            || !mobile.is_session_active()
                        {
                            break;
                        }
                        let Ok(ingress) = mobile.configure_chat(&dir, hooks.clone()) else {
                            break;
                        };
                        let svc = Arc::clone(&ar_svc);
                        let ai_store = Arc::clone(&ar_ai);
                        let mob = Arc::clone(&mobile);
                        tokio::spawn(async move {
                            svc.handle_incoming_with_mobile(
                                &ai_store,
                                &mob,
                                &ingress,
                                expected_gen,
                                incoming,
                            )
                            .await;
                        });
                    }
                })
            }
        };
        if let Some(prev) = guard.replace(ActiveAutoreplyWorker { key, handle }) {
            prev.handle.abort();
        }
    }

    fn stop_autoreply_worker_if(&self, expected: AutoreplyWorkerKey) {
        let mut guard = self.autoreply_worker.lock().unwrap();
        if guard.as_ref().is_some_and(|w| w.key == expected) {
            if matches!(expected, AutoreplyWorkerKey::Mobile(_)) {
                self.mobile.set_chat_autoreply(None);
            }
            if let Some(prev) = guard.take() {
                prev.handle.abort();
            }
        }
    }

    fn stop_mobile_autoreply_worker(&self) {
        let mut guard = self.autoreply_worker.lock().unwrap();
        self.mobile.set_chat_autoreply(None);
        if guard
            .as_ref()
            .is_some_and(|w| matches!(w.key, AutoreplyWorkerKey::Mobile(_)))
        {
            if let Some(prev) = guard.take() {
                prev.handle.abort();
            }
        }
    }

    pub(super) fn stop_mobile_local_workers(&self) {
        if let Some((_, h)) = self.mobile_deletion_task.lock().unwrap().take() {
            h.abort();
        }
        if let Some((_, h)) = self.mobile_backup_task.lock().unwrap().take() {
            h.abort();
        }
        self.stop_mobile_autoreply_worker();
        self.mobile.clear_call_service();
    }

    fn start_mobile_autoreply_worker(&self) {
        if self.pc_enabled() || !self.mobile.is_session_active() {
            return;
        }
        let Some((expected_gen, sess)) = self.mobile.session_with_gen() else {
            return;
        };
        if sess.is_expired() {
            return;
        }
        self.start_autoreply_worker(AutoreplyTarget::Mobile { expected_gen });
    }

    fn start_mobile_backup_worker(&self) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if !self.mobile.is_session_active() {
            return;
        }
        let Some((expected_gen, sess)) = self.mobile.session_with_gen() else {
            return;
        };
        if sess.is_expired() {
            return;
        }
        {
            let guard = self.mobile_backup_task.lock().unwrap();
            if guard
                .as_ref()
                .is_some_and(|(g, h)| *g == expected_gen && !h.is_finished())
            {
                return;
            }
        }
        let mobile = Arc::clone(&self.mobile);
        let dir = self.dir.clone();
        let hooks = Arc::clone(&self.hooks);
        let data_dir = self.settings.data_dir.clone();
        let handle = tokio::spawn(async move {
            let local_after = tokio::time::Instant::now() + Duration::from_secs(120);
            loop {
                let Some((cur_gen, cur_sess)) = mobile.session_with_gen() else {
                    break;
                };
                if cur_gen != expected_gen || cur_sess.is_expired() || !mobile.is_session_active()
                {
                    break;
                }
                let Ok(ingress) = mobile.configure_chat(&dir, hooks.clone()) else {
                    break;
                };
                let store = Arc::clone(&ingress.store);
                crate::drive_backup::scheduled(Arc::clone(&store)).await;
                if tokio::time::Instant::now() >= local_after {
                    let data_dir_c = data_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = crate::backup::maybe_run_scheduled(
                            &store,
                            &data_dir_c,
                            crate::auth::now(),
                        );
                    })
                    .await;
                }
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
        if let Some((_, prev)) = self
            .mobile_backup_task
            .lock()
            .unwrap()
            .replace((expected_gen, handle))
        {
            prev.abort();
        }
    }

    fn start_mobile_deletion_worker(&self) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if !self.mobile.is_session_active() {
            return;
        }
        let Some((expected_gen, sess)) = self.mobile.session_with_gen() else {
            return;
        };
        if sess.is_expired() {
            return;
        }
        {
            let guard = self.mobile_deletion_task.lock().unwrap();
            if guard
                .as_ref()
                .is_some_and(|(g, h)| *g == expected_gen && !h.is_finished())
            {
                return;
            }
        }
        let poll = if self.settings.recall_poll.is_zero() {
            Duration::from_secs(1)
        } else {
            self.settings.recall_poll
        };
        let deletion = Arc::clone(&self.deletion);
        let mobile = Arc::clone(&self.mobile);
        let dir = self.dir.clone();
        let hooks = Arc::clone(&self.hooks);
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(poll);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                let Some((cur_gen, cur_sess)) = mobile.session_with_gen() else {
                    break;
                };
                if cur_gen != expected_gen || cur_sess.is_expired() || !mobile.is_session_active() {
                    break;
                }
                let Ok(ingress) = mobile.configure_chat(&dir, hooks.clone()) else {
                    break;
                };
                if let Err(e) = deletion.tick_mobile(&mobile, &ingress).await {
                    eprintln!("[auto_delete_mobile] {e}");
                }
            }
        });
        if let Some((_, prev)) = self
            .mobile_deletion_task
            .lock()
            .unwrap()
            .replace((expected_gen, handle))
        {
            prev.abort();
        }
    }

    pub(super) fn start_kb_online_sync_worker(&self) {
        if cfg!(test) || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        {
            let guard = self.kb_online_sync_task.lock().unwrap();
            if guard.as_ref().is_some_and(|h| !h.is_finished()) {
                return;
            }
        }
        let autoreply = Arc::clone(&self.autoreply);
        let ai = Arc::clone(&self.ai);
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(120_u64)).await;
            loop {
                crate::ai::online_sync::run_scheduled_online_syncs(
                    Arc::clone(autoreply.kb()),
                    ai.ralo_port(),
                    crate::auth::now() as u64,
                    crate::ai::online_sync::ONLINE_DEFAULT_TZ_OFFSET_MIN,
                )
                .await;
                tokio::time::sleep(Duration::from_secs(60_u64)).await;
            }
        });
        if let Some(prev) = self.kb_online_sync_task.lock().unwrap().replace(handle) {
            prev.abort();
        }
    }

    pub(super) fn sync_retry_cooldown(&self) -> Result<(), u64> {
        const COOLDOWN: Duration = Duration::from_secs(30);
        let mut last = self.sync_retry_at.lock().unwrap();
        if let Some(at) = *last {
            let elapsed = at.elapsed();
            if elapsed < COOLDOWN {
                return Err(COOLDOWN.as_secs() - elapsed.as_secs());
            }
        }
        *last = Some(Instant::now());
        Ok(())
    }

    pub(super) fn ping_seconds(&self) -> f64 {
        self.settings.ping.as_secs_f64()
    }

    pub(super) fn keepalive_state(&self) -> &'static str {
        if self.mode() == crate::accounts::SessionMode::Mobile {
            let st = self.mobile.status();
            let active = self.mobile.is_session_active();
            return if st.expired_code.is_some() {
                "expired"
            } else if st.logged_in && st.connected {
                "connected"
            } else if st.logged_in && !st.reconnect_tripped && active {
                "reconnecting"
            } else {
                "unknown"
            };
        }
        let state = self.state.lock().unwrap();
        if state.session.is_some() && state.receive.as_ref().is_none_or(|r| r.valid.load(std::sync::atomic::Ordering::Acquire)) {
            "unknown"
        } else {
            state.keepalive_state
        }
    }

    pub(super) fn session_end_notice(&self) -> String {
        if self.mode() == crate::accounts::SessionMode::Mobile {
            let st = self.mobile.status();
            if st.expired_code.is_some() {
                return st
                    .expired_reason
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        "Phiên Điện thoại đã hết hạn hoặc bị máy chủ từ chối. Hãy đăng nhập lại kiểu Điện thoại."
                            .to_owned()
                    });
            }
            return String::new();
        }
        let (reason, client, has_session) = {
            let state = self.state.lock().unwrap();
            let active = state.session.is_some()
                && state
                    .receive
                    .as_ref()
                    .is_none_or(|r| r.valid.load(std::sync::atomic::Ordering::Acquire));
            if !active {
                if let Some(notice) = state.mode_mismatch_notice.clone() {
                    return notice;
                }
            }
            (state.session_end_reason, state.client, active)
        };
        if has_session || reason.is_empty() {
            return String::new();
        }
        let last_login_t = self.health.last("login").map_or(0.0, |e| e.t);
        let last_transport = self
            .health
            .last("session_transport")
            .filter(|e| e.t >= last_login_t);
        let phone_logged_in = self.mobile.status().logged_in;
        notice_for_end_reason(reason, client, last_transport.as_ref(), phone_logged_in)
    }

    pub(super) fn receive_status(&self) -> Value {
        if self.mode() == crate::accounts::SessionMode::Mobile {
            return self.mobile.receive_status_json(&self.hooks);
        }
        let (active_receive, last_sync, last_ctrl, sync_error, ctrl_error, last_ws) = {
            let state = self.state.lock().unwrap();
            let err = if !state.receive_error.is_empty() {
                state.receive_error.clone()
            } else {
                state.last_sync_error.clone()
            };
            (
                state.receive.clone(),
                state.last_sync,
                state.last_ctrl,
                err,
                state.last_ctrl_error.clone(),
                state.last_ws.clone(),
            )
        };
        if let Some(receive) = active_receive {
            return receive.status();
        }
        let mut health = self.health.summary(8);
        health["receive_valid"] = json!(false);
        health["webhook_dropped"] = json!(self.hooks.dropped.load(std::sync::atomic::Ordering::Relaxed));
        health["webhook_delivered"] = json!(self.hooks.delivered.load(std::sync::atomic::Ordering::Relaxed));
        health["webhook_failed"] = json!(self.hooks.failed.load(std::sync::atomic::Ordering::Relaxed));
        health["webhook_last_deliveries"] = json!(self.hooks.last_deliveries());
        json!({
            "sync": last_sync,
            "sync_error": sync_error,
            "ctrl": last_ctrl,
            "ctrl_error": ctrl_error,
            "ws": last_ws.unwrap_or_else(|| ws::Status::off_json(self.settings.ping.as_secs_f64())),
            "health": health,
        })
    }

    pub(super) fn sibling(&self, config: &Config, dir: &std::path::Path, uid: &str) -> Self {
        self.sibling_with_mobile_uid(config, dir, uid, None)
    }

    pub(super) fn sibling_with_mobile_uid(
        &self,
        config: &Config,
        dir: &std::path::Path,
        uid: &str,
        expected_mobile_uid: Option<i64>,
    ) -> Self {
        crate::ai::AiStore::mark_account_initialized(dir);
        Self::load_with_mobile_uid(
            config,
            dir,
            Some(uid),
            expected_mobile_uid,
            self.endpoints.clone(),
            self.media.clone(),
            self.media_slot.clone(),
            self.events.clone(),
        )
    }

    pub(super) fn uid(&self) -> Option<String> {
        self.state.lock().unwrap().session.as_ref().map(Session::uid_text)
    }

    pub(super) fn login_options(
        &self,
        chosen: ClientKind,
        add: bool,
        requested_user_agent: Option<&str>,
    ) -> Result<LoginOptions, qr_login::Error> {
        let state = self.state.lock().unwrap();
        let client = chosen;
        let identity = chosen.identity();
        let user_agent = client.resolve_user_agent(identity, requested_user_agent);
        let current = state.session.as_ref().filter(|_| !add);
        let reusable_session = current.filter(|s| {
            s.client() == Some(client)
                && qr_login::device_id_matches_ua(&s.device_id, &user_agent)
        });
        let device_id = match reusable_session {
            Some(s) => s.device_id.clone(),
            None => qr_login::new_device_id_for_ua(&user_agent)?,
        };
        let computer = match client {
            ClientKind::Web => qr_login::WEB_COMPUTER_NAME.to_owned(),
            ClientKind::Pc if !self.computer.is_empty() => self.computer.clone(),
            ClientKind::Pc => computer_name(&device_id),
        };
        let logged_uid = reusable_session.map(|s| s.uid.clone());
        Ok(LoginOptions {
            client,
            identity,
            user_agent,
            device_id,
            computer,
            logged_uid,
            cookie_name: self.cookie_name.clone(),
            cipher_key: self.cipher_key.clone(),
        })
    }

    pub(super) fn effective_user_agent(&self) -> String {
        let state = self.state.lock().unwrap();
        match &state.session {
            Some(session) => session.user_agent(state.identity),
            None => state.client.user_agent(state.identity),
        }
    }

    pub(super) fn install(&self, session: Session, protocol: (i64, i64)) -> Result<(), &'static str> {
        if !self.pc_enabled() { return Err("chua_ho_tro_dien_thoai"); }
        let expected = if self.mode() == crate::accounts::SessionMode::Web { ClientKind::Web } else { ClientKind::Pc };
        if session.client().unwrap_or(ClientKind::Pc) != expected { return Err("kieu_phien_khong_khop_che_do"); }
        let uid_text = session.uid_text();
        if !crate::accounts::valid_uid(&uid_text) {
            return Err("uid_khong_hop_le");
        }
        let (client_name, old_receive, old_uid) = {
            let mut state = self.state.lock().unwrap();
            self.store.save(&session).map_err(|_| "khong_luu_duoc_phien_zalo")?;
            if let Some(monitor) = state.monitor.take() {
                monitor.abort();
            }
            let old_receive = state.receive.take();
            if let Some(receive) = &old_receive {
                receive.stop();
            }
            let old_uid = state.session.as_ref().map(|s| s.uid_text());
            state.client = session.client().unwrap_or_else(|| ClientKind::from_identity(protocol));
            state.identity = protocol;
            state.session = Some(session);
            state.receive_error.clear();
            state.last_sync = "idle";
            state.last_ctrl = "idle";
            state.last_sync_error.clear();
            state.last_ctrl_error.clear();
            state.last_ws = None;
            state.session_end_reason = "";
            state.mode_mismatch_notice = None;
            state.keepalive_state = "unknown";
            (state.client.name(), old_receive, old_uid)
        };
        if let Some(old_recv) = old_receive {
            self.stop_autoreply_worker_if(AutoreplyWorkerKey::Pc(
                Arc::as_ptr(&old_recv) as usize,
            ));
        }
        if let Some(prev_uid) = old_uid.filter(|u| !u.is_empty() && u != &uid_text) {
            super::svc::clear_viewer_caches_for_uid(&prev_uid);
        }
        super::svc::clear_viewer_caches_for_uid(&uid_text);
        self.mobile.set_account_uid_hint(Some(uid_text));
        self.feed_cache.clear();
        self.health.record("login", client_name);
        Ok(())
    }

    pub(super) fn has_session(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.session.is_some()
            && state
                .receive
                .as_ref()
                .is_none_or(|r| r.valid.load(std::sync::atomic::Ordering::Acquire))
    }

    pub(super) fn summary(&self) -> (bool, String, String, &'static str) {
        let state = self.state.lock().unwrap();
        match &state.session {
            Some(session)
                if state
                    .receive
                    .as_ref()
                    .is_none_or(|r| r.valid.load(std::sync::atomic::Ordering::Acquire)) =>
            {
                (true, session.uid_text(), session.phonenum.clone(), state.client.name())
            }
            _ => (false, String::new(), String::new(), state.client.name()),
        }
    }

    pub(super) fn business_categories(&self) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        match &state.receive {
            Some(receive) if receive.valid.load(std::sync::atomic::Ordering::Acquire) => receive.business_categories(),
            Some(_) => Vec::new(),
            None => state.session.as_ref().map(|s| s.business_categories().to_vec()).unwrap_or_default(),
        }
    }

    pub(super) fn send2me_id(&self) -> String {
        let state = self.state.lock().unwrap();
        match &state.session {
            Some(session)
                if state
                    .receive
                    .as_ref()
                    .is_none_or(|r| r.valid.load(std::sync::atomic::Ordering::Acquire)) =>
            {
                if let Some(receive) = &state.receive {
                    let s2m = receive.send2me_id();
                    if !s2m.is_empty() {
                        return s2m;
                    }
                }
                session.send2me_id().trim().to_owned()
            }
            _ => String::new(),
        }
    }

    pub(super) fn logout(&self) -> std::io::Result<()> {
        // Ralo-RoRi: bỏ khoá xem media (viewer cache) của phiên sắp đăng xuất; gọi ngoài khoá state vì uid() tự khoá.
        if let Some(uid) = self.uid() {
            super::svc::clear_viewer_caches_for_uid(&uid);
        }
        let mut old_receive: Option<Arc<Receive>> = None;
        let had_session_res: std::io::Result<bool> = (|| {
            let mut state = self.state.lock().unwrap();
            let had = state.session.is_some();
            if let Some(monitor) = state.monitor.take() {
                monitor.abort();
            }
            if let Some(receive) = state.receive.clone() {
                receive.stop();
                old_receive = Some(receive);
            }
            self.store.clear()?;
            state.receive = None;
            state.session = None;
            state.receive_error.clear();
            state.last_sync = "logged_out";
            state.last_ctrl = "logged_out";
            state.last_sync_error.clear();
            state.last_ctrl_error.clear();
            state.last_ws = None;
            state.session_end_reason = "";
            state.mode_mismatch_notice = None;
            state.keepalive_state = "unknown";
            Ok(had)
        })();
        if let Some(old_recv) = old_receive {
            self.stop_autoreply_worker_if(AutoreplyWorkerKey::Pc(
                Arc::as_ptr(&old_recv) as usize,
            ));
        }
        let had_session = had_session_res?;
        self.feed_cache.clear();
        if had_session {
            self.health.record("session_end", health::REASON_LOCAL_LOGOUT);
        }
        Ok(())
    }
}

fn computer_name(device_id: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ0123456789";
    let digest = Sha256::digest(format!("zalo-pc-qr|{device_id}"));
    let suffix: String = digest[..7]
        .iter()
        .map(|&b| char::from(ALPHABET[usize::from(b) % ALPHABET.len()]))
        .collect();
    format!("DESKTOP-{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    #[tokio::test]
    async fn stop_autoreply_worker_if_preserves_newer_worker() {
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
        let runtime = AccountRuntime::load(
            &config,
            &root.0,
            None,
            ZaloEndpoints::default(),
            None,
            Arc::new(tokio::sync::Semaphore::new(1)),
            Arc::new(crate::events::EventHub::default()),
        );

        let (tx, _rx) =
            tokio::sync::mpsc::channel::<crate::ai::autoreply::IncomingMessage>(1);
        runtime.mobile.set_chat_autoreply(Some(tx));
        {
            let mut guard = runtime.autoreply_worker.lock().unwrap();
            *guard = Some(ActiveAutoreplyWorker {
                key: AutoreplyWorkerKey::Mobile(7_u64),
                handle: tokio::spawn(std::future::pending::<()>()),
            });
        }

        runtime.stop_autoreply_worker_if(AutoreplyWorkerKey::Pc(0x1111_usize));
        assert!(runtime.mobile.has_chat_autoreply());
        assert!(runtime
            .autoreply_worker
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|w| w.key == AutoreplyWorkerKey::Mobile(7_u64)));

        {
            let mut guard = runtime.autoreply_worker.lock().unwrap();
            if let Some(prev) = guard.replace(ActiveAutoreplyWorker {
                key: AutoreplyWorkerKey::Pc(0x2222_usize),
                handle: tokio::spawn(std::future::pending::<()>()),
            }) {
                prev.handle.abort();
            }
        }

        runtime.stop_autoreply_worker_if(AutoreplyWorkerKey::Pc(0x1111_usize));
        assert!(runtime
            .autoreply_worker
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|w| w.key == AutoreplyWorkerKey::Pc(0x2222_usize)));

        runtime.stop_autoreply_worker_if(AutoreplyWorkerKey::Pc(0x2222_usize));
        assert!(runtime.autoreply_worker.lock().unwrap().is_none());
    }
}
