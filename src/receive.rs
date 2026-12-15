use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}},
    time::{Duration, Instant},
};
use serde_json::{Value, json};
use tokio::{sync::{Notify, mpsc}, task::JoinHandle};
use crate::{
    config::Config,
    events::EventHub,
    ingress::Ingress,
    store::Store,
    webhooks::Webhooks,
    zalo::{
        contacts::{Contacts, ProfileNames, ProfileSync},
        cursor::{Channel, Cursor, CursorStore},
        health::{self, AccountHealth},
        http::{ZaloEndpoints, ZaloHttp},
        poll::{self, Poller},
        qr_login,
        session::{Session, SessionStore},
        ws,
    },
};

#[derive(Clone)]
pub struct Settings {
    pub dir: PathBuf,
    pub data_dir: PathBuf,
    pub cookie_name: String,
    pub ws_enabled: bool,
    pub ping: Duration,
    pub contacts_warm_delay: Duration,
    pub profile_lookup_pause: Duration,
    pub sync_retry_check: Duration,
    pub sync_retry_interval: Duration,
    pub poll_backoff: Duration,
    pub poll_max_backoff: Duration,
    pub ws_backoff: Duration,
    pub ws_max_backoff: Duration,
    pub recall_poll: Duration,
    pub read_sync_interval: Duration,
    pub computer: String,
    pub cipher_key: Option<Vec<u8>>,
    pub ws_3003_reconnect_delay: Duration,
    pub ws_3003_repeat_window: Duration,
    pub ws_3003_probe_retry_delay: Duration,
    pub ws_deaf_silent: Duration,
    pub ws_deaf_cooldown: Duration,
    pub ws_deaf_check_interval: Duration,
}

impl Settings {
    pub fn from_config(config: &Config) -> Self {
        Self {
            dir: config.data_dir.clone(),
            data_dir: config.data_dir.clone(),
            cookie_name: config.zalo_cookie_name.clone(),
            ws_enabled: config.ws_enabled,
            ping: Duration::from_secs(config.ws_ping_seconds),
            contacts_warm_delay: Duration::from_millis(config.contacts_warm_delay_ms),
            profile_lookup_pause: Duration::from_millis(config.profile_lookup_pause_ms),
            sync_retry_check: Duration::from_millis(config.sync_retry_check_ms),
            sync_retry_interval: Duration::from_millis(config.sync_retry_interval_ms),
            poll_backoff: Duration::from_millis(config.poll_backoff_ms),
            poll_max_backoff: Duration::from_millis(config.poll_max_backoff_ms),
            ws_backoff: Duration::from_millis(config.ws_backoff_ms),
            ws_max_backoff: Duration::from_millis(config.ws_max_backoff_ms),
            recall_poll: Duration::from_millis(config.recall_poll_ms),
            read_sync_interval: Duration::from_millis(config.read_sync_interval_ms),
            computer: config.zalo_computer.clone(),
            cipher_key: config.zalo_cipher_key.clone(),
            ws_3003_reconnect_delay: Duration::from_secs(5),
            ws_3003_repeat_window: Duration::from_secs(60),
            ws_3003_probe_retry_delay: Duration::from_millis(500),
            ws_deaf_silent: Duration::from_secs(config.ws_deaf_silent_seconds),
            ws_deaf_cooldown: Duration::from_secs(config.ws_deaf_cooldown_seconds),
            ws_deaf_check_interval: if config.ws_deaf_silent_seconds == 0 {
                Duration::ZERO
            } else {
                Duration::from_secs((config.ws_deaf_silent_seconds / 5).clamp(1, 15))
            },
        }
    }
}

const WS_3003_PROBE_MAX_RETRIES: usize = 2;
const BUSINESS_CATEGORIES_REFRESH_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionProbeOutcome {
    Alive,
    AuthFailed,
    NetworkExhausted,
    Stopped,
}

struct ResetAtomicBool(Arc<AtomicBool>);

impl Drop for ResetAtomicBool {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn is_ws_3003_probe_auth_error(err: &crate::zalo::chat::Error) -> bool {
    crate::zalo::chat::keep_alive_auth_error(err)
        || matches!(
            err,
            crate::zalo::chat::Error::Crypto(
                crate::zalo::crypto::Error::Outer(Some(-69 | 102))
                    | crate::zalo::crypto::Error::Inner(Some(-69 | 102))
            )
        )
}

#[derive(Clone)]
struct PollConfig {
    urls: Vec<String>,
    seconds: u64,
    endpoints: ZaloEndpoints,
    http: Arc<ZaloHttp>,
    key: String,
    identity: (i64, i64),
    uid: String,
    cursors: Arc<CursorStore>,
}

struct SyncCoordinator {
    dir: PathBuf,
    session: Mutex<Session>,
    identity: (i64, i64),
    endpoints: ZaloEndpoints,
    http: Arc<ZaloHttp>,
    chat: Arc<crate::zalo::chat::Chat>,
    ingress: Arc<Ingress>,
    health: Arc<AccountHealth>,
    valid: Arc<AtomicBool>,
    revoked: Arc<Notify>,
    end_reason: Mutex<Option<&'static str>>,
    ws: Arc<Mutex<ws::Status>>,
    msg: Arc<Mutex<poll::Status>>,
    ctrl: Arc<Mutex<poll::Status>>,
    msg_config: Mutex<PollConfig>,
    ctrl_config: Mutex<PollConfig>,
    msg_worker: Arc<Mutex<Option<JoinHandle<()>>>>,
    ctrl_worker: Arc<Mutex<Option<JoinHandle<()>>>>,
    ws_worker: Mutex<Option<JoinHandle<()>>>,
    ws_consumer: Mutex<Option<JoinHandle<()>>>,
    ws_3003_worker: Mutex<Option<JoinHandle<()>>>,
    read_backfill_worker: Mutex<Option<JoinHandle<()>>>,
    ws_disconnected: AtomicBool,
    ws_3003_checking: Arc<AtomicBool>,
    ws_paused_3003: AtomicBool,
    ws_3003_last_reconnect: Mutex<Option<Instant>>,
    ws_3003_reconnect_delay: Duration,
    ws_3003_repeat_window: Duration,
    ws_3003_probe_retry_delay: Duration,
    ws_outbound: Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>,
    ws_resync: ws::ResyncSignal,
    ws_urls: Mutex<Vec<String>>,
    ws_enabled: bool,
    ws_ping: Duration,
    ws_backoff: Duration,
    ws_max_backoff: Duration,
    poll_backoff: Duration,
    poll_max_backoff: Duration,
    cookie_header: String,
    user_agent: String,
    computer: String,
    cipher_key: Option<Vec<u8>>,
    msg_restart: Mutex<()>,
    refresh_lock: tokio::sync::Mutex<()>,
    refresh_error: Mutex<String>,
    refresh_auth_fails: Mutex<usize>,
    business_categories_refresh_last: Mutex<Option<Instant>>,
    sync_retry_last: Mutex<Option<Instant>>,
    sync_retry_interval: Duration,
    login_refreshes: Arc<AtomicU64>,
    backfill_done: Arc<AtomicBool>,
    trace: Arc<crate::calls::trace::CallTrace>,
    ws_deaf_cooldown: Duration,
    ws_deaf_silent: Duration,
    ws_deaf_last_reconnect: Mutex<Option<Instant>>,
}

/// B4: kênh cursor của một batch WS — frame hàng đợi control (601/602/603, PC CTRL_PUSH/PULL_CTRL)
/// dùng kênh Ctrl, còn lại (tin nhắn/đã đọc/cảm xúc/đồng bộ) dùng kênh Msg; giống cách poll tách
/// Poller theo Channel::Msg/Channel::Ctrl.
fn ws_cursor_channel(data: &Value) -> Channel {
    if matches!(data["_ws_cmd"].as_u64(), Some(601 | 602 | 603)) { Channel::Ctrl } else { Channel::Msg }
}

struct WsConnEpoch {
    conn_gen: u64,
    msg_epoch: u64,
    ctrl_epoch: u64,
}

struct QueuedWsFrame {
    data: Value,
    epoch: u64,
    conn_gen: u64,
    pending_events: Option<crate::ingress::PendingWsEvents>,
}

async fn run_ws_consumer(
    mut receiver: mpsc::Receiver<QueuedWsFrame>,
    ingress: Arc<Ingress>,
    ws_err: Arc<Mutex<ws::Status>>,
    cursors: Arc<CursorStore>,
    uid: String,
    ws_resync: ws::ResyncSignal,
) {
    struct WsChannelState {
        cursor: Cursor,
        last_known_epoch: u64,
        valid_min_epoch: u64,
        valid_min_conn_gen: u64,
    }
    impl WsChannelState {
        fn from_cursor(cursor: Cursor) -> Self {
            let epoch = cursor.epoch();
            Self {
                cursor,
                last_known_epoch: epoch,
                valid_min_epoch: epoch,
                valid_min_conn_gen: 0,
            }
        }
    }

    let mut msg = WsChannelState::from_cursor(cursors.load(Channel::Msg, &uid));
    let mut ctrl = WsChannelState::from_cursor(cursors.load(Channel::Ctrl, &uid));
    while let Some(QueuedWsFrame { data, epoch: frame_epoch, conn_gen: frame_conn_gen, pending_events }) = receiver.recv().await {
        let result = ingress.handle_queued_ws(data.clone()).await;
        drop(pending_events);
        if result.is_err() {
            ws_err.lock().unwrap().last_error = "khong_luu_duoc_batch_ws".into();
            continue;
        }
        // B4: lưu cursor SAU ingress thành công (giống Poller::run); chỉ tăng khi batch mang
        // trường cursor mới, lỗi lưu thì giữ con trỏ cũ — không tăng vượt event chưa xử lý.
        // 2-15: sau khi lưu thành công, nạp lại từ store để bản sao cục bộ không tụt dưới
        // giá trị poller vừa lưu (hai writer ghi cùng kênh).
        let channel = ws_cursor_channel(&data);
        let ch_state = match channel {
            Channel::Msg => &mut msg,
            Channel::Ctrl => &mut ctrl,
        };
        let latest = cursors.load(channel, &uid);
        if latest.epoch() > ch_state.last_known_epoch {
            ch_state.last_known_epoch = latest.epoch();
            ch_state.valid_min_epoch = latest.epoch();
        }
        ch_state.cursor.sync_from(&latest);
        if frame_epoch < ch_state.valid_min_epoch || frame_conn_gen < ch_state.valid_min_conn_gen {
            if frame_epoch < ch_state.valid_min_epoch {
                ch_state.valid_min_conn_gen =
                    ch_state.valid_min_conn_gen.max(frame_conn_gen.saturating_add(1));
                ws_resync.request_through(frame_conn_gen);
            }
            continue;
        }
        let base_epoch = ch_state.cursor.epoch();
        let mut next = ch_state.cursor.clone();
        next.update(&data);
        if next != ch_state.cursor {
            let store = cursors.clone();
            let saved = next;
            let own = uid.clone();
            match tokio::task::spawn_blocking(move || {
                store.save_with_base_checked(channel, &own, base_epoch, &saved)
            })
            .await
            {
                Ok(Ok((saved_cursor, applied))) => {
                    if applied {
                        ch_state.last_known_epoch = saved_cursor.epoch();
                    } else if saved_cursor.epoch() > ch_state.last_known_epoch {
                        ch_state.last_known_epoch = saved_cursor.epoch();
                        ch_state.valid_min_epoch = saved_cursor.epoch();
                        ch_state.valid_min_conn_gen = ch_state.valid_min_conn_gen.max(frame_conn_gen.saturating_add(1));
                        ws_resync.request_through(frame_conn_gen);
                    }
                    ch_state.cursor = saved_cursor;
                }
                _ => ws_err.lock().unwrap().last_error = "khong_luu_duoc_cursor_ws".into(),
            }
        }
    }
}

impl SyncCoordinator {
    fn client_label(&self) -> &'static str {
        if let Some(client) = self.session.lock().unwrap().client() {
            return match client {
                qr_login::ClientKind::Web => "Web",
                qr_login::ClientKind::Pc => "PC",
            };
        }
        match self.health.last("login").map(|e| e.detail).as_deref() {
            Some("web") => "Web",
            Some("pc") => "PC",
            _ if self.chat.is_web_session() => "Web",
            _ => "PC",
        }
    }

    fn revoke(
        &self,
        poll_state: &'static str,
        reason: &'static str,
        err_text: &str,
        transport_detail: Option<&str>,
    ) {
        // last_close is saved by the WS reader before the async 3003 probe.
        // A poll can revoke and abort that probe; retain the observed kickout.
        let ws_close = {
            let ws = self.ws.lock().unwrap();
            ws.last_close.as_ref()
                .filter(|c| ws.kicked && c.code == 3003)
                .map(|c| (c.code, c.reason.clone()))
        };
        let ws_detail = ws_close.map(|(code, reason)| {
            let reason = if reason.is_empty() { "KICKOUT_BY_WORKER" } else { &reason };
            format!("{}: {code} {reason}", self.client_label())
        });
        let (poll_state, reason, transport_detail) = if let Some(detail) = ws_detail.as_deref() {
            ("kicked_out", health::REASON_REMOTE_REVOKED, Some(detail))
        } else {
            (poll_state, reason, transport_detail)
        };
        {
            let mut end = self.end_reason.lock().unwrap();
            if end.is_none() {
                *end = Some(reason);
                if let Some(detail) = transport_detail {
                    self.health.record("session_transport", detail);
                }
            }
        }
        for st in [&self.msg, &self.ctrl] {
            let mut s = st.lock().unwrap();
            if !matches!(s.state, "kicked_out" | "auth_failed") {
                s.state = poll_state;
            }
            if poll_state == "kicked_out" {
                s.kicked_out = true;
            } else {
                s.auth_failed = true;
            }
            if s.last_error.is_empty() && !err_text.is_empty() {
                s.last_error = err_text.to_owned();
            }
        }
        self.valid.store(false, Ordering::Release);
        for worker in [&self.msg_worker, &self.ctrl_worker] {
            if let Some(task) = worker.lock().unwrap().as_ref() {
                task.abort();
            }
        }
        if let Some(task) = self.read_backfill_worker.lock().unwrap().as_ref() {
            task.abort();
        }
        if let Some(task) = self.ws_3003_worker.lock().unwrap().as_ref() {
            task.abort();
        }
        if !self.ws.lock().unwrap().kicked
            && let Some(task) = self.ws_worker.lock().unwrap().as_ref()
        {
            task.abort();
        }
        self.revoked.notify_waiters();
    }

    fn channel_parts(&self, channel: Channel) -> (&Mutex<PollConfig>, &Arc<Mutex<poll::Status>>, &Arc<Mutex<Option<JoinHandle<()>>>>) {
        match channel {
            Channel::Msg => (&self.msg_config, &self.msg, &self.msg_worker),
            Channel::Ctrl => (&self.ctrl_config, &self.ctrl, &self.ctrl_worker),
        }
    }

    fn spawn_poll(self: &Arc<Self>, channel: Channel) -> Option<JoinHandle<()>> {
        let (cfg_lock, status, _) = self.channel_parts(channel);
        let config = cfg_lock.lock().unwrap().clone();
        if config.urls.is_empty() {
            let mut st = status.lock().unwrap();
            if !matches!(st.state, "kicked_out" | "auth_failed" | "refresh_failed") {
                st.state = "no_endpoints";
            }
            return None;
        }
        let coord = Arc::downgrade(self);
        let probe_coord = Arc::downgrade(self);
        let batch_coord = Arc::downgrade(self);
        let resync = self.ws_resync.clone();
        let mut poller = Poller::new(
            config.urls,
            config.seconds,
            config.endpoints,
            config.http,
            config.key,
            config.identity,
            config.cursors.load(channel, &config.uid),
        )
        .with_backoff(self.poll_backoff, self.poll_max_backoff)
        .with_on_revoke(Arc::new(move |reason| {
            if let Some(c) = coord.upgrade() {
                let state = if reason == health::REASON_REMOTE_REVOKED {
                    "kicked_out"
                } else {
                    "auth_failed"
                };
                let label = c.client_label();
                c.revoke(state, reason, "", Some(&format!("{label}: {reason} (poll)")));
            }
        }))
        .with_auth_probe(Arc::new(move || {
            let probe_coord = probe_coord.clone();
            Box::pin(async move {
                let Some(c) = probe_coord.upgrade() else {
                    return poll::AuthProbe::Alive;
                };
                match c.probe_session_after_3003().await {
                    SessionProbeOutcome::AuthFailed => poll::AuthProbe::Dead,
                    SessionProbeOutcome::Alive => {
                        c.health.record("poll", "auth_kiem_phien_song");
                        eprintln!(
                            "[poll] auth_kiem_phien {} ket_qua=phien_con_song thu_hoi=false",
                            crate::auth::now() as u64
                        );
                        poll::AuthProbe::Alive
                    }
                    SessionProbeOutcome::NetworkExhausted => {
                        c.health.record("poll", "auth_kiem_phien_loi_mang");
                        eprintln!(
                            "[poll] auth_kiem_phien {} ket_qua=loi_mang_het_thu thu_hoi=false",
                            crate::auth::now() as u64
                        );
                        poll::AuthProbe::Alive
                    }
                    SessionProbeOutcome::Stopped => poll::AuthProbe::Alive,
                }
            })
        }))
        .with_on_reset(Arc::new(move || resync.request_current()))
        .with_on_batch(Arc::new(move |info| {
            if let Some(c) = batch_coord.upgrade() {
                c.handle_poll_batch(info);
            }
        }));
        if matches!(channel, Channel::Ctrl) {
            let fast_coord = Arc::downgrade(self);
            poller = poller.with_fast_poll(Arc::new(move || {
                fast_coord.upgrade().is_some_and(|c| c.ws_suspected_deaf())
            }));
        }
        self.health.record(
            "channel_open",
            match channel {
                Channel::Msg => "sync",
                Channel::Ctrl => "ctrl",
            },
        );
        Some(tokio::spawn(poller.run(
            channel,
            config.uid,
            config.cursors,
            self.ingress.clone(),
            status.clone(),
            self.valid.clone(),
        )))
    }

    fn ensure_poll_worker(self: &Arc<Self>, channel: Channel, force_restart: bool) -> bool {
        if !self.valid.load(Ordering::Acquire) {
            return false;
        }
        let (cfg_lock, status_arc, worker_arc) = self.channel_parts(channel);
        if cfg_lock.lock().unwrap().urls.is_empty() {
            return false;
        }
        let mut state = status_arc.lock().unwrap();
        if state.auth_failed || state.kicked_out || matches!(state.state, "auth_failed" | "kicked_out") {
            return false;
        }
        let mut worker = worker_arc.lock().unwrap();
        let alive = worker.as_ref().is_some_and(|task| !task.is_finished());
        if alive && !force_restart && state.state != "persistent_errors" && state.errors < 5 {
            return true;
        }
        if let Some(task) = worker.as_ref().filter(|task| !task.is_finished()) {
            task.abort();
        }
        state.state = "running";
        state.last_error.clear();
        state.errors = 0;
        state.auth_failed = false;
        state.kicked_out = false;
        drop(state);
        drop(worker);
        let spawned = self.spawn_poll(channel);
        let mut worker = worker_arc.lock().unwrap();
        if !self.valid.load(Ordering::Acquire) {
            if let Some(task) = spawned {
                task.abort();
            }
            return false;
        }
        *worker = spawned;
        true
    }

    fn spawn_ws(self: &Arc<Self>) {
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        if !self.ws_enabled {
            self.ws.lock().unwrap().state = "disabled";
            return;
        }
        if self.ws_paused_3003.load(Ordering::Acquire)
            || self.ws_3003_checking.load(Ordering::Acquire)
        {
            return;
        }
        {
            let ws = self.ws.lock().unwrap();
            if ws.kicked || ws.duplicate_limit_reached {
                return;
            }
        }
        let urls = self.ws_urls.lock().unwrap().clone();
        if urls.is_empty() {
            self.ws.lock().unwrap().state = "disabled";
            return;
        }
        // B4: consumer WS giữ con trỏ riêng từng kênh, nạp từ cùng CursorStore/cùng tài khoản như poll.
        let (cursors, uid) = {
            let cfg = self.msg_config.lock().unwrap();
            (cfg.cursors.clone(), cfg.uid.clone())
        };
        let mut worker = self.ws_worker.lock().unwrap();
        if worker.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let (sender, receiver) = mpsc::channel::<QueuedWsFrame>(200);
        let mut options = ws::Options::new(
            urls,
            self.cookie_header.clone(),
            self.user_agent.clone(),
            self.identity,
            self.ws_ping,
        );
        options.backoff = self.ws_backoff;
        options.max_backoff = self.ws_max_backoff.max(self.ws_backoff);
        let coord = Arc::downgrade(self);
        let ws_status = self.ws.clone();
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        let tag_cursors = cursors.clone();
        let tag_uid = uid.clone();
        let call_ingress = self.ingress.clone();
        *worker = Some(tokio::spawn(ws::listen_with_outbound_resync(
            self.endpoints.clone(),
            options,
            sender,
            ws_status,
            Some(self.ws_outbound.clone()),
            Some(self.ws_resync.clone()),
            move |conn_gen| WsConnEpoch {
                conn_gen,
                msg_epoch: tag_cursors.epoch(Channel::Msg, &tag_uid),
                ctrl_epoch: tag_cursors.epoch(Channel::Ctrl, &tag_uid),
            },
            move |ctx, data, received_at| {
                // Nhận diện sự kiện WS ngay khi giải mã xong, trước hàng đợi lưu tin và cursor.
                let pending_events = call_ingress.handle_ws_at(&data, received_at);
                let epoch = match ws_cursor_channel(&data) {
                    Channel::Msg => ctx.msg_epoch,
                    Channel::Ctrl => ctx.ctrl_epoch,
                };
                QueuedWsFrame {
                    data,
                    epoch,
                    conn_gen: ctx.conn_gen,
                    pending_events,
                }
            },
            move |state, note| {
                let Some(c) = coord.upgrade() else { return; };
                let is_kicked_3003 = state == "disabled" && c.ws.lock().unwrap().kicked;
                if is_kicked_3003 {
                    c.chat.trace_web_call_kick();
                    c.spawn_ws_3003_check();
                    return;
                }
                if matches!(state, "connected" | "standdown" | "disabled" | "backoff") {
                    let detail = if note.is_empty() {
                        state.to_owned()
                    } else {
                        format!("{state}: {note}")
                    };
                    c.health.record("ws", &detail);
                    if state == "connected" {
                        c.health.record("channel_open", "ws");
                        if c.ws_disconnected.swap(false, Ordering::AcqRel) {
                            c.spawn_read_backfill(true);
                        }
                    } else if matches!(state, "backoff" | "standdown") {
                        c.ws_disconnected.store(true, Ordering::Release);
                    }
                }
            },
        )));
        drop(worker);

        let mut consumer = self.ws_consumer.lock().unwrap();
        if !self.valid.load(Ordering::Acquire) {
            drop(consumer);
            if let Some(task) = self.ws_worker.lock().unwrap().take() {
                task.abort();
            }
            return;
        }
        if let Some(old) = consumer.take() {
            old.abort();
        }
        let ingress = self.ingress.clone();
        let ws_err = self.ws.clone();
        *consumer = Some(tokio::spawn(run_ws_consumer(
            receiver,
            ingress,
            ws_err,
            cursors,
            uid,
            self.ws_resync.clone(),
        )));
    }

    async fn probe_session_after_3003(&self) -> SessionProbeOutcome {
        for attempt in 0..=WS_3003_PROBE_MAX_RETRIES {
            if !self.valid.load(Ordering::Acquire) {
                return SessionProbeOutcome::Stopped;
            }
            match self.chat.keep_alive().await {
                Ok(_) => return SessionProbeOutcome::Alive,
                Err(crate::zalo::chat::Error::LoggedOut) => return SessionProbeOutcome::Stopped,
                Err(err) if is_ws_3003_probe_auth_error(&err) => {
                    return SessionProbeOutcome::AuthFailed;
                }
                Err(_) => {
                    if attempt < WS_3003_PROBE_MAX_RETRIES {
                        tokio::time::sleep(self.ws_3003_probe_retry_delay).await;
                    }
                }
            }
        }
        SessionProbeOutcome::NetworkExhausted
    }

    fn spawn_ws_3003_check(self: &Arc<Self>) {
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        if self.ws_3003_checking.swap(true, Ordering::AcqRel) {
            return;
        }
        let checking_guard = ResetAtomicBool(self.ws_3003_checking.clone());
        let mut worker = self.ws_3003_worker.lock().unwrap();
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        let coord = Arc::clone(self);
        *worker = Some(tokio::spawn(async move {
            let checking_guard = checking_guard;
            let (close_code, close_reason) = {
                let ws = coord.ws.lock().unwrap();
                ws.last_close
                    .as_ref()
                    .map(|c| (c.code, c.reason.clone()))
                    .unwrap_or((3003_u16, String::new()))
            };
            let outcome = coord.probe_session_after_3003().await;
            if !coord.valid.load(Ordering::Acquire) {
                return;
            }
            match outcome {
                SessionProbeOutcome::Stopped => {}
                SessionProbeOutcome::AuthFailed | SessionProbeOutcome::NetworkExhausted => {
                    let outcome_label = if outcome == SessionProbeOutcome::AuthFailed {
                        "loi_xac_thuc"
                    } else {
                        "loi_mang_het_thu"
                    };
                    eprintln!(
                        "[ws] 3003_kiem_phien {} code={close_code} ly_do={close_reason:?} ket_qua={outcome_label} noi_lai=false",
                        crate::auth::now() as u64
                    );
                    let label = coord.client_label();
                    let reason_text = if close_reason.is_empty() {
                        "KICKOUT_BY_WORKER"
                    } else {
                        close_reason.as_str()
                    };
                    coord.health.record("ws", "disabled: bi da (3003)");
                    coord.revoke(
                        "kicked_out",
                        health::REASON_REMOTE_REVOKED,
                        "ws_bi_da",
                        Some(&format!("{label}: {close_code} {reason_text}")),
                    );
                }
                SessionProbeOutcome::Alive => {
                    let repeated_within_window = coord
                        .ws_3003_last_reconnect
                        .lock()
                        .unwrap()
                        .is_some_and(|at| at.elapsed() < coord.ws_3003_repeat_window);
                    if repeated_within_window {
                        coord.ws_paused_3003.store(true, Ordering::Release);
                        {
                            let mut ws = coord.ws.lock().unwrap();
                            ws.state = "disabled";
                            ws.kicked = false;
                            ws.last_error = "ws_tam_dung_3003".into();
                        }
                        coord.health.record("ws", "ws_tam_dung_3003");
                        eprintln!(
                            "[ws] 3003_kiem_phien {} code={close_code} ly_do={close_reason:?} ket_qua=phien_con_song noi_lai=false hanh_dong=ws_tam_dung_3003",
                            crate::auth::now() as u64
                        );
                        return;
                    }
                    {
                        let mut ws = coord.ws.lock().unwrap();
                        ws.state = "backoff";
                        ws.kicked = false;
                        ws.last_error = "3003_phien_con_song".into();
                    }
                    coord.health.record("ws", "3003_phien_con_song");
                    eprintln!(
                        "[ws] 3003_kiem_phien {} code={close_code} ly_do={close_reason:?} ket_qua=phien_con_song noi_lai=true cho_ms={}",
                        crate::auth::now() as u64,
                        coord.ws_3003_reconnect_delay.as_millis()
                    );
                    tokio::time::sleep(coord.ws_3003_reconnect_delay).await;
                    if !coord.valid.load(Ordering::Acquire) {
                        return;
                    }
                    let prev_worker = coord.ws_worker.lock().unwrap().take();
                    if let Some(task) = prev_worker {
                        let _ = task.await;
                    }
                    if !coord.valid.load(Ordering::Acquire) {
                        return;
                    }
                    *coord.ws_3003_last_reconnect.lock().unwrap() = Some(Instant::now());
                    coord.ws_disconnected.store(true, Ordering::Release);
                    {
                        let mut ws = coord.ws.lock().unwrap();
                        ws.reconnects += 1;
                        ws.kicked = false;
                    }
                    drop(checking_guard);
                    coord.spawn_ws();
                }
            }
        }));
    }

    fn spawn_read_backfill(self: &Arc<Self>, include_lp_poll: bool) {
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        let config = self.msg_config.lock().unwrap().clone();
        let session = self.session.lock().unwrap().clone();
        let run_lp = include_lp_poll && !config.urls.is_empty();
        let run_last_msgs = !session.encryption_key().is_empty();
        if !run_lp && !run_last_msgs {
            return;
        }
        let mut worker = self.read_backfill_worker.lock().unwrap();
        if !self.valid.load(Ordering::Acquire) {
            return;
        }
        if worker.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let endpoints = self.endpoints.clone();
        let http = self.http.clone();
        let identity = self.identity;
        let ingress = self.ingress.clone();
        let valid = self.valid.clone();
        let backfill_done = self.backfill_done.clone();
        let coord = Arc::downgrade(self);
        backfill_done.store(false, Ordering::Release);
        *worker = Some(tokio::spawn(async move {
            if run_lp {
                let poller = Poller::new(
                    config.urls,
                    config.seconds,
                    config.endpoints,
                    config.http,
                    config.key,
                    config.identity,
                    Cursor::default(),
                )
                .with_timeout(Duration::from_secs(config.seconds.clamp(1, 12)))
                .with_on_batch(Arc::new(move |info| {
                    if let Some(c) = coord.upgrade() {
                        c.handle_poll_batch(info);
                    }
                }));
                let _ = poller
                    .backfill_read_state(ingress.clone(), valid.clone(), 5)
                    .await;
            }
            if run_last_msgs && valid.load(Ordering::Acquire) {
                let _ = crate::zalo::phone_sync::sync_read_state_via_last_msgs(
                    &endpoints,
                    &http,
                    &session,
                    identity,
                    &ingress,
                    &valid,
                )
                .await;
            }
            backfill_done.store(true, Ordering::Release);
        }));
    }

    fn needs_sync_recovery(&self) -> bool {
        if !self.valid.load(Ordering::Acquire) {
            return false;
        }
        if self.ws.lock().unwrap().kicked {
            return false;
        }
        for (cfg_lock, st_lock, worker_lock) in [
            (&self.msg_config, &self.msg, &self.msg_worker),
            (&self.ctrl_config, &self.ctrl, &self.ctrl_worker),
        ] {
            let urls_empty = cfg_lock.lock().unwrap().urls.is_empty();
            let (revoked_state, status_needs) = {
                let st = st_lock.lock().unwrap();
                let revoked = st.kicked_out
                    || st.auth_failed
                    || matches!(st.state, "kicked_out" | "auth_failed");
                let needs = st.errors >= 5
                    || matches!(
                        st.state,
                        "no_endpoints" | "refresh_failed" | "stopped" | "persistent_errors"
                    );
                (revoked, needs)
            };
            if revoked_state {
                return false;
            }
            let worker_dead = worker_lock
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(JoinHandle::is_finished);
            if urls_empty || status_needs || worker_dead {
                return true;
            }
        }
        false
    }

    fn sync_retry_due(&self) -> bool {
        let mut last = self.sync_retry_last.lock().unwrap();
        if let Some(at) = *last
            && at.elapsed() < self.sync_retry_interval
        {
            return false;
        }
        *last = Some(Instant::now());
        true
    }

    async fn fetch_login_info(&self) -> Result<serde_json::Map<String, Value>, qr_login::Error> {
        let (device_id, computer) = {
            let s = self.session.lock().unwrap();
            let comp = s
                .client()
                .unwrap_or_else(|| qr_login::ClientKind::from_identity(self.identity))
                .resolve_computer_name(s.computer_name(), &self.computer)
                .to_owned();
            (s.device_id.clone(), comp)
        };
        qr_login::fetch_login_info(
            &self.endpoints,
            &self.http,
            self.identity,
            &device_id,
            &computer,
            self.cipher_key.as_deref(),
        )
        .await
    }

    async fn save_session(&self, saved: Session) {
        let dir = self.dir.clone();
        let valid = self.valid.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if valid.load(Ordering::Acquire) {
                let _ = SessionStore::new(&dir).save(&saved);
            }
        })
        .await;
    }

    fn spawn_business_categories_refresh(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        if !self.valid.load(Ordering::Acquire)
            || !self.session.lock().unwrap().business_categories().is_empty()
        {
            return None;
        }
        {
            let mut last = self.business_categories_refresh_last.lock().unwrap();
            if last.is_some_and(|at| at.elapsed() < BUSINESS_CATEGORIES_REFRESH_INTERVAL) {
                return None;
            }
            *last = Some(Instant::now());
        }
        let coord = self.clone();
        Some(tokio::spawn(async move { coord.refresh_business_categories().await }))
    }

    async fn refresh_business_categories(&self) {
        if !self.valid.load(Ordering::Acquire)
            || !self.session.lock().unwrap().business_categories().is_empty()
        {
            return;
        }

        // Tách riêng khỏi `refresh_poll_endpoints`: lỗi ở đây không đụng `refresh_auth_fails`/revoke,
        // và thành công chỉ nạp danh mục ngành để giữ nguyên URL/khóa mà các poller đang dùng.
        let outcome = match self.fetch_login_info().await {
            Err(_) => "failed",
            Ok(config) => {
                // Serialize the session update and save with poll recovery, after the HTTP request.
                let _guard = self.refresh_lock.lock().await;
                if !self.valid.load(Ordering::Acquire) {
                    return;
                }
                let saved = {
                    let mut sess = self.session.lock().unwrap();
                    if !sess.business_categories().is_empty() {
                        return;
                    }
                    sess.apply_business_categories(&config).then(|| sess.clone())
                };
                if let Some(saved) = saved {
                    self.save_session(saved).await;
                    "loaded"
                } else {
                    "empty_response"
                }
            }
        };
        self.health.record("business_categories_refresh", outcome);
    }

    pub async fn refresh_poll_endpoints(self: &Arc<Self>) -> Result<bool, &'static str> {
        let _guard = self.refresh_lock.lock().await;
        if !self.valid.load(Ordering::Acquire) {
            return Ok(false);
        }
        let result = self.fetch_login_info().await;
        match result {
            Err(err) => {
                let text = err.to_string();
                *self.refresh_error.lock().unwrap() = text.clone();
                if err.is_auth_error() {
                    let fails = {
                        let mut count = self.refresh_auth_fails.lock().unwrap();
                        *count += 1;
                        *count
                    };
                    if fails >= 2 {
                        let label = self.client_label();
                        self.revoke(
                            "auth_failed",
                            health::REASON_SESSION_REJECTED,
                            &text,
                            Some(&format!("{label}: {} ({text})", health::REASON_SESSION_REJECTED)),
                        );
                        return Err(health::REASON_SESSION_REJECTED);
                    }
                } else {
                    *self.refresh_auth_fails.lock().unwrap() = 0;
                }
                if self.msg_config.lock().unwrap().urls.is_empty() {
                    let mut st = self.msg.lock().unwrap();
                    if !matches!(st.state, "kicked_out" | "auth_failed") {
                        st.state = "refresh_failed";
                        st.last_error = text;
                    }
                }
                Ok(false)
            }
            Ok(config) => {
                *self.refresh_auth_fails.lock().unwrap() = 0;
                if !self.valid.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let (saved, has_endpoints, key, msg_urls, msg_sec, ctl_urls, ctl_sec, ws_urls, s2m) = {
                    let mut sess = self.session.lock().unwrap();
                    let has_any = sess.apply_login_info(&config);
                    let (m_urls, m_sec) = sess.poll(Channel::Msg);
                    let (c_urls, c_sec) = sess.poll(Channel::Ctrl);
                    let s2m = sess.send2me_id().trim().to_owned();
                    (
                        sess.clone(),
                        has_any,
                        sess.encryption_key().to_owned(),
                        m_urls.to_vec(),
                        m_sec,
                        c_urls.to_vec(),
                        c_sec,
                        sess.ws_urls(),
                        s2m,
                    )
                };
                if !s2m.is_empty() {
                    self.ingress.set_send2me_id(&s2m);
                }
                if !has_endpoints {
                    *self.refresh_error.lock().unwrap() = "no_endpoints_from_server".into();
                    if self.msg_config.lock().unwrap().urls.is_empty() {
                        let mut st = self.msg.lock().unwrap();
                        if !matches!(st.state, "kicked_out" | "auth_failed") {
                            st.state = "no_endpoints";
                            st.last_error = "no_endpoints_from_server".into();
                        }
                    }
                    return Ok(false);
                }
                self.save_session(saved).await;
                if !self.valid.load(Ordering::Acquire) {
                    return Ok(false);
                }
                {
                    let mut mc = self.msg_config.lock().unwrap();
                    mc.urls = msg_urls;
                    mc.seconds = msg_sec;
                    mc.key = key.clone();
                }
                {
                    let mut cc = self.ctrl_config.lock().unwrap();
                    cc.urls = ctl_urls;
                    cc.seconds = ctl_sec;
                    cc.key = key;
                }
                if !ws_urls.is_empty() {
                    *self.ws_urls.lock().unwrap() = ws_urls;
                }
                self.refresh_error.lock().unwrap().clear();
                self.login_refreshes.fetch_add(1, Ordering::AcqRel);
                Ok(true)
            }
        }
    }

    pub async fn retry_sync_with_refresh(self: &Arc<Self>) -> Value {
        let (msg_kicked, msg_auth, msg_err) = {
            let msg = self.msg.lock().unwrap();
            (
                msg.kicked_out || msg.state == "kicked_out",
                msg.auth_failed || msg.state == "auth_failed",
                msg.last_error.clone(),
            )
        };
        let (ctrl_kicked, ctrl_auth) = {
            let ctrl = self.ctrl.lock().unwrap();
            (
                ctrl.kicked_out || ctrl.state == "kicked_out",
                ctrl.auth_failed || ctrl.state == "auth_failed",
            )
        };
        if msg_kicked || ctrl_kicked {
            return json!({"ok": false, "sync": "kicked_out", "sync_error": msg_err});
        }
        if msg_auth || ctrl_auth {
            return json!({"ok": false, "sync": "auth_failed", "sync_error": msg_err});
        }
        let mc_empty = self.msg_config.lock().unwrap().urls.is_empty();
        let cc_empty = self.ctrl_config.lock().unwrap().urls.is_empty();
        let msg_need = {
            let msg = self.msg.lock().unwrap();
            msg.errors >= 5 || matches!(msg.state, "no_endpoints" | "refresh_failed" | "persistent_errors")
        };
        let ctrl_need = {
            let ctrl = self.ctrl.lock().unwrap();
            ctrl.errors >= 5 || matches!(ctrl.state, "no_endpoints" | "refresh_failed" | "persistent_errors")
        };
        let need_refresh = mc_empty || cc_empty || msg_need || ctrl_need;
        let refreshed = if need_refresh {
            match self.refresh_poll_endpoints().await {
                Ok(ok) => ok,
                Err(_) => {
                    let msg = self.msg.lock().unwrap();
                    return json!({"ok": false, "sync": msg.state, "sync_error": msg.last_error});
                }
            }
        } else {
            false
        };
        let sync = {
            let _restart = self.msg_restart.lock().unwrap();
            let sync = self.ensure_poll_worker(Channel::Msg, refreshed);
            if sync || !self.ctrl_config.lock().unwrap().urls.is_empty() {
                self.ensure_poll_worker(Channel::Ctrl, refreshed);
            }
            sync
        };
        if refreshed && self.valid.load(Ordering::Acquire) {
            self.spawn_ws();
            let (cursors, uid) = {
                let cfg = self.msg_config.lock().unwrap();
                (cfg.cursors.clone(), cfg.uid.clone())
            };
            let has_saved_cursor = cursors.load(Channel::Msg, &uid) != Cursor::default();
            self.spawn_read_backfill(has_saved_cursor);
        }
        let status = self.msg.lock().unwrap();
        json!({"ok": sync && status.state == "running", "sync": status.state, "sync_error": status.last_error})
    }

    pub fn retry_sync_local(self: &Arc<Self>) -> Value {
        let _restart = self.msg_restart.lock().unwrap();
        let sync = self.ensure_poll_worker(Channel::Msg, false);
        if sync {
            self.ensure_poll_worker(Channel::Ctrl, false);
        }
        let status = self.msg.lock().unwrap();
        json!({"ok": sync && status.state == "running", "sync": status.state, "sync_error": status.last_error})
    }

    /// Báo hiệu WS đang nghi câm để kênh Ctrl rút ngắn chu kỳ poll (half-threshold hoặc đang nối lại).
    fn ws_suspected_deaf_at(&self, now: f64) -> bool {
        if !self.valid.load(Ordering::Acquire)
            || !self.ws_enabled
            || self.ws_paused_3003.load(Ordering::Acquire)
        {
            return false;
        }
        let ws = self.ws.lock().unwrap();
        if ws.kicked || ws.duplicate_limit_reached {
            return false;
        }
        if matches!(ws.state, "connecting" | "backoff" | "standdown") {
            return true;
        }
        if ws.state == "connected" && !self.ws_deaf_silent.is_zero() {
            return ws
                .current_silence_secs(now)
                .is_some_and(|s| s >= self.ws_deaf_silent.as_secs_f64() * 0.5);
        }
        false
    }

    fn ws_suspected_deaf(&self) -> bool {
        self.ws_suspected_deaf_at(crate::auth::now())
    }

    #[allow(clippy::too_many_arguments)]
    /// Thực thi resync WS khi phát hiện WS điếc (từ poll hoặc watchdog), tôn trọng cooldown trừ cuộc gọi.
    fn trigger_ws_deaf_reconnect(
        &self,
        source: &'static str,
        event_kind: &'static str,
        trigger_reason: &'static str,
        bypass_cooldown: bool,
        delay_ms: Option<i64>,
        call_id: Option<u32>,
        last_event_ago: Option<u64>,
        silence_secs: Option<f64>,
        now: f64,
        mono_now: Instant,
    ) -> bool {
        let mut cooldown_rem_s: Option<u64> = None;
        let mut did_reconnect = false;
        let mut cooldown_bypassed = false;
        let (action, outcome_reason) = {
            let mut last = self.ws_deaf_last_reconnect.lock().unwrap();
            let elapsed = (*last).map(|at| mono_now.saturating_duration_since(at));
            let in_cooldown = elapsed.is_some_and(|e| e < self.ws_deaf_cooldown);
            if in_cooldown && !bypass_cooldown {
                let rem = self
                    .ws_deaf_cooldown
                    .saturating_sub(elapsed.unwrap_or_default())
                    .as_secs()
                    .max(1);
                cooldown_rem_s = Some(rem);
                ("skip", "cooldown")
            } else if self.ws_resync.request_current_if_active() {
                *last = Some(mono_now);
                did_reconnect = true;
                cooldown_bypassed = in_cooldown && bypass_cooldown;
                ("reconnect", trigger_reason)
            } else {
                ("skip", "resync_pending")
            }
        };
        if did_reconnect {
            self.ws.lock().unwrap().deaf_reconnects += 1;
        }
        let delay_str = delay_ms.map_or_else(|| "-".to_owned(), |d| d.to_string());
        let last_event_ago_str =
            last_event_ago.map_or_else(|| "-".to_owned(), |s| s.to_string());
        let silent_s = silence_secs.map(|s| s.round() as u64).unwrap_or(0);
        let silent_limit_s = self.ws_deaf_silent.as_secs();
        let mut detail = format!(
            "source={source} event_kind={event_kind} delay_ms={delay_str} last_event_ago={last_event_ago_str} silent_s={silent_s} silent_limit_s={silent_limit_s} ws_state=connected action={action} reason={outcome_reason}"
        );
        if cooldown_bypassed {
            detail.push_str(" cooldown_bypass=true");
        }
        if let Some(rem) = cooldown_rem_s {
            detail.push_str(&format!(
                " cooldown_s={} cooldown_rem_s={rem}",
                self.ws_deaf_cooldown.as_secs()
            ));
        }
        if let Some(cid) = call_id {
            self.trace.note(cid, "ws_deaf", &detail);
        }
        self.trace.note_general("ws_deaf", &detail);
        self.health.record("ws_deaf", &detail);
        eprintln!("[ws] {} stage=ws_deaf {detail}", now as u64);
        did_reconnect
    }

    fn handle_poll_batch(&self, info: poll::PollBatchInfo) {
        self.handle_poll_batch_at(info, crate::auth::now(), Instant::now());
    }

    fn handle_poll_batch_at(&self, info: poll::PollBatchInfo, now: f64, mono_now: Instant) -> bool {
        if !self.valid.load(Ordering::Acquire)
            || !self.ws_enabled
            || self.ws_paused_3003.load(Ordering::Acquire)
        {
            return false;
        }
        let (ws_connected, ws_kicked, ws_dup_limit, last_event_ago, silence_secs) = {
            let ws = self.ws.lock().unwrap();
            (
                ws.state == "connected",
                ws.kicked,
                ws.duplicate_limit_reached,
                ws.last_event_ago_at(now),
                ws.current_silence_secs(now),
            )
        };
        if !ws_connected || ws_kicked || ws_dup_limit {
            return false;
        }
        // Lượt bù đã đọc (`msg_poll_backfill`) chủ đích kéo `clearUnreads` lịch sử từ `Cursor::default()`
        // lúc khởi động / vừa nối lại WS; các mốc đã đọc lịch sử đó không có trên phiên WS mới nên không
        // được xem là bằng chứng WS điếc (`poll_before_ws`), còn tin nhắn/cuộc gọi/control mới vẫn tính.
        let is_read_backfill = info.via == "msg_poll_backfill";
        let fresh_kind = if is_read_backfill {
            info.stats.fresh_non_read_event_kind()
        } else {
            info.stats.fresh_event_kind()
        };
        let has_activity = if is_read_backfill {
            info.stats.has_non_read_activity()
        } else {
            info.stats.has_any_activity()
        };
        let (trigger_reason, event_kind) = if let Some(kind) = fresh_kind {
            ("poll_before_ws", kind)
        } else if (info.cursor_advanced || has_activity)
            && !self.ws_deaf_silent.is_zero()
            && silence_secs.is_some_and(|s| s >= self.ws_deaf_silent.as_secs_f64())
        {
            ("ws_silent_poll_active", "poll_data")
        } else {
            return false;
        };
        let bypass_cooldown = event_kind == "call";
        self.trigger_ws_deaf_reconnect(
            info.via,
            event_kind,
            trigger_reason,
            bypass_cooldown,
            info.stats.first_delay_ms,
            info.stats.first_call_id,
            last_event_ago,
            silence_secs,
            now,
            mono_now,
        )
    }

    /// Watchdog chủ động kiểm tra WS im lặng quá ngưỡng `ws_deaf_silent` ngay cả khi poll không có dữ liệu mới.
    fn check_ws_deaf_silence(&self) -> bool {
        self.check_ws_deaf_silence_at(crate::auth::now(), Instant::now())
    }

    fn check_ws_deaf_silence_at(&self, now: f64, mono_now: Instant) -> bool {
        if !self.valid.load(Ordering::Acquire)
            || !self.ws_enabled
            || self.ws_paused_3003.load(Ordering::Acquire)
            || self.ws_deaf_silent.is_zero()
        {
            return false;
        }
        let (ws_connected, ws_kicked, ws_dup_limit, last_event_ago, silence_secs) = {
            let ws = self.ws.lock().unwrap();
            (
                ws.state == "connected",
                ws.kicked,
                ws.duplicate_limit_reached,
                ws.last_event_ago_at(now),
                ws.current_silence_secs(now),
            )
        };
        if !ws_connected
            || ws_kicked
            || ws_dup_limit
            || !silence_secs.is_some_and(|s| s >= self.ws_deaf_silent.as_secs_f64())
        {
            return false;
        }
        self.trigger_ws_deaf_reconnect(
            "watchdog",
            "silence",
            "ws_silent_timeout",
            false,
            None,
            None,
            last_event_ago,
            silence_secs,
            now,
            mono_now,
        )
    }
}

pub struct Receive {
    pub ingress: Arc<Ingress>,
    pub contacts: Arc<Contacts>,
    pub profile_names: Arc<ProfileNames>,
    pub profile_sync: Arc<ProfileSync>,
    pub valid: Arc<AtomicBool>,
    pub chat: Arc<crate::zalo::chat::Chat>,
    pub calls: Arc<crate::calls::service::CallService>,
    pub(crate) file_inbox: Arc<crate::zalo::file_inbox::FileInbox>,
    pub recall: Arc<crate::zalo::recall::RecallQueue>,
    pub deletion: Arc<crate::auto_delete::Scheduler>,
    pub phone_sync: Arc<crate::zalo::phone_sync::PhoneSync>,
    coordinator: Arc<SyncCoordinator>,
    ws: Arc<Mutex<ws::Status>>,
    msg: Arc<Mutex<poll::Status>>,
    ctrl: Arc<Mutex<poll::Status>>,
    msg_worker: Arc<Mutex<Option<JoinHandle<()>>>>,
    ctrl_worker: Arc<Mutex<Option<JoinHandle<()>>>>,
    workers: Vec<JoinHandle<()>>,
}

impl Receive {
    pub fn start(
        settings: &Settings,
        session: &Session,
        endpoints: ZaloEndpoints,
        identity: (i64, i64),
        hooks: Arc<Webhooks>,
        events: Arc<EventHub>,
        media: Option<Arc<dyn crate::calls::MediaTransport>>,
    ) -> Result<Self, &'static str> {
        Self::start_with_health(
            settings,
            session,
            endpoints,
            identity,
            hooks,
            events,
            media,
            AccountHealth::open(&settings.dir),
        )
    }

    pub fn start_with_health(
        settings: &Settings,
        session: &Session,
        endpoints: ZaloEndpoints,
        identity: (i64, i64),
        hooks: Arc<Webhooks>,
        events: Arc<EventHub>,
        media: Option<Arc<dyn crate::calls::MediaTransport>>,
        health: Arc<AccountHealth>,
    ) -> Result<Self, &'static str> {
        Self::start_with_health_and_trace(
            settings,
            session,
            endpoints,
            identity,
            hooks,
            events,
            media,
            health,
            Arc::new(crate::calls::trace::CallTrace::new(&settings.dir)),
        )
    }

    pub fn start_with_health_and_trace(
        settings: &Settings,
        session: &Session,
        endpoints: ZaloEndpoints,
        identity: (i64, i64),
        hooks: Arc<Webhooks>,
        events: Arc<EventHub>,
        media: Option<Arc<dyn crate::calls::MediaTransport>>,
        health: Arc<AccountHealth>,
        trace: Arc<crate::calls::trace::CallTrace>,
    ) -> Result<Self, &'static str> {
        Self::start_with_health_trace_and_deletion(
            settings,
            session,
            endpoints,
            identity,
            hooks,
            events,
            media,
            health,
            trace,
            None,
        )
    }

    pub fn start_with_health_trace_and_deletion(
        settings: &Settings,
        session: &Session,
        endpoints: ZaloEndpoints,
        identity: (i64, i64),
        hooks: Arc<Webhooks>,
        events: Arc<EventHub>,
        media: Option<Arc<dyn crate::calls::MediaTransport>>,
        health: Arc<AccountHealth>,
        trace: Arc<crate::calls::trace::CallTrace>,
        deletion: Option<Arc<crate::auto_delete::Scheduler>>,
    ) -> Result<Self, &'static str> {
        let own_uin = session.uin_text();
        let store = Arc::new(
            Store::open_with_uin(
                &settings.dir,
                &session.uid_text(),
                (!own_uin.is_empty()).then_some(own_uin.as_str()),
            )
            .map_err(|_| "khong_mo_duoc_kho_tin")?,
        );
        let user_agent = session.user_agent(identity);
        let mut http = ZaloHttp::new(endpoints.clone(), &user_agent).map_err(|_| "khong_tao_duoc_http_nhan")?;
        let cookie_header = session.cookie_header(&settings.cookie_name);
        http.session_cookie_header(&cookie_header).map_err(|_| "cookie_zalo_khong_hop_le")?;
        let http = Arc::new(http);
        let cursors = Arc::new(CursorStore::open(&settings.dir));
        let ws = Arc::new(Mutex::new(ws::Status {
            ping_seconds: settings.ping.as_secs_f64(),
            ..ws::Status::default()
        }));
        let msg = Arc::new(Mutex::new(poll::Status::default()));
        let ctrl = Arc::new(Mutex::new(poll::Status::default()));
        let valid = Arc::new(AtomicBool::new(true));
        let mut workers = Vec::new();
        let file_inbox = Arc::new(crate::zalo::file_inbox::FileInbox::new(
            &settings.dir,
            &session.uid_text(),
            endpoints.clone(),
            &cookie_header,
            &user_agent,
            valid.clone(),
        ));
        let (file_sender, mut file_receiver) = mpsc::channel::<crate::zalo::file_inbox::Attachment>(32);
        let downloads = file_inbox.clone();
        workers.push(tokio::spawn(async move {
            while let Some(file) = file_receiver.recv().await {
                let _ = downloads.download(file).await;
            }
        }));
        let ingress = Arc::new(
            Ingress::new(store, events.clone(), hooks.clone(), session.uid_text())
                .with_reactions(&settings.dir)
                .with_file_downloads(file_sender),
        );
        let chat = Arc::new(crate::zalo::chat::Chat::new(
            http.clone(),
            endpoints.clone(),
            session.clone(),
            identity,
            valid.clone(),
            ingress.files.clone(),
        ));
        let chat_for_ttl = chat.clone();
        ingress.set_ttl_invalidate(Arc::new(move || chat_for_ttl.invalidate_ttl_sync()));
        let calls = crate::calls::service::CallService::new_with_trace(chat.clone(), hooks, events, media, &settings.dir, trace.clone());
        ingress.set_call_service(calls.clone());
        {
            // Gộp «đã nhận» theo hội thoại trong 150 ms, tối đa 50 tin mỗi lần (như _ReceiptBatcher của Python); lỗi chỉ bỏ qua, không ảnh hưởng nhận tin.
            let (tx, mut rx) = mpsc::channel::<(String,String,Value)>(512);
            ingress.set_receipts(tx);
            let (chat, valid) = (chat.clone(), valid.clone());
            workers.push(tokio::spawn(async move {
                while let Some(first) = rx.recv().await {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    let mut pending: std::collections::HashMap<(String,String),Vec<Value>> = std::collections::HashMap::new();
                    pending.entry((first.0, first.1)).or_default().push(first.2);
                    while let Ok((kind, thread, raw)) = rx.try_recv() { pending.entry((kind, thread)).or_default().push(raw); }
                    if !valid.load(Ordering::Acquire) { break; }
                    for ((kind, thread), raws) in pending {
                        for part in raws.chunks(50) { let _ = chat.send_delivered(&kind, &thread, part).await; }
                    }
                }
            }));
        }
        let poll_config = |channel| {
            let (urls, seconds) = session.poll(channel);
            PollConfig {
                urls: urls.to_vec(),
                seconds,
                endpoints: endpoints.clone(),
                http: http.clone(),
                key: session.encryption_key().into(),
                identity,
                uid: session.uid_text(),
                cursors: cursors.clone(),
            }
        };
        let contacts = Arc::new(Contacts::new(http.clone(), endpoints.clone(), session.clone(), identity));
        let book = contacts.book();
        let profile_names = ProfileNames::open(
            &settings.dir,
            session.uid_text(),
            book.clone(),
            ingress.events.clone(),
            valid.clone(),
            contacts.profile_lookup_v2(),
            settings.profile_lookup_pause,
        );
        book.set_ensurer(profile_names.ensurer());
        // Đồng bộ hồ sơ P1-12: trạng thái bền riêng (profile_sync.json, 0600),
        // cùng thư mục dữ liệu với profile_names.json.
        let profile_sync = ProfileSync::open(&settings.dir);
        ingress.store.set_contacts(book.clone());
        ingress.set_contacts(book.clone());
        book.set_send2me_id(session.send2me_id());
        ingress.set_send2me_id(session.send2me_id());
        {
            let hydrate_store = ingress.store.clone();
            let hydrate_book = book.clone();
            workers.push(tokio::spawn(async move {
                if let Ok(Ok(rows)) = tokio::task::spawn_blocking(move || hydrate_store.threads()).await {
                    for row in rows {
                        if row["thread_type"].as_str() != Some("user") {
                            continue;
                        }
                        let tid = row["thread_id"].as_str().unwrap_or("");
                        if tid.is_empty() {
                            continue;
                        }
                        let meta = crate::zalo::contacts::classify_contact_meta(&row, false, false);
                        if !meta.is_empty() {
                            hydrate_book.remember_meta(tid, meta);
                        }
                    }
                }
            }));
        }
        calls.set_contacts(book);

        let msg_config = poll_config(Channel::Msg);
        let ctrl_config = poll_config(Channel::Ctrl);
        let msg_worker = Arc::new(Mutex::new(None));
        let ctrl_worker = Arc::new(Mutex::new(None));
        let ws_outbound = Arc::new(Mutex::new(None));
        let phone_sync = Arc::new(crate::zalo::phone_sync::PhoneSync::new(
            settings.dir.clone(),
            session.clone(),
            endpoints.clone(),
            http.clone(),
            identity,
            ingress.clone(),
            contacts.clone(),
            valid.clone(),
            ws_outbound.clone(),
        ));
        {
            // Weak: ingress giữ hook, phone_sync giữ ingress ⇒ Arc mạnh tạo vòng tham chiếu, mỗi phiên đăng nhập/đăng xuất rò Ingress+Store (sqlite)+Webhooks.
            let ps = Arc::downgrade(&phone_sync);
            ingress.set_phone_sync_hook(Arc::new(move |data| {
                if let Some(ps) = ps.upgrade() {
                    ps.handle_control_batch(data);
                }
            }));
        }
        {
            let ps = Arc::downgrade(&phone_sync);
            ingress.set_missing_msg_catchup(Arc::new(move |kind, thread_id, msg_id| {
                if let Some(ps) = ps.upgrade() {
                    ps.request_thread_catchup(kind, thread_id, msg_id);
                }
            }));
        }
        phone_sync.spawn_resume_if_pending();
        let keepalive_ok = Arc::new(AtomicU64::new(0));
        let login_refreshes = Arc::new(AtomicU64::new(0));
        let backfill_done = Arc::new(AtomicBool::new(true));
        let coordinator = Arc::new(SyncCoordinator {
            dir: settings.dir.clone(),
            session: Mutex::new(session.clone()),
            identity,
            endpoints,
            http,
            chat: chat.clone(),
            ingress: ingress.clone(),
            health,
            valid: valid.clone(),
            revoked: Arc::new(Notify::new()),
            end_reason: Mutex::new(None),
            ws: ws.clone(),
            msg: msg.clone(),
            ctrl: ctrl.clone(),
            msg_config: Mutex::new(msg_config),
            ctrl_config: Mutex::new(ctrl_config),
            msg_worker: msg_worker.clone(),
            ctrl_worker: ctrl_worker.clone(),
            ws_worker: Mutex::new(None),
            ws_consumer: Mutex::new(None),
            ws_3003_worker: Mutex::new(None),
            read_backfill_worker: Mutex::new(None),
            ws_disconnected: AtomicBool::new(false),
            ws_3003_checking: Arc::new(AtomicBool::new(false)),
            ws_paused_3003: AtomicBool::new(false),
            ws_3003_last_reconnect: Mutex::new(None),
            ws_3003_reconnect_delay: settings.ws_3003_reconnect_delay,
            ws_3003_repeat_window: settings.ws_3003_repeat_window,
            ws_3003_probe_retry_delay: settings.ws_3003_probe_retry_delay,
            ws_outbound,
            ws_resync: ws::ResyncSignal::new(),
            ws_urls: Mutex::new(session.ws_urls()),
            ws_enabled: settings.ws_enabled,
            ws_ping: settings.ping,
            ws_backoff: settings.ws_backoff,
            ws_max_backoff: settings.ws_max_backoff,
            poll_backoff: settings.poll_backoff,
            poll_max_backoff: settings.poll_max_backoff,
            cookie_header,
            user_agent,
            computer: settings.computer.clone(),
            cipher_key: settings.cipher_key.clone(),
            msg_restart: Mutex::new(()),
            refresh_lock: tokio::sync::Mutex::new(()),
            refresh_error: Mutex::new(String::new()),
            refresh_auth_fails: Mutex::new(0),
            business_categories_refresh_last: Mutex::new(None),
            sync_retry_last: Mutex::new(None),
            sync_retry_interval: settings.sync_retry_interval,
            login_refreshes: login_refreshes.clone(),
            backfill_done: backfill_done.clone(),
            trace,
            ws_deaf_cooldown: settings.ws_deaf_cooldown,
            ws_deaf_silent: settings.ws_deaf_silent,
            ws_deaf_last_reconnect: Mutex::new(None),
        });

        {
            // đồng bộ điện thoại xong ⇒ bù đã đọc lại (Weak: không giữ vòng tham chiếu coordinator ↔ phone_sync)
            let weak = Arc::downgrade(&coordinator);
            phone_sync.set_on_done(Arc::new(move || {
                if let Some(c) = weak.upgrade() {
                    c.spawn_read_backfill(true);
                }
            }));
        }
        {
            let ws_st = ws.clone();
            let ctrl_st = ctrl.clone();
            let msg_st = msg.clone();
            let ka_ok = keepalive_ok.clone();
            let lr = login_refreshes.clone();
            let bf = backfill_done.clone();
            calls.set_startup_probe(Arc::new(move || {
                let (ws_state, ws_up_s, ws_hb) = {
                    let w = ws_st.lock().unwrap();
                    let up = if w.state == "connected" {
                        w.connected_at.map(|t| (crate::auth::now() - t).max(0.0) as u64)
                    } else {
                        None
                    };
                    (w.state, up, w.heartbeats)
                };
                let ctrl_polls = ctrl_st.lock().unwrap().polls;
                let msg_polls = msg_st.lock().unwrap().polls;
                crate::calls::service::StartupStatus {
                    ws_state,
                    ws_up_s,
                    ws_hb,
                    ctrl_polls,
                    msg_polls,
                    keepalive_ok: ka_ok.load(Ordering::Acquire),
                    login_refresh: lr.load(Ordering::Acquire),
                    backfill_done: bf.load(Ordering::Acquire),
                }
            }));
        }
        *msg_worker.lock().unwrap() = coordinator.spawn_poll(Channel::Msg);
        *ctrl_worker.lock().unwrap() = coordinator.spawn_poll(Channel::Ctrl);
        coordinator.spawn_ws();
        // Khi đã có con trỏ lưu trong sync_cursor.json, bộ kéo chính chỉ nhận hành động MỚI nên cần
        // một lượt bù «đã đọc» bằng con trỏ tạm mặc định; phiên mới tinh (con trỏ đã là mặc định)
        // thì bộ kéo chính vốn đang kéo từ đầu và không gửi trùng hai yêu cầu lp_chat.
        let has_saved_cursor = cursors.load(Channel::Msg, &session.uid_text()) != Cursor::default();
        coordinator.spawn_read_backfill(has_saved_cursor);

        if !session.cookie().is_empty() && !session.encryption_key().is_empty() {
            let warm_contacts = contacts.clone();
            let warm_ingress = ingress.clone();
            let warm_valid = valid.clone();
            let warm_delay = settings.contacts_warm_delay;
            workers.push(tokio::spawn(async move {
                tokio::time::sleep(warm_delay).await;
                let mut backoff = Duration::from_secs(15);
                while warm_valid.load(Ordering::Acquire) {
                    match warm_contacts.get(false).await {
                        Ok(data) => {
                            let ids = data["friends"]["rows"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|v| v["id"].as_str().map(str::to_owned))
                                .collect();
                            *warm_ingress.friends.lock().unwrap() = Some(ids);
                            if !data["cached"].as_bool().unwrap_or(false)
                                && let Some(active_groups) = warm_contacts.book().group_ids()
                            {
                                let store = warm_ingress.store.clone();
                                let _ = tokio::task::spawn_blocking(move || store.sync_active_groups(&active_groups, 60.0)).await;
                            }
                            backoff = Duration::from_secs(15);
                            tokio::time::sleep(Duration::from_secs(600)).await;
                        }
                        Err(_) => {
                            tokio::time::sleep(backoff).await;
                            backoff = (backoff * 2).min(Duration::from_secs(300));
                        }
                    }
                }
            }));

            let s2m_valid = valid.clone();
            let s2m_ingress = ingress.clone();
            let s2m_phone_sync = phone_sync.clone();
            let s2m_contacts = contacts.clone();
            let s2m_store = ingress.store.clone();
            let s2m_own = session.uid_text();
            let s2m_delay = settings.contacts_warm_delay;
            workers.push(tokio::spawn(async move {
                tokio::time::sleep(s2m_delay + Duration::from_secs(1)).await;
                if !s2m_valid.load(Ordering::Acquire) {
                    return;
                }
                let s2m = s2m_contacts.book().send2me_id();
                if s2m.is_empty() {
                    return;
                }
                let s2m_clone = s2m.clone();
                let count = tokio::task::spawn_blocking(move || {
                    s2m_store.thread_message_count("user", &s2m_clone)
                })
                .await;
                if matches!(count, Ok(Ok(0))) {
                    let summary = s2m_phone_sync.sync_cloud_thread(&s2m, false, true, None, 4).await;
                    if summary.added > 0 && s2m_valid.load(Ordering::Acquire) {
                        s2m_ingress.events.publish_for(
                            &s2m_own,
                            json!({
                                "type": "history_imported",
                                "added": summary.added,
                                "thread_type": "user",
                                "thread_id": s2m,
                                "source": "cloud"
                            }),
                        );
                    }
                }
            }));
        }

        {
            // keepAlive như Python (server.py check_keepalive): hỏi Zalo sau 20 giây rồi mỗi 300 giây; lỗi xác thực HAI lần liên tiếp ⇒ phiên đã chết
            // (kết thúc để UI hiện lại QR); lỗi mạng chỉ bỏ qua. Trước đây Rust không gọi keepAlive nên phiên có thể chết âm thầm.
            let (coord, chat, ka_ok) = (coordinator.clone(), chat.clone(), keepalive_ok.clone());
            workers.push(tokio::spawn(async move {
                let mut auth_fails = 0u32;
                tokio::time::sleep(Duration::from_secs(20)).await;      // lần đầu sau 20 s (không chen vào lúc khởi động/đồng bộ ban đầu), rồi mỗi 300 s
                loop {
                    if !coord.valid.load(Ordering::Acquire) { break; }
                    match chat.keep_alive().await {
                        Ok(_) => {
                            auth_fails = 0;
                            ka_ok.fetch_add(1, Ordering::AcqRel);
                        }
                        Err(error) if crate::zalo::chat::keep_alive_auth_error(&error) => {
                            auth_fails += 1;
                            if auth_fails >= 2 {
                                let label = coord.client_label();
                                coord.revoke(
                                    "auth_failed",
                                    health::REASON_SESSION_REJECTED,
                                    "keepalive_auth",
                                    Some(&format!("{label}: {} (keepalive_auth)", health::REASON_SESSION_REJECTED)),
                                );
                                break;
                            }
                        }
                        Err(_) => {}
                    }
                    tokio::time::sleep(Duration::from_secs(300)).await;
                }
            }));
        }

        if !session.cookie().is_empty() && !session.encryption_key().is_empty() {
            let coord = coordinator.clone();
            let interval = settings.read_sync_interval;
            workers.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    if !coord.valid.load(Ordering::Acquire) {
                        break;
                    }
                    coord.spawn_read_backfill(false);
                }
            }));
        }

        {
            let coord = coordinator.clone();
            let check_interval = settings.sync_retry_check;
            workers.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(check_interval).await;
                    if !coord.valid.load(Ordering::Acquire) {
                        break;
                    }
                    if coord.needs_sync_recovery() && coord.sync_retry_due() {
                        let _ = coord.retry_sync_with_refresh().await;
                    }
                }
            }));
        }

        if settings.ws_enabled
            && !settings.ws_deaf_silent.is_zero()
            && !settings.ws_deaf_check_interval.is_zero()
        {
            let coord = coordinator.clone();
            let interval = settings.ws_deaf_check_interval;
            workers.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    if !coord.valid.load(Ordering::Acquire) {
                        break;
                    }
                    coord.check_ws_deaf_silence();
                }
            }));
        }

        {
            let (store, inbox, valid) = (ingress.store.clone(), file_inbox.clone(), valid.clone());
            workers.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(600)).await;
                    if !valid.load(Ordering::Acquire) { break; }
                    let (store, inbox) = (store.clone(), inbox.clone());
                    let _ = tokio::task::spawn_blocking(move || inbox.apply_policy(&store.retention())).await;
                }
            }));
        }
        let (prune_store, prune_valid) = (ingress.store.clone(), valid.clone());
        workers.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(120)).await;
            loop {
                if !prune_valid.load(Ordering::Acquire) { break; }
                let store = prune_store.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = store.prune(crate::auth::now());
                    store.release_memory();
                })
                .await;
                tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
            }
        }));
        let (ttl_store, ttl_valid) = (ingress.store.clone(), valid.clone());
        workers.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            while ttl_valid.load(Ordering::Acquire) {
                let store = ttl_store.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = store.purge_expired_zalo_ttl_if_enabled(crate::auth::now());
                })
                .await;
                tokio::time::sleep(Duration::from_secs(300)).await;
            }
        }));
        let (backup_store, backup_valid, backup_data_dir) =
            (ingress.store.clone(), valid.clone(), settings.data_dir.clone());
        workers.push(tokio::spawn(async move {
            // Drive kéo/đẩy ngay khi phiên sẵn sàng; sao lưu cục bộ giữ độ trễ 120 s như trước
            // (không chạy bản sao lưu đĩa ngay lúc khởi động).
            let local_after = tokio::time::Instant::now() + Duration::from_secs(120);
            loop {
                if !backup_valid.load(Ordering::Acquire) { break; }
                let store = backup_store.clone();
                let data_dir = backup_data_dir.clone();
                crate::drive_backup::scheduled(store.clone()).await;
                if tokio::time::Instant::now() < local_after {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    continue;
                }
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = crate::backup::maybe_run_scheduled(&store, &data_dir, crate::auth::now());
                })
                .await;
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        }));

        let deletion = deletion.unwrap_or_else(|| {
            Arc::new(crate::auto_delete::Scheduler::open_resilient(
                settings.dir.join("auto_delete.json"),
            ))
        });
        let recall = Arc::new(crate::zalo::recall::RecallQueue::open(
            settings.dir.join("recall_queue.json"),
        ));
        {
            let deletion_worker=deletion.clone();
            let recall_worker = recall.clone();
            let recall_chat = chat.clone();
            let recall_ingress = ingress.clone();
            let recall_valid = valid.clone();
            let recall_interval = settings.recall_poll;
            workers.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(recall_interval).await;
                    if !recall_valid.load(Ordering::Acquire) {
                        break;
                    }
                    if let Err(e)=deletion_worker.tick(&recall_chat,&recall_ingress).await {eprintln!("[auto_delete] {e}");}
                    let chat = recall_chat.clone();
                    let ingress = recall_ingress.clone();
                    let _ = recall_worker
                        .run_due(move |item| {
                            let chat = chat.clone();
                            let ingress = ingress.clone();
                            async move { execute_recall_undo(&chat, &ingress, &item).await }
                        })
                        .await;
                }
            }));
        }

        Ok(Self {
            ingress,
            contacts,
            profile_names,
            profile_sync,
            chat,
            calls,
            file_inbox,
            recall,
            deletion,
            phone_sync,
            valid,
            coordinator,
            ws,
            msg,
            ctrl,
            msg_worker,
            ctrl_worker,
            workers,
        })
    }

    pub fn retry_sync(&self) -> Value {
        self.coordinator.retry_sync_local()
    }

    pub async fn retry_sync_with_refresh(&self) -> Value {
        self.coordinator.retry_sync_with_refresh().await
    }

    pub fn revoked_notifier(&self) -> Arc<Notify> {
        self.coordinator.revoked.clone()
    }

    pub fn end_reason(&self) -> Option<&'static str> {
        *self.coordinator.end_reason.lock().unwrap()
    }

    pub fn business_categories(&self) -> Vec<Value> {
        self.coordinator.session.lock().unwrap().business_categories().to_vec()
    }

    pub(crate) fn request_business_categories(&self) {
        drop(self.coordinator.spawn_business_categories_refresh());
    }

    pub fn send2me_id(&self) -> String {
        self.contacts.book().send2me_id()
    }

    pub fn status(&self) -> Value {
        let msg = self.msg.lock().unwrap();
        let ctrl = self.ctrl.lock().unwrap();
        let ws = self.ws.lock().unwrap();
        let mut health = self.coordinator.health.summary(8);
        health["receive_valid"] = json!(self.valid.load(Ordering::Acquire));
        health["webhook_dropped"] = json!(self.ingress.hooks.dropped.load(Ordering::Relaxed));
        health["webhook_delivered"] = json!(self.ingress.hooks.delivered.load(Ordering::Relaxed));
        health["webhook_failed"] = json!(self.ingress.hooks.failed.load(Ordering::Relaxed));
        health["webhook_last_deliveries"] = json!(self.ingress.hooks.last_deliveries());
        json!({
            "sync": msg.state,
            "sync_error": msg.last_error,
            "ctrl": ctrl.state,
            "ctrl_error": ctrl.last_error,
            "ws": ws.to_status_json(),
            "health": health,
        })
    }

    pub fn stop(&self) {
        self.valid.store(false, Ordering::Release);
        self.phone_sync.shutdown();
        self.calls.shutdown();
        self.ingress.files.close();
        if let Some(worker) = self.msg_worker.lock().unwrap().as_ref() {
            worker.abort();
        }
        if let Some(worker) = self.ctrl_worker.lock().unwrap().as_ref() {
            worker.abort();
        }
        if let Some(worker) = self.coordinator.ws_worker.lock().unwrap().as_ref() {
            worker.abort();
        }
        if let Some(worker) = self.coordinator.ws_consumer.lock().unwrap().as_ref() {
            worker.abort();
        }
        if let Some(worker) = self.coordinator.ws_3003_worker.lock().unwrap().as_ref() {
            worker.abort();
        }
        if let Some(worker) = self.coordinator.read_backfill_worker.lock().unwrap().as_ref() {
            worker.abort();
        }
        for worker in &self.workers {
            worker.abort();
        }
    }
}

impl Drop for Receive {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn execute_recall_undo(
    chat: &crate::zalo::chat::Chat,
    ingress: &Ingress,
    item: &crate::zalo::recall::RecallItem,
) -> Result<(), crate::zalo::recall::UndoError> {
    use crate::zalo::{chat::Error as ChatError, recall::UndoError};
    if !chat.is_active() {
        return Err(UndoError::NotReady);
    }
    let cli = item.cli_msg_id.trim().parse::<u64>().ok();
    match chat
        .undo_message(&item.thread_type, &item.thread_id, &item.msg_id, cli)
        .await
    {
        Ok(_) => {
            let store = ingress.store.clone();
            let kind = item.thread_type.clone();
            let thread = item.thread_id.clone();
            let ids = json!({"msgId": item.msg_id, "cliMsgId": item.cli_msg_id});
            if let Ok(Ok(changed)) =
                tokio::task::spawn_blocking(move || store.change_message(&kind, &thread, &ids, false)).await
                && !changed.is_empty()
            {
                ingress.events.publish_for(
                    &chat.own(),
                    json!({
                        "type": "recall",
                        "thread_type": item.thread_type,
                        "thread_id": item.thread_id,
                        "msg_ids": changed,
                        "at": crate::auth::now(),
                    }),
                );
            }
            Ok(())
        }
        Err(ChatError::LoggedOut) => Err(UndoError::NotReady),
        Err(err) => Err(UndoError::Failed(err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::get};
    use serde_json::json;
    use std::sync::atomic::AtomicUsize;
    use crate::{
        test_support::{FakeZalo, Fixture},
        zalo::{crypto, http::ZaloEndpoints, session::Session},
    };

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    async fn poll(State(hits): State<Arc<AtomicUsize>>, headers: axum::http::HeaderMap) -> Json<Value> {
        assert_eq!(headers[axum::http::header::COOKIE], "zpw_sek=fake-cookie");
        hits.fetch_add(1, Ordering::Relaxed);
        Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":{"lastActionId":"2"}})).unwrap()}))
    }

    #[derive(Clone, Copy)]
    enum CategoryRefreshReply {
        CategoriesWithNewEndpoints,
        ServerError,
        Unauthorized,
    }

    async fn category_refresh_fixture(
        reply: CategoryRefreshReply,
        saved_categories: Vec<Value>,
    ) -> (FakeZalo, Fixture, Session, Arc<AtomicUsize>) {
        let login_hits = Arc::new(AtomicUsize::new(0));
        let route_hits = login_hits.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/login/getLoginInfo",
                    get(move || {
                        let hits = route_hits.clone();
                        async move {
                            hits.fetch_add(1, Ordering::Relaxed);
                            match reply {
                                CategoryRefreshReply::CategoriesWithNewEndpoints => (
                                    StatusCode::OK,
                                    Json(json!({
                                        "error_code": 0,
                                        "data": {
                                            "zpw_enk": "b3RoZXItMTYtYnl0ZS1rZXk=",
                                            "zpw_chts_new": ["http://127.0.0.1:9/other-msg"],
                                            "zpw_ctrs_new": ["http://127.0.0.1:9/other-ctrl"],
                                            "zpw_ws": ["ws://127.0.0.1:9/other-ws"],
                                            "send2me_id": "other-s2m",
                                            "features": {"ba_config": {"extra": {"cate_shop": [
                                                {"id": 45, "vi": "Ngành thử"}
                                            ]}}}
                                        }
                                    })),
                                )
                                    .into_response(),
                                CategoryRefreshReply::ServerError => {
                                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                                }
                                CategoryRefreshReply::Unauthorized => {
                                    StatusCode::UNAUTHORIZED.into_response()
                                }
                            }
                        }
                    }),
                )
                .route("/msg/", get(|| async {
                    Json(json!({"error_code": 0, "data": crypto::session_encrypt(
                        KEY, &json!({"error_code": 0, "data": {"lastActionId": "m1"}})
                    ).unwrap()}))
                }))
                .route("/ctrl/", get(|| async {
                    Json(json!({"error_code": 0, "data": crypto::session_encrypt(
                        KEY, &json!({"error_code": 0, "data": {"lastActionId": "c1"}})
                    ).unwrap()}))
                })),
        )
        .await;
        let root = Fixture::new();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)],
            "poll_ctl_urls": [format!("http://{}/ctrl", fake.addr)],
            "business_categories": saved_categories,
        }))
        .unwrap();
        (fake, root, session, login_hits)
    }

    async fn category_refresh_receive(
        reply: CategoryRefreshReply,
    ) -> (Receive, FakeZalo, Fixture, Arc<AtomicUsize>) {
        let (fake, root, session, login_hits) = category_refresh_fixture(reply, vec![]).await;
        let config = root
            .config(&[
                ("ZALO_PC_WS", "0"),
                ("ZALO_PC_SYNC_RETRY_CHECK_MS", "20"),
                ("ZALO_PC_SYNC_RETRY_INTERVAL_MS", "20"),
            ])
            .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();
        (receive, fake, root, login_hits)
    }

    async fn category_refresh_app(
        saved_categories: Vec<Value>,
    ) -> (Router, FakeZalo, Fixture, Arc<AtomicUsize>) {
        let (fake, root, session, login_hits) =
            category_refresh_fixture(CategoryRefreshReply::CategoriesWithNewEndpoints, saved_categories).await;
        SessionStore::new(&root.0).save(&session).unwrap();
        let app = crate::rest::router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        (app, fake, root, login_hits)
    }

    #[tokio::test]
    async fn restored_session_backfills_missing_business_categories_once() {
        use crate::rest::tests::{login_ok, send};
        let (app, _fake, _root, login_hits) = category_refresh_app(vec![]).await;
        let cookie = login_ok(&app).await;
        assert_eq!(send(&app, "GET", "/api/status", "", "").await.0, 401);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(login_hits.load(Ordering::Relaxed), 0);

        let first = send(&app, "GET", "/api/status", &cookie, "").await;
        assert_eq!(first.0, 200);
        assert!(first.2.get("business_categories").is_none());
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let (code, _, status) = send(&app, "GET", "/api/status", &cookie, "").await;
                assert_eq!(code, 200);
                if let Some(categories) = status.get("business_categories") {
                    assert_eq!(*categories, json!([{"id": 45, "vi": "Ngành thử"}]));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(login_hits.load(Ordering::Relaxed), 1);
        send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    }

    #[tokio::test]
    async fn restored_session_with_business_categories_does_not_refresh() {
        use crate::rest::tests::{login_ok, send};
        let saved = vec![json!({"id": 46, "vi": "Đã có"})];
        let (app, _fake, _root, login_hits) = category_refresh_app(saved.clone()).await;
        let cookie = login_ok(&app).await;
        let (code, _, status) = send(&app, "GET", "/api/status", &cookie, "").await;
        assert_eq!(code, 200);
        assert_eq!(status["business_categories"], json!(saved));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(login_hits.load(Ordering::Relaxed), 0);
        send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    }

    #[tokio::test]
    async fn failed_business_category_refresh_waits_six_hours_before_retry() {
        let (receive, _fake, _root, login_hits) =
            category_refresh_receive(CategoryRefreshReply::ServerError).await;
        let task = receive.coordinator.spawn_business_categories_refresh().unwrap();
        tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(login_hits.load(Ordering::Relaxed), 1);

        *receive.coordinator.business_categories_refresh_last.lock().unwrap() =
            Some(Instant::now() - Duration::from_secs(5 * 60 * 60));
        assert!(receive.coordinator.spawn_business_categories_refresh().is_none());
        assert_eq!(login_hits.load(Ordering::Relaxed), 1);

        *receive.coordinator.business_categories_refresh_last.lock().unwrap() =
            Some(Instant::now() - BUSINESS_CATEGORIES_REFRESH_INTERVAL - Duration::from_secs(1));
        receive.coordinator.spawn_business_categories_refresh().unwrap().await.unwrap();
        assert_eq!(login_hits.load(Ordering::Relaxed), 2);
        receive.stop();
    }

    #[tokio::test]
    async fn business_category_refresh_auth_error_does_not_revoke_session() {
        let (receive, _fake, _root, login_hits) =
            category_refresh_receive(CategoryRefreshReply::Unauthorized).await;
        let task = receive.coordinator.spawn_business_categories_refresh().unwrap();
        tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap();

        *receive.coordinator.refresh_auth_fails.lock().unwrap() = 1;
        *receive.coordinator.business_categories_refresh_last.lock().unwrap() =
            Some(Instant::now() - BUSINESS_CATEGORIES_REFRESH_INTERVAL - Duration::from_secs(1));
        receive.coordinator.spawn_business_categories_refresh().unwrap().await.unwrap();

        assert_eq!(login_hits.load(Ordering::Relaxed), 2);
        assert!(receive.valid.load(Ordering::Acquire));
        assert_eq!(receive.end_reason(), None);
        assert_eq!(*receive.coordinator.refresh_auth_fails.lock().unwrap(), 1);
        assert!(receive.business_categories().is_empty());
        receive.stop();
    }

    #[tokio::test]
    async fn business_category_refresh_keeps_existing_poll_urls_and_keys() {
        let (receive, fake, root, login_hits) =
            category_refresh_receive(CategoryRefreshReply::CategoriesWithNewEndpoints).await;
        let task = receive.coordinator.spawn_business_categories_refresh().unwrap();
        tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap();

        let expected_msg_url = format!("http://{}/msg", fake.addr);
        let expected_ctrl_url = format!("http://{}/ctrl", fake.addr);
        assert_eq!(login_hits.load(Ordering::Relaxed), 1);
        assert_eq!(receive.business_categories(), vec![json!({"id": 45, "vi": "Ngành thử"})]);
        assert_eq!(receive.coordinator.login_refreshes.load(Ordering::Acquire), 0);
        assert_eq!(receive.coordinator.msg_config.lock().unwrap().urls, vec![expected_msg_url.clone()]);
        assert_eq!(receive.coordinator.msg_config.lock().unwrap().key, KEY);
        assert_eq!(receive.coordinator.ctrl_config.lock().unwrap().urls, vec![expected_ctrl_url.clone()]);
        assert_eq!(receive.coordinator.ctrl_config.lock().unwrap().key, KEY);
        assert!(receive.coordinator.ws_urls.lock().unwrap().is_empty());
        {
            let sess = receive.coordinator.session.lock().unwrap();
            assert_eq!(sess.poll(Channel::Msg).0, &[expected_msg_url.clone()]);
            assert_eq!(sess.poll(Channel::Ctrl).0, &[expected_ctrl_url.clone()]);
            assert_eq!(sess.encryption_key(), KEY);
            assert!(sess.ws_urls().is_empty());
            assert!(sess.send2me_id().is_empty());
        }
        let persisted = SessionStore::new(&root.0).load().unwrap();
        assert_eq!(persisted.business_categories(), &[json!({"id": 45, "vi": "Ngành thử"})]);
        assert_eq!(persisted.poll(Channel::Msg).0, &[expected_msg_url]);
        assert_eq!(persisted.poll(Channel::Ctrl).0, &[expected_ctrl_url]);
        assert_eq!(persisted.encryption_key(), KEY);
        receive.stop();
    }

    #[tokio::test]
    async fn sync_retry_restarts_stopped_message_poller_without_replacing_call_state() {
        let hits = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(Router::new().route("/msg/", get(poll)).with_state(hits.clone())).await;
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own", "zpw_sek": "fake-cookie", "zpw_enk": KEY,
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)]
        })).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        ).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while hits.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        let calls = receive.calls.clone();
        let before = hits.load(Ordering::Relaxed);
        receive.msg_worker.lock().unwrap().as_ref().unwrap().abort();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !receive.msg_worker.lock().unwrap().as_ref().unwrap().is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        receive.msg.lock().unwrap().state = "persistent_errors";
        assert_eq!(receive.retry_sync(), json!({"ok": true, "sync": "running", "sync_error": ""}));
        tokio::time::timeout(Duration::from_secs(2), async {
            while hits.load(Ordering::Relaxed) <= before {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
        assert!(Arc::ptr_eq(&calls, &receive.calls));
        receive.stop();
    }

    /// Tạo/huỷ phiên nhiều lần: mọi task theo phiên bị huỷ và các Arc lớn (coordinator, phone_sync, ingress) được giải phóng
    /// (trước đây hook phone_sync giữ Arc mạnh ⇒ vòng ingress↔phone_sync, mỗi phiên rò một Ingress + kho tin).
    #[tokio::test]
    async fn start_drop_cycles_release_session_tasks_and_arcs() {
        let hits = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(Router::new().route("/msg/", get(poll)).with_state(hits.clone())).await;
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own", "zpw_sek": "fake-cookie", "zpw_enk": KEY,
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)]
        })).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let events = Arc::new(EventHub::default());
        let mut coordinators = Vec::new();
        let mut phone_syncs = Vec::new();
        let mut ingresses = Vec::new();
        for _ in 0..4 {
            let receive = Receive::start(
                &Settings::from_config(&config),
                &session,
                ZaloEndpoints::loopback(fake.addr),
                (24, 697),
                hooks.clone(),
                events.clone(),
                None,
            ).unwrap();
            coordinators.push(Arc::downgrade(&receive.coordinator));
            phone_syncs.push(Arc::downgrade(&receive.phone_sync));
            ingresses.push(Arc::downgrade(&receive.ingress));
            tokio::time::sleep(Duration::from_millis(30)).await;
            drop(receive);
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while coordinators.iter().any(|w| w.strong_count() > 0)
                || phone_syncs.iter().any(|w| w.strong_count() > 0)
                || ingresses.iter().any(|w| w.strong_count() > 0)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("sau khi huỷ phiên không còn Arc coordinator/phone_sync/ingress nào sống");
    }

    #[tokio::test]
    async fn warm_contacts_loop_populates_book_and_contact_status_without_manual_api_call() {
        let fake = FakeZalo::spawn(Router::new()
            .route("/api/social/friend/getfriends", get(|| async {
                Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":[{"userId":"friend-1","displayName":"Ban Warm A"}]})).unwrap()}))
            }))
            .route("/api/group/getlg/v4", get(|| async {
                Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":{"gridVerMap":{}}})).unwrap()}))
            }))
        ).await;
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "20")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own", "zpw_sek": "fake-cookie", "zpw_enk": KEY, "device_id": "fake-dev", "client": "pc"
        })).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        ).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !receive.ingress.contacts_ready() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(receive.ingress.contact_status("user", "friend-1"), "friend");
        assert_eq!(receive.ingress.contact_status("user", "stranger-1"), "stranger");
        assert_eq!(receive.contacts.book().name("user", "friend-1").as_deref(), Some("Ban Warm A"));
        receive.stop();
    }

    #[tokio::test]
    async fn sync_retry_loop_refreshes_empty_and_stale_poll_urls_via_get_login_info() {
        let login_hits = Arc::new(AtomicUsize::new(0));
        let lh = login_hits.clone();
        let msg_v1_hits = Arc::new(AtomicUsize::new(0));
        let m1 = msg_v1_hits.clone();
        let msg_v2_hits = Arc::new(AtomicUsize::new(0));
        let m2 = msg_v2_hits.clone();
        let stage = Arc::new(AtomicUsize::new(0));
        let st = stage.clone();

        let fake = FakeZalo::spawn(Router::new()
            .route("/api/login/getLoginInfo", get(move |headers: axum::http::HeaderMap| {
                let lh = lh.clone();
                let st = st.clone();
                async move {
                    let host = headers[axum::http::header::HOST].to_str().unwrap();
                    let n = lh.fetch_add(1, Ordering::Relaxed);
                    let cur_stage = st.load(Ordering::Acquire);
                    let msg_url = if cur_stage == 0 && n == 0 {
                        format!("http://{host}/msg-v1")
                    } else {
                        format!("http://{host}/msg-v2")
                    };
                    Json(json!({"error_code": 0, "data": {
                        "zpw_enk": KEY,
                        "zpw_chts_new": [msg_url],
                        "zpw_ctrs_new": [format!("http://{host}/ctrl")]
                    }}))
                }
            }))
            .route("/msg-v1/", get(move || {
                let m1 = m1.clone();
                async move {
                    m1.fetch_add(1, Ordering::Relaxed);
                    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code": 500})))
                }
            }))
            .route("/msg-v2/", get(move || {
                let m2 = m2.clone();
                async move {
                    m2.fetch_add(1, Ordering::Relaxed);
                    Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({
                        "error_code": 0,
                        "data": {"lastActionId": "v2-ok", "msgs": [{"msgId": "m-refreshed", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-phuc-hoi", "ts": 1700000000}]}
                    })).unwrap()}))
                }
            }))
            .route("/ctrl/", get(|| async {
                Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {"lastActionId": "c1"}})).unwrap()}))
            }))
        ).await;

        let root = Fixture::new();
        let config = root.config(&[
            ("ZALO_PC_WS", "0"),
            ("ZALO_PC_SYNC_RETRY_CHECK_MS", "20"),
            ("ZALO_PC_SYNC_RETRY_INTERVAL_MS", "20"),
            ("ZALO_PC_POLL_BACKOFF_MS", "5"),
            ("ZALO_PC_POLL_MAX_BACKOFF_MS", "15"),
        ]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own", "zpw_sek": "fake-cookie", "zpw_enk": KEY, "device_id": "fake-dev", "client": "pc"
        })).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        ).unwrap();

        // Chờ vòng _sync_retry_loop gọi getLoginInfo nạp /msg-v1 rồi lỗi liên tiếp -> đổi sang /msg-v2.
        tokio::time::timeout(Duration::from_secs(5), async {
            while msg_v1_hits.load(Ordering::Relaxed) < 5 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        stage.store(1, Ordering::Release);
        tokio::time::timeout(Duration::from_secs(5), async {
            while msg_v2_hits.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        // Máy giả nhận /msg-v2 chưa có nghĩa tin đã được giải mã + lưu: chờ đúng kết quả cần kiểm
        // (chập chờn 1/10 trên ha200 05/12 khi đọc kho ngay sau msg_v2_hits > 0).
        let msgs = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (msgs, _) = receive.ingress.store.history("user", "peer-1", 10, 0, None).unwrap();
                if !msgs.is_empty() { break msgs; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert!(!msgs.is_empty());
        assert_eq!(msgs[0]["text"], "tin-phuc-hoi");
        assert!(login_hits.load(Ordering::Relaxed) >= 2);
        let restored = SessionStore::new(&root.0).load().unwrap();
        assert!(restored.poll(Channel::Msg).0[0].ends_with("/msg-v2"));
        receive.stop();
    }

    #[tokio::test]
    async fn ws_close_3003_revokes_receive_and_stops_all_channels_immediately() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::{accept_async, tungstenite::protocol::{CloseFrame, frame::coding::CloseCode}};
        use futures_util::SinkExt;

        let keepalive_hits = Arc::new(AtomicUsize::new(0));
        let kh = keepalive_hits.clone();
        let fake_http = FakeZalo::spawn(Router::new().route(
            "/keepalive",
            get(move || {
                let kh = kh.clone();
                async move {
                    kh.fetch_add(1, Ordering::Relaxed);
                    Json(json!({"error_code": 600, "data": {}}))
                }
            }),
        ))
        .await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let acc = accepts.clone();
        let fake_ws = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            acc.fetch_add(1, Ordering::Relaxed);
            let mut socket = accept_async(stream).await.unwrap();
            let _ = socket
                .close(Some(CloseFrame {
                    code: CloseCode::Library(3003),
                    reason: "kicked".into(),
                }))
                .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "1")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{ws_addr}/ws")]
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback_multi(fake_http.addr, &[ws_addr]),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            let revoked = receive.revoked_notifier();
            while receive.valid.load(Ordering::Acquire) {
                tokio::select! {
                    _ = revoked.notified() => (),
                    _ = tokio::time::sleep(Duration::from_millis(10)) => (),
                }
            }
        })
        .await
        .unwrap();
        fake_ws.await.unwrap();

        assert_eq!(accepts.load(Ordering::Relaxed), 1);
        assert_eq!(keepalive_hits.load(Ordering::Relaxed), 1);
        assert_eq!(receive.end_reason(), Some(health::REASON_REMOTE_REVOKED));
        let st = receive.status();
        assert_eq!(st["sync"], "kicked_out");
        assert_eq!(st["ws"]["kicked"], true);
        assert_eq!(st["ws"]["active"], false);
        assert_eq!(st["ws"]["last_close"]["code"], 3003);
        assert_eq!(st["ws"]["last_error"], "ws_bi_da");
        receive.stop();
    }

    #[tokio::test]
    async fn poll_revoke_during_ws_3003_probe_preserves_kickout_reason() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::{accept_async, tungstenite::protocol::{CloseFrame, frame::coding::CloseCode}};

        let probe_started = Arc::new(Notify::new());
        let probe_release = Arc::new(Notify::new());
        let started = probe_started.clone();
        let release = probe_release.clone();
        let fake_http = FakeZalo::spawn(Router::new().route(
            "/keepalive",
            get(move || {
                let started = started.clone();
                let release = release.clone();
                async move {
                    started.notify_one();
                    release.notified().await;
                    Json(json!({"error_code": 600, "data": {}}))
                }
            }),
        )).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        let fake_ws = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            let _ = socket.close(Some(CloseFrame {
                code: CloseCode::Library(3003),
                reason: "KICKOUT_BY_WORKER".into(),
            })).await;
        });
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "1")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own", "zpw_sek": "fake-cookie", "zpw_enk": KEY,
            "device_id": "fake-dev", "client": "pc",
            "ws_endpoint": [format!("ws://{ws_addr}/ws")]
        })).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings, &session,
            ZaloEndpoints::loopback_multi(fake_http.addr, &[ws_addr]), (24, 697),
            Webhooks::open(&root.0, &json!({})), Arc::new(EventHub::default()), None,
        ).unwrap();
        // Hold the actual WS auth probe open, then deliver the poll callback.
        tokio::time::timeout(Duration::from_secs(3), probe_started.notified()).await.unwrap();
        assert!(receive.valid.load(Ordering::Acquire));
        assert!(receive.coordinator.ws_3003_checking.load(Ordering::Acquire));
        receive.coordinator.revoke(
            "auth_failed", health::REASON_SESSION_REJECTED, "",
            Some("PC: session_rejected (poll)"),
        );
        assert_eq!(receive.end_reason(), Some(health::REASON_REMOTE_REVOKED));
        assert_eq!(receive.status()["sync"], "kicked_out");
        let transport = receive.coordinator.health.last("session_transport").unwrap();
        assert_eq!(transport.detail, "PC: 3003 KICKOUT_BY_WORKER");
        tokio::time::timeout(Duration::from_secs(3), async {
            while receive.coordinator.ws_3003_checking.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        // A later poll failure must not overwrite the recorded WS cause.
        receive.coordinator.revoke(
            "auth_failed", health::REASON_SESSION_REJECTED, "", Some("PC: poll"),
        );
        assert_eq!(receive.coordinator.health.last("session_transport").unwrap().detail, transport.detail);
        probe_release.notify_one();
        fake_ws.await.unwrap();
        receive.stop();
    }

    #[tokio::test]
    async fn ws_close_3003_with_alive_session_reconnects_once_without_revoking() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::{
            accept_async,
            tungstenite::{
                Message,
                protocol::{CloseFrame, frame::coding::CloseCode},
            },
        };
        use futures_util::{SinkExt, StreamExt};

        let keepalive_hits = Arc::new(AtomicUsize::new(0));
        let kh = keepalive_hits.clone();
        let fake_http = FakeZalo::spawn(Router::new().route(
            "/keepalive",
            get(move || {
                let kh = kh.clone();
                async move {
                    kh.fetch_add(1, Ordering::Relaxed);
                    Json(json!({
                        "error_code": 0,
                        "data": crypto::session_encrypt(
                            KEY,
                            &json!({"error_code": 0, "data": {"ok": true}})
                        ).unwrap()
                    }))
                }
            }),
        ))
        .await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let acc = accepts.clone();
        let fake_ws = tokio::spawn(async move {
            for idx in 0..2 {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                acc.fetch_add(1, Ordering::Relaxed);
                let mut socket = accept_async(stream).await.unwrap();
                let _ = socket
                    .send(Message::Binary(ws::encode(1, 1, &json!({"key": KEY}))))
                    .await;
                if idx == 0 {
                    let _ = socket
                        .close(Some(CloseFrame {
                            code: CloseCode::Library(3003),
                            reason: "other-client".into(),
                        }))
                        .await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                } else {
                    while let Some(Ok(frame)) = socket.next().await {
                        if let Message::Ping(p) = frame {
                            let _ = socket.send(Message::Pong(p)).await;
                        }
                    }
                }
            }
        });

        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "1")]).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_3003_reconnect_delay = Duration::from_millis(40);
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{ws_addr}/ws")]
        }))
        .unwrap();
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback_multi(fake_http.addr, &[ws_addr]),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(accepts.load(Ordering::Relaxed) == 2
                && receive.status()["ws"]["state"] == "connected")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(receive.valid.load(Ordering::Acquire));
        assert!(receive.end_reason().is_none());
        assert_eq!(accepts.load(Ordering::Relaxed), 2);
        assert_eq!(keepalive_hits.load(Ordering::Relaxed), 1);
        let st = receive.status();
        assert_eq!(st["ws"]["state"], "connected");
        assert_eq!(st["ws"]["active"], true);
        assert_eq!(st["ws"]["kicked"], false);
        assert!(
            receive
                .coordinator
                .health
                .summary(20)["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|ev| ev["kind"] == "ws" && ev["detail"] == "3003_phien_con_song")
        );

        receive.stop();
        fake_ws.abort();
    }

    #[tokio::test]
    async fn ws_repeated_3003_within_60s_pauses_ws_keeps_http_poll_and_does_not_revoke() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::{
            accept_async,
            tungstenite::{
                Message,
                protocol::{CloseFrame, frame::coding::CloseCode},
            },
        };
        use futures_util::SinkExt;

        let keepalive_hits = Arc::new(AtomicUsize::new(0));
        let kh = keepalive_hits.clone();
        let poll_hits = Arc::new(AtomicUsize::new(0));
        let fake_http = FakeZalo::spawn(
            Router::new()
                .route(
                    "/keepalive",
                    get(move || {
                        let kh = kh.clone();
                        async move {
                            kh.fetch_add(1, Ordering::Relaxed);
                            Json(json!({
                                "error_code": 0,
                                "data": crypto::session_encrypt(
                                    KEY,
                                    &json!({"error_code": 0, "data": {"ok": true}})
                                ).unwrap()
                            }))
                        }
                    }),
                )
                .route("/msg/", get(poll))
                .with_state(poll_hits.clone()),
        )
        .await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let acc = accepts.clone();
        let fake_ws = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let idx = acc.fetch_add(1, Ordering::Relaxed);
                let mut socket = accept_async(stream).await.unwrap();
                let _ = socket
                    .send(Message::Binary(ws::encode(1, 1, &json!({"key": KEY}))))
                    .await;
                if idx == 0 {
                    let _ = socket
                        .close(Some(CloseFrame {
                            code: CloseCode::Library(3003),
                            reason: "kick-1".into(),
                        }))
                        .await;
                } else {
                    let _ = socket
                        .send(Message::Binary(ws::encode(3003, 1, &json!({}))))
                        .await;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });

        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "1")]).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_3003_reconnect_delay = Duration::from_millis(30);
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{ws_addr}/ws")],
            "poll_msg_urls": [format!("http://{}/msg", fake_http.addr)]
        }))
        .unwrap();
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback_multi(fake_http.addr, &[ws_addr]),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(accepts.load(Ordering::Relaxed) == 2
                && receive.status()["ws"]["last_error"] == "ws_tam_dung_3003"
                && receive.status()["ws"]["state"] == "disabled")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert!(
            receive
                .coordinator
                .health
                .summary(20)["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|ev| ev["kind"] == "ws" && ev["detail"] == "3003_phien_con_song")
        );

        let polls_at_pause = poll_hits.load(Ordering::Relaxed);
        tokio::time::timeout(Duration::from_secs(4), async {
            while poll_hits.load(Ordering::Relaxed) <= polls_at_pause {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();

        receive.coordinator.spawn_ws();
        tokio::time::sleep(Duration::from_millis(80)).await;

        assert!(receive.valid.load(Ordering::Acquire));
        assert!(receive.end_reason().is_none());
        assert_eq!(accepts.load(Ordering::Relaxed), 2);
        assert_eq!(keepalive_hits.load(Ordering::Relaxed), 2);
        let st = receive.status();
        assert_eq!(st["sync"], "running");
        assert_eq!(st["ws"]["state"], "disabled");
        assert_eq!(st["ws"]["active"], false);
        assert_eq!(st["ws"]["kicked"], false);
        assert_eq!(st["ws"]["last_error"], "ws_tam_dung_3003");
        assert_eq!(
            receive
                .coordinator
                .health
                .last("ws")
                .map(|ev| ev.detail)
                .as_deref(),
            Some("ws_tam_dung_3003")
        );

        receive.stop();
        fake_ws.abort();
    }

    #[tokio::test]
    async fn ws_close_3003_probe_network_error_retries_twice_then_revokes() {
        use tokio::net::TcpListener;
        use tokio_tungstenite::{
            accept_async,
            tungstenite::protocol::{CloseFrame, frame::coding::CloseCode},
        };
        use futures_util::SinkExt;

        let keepalive_hits = Arc::new(AtomicUsize::new(0));
        let kh = keepalive_hits.clone();
        let fake_http = FakeZalo::spawn(Router::new().route(
            "/keepalive",
            get(move || {
                let kh = kh.clone();
                async move {
                    kh.fetch_add(1, Ordering::Relaxed);
                    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code": 500})))
                }
            }),
        ))
        .await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let acc = accepts.clone();
        let fake_ws = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            acc.fetch_add(1, Ordering::Relaxed);
            let mut socket = accept_async(stream).await.unwrap();
            let _ = socket
                .close(Some(CloseFrame {
                    code: CloseCode::Library(3003),
                    reason: "kicked-net".into(),
                }))
                .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "1")]).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_3003_probe_retry_delay = Duration::from_millis(10);
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{ws_addr}/ws")]
        }))
        .unwrap();
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback_multi(fake_http.addr, &[ws_addr]),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            let revoked = receive.revoked_notifier();
            while receive.valid.load(Ordering::Acquire) {
                tokio::select! {
                    _ = revoked.notified() => (),
                    _ = tokio::time::sleep(Duration::from_millis(10)) => (),
                }
            }
        })
        .await
        .unwrap();
        fake_ws.await.unwrap();

        assert_eq!(accepts.load(Ordering::Relaxed), 1);
        assert_eq!(keepalive_hits.load(Ordering::Relaxed), 3);
        assert_eq!(receive.end_reason(), Some(health::REASON_REMOTE_REVOKED));
        let st = receive.status();
        assert_eq!(st["sync"], "kicked_out");
        assert_eq!(st["ws"]["kicked"], true);
        assert_eq!(st["ws"]["active"], false);
        assert_eq!(st["ws"]["last_close"]["code"], 3003);
        assert_eq!(st["ws"]["last_error"], "ws_bi_da");
        receive.stop();
    }

    #[tokio::test]
    async fn poll_two_auth_errors_with_alive_keepalive_probe_does_not_revoke() {
        let keepalive_hits = Arc::new(AtomicUsize::new(0));
        let kh_msg = keepalive_hits.clone();
        let kh_ka = keepalive_hits.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/msg/",
                    get(move || {
                        let kh = kh_msg.clone();
                        async move {
                            if kh.load(Ordering::Relaxed) == 0 {
                                StatusCode::UNAUTHORIZED.into_response()
                            } else {
                                Json(json!({"error_code": 0, "data": null})).into_response()
                            }
                        }
                    }),
                )
                .route(
                    "/keepalive",
                    get(move || {
                        let kh = kh_ka.clone();
                        async move {
                            kh.fetch_add(1, Ordering::Relaxed);
                            Json(json!({
                                "error_code": 0,
                                "data": crypto::session_encrypt(
                                    KEY,
                                    &json!({"error_code": 0, "data": {"ok": true}})
                                ).unwrap()
                            }))
                        }
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.poll_backoff = Duration::from_millis(5);
        settings.poll_max_backoff = Duration::from_millis(20);
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)]
        }))
        .unwrap();
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(keepalive_hits.load(Ordering::Relaxed) >= 1
                && receive.msg.lock().unwrap().state == "running")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert!(receive.valid.load(Ordering::Acquire));
        assert!(receive.end_reason().is_none());
        assert!(!receive.msg.lock().unwrap().auth_failed);
        assert!(
            receive
                .coordinator
                .health
                .summary(20)["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|ev| ev["kind"] == "poll" && ev["detail"] == "auth_kiem_phien_song")
        );
        receive.stop();
    }

    #[tokio::test]
    async fn poll_two_auth_errors_with_dead_keepalive_probe_revokes_session() {
        let keepalive_hits = Arc::new(AtomicUsize::new(0));
        let kh = keepalive_hits.clone();
        let fake = FakeZalo::spawn(
            Router::new()
                .route("/msg/", get(|| async { StatusCode::UNAUTHORIZED }))
                .route(
                    "/keepalive",
                    get(move || {
                        let kh = kh.clone();
                        async move {
                            kh.fetch_add(1, Ordering::Relaxed);
                            StatusCode::UNAUTHORIZED
                        }
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.poll_backoff = Duration::from_millis(5);
        settings.poll_max_backoff = Duration::from_millis(20);
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)]
        }))
        .unwrap();
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            let revoked = receive.revoked_notifier();
            while receive.valid.load(Ordering::Acquire) {
                tokio::select! {
                    _ = revoked.notified() => (),
                    _ = tokio::time::sleep(Duration::from_millis(10)) => (),
                }
            }
        })
        .await
        .unwrap();

        assert!(keepalive_hits.load(Ordering::Relaxed) >= 1);
        assert_eq!(receive.end_reason(), Some(health::REASON_SESSION_REJECTED));
        assert_eq!(receive.status()["sync"], "auth_failed");
        receive.stop();
    }

    #[tokio::test]
    async fn read_backfill_runs_once_on_startup_and_again_after_ws_reconnect() {
        use axum::{
            extract::ws::{Message as AxumWsMessage, WebSocketUpgrade},
            http::Uri,
        };

        let root = Fixture::new();
        CursorStore::open(&root.0)
            .save(
                Channel::Msg,
                "fake-own",
                &Cursor::from_value(&json!({"lastActionId": "500000"})),
            )
            .unwrap();
        Store::open(&root.0, "fake-own")
            .unwrap()
            .record(
                "user",
                "peer-1",
                &json!({
                    "id": "m1",
                    "sender_id": "peer-1",
                    "sender_name": "Peer 1",
                    "text": "hi1",
                    "time": 1700000010.0,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "m1", "uidFrom": "peer-1", "ts": 1700000010000i64}
                }),
            )
            .unwrap();

        let ws_accepts = Arc::new(AtomicUsize::new(0));
        let backfill_hits = Arc::new(AtomicUsize::new(0));
        let (drop_first_ws_tx, drop_first_ws_rx) = tokio::sync::watch::channel(false);
        let wa = ws_accepts.clone();
        let bh = backfill_hits.clone();

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/ws",
                    get(move |upgrade: WebSocketUpgrade| {
                        let wa = wa.clone();
                        let mut drop_rx = drop_first_ws_rx.clone();
                        async move {
                            let idx = wa.fetch_add(1, Ordering::AcqRel);
                            upgrade.on_upgrade(move |mut socket| async move {
                                let _ = socket
                                    .send(AxumWsMessage::Binary(
                                        ws::encode(1, 1, &json!({"key": KEY})).into(),
                                    ))
                                    .await;
                                if idx == 0 {
                                    let _ = drop_rx.wait_for(|should_drop| *should_drop).await;
                                    return;
                                }
                                while let Some(Ok(frame)) = socket.recv().await {
                                    if let AxumWsMessage::Ping(p) = frame {
                                        let _ = socket.send(AxumWsMessage::Pong(p)).await;
                                    }
                                }
                            })
                        }
                    }),
                )
                .route(
                    "/lp/",
                    get(move |uri: Uri| {
                        let bh = bh.clone();
                        async move {
                            let params = uri
                                .query()
                                .unwrap_or("")
                                .split('&')
                                .find_map(|kv| kv.strip_prefix("params="))
                                .unwrap_or("");
                            if params.starts_with("1,1,") {
                                let n = bh.fetch_add(1, Ordering::AcqRel) + 1;
                                let data = if n == 1 {
                                    json!({
                                        "clearUnreads": [{
                                            "idTo": "peer-1",
                                            "ts": 1700000010000i64,
                                            "lastMsgId": "m1"
                                        }],
                                        "more": 0,
                                        "lastActionId": "100"
                                    })
                                } else {
                                    json!({
                                        "clearUnreads": [{
                                            "idTo": "peer-2",
                                            "ts": 1700000020000i64,
                                            "lastMsgId": "m2"
                                        }],
                                        "more": 0,
                                        "lastActionId": "200"
                                    })
                                };
                                Json(json!({
                                    "error_code": 0,
                                    "data": crypto::session_encrypt(
                                        KEY,
                                        &json!({"error_code": 0, "data": data}),
                                    ).unwrap()
                                }))
                            } else {
                                tokio::time::sleep(Duration::from_millis(25)).await;
                                Json(json!({
                                    "error_code": 0,
                                    "data": crypto::session_encrypt(
                                        KEY,
                                        &json!({"error_code": 0, "data": {"lastActionId": "500000", "more": 0}}),
                                    ).unwrap()
                                }))
                            }
                        }
                    }),
                ),
        )
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_WS_BACKOFF_MS", "20"),
                ("ZALO_PC_WS_MAX_BACKOFF_MS", "40"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "poll_msg_urls": [format!("http://{}/lp", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        let unread_for = |peer: &str| -> Option<u64> {
            receive
                .ingress
                .store
                .threads()
                .unwrap()
                .into_iter()
                .find(|t| t["thread_type"] == "user" && t["thread_id"] == peer)
                .and_then(|t| t["unread"].as_u64())
        };
        let backfill_worker_finished = || {
            receive.coordinator.backfill_done.load(Ordering::Acquire)
                && receive
                    .coordinator
                    .read_backfill_worker
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(JoinHandle::is_finished)
        };

        tokio::time::timeout(Duration::from_secs(5), async {
            while !(ws_accepts.load(Ordering::Acquire) == 1
                && receive.status()["ws"]["state"] == "connected"
                && backfill_hits.load(Ordering::Acquire) == 1
                && unread_for("peer-1") == Some(0)
                && backfill_worker_finished()
                && receive.msg.lock().unwrap().polls >= 1)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert_eq!(backfill_hits.load(Ordering::Acquire), 1);
        assert_eq!(ws_accepts.load(Ordering::Acquire), 1);
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);

        receive
            .ingress
            .handle(json!({
                "msgs": [{
                    "msgId": "m2",
                    "uidFrom": "peer-2",
                    "idTo": "fake-own",
                    "content": "hi2",
                    "ts": 1700000020000i64
                }]
            }))
            .await
            .unwrap();
        assert_eq!(unread_for("peer-2"), Some(1));

        drop_first_ws_tx.send(true).unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while !(ws_accepts.load(Ordering::Acquire) == 2
                && receive.status()["ws"]["state"] == "connected"
                && backfill_hits.load(Ordering::Acquire) == 2
                && unread_for("peer-2") == Some(0)
                && backfill_worker_finished())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert_eq!(ws_accepts.load(Ordering::Acquire), 2);
        assert_eq!(backfill_hits.load(Ordering::Acquire), 2);
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);
        assert!(
            CursorStore::open(&root.0)
                .load(Channel::Msg, "fake-own")
                .param()
                .starts_with("500000,")
        );
        receive.stop();
    }

    #[tokio::test]
    async fn read_backfill_clear_unreads_after_ws_connected_does_not_trigger_ws_deaf_reconnect() {
        use axum::{
            extract::ws::{Message as AxumWsMessage, WebSocketUpgrade},
            http::Uri,
        };

        let root = Fixture::new();
        CursorStore::open(&root.0)
            .save(
                Channel::Msg,
                "fake-own",
                &Cursor::from_value(&json!({"lastActionId": "500000"})),
            )
            .unwrap();
        Store::open(&root.0, "fake-own")
            .unwrap()
            .record(
                "user",
                "peer-1",
                &json!({
                    "id": "m1",
                    "sender_id": "peer-1",
                    "sender_name": "Peer 1",
                    "text": "hi1",
                    "time": 1700000010.0,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "m1", "uidFrom": "peer-1", "ts": 1700000010000_i64}
                }),
            )
            .unwrap();

        let ws_accepts = Arc::new(AtomicUsize::new(0));
        let backfill_hits = Arc::new(AtomicUsize::new(0));
        let (allow_backfill_tx, allow_backfill_rx) = tokio::sync::watch::channel(false);
        let wa = ws_accepts.clone();
        let bh = backfill_hits.clone();

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/ws",
                    get(move |upgrade: WebSocketUpgrade| {
                        let wa = wa.clone();
                        async move {
                            wa.fetch_add(1, Ordering::AcqRel);
                            upgrade.on_upgrade(move |mut socket| async move {
                                let _ = socket
                                    .send(AxumWsMessage::Binary(
                                        ws::encode(1, 1, &json!({"key": KEY})).into(),
                                    ))
                                    .await;
                                while let Some(Ok(frame)) = socket.recv().await {
                                    if let AxumWsMessage::Ping(p) = frame {
                                        let _ = socket.send(AxumWsMessage::Pong(p)).await;
                                    }
                                }
                            })
                        }
                    }),
                )
                .route(
                    "/lp/",
                    get(move |uri: Uri| {
                        let bh = bh.clone();
                        let mut allow_rx = allow_backfill_rx.clone();
                        async move {
                            let params = uri
                                .query()
                                .unwrap_or("")
                                .split('&')
                                .find_map(|kv| kv.strip_prefix("params="))
                                .unwrap_or("");
                            if params.starts_with("1,1,") {
                                let _ = allow_rx.wait_for(|ready| *ready).await;
                                bh.fetch_add(1, Ordering::AcqRel);
                                Json(json!({
                                    "error_code": 0,
                                    "data": crypto::session_encrypt(
                                        KEY,
                                        &json!({
                                            "error_code": 0,
                                            "data": {
                                                "clearUnreads": [{
                                                    "idTo": "peer-1",
                                                    "ts": 1700000010000_i64,
                                                    "lastMsgId": "m1"
                                                }],
                                                "more": 0,
                                                "lastActionId": "100"
                                            }
                                        }),
                                    ).unwrap()
                                }))
                            } else {
                                tokio::time::sleep(Duration::from_millis(25)).await;
                                Json(json!({
                                    "error_code": 0,
                                    "data": crypto::session_encrypt(
                                        KEY,
                                        &json!({"error_code": 0, "data": {"lastActionId": "500000", "more": 0}}),
                                    ).unwrap()
                                }))
                            }
                        }
                    }),
                ),
        )
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_WS_BACKOFF_MS", "20"),
                ("ZALO_PC_WS_MAX_BACKOFF_MS", "40"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "poll_msg_urls": [format!("http://{}/lp", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        let unread_for = |peer: &str| -> Option<u64> {
            receive
                .ingress
                .store
                .threads()
                .unwrap()
                .into_iter()
                .find(|t| t["thread_type"] == "user" && t["thread_id"] == peer)
                .and_then(|t| t["unread"].as_u64())
        };
        let backfill_worker_finished = || {
            receive.coordinator.backfill_done.load(Ordering::Acquire)
                && receive
                    .coordinator
                    .read_backfill_worker
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(JoinHandle::is_finished)
        };

        tokio::time::timeout(Duration::from_secs(5), async {
            while !(ws_accepts.load(Ordering::Acquire) == 1
                && receive.status()["ws"]["state"] == "connected")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        allow_backfill_tx.send(true).unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while !(backfill_hits.load(Ordering::Acquire) == 1
                && unread_for("peer-1") == Some(0)
                && backfill_worker_finished()
                && receive.msg.lock().unwrap().polls >= 1)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert_eq!(ws_accepts.load(Ordering::Acquire), 1);
        assert_eq!(receive.status()["ws"]["state"], "connected");
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);
        assert_eq!(receive.status()["ws"]["reconnects"], 0);
        assert_eq!(backfill_hits.load(Ordering::Acquire), 1);
        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn needs_sync_recovery_and_retry_sync_have_no_mutex_lock_order_deadlock() {
        let fake = FakeZalo::spawn(
            Router::new()
                .route("/msg/", get(poll))
                .route("/ctrl/", get(poll))
                .with_state(Arc::new(AtomicUsize::new(0))),
        )
        .await;
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)],
            "poll_ctl_urls": [format!("http://{}/ctrl", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        let coord1 = receive.coordinator.clone();
        let coord2 = receive.coordinator.clone();
        let coord3 = receive.coordinator.clone();
        let handle = tokio::runtime::Handle::current();

        let task = tokio::task::spawn_blocking(move || {
            std::thread::scope(|s| {
                let h1 = handle.clone();
                s.spawn(move || {
                    let _enter = h1.enter();
                    for _ in 0..2000 {
                        let _ = coord1.needs_sync_recovery();
                    }
                });
                let h2 = handle.clone();
                s.spawn(move || {
                    let _enter = h2.enter();
                    for _ in 0..2000 {
                        let _ = coord2.retry_sync_local();
                        let _ = coord2.msg_config.lock().unwrap().urls.is_empty();
                        let _ = coord2.msg.lock().unwrap().errors;
                    }
                });
                let h3 = handle.clone();
                s.spawn(move || {
                    for _ in 0..200 {
                        let _ = h3.block_on(coord3.retry_sync_with_refresh());
                    }
                });
            });
        });

        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        receive.stop();
    }

    #[tokio::test]
    async fn spawn_ws_and_ensure_poll_worker_do_not_spawn_tasks_after_stop() {
        let hits = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(Router::new().route("/msg/", get(poll)).with_state(hits)).await;
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_WS", "1")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        receive.stop();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !receive
                .msg_worker
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        *receive.coordinator.ws_urls.lock().unwrap() = vec![format!("ws://{}/ws", fake.addr)];
        receive.coordinator.spawn_ws();
        assert!(!receive.coordinator.ensure_poll_worker(Channel::Msg, true));
        assert!(receive.coordinator.ws_worker.lock().unwrap().is_none());
        assert!(receive.coordinator.ws_consumer.lock().unwrap().is_none());
        assert!(
            receive
                .msg_worker
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
        );
    }

    #[tokio::test]
    async fn startup_and_periodic_read_sync_uses_get_last_msgs_when_lp_chat_has_no_markers() {
        use axum::{http::Uri, routing::any};

        let root = Fixture::new();
        CursorStore::open(&root.0)
            .save(
                Channel::Msg,
                "fake-own",
                &Cursor::from_value(&json!({"lastActionId": "500000"})),
            )
            .unwrap();
        {
            let store = Store::open(&root.0, "fake-own").unwrap();
            for (msg_id, ts_sec, ts_ms) in [
                ("m1", 1700000010.0, 1700000010000_i64),
                ("m2", 1700000020.0, 1700000020000_i64),
            ] {
                store
                    .record(
                        "user",
                        "peer-1",
                        &json!({
                            "id": msg_id,
                            "sender_id": "peer-1",
                            "sender_name": "Peer 1",
                            "text": msg_id,
                            "time": ts_sec,
                            "kind": "text",
                            "is_self": false,
                            "raw": {"msgId": msg_id, "uidFrom": "peer-1", "ts": ts_ms}
                        }),
                    )
                    .unwrap();
            }
            store
                .record(
                    "group",
                    "7953696368991176113",
                    &json!({
                        "id": "g1",
                        "sender_id": "peer-2",
                        "sender_name": "Peer 2",
                        "text": "g1",
                        "time": 1700000030.0,
                        "kind": "text",
                        "is_self": false,
                        "raw": {"msgId": "g1", "uidFrom": "peer-2", "ts": 1700000030000_i64}
                    }),
                )
                .unwrap();
        }

        let last_msgs_hits = Arc::new(AtomicUsize::new(0));
        let lmh = last_msgs_hits.clone();

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/lp/",
                    get(move |uri: Uri| async move {
                        let params = uri
                            .query()
                            .unwrap_or("")
                            .split('&')
                            .find_map(|kv| kv.strip_prefix("params="))
                            .unwrap_or("");
                        if !params.starts_with("1,1,") {
                            tokio::time::sleep(Duration::from_millis(25)).await;
                        }
                        Json(json!({
                            "error_code": 0,
                            "data": crypto::session_encrypt(
                                KEY,
                                &json!({"error_code": 0, "data": {"lastActionId": "500000", "more": 0}}),
                            ).unwrap()
                        }))
                    }),
                )
                .route(
                    "/api/preloadconvers/get-last-msgs",
                    any(move || {
                        let lmh = lmh.clone();
                        async move {
                            let hit = lmh.fetch_add(1, Ordering::Relaxed);
                            let data = if hit == 0 {
                                json!({
                                    "statusMap": {
                                        "clearUnreads": [{
                                            "idTo": "peer-1",
                                            "ts": 1700000020000_i64,
                                            "lastMsgId": "m2"
                                        }]
                                    }
                                })
                            } else if hit == 1 {
                                json!({})
                            } else {
                                json!({
                                    "statusMap": {
                                        "clearUnreads": [{
                                            "idTo": "7953696368991176113",
                                            "isGroup": 1,
                                            "ts": 1700000030000_i64,
                                            "lastMsgId": "g1"
                                        }]
                                    }
                                })
                            };
                            Json(json!({
                                "error_code": 0,
                                "data": crypto::session_encrypt(
                                    KEY,
                                    &json!({"error_code": 0, "data": data}),
                                ).unwrap()
                            }))
                        }
                    }),
                ),
        )
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "0"),
                ("ZALO_PC_READ_SYNC_INTERVAL_MS", "60"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "poll_msg_urls": [format!("http://{}/lp", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        let unread_for = |thread_type: &str, peer: &str| -> Option<u64> {
            receive
                .ingress
                .store
                .threads()
                .unwrap()
                .into_iter()
                .find(|t| t["thread_type"] == thread_type && t["thread_id"] == peer)
                .and_then(|t| t["unread"].as_u64())
        };

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(unread_for("user", "peer-1") == Some(0)
                && unread_for("group", "7953696368991176113") == Some(0))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let hits_settled = last_msgs_hits.load(Ordering::Relaxed);
        assert!(hits_settled >= 3);
        tokio::time::sleep(Duration::from_millis(180)).await;
        assert_eq!(last_msgs_hits.load(Ordering::Relaxed), hits_settled);
        receive.stop();
    }

    #[tokio::test]
    async fn web_refresh_poll_endpoints_sends_web_computer_name_and_web_user_agent() {
        use std::collections::HashMap;
        use aes::Aes256;
        use axum::http::{HeaderMap, Uri, header};
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
        use md5::{Digest, Md5};

        let captured: Arc<Mutex<Option<(String, String, String, HashMap<String, String>)>>> =
            Arc::new(Mutex::new(None));
        let fake = FakeZalo::spawn(Router::new().route(
            "/api/login/getLoginInfo",
            get({
                let captured = captured.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let captured = captured.clone();
                    async move {
                        let host = headers[header::HOST].to_str().unwrap().to_owned();
                        let ua = headers[header::USER_AGENT].to_str().unwrap().to_owned();
                        let origin = headers[header::ORIGIN].to_str().unwrap().to_owned();
                        let cookie = headers[header::COOKIE].to_str().unwrap().to_owned();
                        let url = reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
                        let query: HashMap<String, String> =
                            url.query_pairs().into_owned().collect();
                        *captured.lock().unwrap() = Some((ua, origin, cookie, query));
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "zpw_enk": KEY,
                                "zpw_chts_new": [format!("http://{host}/msg")],
                                "zpw_ctrs_new": [format!("http://{host}/ctl")],
                            }
                        }))
                    }
                }
            }),
        ))
        .await;

        let root = Fixture::new();
        let config = root
            .config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_COMPUTER_NAME", "MY-WINDOWS-PC")])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "client": "web",
            "computer": "DESKTOP-OLD",
            "device_id": "fake-web-id",
            "web_cookies": {"zpsid": "fake-zpsid"},
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (30, 695),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        let ok = receive.coordinator.refresh_poll_endpoints().await.unwrap();
        assert!(ok);

        let (ua, origin, cookie, query) = captured.lock().unwrap().take().unwrap();
        assert!(cookie.contains("zpw_sek=fake-cookie"));
        assert!(cookie.contains("zpsid=fake-zpsid"));
        assert_eq!(query.get("enc_ver").map(String::as_str), Some("v2"));
        assert_eq!(query.get("nretry").map(String::as_str), Some("0"));
        assert_eq!(query.get("type").map(String::as_str), Some("30"));
        assert_eq!(query.get("client_version").map(String::as_str), Some("695"));
        assert_eq!(query.get("zpw_type").map(String::as_str), Some("30"));
        assert_eq!(query.get("zpw_ver").map(String::as_str), Some("695"));
        let zcid = query.get("zcid").unwrap();
        let zcid_ext = query.get("zcid_ext").unwrap();
        let digest = format!("{:X}", Md5::digest(zcid_ext.as_bytes()));
        let mut key = [0u8; 32];
        for (b, d) in key.iter_mut().zip(
            digest
                .bytes()
                .step_by(2)
                .take(8)
                .chain(zcid.bytes().step_by(2).take(12))
                .chain(zcid.bytes().rev().step_by(2).take(12)),
        ) {
            *b = d;
        }
        let mut encrypted = STANDARD.decode(query.get("params").unwrap()).unwrap();
        let plain = cbc::Decryptor::<Aes256>::new((&key).into(), (&[0u8; 16]).into())
            .decrypt_padded_mut::<Pkcs7>(&mut encrypted)
            .unwrap();
        let decrypted: Value = serde_json::from_slice(plain).unwrap();
        assert_eq!(decrypted["computer_name"], "Web");
        assert_eq!(decrypted["imei"], "fake-web-id");
        assert_eq!(ua, qr_login::WEB_USER_AGENT);
        assert_eq!(origin, "https://chat.zalo.me");

        receive.stop();
    }

    #[tokio::test]
    async fn web_session_saved_user_agent_used_for_refresh_chat_poll_file_and_ws() {
        use axum::{
            extract::ws::{Message as AxumWsMessage, WebSocketUpgrade},
            http::{HeaderMap, header},
        };

        let firefox_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:136.0) Gecko/20100101 Firefox/136.0";
        let refresh_ua: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let keepalive_ua: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let poll_ua: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let ws_ua: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let file_ua: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/login/getLoginInfo",
                    get({
                        let refresh_ua = refresh_ua.clone();
                        move |headers: HeaderMap| {
                            let refresh_ua = refresh_ua.clone();
                            async move {
                                let host = headers[header::HOST].to_str().unwrap().to_owned();
                                let ua = headers
                                    .get(header::USER_AGENT)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or("")
                                    .to_owned();
                                *refresh_ua.lock().unwrap() = Some(ua);
                                Json(json!({
                                    "error_code": 0,
                                    "data": {
                                        "zpw_enk": KEY,
                                        "zpw_chts_new": [format!("http://{host}/99100")],
                                        "zpw_ctrs_new": [format!("http://{host}/99101")],
                                    }
                                }))
                            }
                        }
                    }),
                )
                .route(
                    "/keepalive",
                    get({
                        let keepalive_ua = keepalive_ua.clone();
                        move |headers: HeaderMap| {
                            let keepalive_ua = keepalive_ua.clone();
                            async move {
                                let ua = headers
                                    .get(header::USER_AGENT)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or("")
                                    .to_owned();
                                *keepalive_ua.lock().unwrap() = Some(ua);
                                Json(json!({
                                    "error_code": 0,
                                    "data": crypto::session_encrypt(
                                        KEY,
                                        &json!({"error_code": 0, "data": {"ok": true}}),
                                    ).unwrap()
                                }))
                            }
                        }
                    }),
                )
                .route(
                    "/99100/",
                    get({
                        let poll_ua = poll_ua.clone();
                        move |headers: HeaderMap| {
                            let poll_ua = poll_ua.clone();
                            async move {
                                let ua = headers
                                    .get(header::USER_AGENT)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or("")
                                    .to_owned();
                                *poll_ua.lock().unwrap() = Some(ua);
                                Json(json!({
                                    "error_code": 0,
                                    "data": crypto::session_encrypt(
                                        KEY,
                                        &json!({"error_code": 0, "data": {"lastActionId": "2"}}),
                                    ).unwrap()
                                }))
                            }
                        }
                    }),
                )
                .route(
                    "/99101/",
                    get(|| async {
                        Json(json!({
                            "error_code": 0,
                            "data": crypto::session_encrypt(
                                KEY,
                                &json!({"error_code": 0, "data": {"lastActionId": "2"}}),
                            ).unwrap()
                        }))
                    }),
                )
                .route(
                    "/ws",
                    get({
                        let ws_ua = ws_ua.clone();
                        move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
                            let ws_ua = ws_ua.clone();
                            async move {
                                let ua = headers
                                    .get(header::USER_AGENT)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or("")
                                    .to_owned();
                                *ws_ua.lock().unwrap() = Some(ua);
                                upgrade.on_upgrade(move |mut socket| async move {
                                    let _ = socket
                                        .send(AxumWsMessage::Binary(
                                            ws::encode(1, 1, &json!({"key": KEY})).into(),
                                        ))
                                        .await;
                                    while let Some(Ok(frame)) = socket.recv().await {
                                        if let AxumWsMessage::Ping(p) = frame {
                                            let _ = socket.send(AxumWsMessage::Pong(p)).await;
                                        }
                                    }
                                })
                            }
                        }
                    }),
                )
                .route(
                    "/file.bin",
                    get({
                        let file_ua = file_ua.clone();
                        move |headers: HeaderMap| {
                            let file_ua = file_ua.clone();
                            async move {
                                let ua = headers
                                    .get(header::USER_AGENT)
                                    .and_then(|v| v.to_str().ok())
                                    .unwrap_or("")
                                    .to_owned();
                                *file_ua.lock().unwrap() = Some(ua);
                                b"hello-file".to_vec()
                            }
                        }
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000"),
                ("ZALO_PC_POLL_BACKOFF_MS", "10"),
                ("ZALO_PC_POLL_MAX_BACKOFF_MS", "20"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "client": "web",
            "computer": "Web",
            "device_id": "fake-web-id",
            "user_agent": firefox_ua,
            "poll_msg_urls": [format!("http://{}/99100", fake.addr)],
            "poll_ctl_urls": [format!("http://{}/99101", fake.addr)],
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (30, 695),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        assert!(receive.coordinator.refresh_poll_endpoints().await.unwrap());
        let ka = receive.chat.keep_alive().await.unwrap();
        assert_eq!(ka["ok"], true);
        let fetched = receive
            .file_inbox
            .fetch(&format!("http://{}/file.bin", fake.addr), None, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(fetched.data, b"hello-file");

        tokio::time::timeout(Duration::from_secs(3), async {
            while poll_ua.lock().unwrap().is_none() || ws_ua.lock().unwrap().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert_eq!(refresh_ua.lock().unwrap().as_deref(), Some(firefox_ua));
        assert_eq!(keepalive_ua.lock().unwrap().as_deref(), Some(firefox_ua));
        assert_eq!(poll_ua.lock().unwrap().as_deref(), Some(firefox_ua));
        assert_eq!(ws_ua.lock().unwrap().as_deref(), Some(firefox_ua));
        assert_eq!(file_ua.lock().unwrap().as_deref(), Some(firefox_ua));

        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn read_backfill_concurrent_with_main_poller_keeps_one_shot_poll_message() {
        use axum::http::Uri;
        use tokio::sync::Notify;

        let root = Fixture::new();
        CursorStore::open(&root.0)
            .save(
                Channel::Msg,
                "fake-own",
                &Cursor::from_value(&json!({"lastActionId": "500000"})),
            )
            .unwrap();

        let delivered = Arc::new(AtomicBool::new(false));
        let backfill_served = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let (ready_tx, ready_rx) = tokio::sync::watch::channel(false);
        let accepts = Arc::new(AtomicUsize::new(0));

        let fake = FakeZalo::spawn(Router::new().route(
            "/ws",
            get({
                let accepts = accepts.clone();
                move |upgrade: axum::extract::ws::WebSocketUpgrade| {
                    let accepts = accepts.clone();
                    async move {
                        upgrade.on_upgrade(move |socket| ws_deaf_serve_hello_only(socket, accepts))
                    }
                }
            }),
        ).route(
            "/lp/",
            get({
                let delivered = delivered.clone();
                let backfill_served = backfill_served.clone();
                let notify = notify.clone();
                move |uri: Uri| {
                    let delivered = delivered.clone();
                    let backfill_served = backfill_served.clone();
                    let notify = notify.clone();
                    let mut ready_rx = ready_rx.clone();
                    async move {
                        let params = uri
                            .query()
                            .unwrap_or("")
                            .split('&')
                            .find_map(|kv| kv.strip_prefix("params="))
                            .unwrap_or("");
                        let is_backfill = params.starts_with("1,1,");
                        if is_backfill {
                            let _ = ready_rx.wait_for(|ready| *ready).await;
                        } else {
                            let wait = notify.notified();
                            tokio::pin!(wait);
                            wait.as_mut().enable();
                            if !backfill_served.load(Ordering::Acquire) {
                                let _ =
                                    tokio::time::timeout(Duration::from_millis(1000), wait).await;
                            }
                        }
                        let data = if is_backfill && !delivered.swap(true, Ordering::AcqRel) {
                            json!({
                                "lastActionId": "500001",
                                "more": 0,
                                "msgs": [{
                                    "msgId": "m-race-receive",
                                    "uidFrom": "peer-race",
                                    "idTo": "fake-own",
                                    "content": "tin-backfill-khong-mat",
                                    "ts": 1700000100000_i64
                                }]
                            })
                        } else {
                            json!({
                                "lastActionId": "500001",
                                "more": 0
                            })
                        };
                        if is_backfill {
                            backfill_served.store(true, Ordering::Release);
                            notify.notify_waiters();
                        }
                        Json(json!({
                            "error_code": 0,
                            "data": crypto::session_encrypt(
                                KEY,
                                &json!({"error_code": 0, "data": data}),
                            ).unwrap()
                        }))
                    }
                }
            }),
        ))
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_POLL_BACKOFF_MS", "5"),
                ("ZALO_PC_POLL_MAX_BACKOFF_MS", "15"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "poll_msg_urls": [format!("http://{}/lp", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while receive.status()["ws"]["state"] != "connected" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        ready_tx.send(true).unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(receive.coordinator.backfill_done.load(Ordering::Acquire)
                && accepts.load(Ordering::Acquire) >= 2
                && CursorStore::open(&root.0)
                    .load(Channel::Msg, "fake-own")
                    .param()
                    .starts_with("500001,"))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert!(backfill_served.load(Ordering::Acquire));
        let (msgs, _) = receive
            .ingress
            .store
            .history("user", "peer-race", 10, 0, None)
            .unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["id"], "m-race-receive");
        assert_eq!(msgs[0]["text"], "tin-backfill-khong-mat");
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 1);
        let log = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap();
        assert!(log.contains("source=msg_poll_backfill event_kind=message"), "{log}");

        receive.stop();
    }

    /// B4: WS consumer lưu cursor sau ingress thành công, cùng CursorStore/cùng tài khoản như poll.
    /// Khung giả WS gửi frame plaintext (encrypt=0); poll không chạy (không có poll_msg_urls).
    fn ws_plain_frame(cmd: u16, inner: Value) -> Vec<u8> {
        let body = json!({"encrypt": 0, "data": serde_json::to_string(&json!({"data": inner})).unwrap()});
        ws::encode(cmd, 1, &body)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn b4_ws_consumer_saves_cursor_after_successful_ingress_per_channel() {
        use axum::{
            extract::{State, ws::{Message as AxumWsMessage, WebSocketUpgrade}},
        };

        let root = Fixture::new();
        let send_frames = Arc::new(tokio::sync::Notify::new());
        let fake = FakeZalo::spawn(Router::new().route(
            "/ws",
            get(|State(send_frames): State<Arc<tokio::sync::Notify>>, upgrade: WebSocketUpgrade| async move {
                upgrade.on_upgrade(move |mut socket| async move {
                    let _ = socket
                        .send(AxumWsMessage::Binary(ws::encode(1, 1, &json!({"key": KEY})).into()))
                        .await;
                    send_frames.notified().await;
                    // Frame tin nhắn (kênh Msg) mang lastActionId mới.
                    let _ = socket
                        .send(AxumWsMessage::Binary(
                            ws_plain_frame(
                                501,
                                json!({
                                    "msgs": [{"msgId": "m-ws-b4", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin qua ws", "ts": 1700000100000i64}],
                                    "lastActionId": "700001",
                                    "more": 0
                                }),
                            )
                            .into(),
                        ))
                        .await;
                    // Frame control queue (kênh Ctrl) mang queueStatus + lastActionId riêng.
                    let _ = socket
                        .send(AxumWsMessage::Binary(
                            ws_plain_frame(
                                601,
                                json!({
                                    "queueStatus": {"ctrlq": {"lastId": "77", "ids": ["70"]}},
                                    "lastActionId": "700002",
                                    "controls": [{"content": {"act_type": "voip", "data": {
                                        "act": "request", "callId": 73301, "callerId": "peer-1",
                                        "callType": 0, "ts": crate::auth::now() * 1000.0
                                    }}}]
                                }),
                            )
                            .into(),
                        ))
                        .await;
                    while let Some(Ok(frame)) = socket.recv().await {
                        if let AxumWsMessage::Ping(p) = frame {
                            let _ = socket.send(AxumWsMessage::Pong(p)).await;
                        }
                    }
                })
            }),
        ).with_state(send_frames.clone()))
        .await;

        let config = root
            .config(&[("ZALO_PC_WS", "1"), ("ZALO_PC_WS_BACKOFF_MS", "20"), ("ZALO_PC_WS_MAX_BACKOFF_MS", "40")])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        // Cuộc gọi phải tới ngay qua socket, trong khi consumer chưa thể lưu tin/cursor.
        let gate = receive.ingress.lock_batch_data_for_test().await;
        send_frames.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(call) = receive.calls.store.find(73301) {
                    assert_eq!((call.status.as_str(), call.call_type.as_str()), ("incoming", "user"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        drop(gate);

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let stored = CursorStore::open(&root.0);
                let msg_ok = stored.load(Channel::Msg, "fake-own").param().starts_with("700001,");
                let ctrl_ok = stored.load(Channel::Ctrl, "fake-own").param().starts_with("700002,");
                let (hist, _) = receive.ingress.store.history("user", "peer-1", 10, 0, None).unwrap();
                if msg_ok && ctrl_ok && hist.iter().any(|m| m["id"] == "m-ws-b4") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        // Bền qua "restart": mở lại store mới, cursor vẫn là giá trị WS đã lưu; kênh không lẫn nhau.
        let restarted = CursorStore::open(&root.0);
        assert!(restarted.load(Channel::Msg, "fake-own").param().starts_with("700001,"));
        assert!(restarted.load(Channel::Ctrl, "fake-own").param().starts_with("700002,"));
        assert!(restarted.load(Channel::Msg, "fake-other").param().starts_with("1,"));
        let trace = std::fs::read_to_string(root.0.join("calltrace/73301.log")).unwrap();
        let requests: Vec<_> = trace.lines().filter(|line| line.contains("stage=incoming_request")).collect();
        assert_eq!(requests.len(), 1, "{trace}");
        assert!(requests[0].contains("via=ws call_type=user cmd=601 sub=1 delay_ms="), "{trace}");

        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn b4_ws_consumer_does_not_advance_cursor_when_cursor_store_is_corrupt() {
        use axum::{
            extract::ws::{Message as AxumWsMessage, WebSocketUpgrade},
        };

        let root = Fixture::new();
        std::fs::write(root.0.join("sync_cursor.json"), b"fake-broken-json").unwrap();
        let fake = FakeZalo::spawn(Router::new().route(
            "/ws",
            get(move |upgrade: WebSocketUpgrade| async move {
                upgrade.on_upgrade(move |mut socket| async move {
                    let _ = socket
                        .send(AxumWsMessage::Binary(ws::encode(1, 1, &json!({"key": KEY})).into()))
                        .await;
                    let _ = socket
                        .send(AxumWsMessage::Binary(
                            ws_plain_frame(
                                501,
                                json!({
                                    "msgs": [{"msgId": "m-ws-b4-broken", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin qua ws", "ts": 1700000100000i64}],
                                    "lastActionId": "700001",
                                    "more": 0
                                }),
                            )
                            .into(),
                        ))
                        .await;
                    while let Some(Ok(frame)) = socket.recv().await {
                        if let AxumWsMessage::Ping(p) = frame {
                            let _ = socket.send(AxumWsMessage::Pong(p)).await;
                        }
                    }
                })
            }),
        ))
        .await;

        let config = root
            .config(&[("ZALO_PC_WS", "1"), ("ZALO_PC_WS_BACKOFF_MS", "20"), ("ZALO_PC_WS_MAX_BACKOFF_MS", "40")])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        // Ingress vẫn chạy (tin được lưu) nhưng tệp cursor hỏng phải giữ nguyên bytes — không tăng vượt event chưa lưu được.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (hist, _) = receive.ingress.store.history("user", "peer-1", 10, 0, None).unwrap();
                if hist.iter().any(|m| m["id"] == "m-ws-b4-broken") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(std::fs::read(root.0.join("sync_cursor.json")).unwrap(), b"fake-broken-json");

        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn h2_ws_queued_frames_before_poll_reset_do_not_resurrect_old_cursor() {
        let root = Fixture::new();
        let cursors = Arc::new(CursorStore::open(&root.0));
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": "200"}));
        cursors.save(Channel::Msg, "fake-own", &init).unwrap();
        assert_eq!(cursors.epoch(Channel::Msg, "fake-own"), 0);

        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store.clone(),
            Arc::new(EventHub::default()),
            Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));
        let ws_err = Arc::new(Mutex::new(ws::Status::default()));
        let (tx, rx) = mpsc::channel::<QueuedWsFrame>(16);

        let pre_epoch = cursors.epoch(Channel::Msg, "fake-own");
        assert_eq!(pre_epoch, 0);
        tx.send(QueuedWsFrame {
            data: json!({
                "msgs": [{"msgId": "m-ws-q1", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-q1", "ts": 1700000100000i64}],
                "lastActionId": "200"
            }),
            epoch: pre_epoch,
            conn_gen: 1,
            pending_events: None,
        })
        .await
        .unwrap();
        tx.send(QueuedWsFrame {
            data: json!({
                "msgs": [{"msgId": "m-ws-q2", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-q2", "ts": 1700000101000i64}],
                "lastActionId": "250"
            }),
            epoch: pre_epoch,
            conn_gen: 1,
            pending_events: None,
        })
        .await
        .unwrap();

        let mut poll_reset = cursors.load(Channel::Msg, "fake-own");
        poll_reset.update(&json!({"resetLastActionId": "81"}));
        cursors.save(Channel::Msg, "fake-own", &poll_reset).unwrap();
        assert_eq!(cursors.epoch(Channel::Msg, "fake-own"), 1);

        let consumer = tokio::spawn(run_ws_consumer(
            rx,
            ingress,
            ws_err,
            cursors.clone(),
            "fake-own".into(),
            ws::ResyncSignal::new(),
        ));

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let (hist, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
                if hist.iter().any(|m| m["id"] == "m-ws-q1") && hist.iter().any(|m| m["id"] == "m-ws-q2") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert_eq!(cursors.load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");
        assert_eq!(
            CursorStore::open(&root.0).load(Channel::Msg, "fake-own").param(),
            "81,1,e30%3D%2C1"
        );

        let post_epoch = cursors.epoch(Channel::Msg, "fake-own");
        assert_eq!(post_epoch, 1);
        tx.send(QueuedWsFrame {
            data: json!({
                "msgs": [{"msgId": "m-ws-q3", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-q3", "ts": 1700000102000i64}],
                "lastActionId": "95"
            }),
            epoch: post_epoch,
            conn_gen: 2,
            pending_events: None,
        })
        .await
        .unwrap();
        drop(tx);
        consumer.await.unwrap();

        assert_eq!(
            CursorStore::open(&root.0).load(Channel::Msg, "fake-own").param(),
            "95,1,e30%3D%2C1"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn h2_ws_two_consecutive_resets_keep_second_reset_and_still_reject_frames_before_poll_reset() {
        let root1 = Fixture::new();
        let cursors1 = Arc::new(CursorStore::open(&root1.0));
        let mut init1 = Cursor::default();
        init1.update(&json!({"lastActionId": "200", "lastActionIdOther": "40"}));
        cursors1.save(Channel::Msg, "fake-own", &init1).unwrap();
        assert_eq!(cursors1.epoch(Channel::Msg, "fake-own"), 0);

        let store1 = Arc::new(Store::open(&root1.0, "fake-own").unwrap());
        let ingress1 = Arc::new(Ingress::new(
            store1,
            Arc::new(EventHub::default()),
            Webhooks::open(&root1.0, &json!({})),
            "fake-own".into(),
        ));
        let ws_err1 = Arc::new(Mutex::new(ws::Status::default()));
        let (tx1, rx1) = mpsc::channel::<QueuedWsFrame>(16);
        let pre_epoch1 = cursors1.epoch(Channel::Msg, "fake-own");
        assert_eq!(pre_epoch1, 0);
        tx1.send(QueuedWsFrame {
            data: json!({
                "msgs": [{"msgId": "m-ws-r1", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-r1", "ts": 1700000200000i64}],
                "resetLastActionId": "81"
            }),
            epoch: pre_epoch1,
            conn_gen: 1,
            pending_events: None,
        })
        .await
        .unwrap();
        tx1.send(QueuedWsFrame {
            data: json!({
                "msgs": [{"msgId": "m-ws-r2", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-r2", "ts": 1700000201000i64}],
                "resetLastActionId": "40"
            }),
            epoch: pre_epoch1,
            conn_gen: 1,
            pending_events: None,
        })
        .await
        .unwrap();
        drop(tx1);

        run_ws_consumer(rx1, ingress1, ws_err1, cursors1.clone(), "fake-own".into(), ws::ResyncSignal::new()).await;

        let reopened1 = CursorStore::open(&root1.0).load(Channel::Msg, "fake-own");
        assert_eq!(reopened1.param(), "40,1,e30%3D%2C1");
        assert_eq!(reopened1.epoch(), 2);

        let root2 = Fixture::new();
        let cursors2 = Arc::new(CursorStore::open(&root2.0));
        let mut init2 = Cursor::default();
        init2.update(&json!({"lastActionId": "200", "lastActionIdOther": "40"}));
        cursors2.save(Channel::Msg, "fake-own", &init2).unwrap();
        assert_eq!(cursors2.epoch(Channel::Msg, "fake-own"), 0);

        let store2 = Arc::new(Store::open(&root2.0, "fake-own").unwrap());
        let ingress2 = Arc::new(Ingress::new(
            store2,
            Arc::new(EventHub::default()),
            Webhooks::open(&root2.0, &json!({})),
            "fake-own".into(),
        ));
        let ws_err2 = Arc::new(Mutex::new(ws::Status::default()));
        let (tx2, rx2) = mpsc::channel::<QueuedWsFrame>(16);
        let pre_epoch2 = cursors2.epoch(Channel::Msg, "fake-own");
        assert_eq!(pre_epoch2, 0);
        tx2.send(QueuedWsFrame {
            data: json!({
                "msgs": [{"msgId": "m-ws-r3", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-r3", "ts": 1700000202000i64}],
                "resetLastActionId": "81"
            }),
            epoch: pre_epoch2,
            conn_gen: 1,
            pending_events: None,
        })
        .await
        .unwrap();
        tx2.send(QueuedWsFrame {
            data: json!({
                "msgs": [{"msgId": "m-ws-r4", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-r4", "ts": 1700000203000i64}],
                "resetLastActionId": "40"
            }),
            epoch: pre_epoch2,
            conn_gen: 1,
            pending_events: None,
        })
        .await
        .unwrap();
        drop(tx2);

        let mut poll_reset = cursors2.load(Channel::Msg, "fake-own");
        poll_reset.update(&json!({"resetLastActionId": "500"}));
        cursors2.save(Channel::Msg, "fake-own", &poll_reset).unwrap();
        assert_eq!(cursors2.epoch(Channel::Msg, "fake-own"), 1);

        run_ws_consumer(rx2, ingress2, ws_err2, cursors2.clone(), "fake-own".into(), ws::ResyncSignal::new()).await;

        let reopened2 = CursorStore::open(&root2.0).load(Channel::Msg, "fake-own");
        assert_eq!(reopened2.param(), "500,1,e30%3D%2C1");
        assert_eq!(reopened2.epoch(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn h2_ws_socket_backpressure_before_poll_reset_resyncs_and_never_writes_250() {
        use axum::extract::ws::{Message as AxumWsMessage, WebSocketUpgrade};

        let root = Fixture::new();
        let cursors = Arc::new(CursorStore::open(&root.0));
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": "200"}));
        cursors.save(Channel::Msg, "fake-own", &init).unwrap();
        assert_eq!(cursors.epoch(Channel::Msg, "fake-own"), 0);

        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let ingress = Arc::new(Ingress::new(
            store.clone(),
            Arc::new(EventHub::default()),
            Webhooks::open(&root.0, &json!({})),
            "fake-own".into(),
        ));

        let accepts = Arc::new(AtomicUsize::new(0));
        let conn1_all_sent = Arc::new(Notify::new());
        let conn2_go = Arc::new(Notify::new());

        let srv_accepts = accepts.clone();
        let srv_conn1_sent = conn1_all_sent.clone();
        let srv_conn2_go = conn2_go.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/ws",
            get(move |upgrade: WebSocketUpgrade| {
                let srv_accepts = srv_accepts.clone();
                let srv_conn1_sent = srv_conn1_sent.clone();
                let srv_conn2_go = srv_conn2_go.clone();
                async move {
                    upgrade.on_upgrade(move |mut socket| async move {
                        let conn_num = srv_accepts.fetch_add(1, Ordering::AcqRel) + 1;
                        if conn_num == 1 {
                            let _ = socket
                                .send(AxumWsMessage::Binary(ws::encode(1, 1, &json!({"key": KEY})).into()))
                                .await;
                            for i in 1..=205usize {
                                let _ = socket
                                    .send(AxumWsMessage::Binary(
                                        ws_plain_frame(
                                            501,
                                            json!({
                                                "msgs": [{"msgId": format!("m-back-{i}"), "uidFrom": "peer-1", "idTo": "fake-own", "content": format!("tin-{i}"), "ts": 1700000300000i64 + i as i64}],
                                                "lastActionId": "200"
                                            }),
                                        )
                                        .into(),
                                    ))
                                    .await;
                            }
                            let _ = socket
                                .send(AxumWsMessage::Binary(
                                    ws_plain_frame(
                                        501,
                                        json!({
                                            "msgs": [{"msgId": "m-socket-250", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-250", "ts": 1700000300500i64}],
                                            "lastActionId": "250"
                                        }),
                                    )
                                    .into(),
                                ))
                                .await;
                            srv_conn1_sent.notify_one();
                            while let Some(Ok(frame)) = socket.recv().await {
                                if let AxumWsMessage::Ping(p) = frame {
                                    let _ = socket.send(AxumWsMessage::Pong(p)).await;
                                }
                            }
                        } else {
                            srv_conn2_go.notified().await;
                            let _ = socket
                                .send(AxumWsMessage::Binary(ws::encode(1, 1, &json!({"key": KEY})).into()))
                                .await;
                            let _ = socket
                                .send(AxumWsMessage::Binary(
                                    ws_plain_frame(
                                        501,
                                        json!({
                                            "msgs": [{"msgId": "m-resync-95", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-95", "ts": 1700000300900i64}],
                                            "lastActionId": "95"
                                        }),
                                    )
                                    .into(),
                                ))
                                .await;
                            let _ = socket
                                .send(AxumWsMessage::Binary(ws::encode(3003, 1, &json!({})).into()))
                                .await;
                            while let Some(Ok(frame)) = socket.recv().await {
                                if let AxumWsMessage::Ping(p) = frame {
                                    let _ = socket.send(AxumWsMessage::Pong(p)).await;
                                }
                            }
                        }
                    })
                }
            }),
        ))
        .await;

        let (sender, receiver) = mpsc::channel::<QueuedWsFrame>(200);
        let probe_tx = sender.clone();
        let ws_status = Arc::new(Mutex::new(ws::Status::default()));
        let ws_resync = ws::ResyncSignal::new();
        let mut options = ws::Options::new(
            vec![format!("ws://{}/ws", fake.addr)],
            "zpw_sek=fake-cookie".into(),
            "fake-agent".into(),
            (24, 697),
            Duration::from_secs(30),
        );
        options.backoff = Duration::from_millis(20);
        options.max_backoff = Duration::from_millis(40);

        let tag_cursors = cursors.clone();
        let ws_task = tokio::spawn(ws::listen_with_outbound_resync(
            ZaloEndpoints::loopback(fake.addr),
            options,
            sender,
            ws_status.clone(),
            None,
            Some(ws_resync.clone()),
            move |conn_gen| WsConnEpoch {
                conn_gen,
                msg_epoch: tag_cursors.epoch(Channel::Msg, "fake-own"),
                ctrl_epoch: tag_cursors.epoch(Channel::Ctrl, "fake-own"),
            },
            |ctx, data, _| {
                let epoch = match ws_cursor_channel(&data) {
                    Channel::Msg => ctx.msg_epoch,
                    Channel::Ctrl => ctx.ctrl_epoch,
                };
                QueuedWsFrame {
                    data,
                    epoch,
                    conn_gen: ctx.conn_gen,
                    pending_events: None,
                }
            },
            |_, _| {},
        ));

        tokio::time::timeout(Duration::from_secs(5), async {
            conn1_all_sent.notified().await;
            while probe_tx.capacity() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        drop(probe_tx);
        tokio::time::sleep(Duration::from_millis(30)).await;

        let mut poll_reset = cursors.load(Channel::Msg, "fake-own");
        poll_reset.update(&json!({"resetLastActionId": "81"}));
        cursors.save(Channel::Msg, "fake-own", &poll_reset).unwrap();
        assert_eq!(cursors.epoch(Channel::Msg, "fake-own"), 1);

        let consumer = tokio::spawn(run_ws_consumer(
            receiver,
            ingress,
            ws_status,
            cursors.clone(),
            "fake-own".into(),
            ws_resync,
        ));

        tokio::time::timeout(Duration::from_secs(5), async {
            while accepts.load(Ordering::Acquire) < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            CursorStore::open(&root.0).load(Channel::Msg, "fake-own").param(),
            "81,1,e30%3D%2C1"
        );

        conn2_go.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (hist, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
                let has_95 = hist.iter().any(|m| m["id"] == "m-resync-95");
                let cur = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
                if has_95 && cur.param() == "95,1,e30%3D%2C1" && cur.epoch() == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let _ = tokio::time::timeout(Duration::from_secs(2), ws_task).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), consumer).await;
    }

    fn ws_deaf_enc(data: Value) -> Json<Value> {
        Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": data})).unwrap()
        }))
    }

    async fn ws_deaf_serve_hello_only(
        mut socket: axum::extract::ws::WebSocket,
        accepts: Arc<AtomicUsize>,
    ) {
        use axum::extract::ws::Message as AxumWsMessage;
        accepts.fetch_add(1, Ordering::AcqRel);
        let _ = socket
            .send(AxumWsMessage::Binary(ws::encode(1, 1, &json!({"key": KEY})).into()))
            .await;
        while let Some(Ok(frame)) = socket.recv().await {
            if let AxumWsMessage::Ping(p) = frame {
                let _ = socket.send(AxumWsMessage::Pong(p)).await;
            }
        }
    }

    fn ws_deaf_test_receive(root: &Fixture) -> Receive {
        let config = root.config(&[("ZALO_PC_WS", "1")]).unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
        })).unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback("127.0.0.1:0".parse().unwrap()),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        ).unwrap();
        {
            let mut ws = receive.ws.lock().unwrap();
            ws.state = "connected";
            ws.connected_at = Some(crate::auth::now());
        }
        receive.coordinator.ws_resync.next_connection();
        receive
    }

    #[tokio::test]
    async fn ws_deaf_replayed_read_marker_at_same_cursor_is_not_activity() {
        let root = Fixture::new();
        let receive = ws_deaf_test_receive(&root);
        let batch = json!({
            "lastActionId": "81000",
            "clearUnreads": [{"idTo": "peer-read", "isGroup": 0, "lastMsgId": "old",
                "ts": 1700000001000_i64, "type": 0}]
        });
        let first = receive.ingress.handle_from_with_stats(batch.clone(), "ws").await.unwrap();
        assert!(first.has_any_activity());
        {
            let mut ws = receive.ws.lock().unwrap();
            let old = crate::auth::now() - 21.0 * 60.0;
            ws.connected_at = Some(old);
            ws.last_event_at = Some(old);
        }
        let mut cursor = Cursor::from_value(&json!({"lastActionId": "81000"}));
        let previous = cursor.clone();
        cursor.update(&batch);
        let stats = receive.ingress.handle_from_with_stats(batch, "msg_poll").await.unwrap();
        assert_eq!(stats.read_markers, 1);
        assert!(cursor == previous);
        receive.coordinator.handle_poll_batch(poll::PollBatchInfo {
            via: "msg_poll", stats, cursor_advanced: cursor != previous,
        });
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);
        receive.stop();
    }

    #[tokio::test]
    async fn ws_deaf_poll_can_reduce_unread_without_reconnecting_while_ws_marker_is_queued() {
        let root = Fixture::new();
        let receive = ws_deaf_test_receive(&root);
        receive.ingress.handle(json!({"msgs": [{
            "msgId": "to-read", "uidFrom": "peer-read", "idTo": "fake-own",
            "content": "unread", "ts": 1700000001000_i64
        }]})).await.unwrap();
        let unread = || receive.ingress.store.threads().unwrap().into_iter()
            .find(|thread| thread["thread_id"] == "peer-read").unwrap()["unread"].as_u64().unwrap();
        assert_eq!(unread(), 1);
        let batch = json!({
            "lastActionId": "81000",
            "clearUnreads": [{"idTo": "peer-read", "isGroup": 0, "lastMsgId": "to-read",
                "ts": 1700000001000_i64, "type": 0}]
        });
        let ws_data = ws::ws_event_payload(524, 0, &json!({"data": batch.clone()})).unwrap();
        let pending = receive.ingress.handle_ws_at(&ws_data, crate::auth::now());
        let mut poll_batch = batch;
        poll_batch["clearUnreads"][0]["ts"] = json!(1700000001_i64);
        let stats = receive.ingress.handle_from_with_stats(poll_batch, "msg_poll").await.unwrap();
        assert_eq!(stats.read_decreased, 1);
        assert_eq!(unread(), 0);
        assert!(!stats.has_any_activity());
        receive.coordinator.handle_poll_batch(poll::PollBatchInfo {
            via: "msg_poll", stats, cursor_advanced: false,
        });
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);
        let consumed = receive.ingress.handle_queued_ws(ws_data).await.unwrap();
        assert_eq!(consumed.read_decreased, 0);
        drop(pending);
        receive.stop();
    }

    #[tokio::test]
    async fn ws_deaf_file_done_counts_once_in_either_delivery_order() {
        let root = Fixture::new();
        let receive = ws_deaf_test_receive(&root);
        let file_done = |file_id: &str| json!({"controls": [{"content": {
            "act_type": "file_done", "fileId": file_id, "data": {"url": "https://files.zdn.vn/fake"}
        }}]});
        let poll_file = |stats| receive.coordinator.handle_poll_batch(poll::PollBatchInfo {
            via: "ctrl_poll", stats, cursor_advanced: false,
        });
        let ws_first = file_done("ws-first");
        receive.ingress.handle_from_with_stats(ws_first.clone(), "ws").await.unwrap();
        let stats = receive.ingress.handle_from_with_stats(ws_first, "ctrl_poll").await.unwrap();
        assert_eq!(stats.control_events, 0);
        poll_file(stats);
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);

        let poll_first = file_done("poll-first");
        let stats = receive.ingress.handle_from_with_stats(poll_first.clone(), "ctrl_poll").await.unwrap();
        assert_eq!(stats.control_events, 1);
        poll_file(stats);
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 1);
        receive.ingress.handle_from_with_stats(poll_first.clone(), "ws").await.unwrap();
        let stats = receive.ingress.handle_from_with_stats(poll_first, "ctrl_poll").await.unwrap();
        assert_eq!(stats.control_events, 0);
        receive.stop();
    }

    #[tokio::test]
    async fn ws_deaf_reconnected_session_with_three_historical_duplicates_still_resyncs() {
        let root = Fixture::new();
        let receive = ws_deaf_test_receive(&root);
        {
            let mut ws = receive.ws.lock().unwrap();
            ws.reconnects = 3;
            ws.duplicates = 3;
        }
        let generation = receive.coordinator.ws_resync.next_connection();
        let stats = receive.ingress.handle_from_with_stats(json!({"msgs": [{
            "msgId": "fresh-after-duplicates", "uidFrom": "peer", "idTo": "fake-own", "content": "fresh"
        }]}), "msg_poll").await.unwrap();
        receive.coordinator.handle_poll_batch(poll::PollBatchInfo {
            via: "msg_poll", stats, cursor_advanced: false,
        });
        assert!(receive.coordinator.ws_resync.is_stale(generation));
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 1);
        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_deaf_poll_event_before_ws_triggers_resync_and_records_trace() {
        use axum::extract::ws::WebSocketUpgrade;
        use tokio::sync::watch;

        let root = Fixture::new();
        let accepts = Arc::new(AtomicUsize::new(0));
        let (ctrl_tx, ctrl_rx) = watch::channel(false);
        let sent_call = Arc::new(AtomicBool::new(false));

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/ws",
                    get({
                        let accepts = accepts.clone();
                        move |upgrade: WebSocketUpgrade| {
                            let accepts = accepts.clone();
                            async move {
                                upgrade.on_upgrade(move |socket| ws_deaf_serve_hello_only(socket, accepts))
                            }
                        }
                    }),
                )
                .route(
                    "/ctrl/",
                    get({
                        let ctrl_rx = ctrl_rx.clone();
                        let sent_call = sent_call.clone();
                        move || {
                            let mut ctrl_rx = ctrl_rx.clone();
                            let sent_call = sent_call.clone();
                            async move {
                                let _ = ctrl_rx.wait_for(|v| *v).await;
                                if !sent_call.swap(true, Ordering::AcqRel) {
                                    let req_ts = (crate::auth::now() - 5.0) * 1000.0;
                                    ws_deaf_enc(json!({
                                        "lastActionId": "81001",
                                        "controls": [{
                                            "content": {
                                                "act_type": "voip",
                                                "data": {
                                                    "act": "request",
                                                    "callId": 81001,
                                                    "callerId": "peer-deaf",
                                                    "callType": 0,
                                                    "ts": req_ts
                                                }
                                            }
                                        }]
                                    }))
                                } else {
                                    ws_deaf_enc(json!({"lastActionId": "81001", "controls": []}))
                                }
                            }
                        }
                    }),
                ),
        )
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000"),
                ("ZALO_PC_POLL_BACKOFF_MS", "10"),
                ("ZALO_PC_POLL_MAX_BACKOFF_MS", "20"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "poll_ctl_urls": [format!("http://{}/ctrl", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(accepts.load(Ordering::Acquire) == 1
                && receive.status()["ws"]["state"] == "connected")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let _ = ctrl_tx.send(true);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !(accepts.load(Ordering::Acquire) >= 2
                && receive.status()["ws"]["state"] == "connected"
                && receive.status()["ws"]["deaf_reconnects"].as_u64().unwrap_or(0) >= 1
                && receive.calls.store.find(81001).is_some())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let st = receive.status();
        assert!(st["ws"]["reconnects"].as_u64().unwrap_or(0) >= 1, "{st}");
        assert_eq!(st["ws"]["deaf_reconnects"], 1, "{st}");
        assert_eq!(receive.calls.store.find(81001).unwrap().status, "incoming");

        let call_log = std::fs::read_to_string(root.0.join("calltrace/81001.log")).unwrap();
        assert!(call_log.contains("stage=ws_deaf"), "{call_log}");
        assert!(call_log.contains("source=ctrl_poll"), "{call_log}");
        assert!(call_log.contains("event_kind=call"), "{call_log}");
        assert!(call_log.contains("delay_ms="), "{call_log}");
        assert!(call_log.contains("last_event_ago="), "{call_log}");
        assert!(call_log.contains("action=reconnect"), "{call_log}");
        assert!(call_log.contains("reason=poll_before_ws"), "{call_log}");

        let general_log = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap();
        assert!(general_log.contains("stage=ws_deaf"), "{general_log}");
        assert!(general_log.contains("reason=poll_before_ws"), "{general_log}");

        assert!(
            receive
                .coordinator
                .health
                .summary(20)["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|ev| ev["kind"] == "ws_deaf")
        );

        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_deaf_duplicate_event_already_seen_by_ws_does_not_reconnect() {
        check_ws_deaf_duplicate_event(false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_deaf_duplicate_message_queued_behind_ingress_does_not_reconnect() {
        check_ws_deaf_duplicate_event(true).await;
    }

    async fn check_ws_deaf_duplicate_event(queued: bool) {
        use axum::extract::ws::{Message as AxumWsMessage, WebSocketUpgrade};
        use tokio::sync::watch;

        let root = Fixture::new();
        let accepts = Arc::new(AtomicUsize::new(0));
        let (poll_tx, poll_rx) = watch::channel(false);
        let (ws_msg_tx, ws_msg_rx) = watch::channel(!queued);
        let sent_ctrl = Arc::new(AtomicBool::new(false));
        let sent_msg = Arc::new(AtomicBool::new(false));
        let req_ts = crate::auth::now() * 1000.0;
        let call_payload = json!({
            "controls": [{
                "content": {
                    "act_type": "voip",
                    "data": {
                        "act": "request",
                        "callId": 81002,
                        "callerId": "peer-1",
                        "callType": 0,
                        "ts": req_ts
                    }
                }
            }]
        });
        let mut msg_payload = json!({
            "msgs": [{
                "msgId": "m-ws-dup-1",
                "uidFrom": "peer-1",
                "idTo": "fake-own",
                "content": "tin-ws-truoc",
                "ts": 1700000400000_i64
            }],
            "lastActionId": "81002"
        });
        let mut ws_msg_payload = msg_payload.clone();
        if queued {
            msg_payload["msgs"][0]["cliMsgId"] = json!("m-ws-dup-client");
            let ws_msg = ws_msg_payload["msgs"][0].as_object_mut().unwrap();
            ws_msg.remove("msgId");
            ws_msg.insert("cliMsgId".into(), json!("m-ws-dup-client"));
        }

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/ws",
                    get({
                        let accepts = accepts.clone();
                        let call_payload = call_payload.clone();
                        let msg_payload = ws_msg_payload.clone();
                        let ws_msg_rx = ws_msg_rx.clone();
                        move |upgrade: WebSocketUpgrade| {
                            let accepts = accepts.clone();
                            let call_payload = call_payload.clone();
                            let msg_payload = msg_payload.clone();
                            let mut ws_msg_rx = ws_msg_rx.clone();
                            async move {
                                upgrade.on_upgrade(move |mut socket| async move {
                                    accepts.fetch_add(1, Ordering::AcqRel);
                                    let _ = socket
                                        .send(AxumWsMessage::Binary(ws::encode(1, 1, &json!({"key": KEY})).into()))
                                        .await;
                                    let _ = socket
                                        .send(AxumWsMessage::Binary(ws_plain_frame(601, call_payload).into()))
                                        .await;
                                    let _ = ws_msg_rx.wait_for(|ready| *ready).await;
                                    let _ = socket
                                        .send(AxumWsMessage::Binary(ws_plain_frame(501, msg_payload).into()))
                                        .await;
                                    while let Some(Ok(frame)) = socket.recv().await {
                                        if let AxumWsMessage::Ping(p) = frame {
                                            let _ = socket.send(AxumWsMessage::Pong(p)).await;
                                        }
                                    }
                                })
                            }
                        }
                    }),
                )
                .route(
                    "/ctrl/",
                    get({
                        let poll_rx = poll_rx.clone();
                        let sent_ctrl = sent_ctrl.clone();
                        let call_payload = call_payload.clone();
                        move || {
                            let mut poll_rx = poll_rx.clone();
                            let sent_ctrl = sent_ctrl.clone();
                            let call_payload = call_payload.clone();
                            async move {
                                let _ = poll_rx.wait_for(|v| *v).await;
                                if !sent_ctrl.swap(true, Ordering::AcqRel) {
                                    ws_deaf_enc(call_payload)
                                } else {
                                    ws_deaf_enc(json!({"lastActionId": "81002", "controls": []}))
                                }
                            }
                        }
                    }),
                )
                .route(
                    "/msg/",
                    get({
                        let poll_rx = poll_rx.clone();
                        let sent_msg = sent_msg.clone();
                        let msg_payload = msg_payload.clone();
                        move || {
                            let mut poll_rx = poll_rx.clone();
                            let sent_msg = sent_msg.clone();
                            let msg_payload = msg_payload.clone();
                            async move {
                                let _ = poll_rx.wait_for(|v| *v).await;
                                if !sent_msg.swap(true, Ordering::AcqRel) {
                                    ws_deaf_enc(msg_payload)
                                } else {
                                    ws_deaf_enc(json!({"lastActionId": "81002", "msgs": []}))
                                }
                            }
                        }
                    }),
                ),
        )
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000"),
                ("ZALO_PC_POLL_BACKOFF_MS", "10"),
                ("ZALO_PC_POLL_MAX_BACKOFF_MS", "20"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "poll_ctl_urls": [format!("http://{}/ctrl", fake.addr)],
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ws_ok = receive.status()["ws"]["state"] == "connected";
                let call_ok = receive.calls.store.find(81002).is_some();
                let msg_ok = receive
                    .ingress
                    .store
                    .history("user", "peer-1", 10, 0, None)
                    .unwrap()
                    .0
                    .iter()
                    .any(|m| m["id"] == "m-ws-dup-1");
                if ws_ok && call_ok && (queued || msg_ok) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let release_ws = if queued {
            // Hold the decoded WS frame in the consumer before it can enter the store gate.
            let ws_queued = Arc::new(tokio::sync::Notify::new());
            let (release_ws, wait_ws) = std::sync::mpsc::channel::<()>();
            let wait_ws = Mutex::new(Some(wait_ws));
            receive.ingress.set_phone_sync_hook(Arc::new({
                let ws_queued = ws_queued.clone();
                move |data| {
                    if data["msgs"][0]["cliMsgId"] == "m-ws-dup-client" {
                        let waiter = wait_ws.lock().unwrap().take();
                        let Some(wait_ws) = waiter else { return };
                        ws_queued.notify_one();
                        tokio::task::block_in_place(|| {
                            let _ = wait_ws.recv_timeout(Duration::from_secs(8));
                        });
                    }
                }
            }));
            ws_msg_tx.send(true).unwrap();
            tokio::time::timeout(Duration::from_secs(3), ws_queued.notified()).await.unwrap();
            assert!(receive.ingress.store.history("user", "peer-1", 10, 0, None).unwrap().0.is_empty());
            Some(release_ws)
        } else {
            None
        };
        poll_tx.send(true).unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            while receive.ctrl.lock().unwrap().polls < 1 || receive.msg.lock().unwrap().polls < 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;

        let st = receive.status();
        assert_eq!(accepts.load(Ordering::Acquire), 1, "{st}");
        assert_eq!(st["ws"]["deaf_reconnects"], 0, "{st}");
        assert_eq!(st["ws"]["reconnects"], 0, "{st}");
        let (msgs, _) = receive.ingress.store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["id"], "m-ws-dup-1");
        let general_path = root.0.join("calltrace/_chung.log");
        if general_path.exists() {
            let general_log = std::fs::read_to_string(general_path).unwrap();
            assert!(!general_log.contains("stage=ws_deaf"), "{general_log}");
        }

        drop(release_ws);
        tokio::time::timeout(Duration::from_secs(3), async {
            while receive.ingress.has_pending_ws_events_for_test() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let (msgs, _) = receive.ingress.store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(msgs.len(), 1, "WS consumer must not insert the client alias again");
        assert_eq!(msgs[0]["id"], "m-ws-dup-1");
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);
        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_deaf_reconnect_respects_30s_cooldown_and_logs_skip_reason() {
        use axum::extract::ws::WebSocketUpgrade;
        use tokio::sync::watch;

        let root = Fixture::new();
        let accepts = Arc::new(AtomicUsize::new(0));
        let (stage_tx, stage_rx) = watch::channel(0_usize);
        let sent_1 = Arc::new(AtomicBool::new(false));
        let sent_2 = Arc::new(AtomicBool::new(false));

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/ws",
                    get({
                        let accepts = accepts.clone();
                        move |upgrade: WebSocketUpgrade| {
                            let accepts = accepts.clone();
                            async move {
                                upgrade.on_upgrade(move |socket| ws_deaf_serve_hello_only(socket, accepts))
                            }
                        }
                    }),
                )
                .route(
                    "/msg/",
                    get({
                        let stage_rx = stage_rx.clone();
                        let sent_1 = sent_1.clone();
                        let sent_2 = sent_2.clone();
                        move || {
                            let mut stage_rx = stage_rx.clone();
                            let sent_1 = sent_1.clone();
                            let sent_2 = sent_2.clone();
                            async move {
                                let _ = stage_rx.wait_for(|v| *v >= 1).await;
                                let cur = *stage_rx.borrow();
                                if cur >= 2 && !sent_2.swap(true, Ordering::AcqRel) {
                                    ws_deaf_enc(json!({
                                        "lastActionId": "102",
                                        "msgs": [{
                                            "msgId": "m-deaf-cd-2",
                                            "uidFrom": "peer-1",
                                            "idTo": "fake-own",
                                            "content": "tin-2",
                                            "ts": (crate::auth::now() - 1.0) * 1000.0
                                        }]
                                    }))
                                } else if cur >= 1 && !sent_1.swap(true, Ordering::AcqRel) {
                                    ws_deaf_enc(json!({
                                        "lastActionId": "101",
                                        "msgs": [{
                                            "msgId": "m-deaf-cd-1",
                                            "uidFrom": "peer-1",
                                            "idTo": "fake-own",
                                            "content": "tin-1",
                                            "ts": (crate::auth::now() - 2.0) * 1000.0
                                        }]
                                    }))
                                } else {
                                    ws_deaf_enc(json!({
                                        "lastActionId": if cur >= 2 { "102" } else { "101" },
                                        "msgs": []
                                    }))
                                }
                            }
                        }
                    }),
                ),
        )
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000"),
                ("ZALO_PC_POLL_BACKOFF_MS", "10"),
                ("ZALO_PC_POLL_MAX_BACKOFF_MS", "20"),
            ])
            .unwrap();
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)],
        }))
        .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_check_interval = Duration::ZERO;
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(accepts.load(Ordering::Acquire) == 1
                && receive.status()["ws"]["state"] == "connected")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let _ = stage_tx.send(1_usize);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !(accepts.load(Ordering::Acquire) == 2
                && receive.status()["ws"]["state"] == "connected"
                && receive.status()["ws"]["deaf_reconnects"] == 1)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let _ = stage_tx.send(2_usize);

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let has_msg2 = receive
                    .ingress
                    .store
                    .history("user", "peer-1", 10, 0, None)
                    .unwrap()
                    .0
                    .iter()
                    .any(|m| m["id"] == "m-deaf-cd-2");
                let has_cooldown_log = std::fs::read_to_string(root.0.join("calltrace/_chung.log"))
                    .is_ok_and(|s| s.contains("reason=cooldown"));
                if has_msg2 && has_cooldown_log {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(150)).await;
        let st = receive.status();
        assert_eq!(accepts.load(Ordering::Acquire), 2, "{st}");
        assert_eq!(st["ws"]["deaf_reconnects"], 1, "{st}");

        let general_log = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap();
        assert!(general_log.contains("stage=ws_deaf"), "{general_log}");
        assert!(general_log.contains("action=skip"), "{general_log}");
        assert!(general_log.contains("reason=cooldown"), "{general_log}");
        assert!(general_log.contains("cooldown_s=30"), "{general_log}");
        assert!(general_log.contains("cooldown_rem_s="), "{general_log}");

        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_deaf_silence_on_both_paths_does_not_reconnect_but_silent_ws_with_poll_activity_does() {
        use axum::extract::ws::WebSocketUpgrade;
        use tokio::sync::watch;

        let root = Fixture::new();
        let accepts = Arc::new(AtomicUsize::new(0));
        let (poll_tx, poll_rx) = watch::channel(false);
        let trigger_new_data = Arc::new(AtomicBool::new(false));

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/ws",
                    get({
                        let accepts = accepts.clone();
                        move |upgrade: WebSocketUpgrade| {
                            let accepts = accepts.clone();
                            async move {
                                upgrade.on_upgrade(move |socket| ws_deaf_serve_hello_only(socket, accepts))
                            }
                        }
                    }),
                )
                .route(
                    "/msg/",
                    get({
                        let poll_rx = poll_rx.clone();
                        let trigger_new_data = trigger_new_data.clone();
                        move || {
                            let mut poll_rx = poll_rx.clone();
                            let trigger_new_data = trigger_new_data.clone();
                            async move {
                                let _ = poll_rx.wait_for(|v| *v).await;
                                if trigger_new_data.load(Ordering::Acquire) {
                                    ws_deaf_enc(json!({"lastActionId": "9001", "msgs": []}))
                                } else {
                                    ws_deaf_enc(json!({"msgs": []}))
                                }
                            }
                        }
                    }),
                ),
        )
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000"),
                ("ZALO_PC_POLL_BACKOFF_MS", "10"),
                ("ZALO_PC_POLL_MAX_BACKOFF_MS", "20"),
            ])
            .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_silent = Duration::from_millis(80);
        settings.ws_deaf_cooldown = Duration::from_secs(30);
        // Cô lập đường dẫn ws_silent_poll_active của handle_poll_batch khỏi watchdog nền.
        settings.ws_deaf_check_interval = Duration::ZERO;
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "poll_msg_urls": [format!("http://{}/msg", fake.addr)],
        }))
        .unwrap();
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(accepts.load(Ordering::Acquire) == 1
                && receive.status()["ws"]["state"] == "connected")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let _ = poll_tx.send(true);

        tokio::time::timeout(Duration::from_secs(5), async {
            while receive.msg.lock().unwrap().polls < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;

        let mid_st = receive.status();
        assert_eq!(accepts.load(Ordering::Acquire), 1, "{mid_st}");
        assert_eq!(mid_st["ws"]["deaf_reconnects"], 0, "{mid_st}");
        let general_path = root.0.join("calltrace/_chung.log");
        if general_path.exists() {
            let log = std::fs::read_to_string(&general_path).unwrap();
            assert!(!log.contains("stage=ws_deaf"), "{log}");
        }

        trigger_new_data.store(true, Ordering::Release);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !(accepts.load(Ordering::Acquire) >= 2
                && receive.status()["ws"]["deaf_reconnects"].as_u64().unwrap_or(0) >= 1)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let end_st = receive.status();
        assert_eq!(end_st["ws"]["deaf_reconnects"], 1, "{end_st}");
        let general_log = std::fs::read_to_string(general_path).unwrap();
        assert!(general_log.contains("stage=ws_deaf"), "{general_log}");
        assert!(general_log.contains("source=msg_poll"), "{general_log}");
        assert!(general_log.contains("event_kind=poll_data"), "{general_log}");
        assert!(general_log.contains("action=reconnect"), "{general_log}");
        assert!(general_log.contains("reason=ws_silent_poll_active"), "{general_log}");

        receive.stop();
    }

    #[tokio::test]
    async fn ws_deaf_proactive_watchdog_reconnects_on_silence_with_fake_clock() {
        let root = Fixture::new();
        let receive = ws_deaf_test_receive(&root);
        assert_eq!(receive.coordinator.ws_deaf_silent, Duration::from_secs(150));

        {
            let mut ws = receive.ws.lock().unwrap();
            ws.state = "connected";
            ws.connected_at = Some(1000.0);
            ws.last_event_at = None;
        }
        let gen1 = receive.coordinator.ws_resync.next_connection();
        let t0 = Instant::now();

        assert!(!receive.coordinator.ws_suspected_deaf_at(1074.0));
        assert!(receive.coordinator.ws_suspected_deaf_at(1075.0));

        assert!(
            !receive
                .coordinator
                .check_ws_deaf_silence_at(1149.0, t0 + Duration::from_secs(149))
        );
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 0);
        assert!(!receive.coordinator.ws_resync.is_stale(gen1));

        assert!(
            receive
                .coordinator
                .check_ws_deaf_silence_at(1150.0, t0 + Duration::from_secs(150))
        );
        assert!(receive.coordinator.ws_resync.is_stale(gen1));
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 1);

        let log = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap();
        assert!(log.contains("source=watchdog"), "{log}");
        assert!(log.contains("event_kind=silence"), "{log}");
        assert!(log.contains("action=reconnect"), "{log}");
        assert!(log.contains("reason=ws_silent_timeout"), "{log}");
        assert!(log.contains("silent_limit_s=150"), "{log}");

        let gen2 = receive.coordinator.ws_resync.next_connection();
        {
            let mut ws = receive.ws.lock().unwrap();
            ws.state = "connected";
            ws.connected_at = Some(1150.0);
        }
        assert!(
            !receive
                .coordinator
                .check_ws_deaf_silence_at(1310.0, t0 + Duration::from_secs(160))
        );
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 1);
        assert!(!receive.coordinator.ws_resync.is_stale(gen2));

        let log_after = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap();
        assert!(log_after.contains("reason=cooldown"), "{log_after}");

        receive.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ws_deaf_proactive_watchdog_worker_reconnects_silent_ws_without_poll_activity() {
        use axum::extract::ws::WebSocketUpgrade;

        let root = Fixture::new();
        let accepts = Arc::new(AtomicUsize::new(0));

        let fake = FakeZalo::spawn(Router::new().route(
            "/ws",
            get({
                let accepts = accepts.clone();
                move |upgrade: WebSocketUpgrade| {
                    let accepts = accepts.clone();
                    async move {
                        upgrade.on_upgrade(move |socket| ws_deaf_serve_hello_only(socket, accepts))
                    }
                }
            }),
        ))
        .await;

        let config = root
            .config(&[
                ("ZALO_PC_WS", "1"),
                ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000"),
            ])
            .unwrap();
        let mut settings = Settings::from_config(&config);
        settings.ws_deaf_silent = Duration::from_millis(80);
        settings.ws_deaf_check_interval = Duration::from_millis(20);
        settings.ws_deaf_cooldown = Duration::from_secs(30);
        let session: Session = serde_json::from_value(json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": KEY,
            "device_id": "fake-dev",
            "client": "pc",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
        }))
        .unwrap();
        let receive = Receive::start(
            &settings,
            &session,
            ZaloEndpoints::loopback(fake.addr),
            (24, 697),
            Webhooks::open(&root.0, &json!({})),
            Arc::new(EventHub::default()),
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while !(accepts.load(Ordering::Acquire) >= 2
                && receive.status()["ws"]["deaf_reconnects"].as_u64().unwrap_or(0) >= 1)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let general_log = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap();
        assert!(general_log.contains("stage=ws_deaf"), "{general_log}");
        assert!(general_log.contains("source=watchdog"), "{general_log}");
        assert!(general_log.contains("reason=ws_silent_timeout"), "{general_log}");
        assert!(general_log.contains("action=reconnect"), "{general_log}");

        receive.stop();
    }

    #[tokio::test]
    async fn ws_deaf_incoming_call_during_cooldown_bypasses_cooldown_and_processes_immediately() {
        let root = Fixture::new();
        let receive = ws_deaf_test_receive(&root);
        let t0 = Instant::now();
        let base_now = 2000.0;

        let init_stats = receive
            .ingress
            .handle_from_with_stats(
                json!({
                    "msgs": [{
                        "msgId": "m-cd-init",
                        "uidFrom": "peer-1",
                        "idTo": "fake-own",
                        "content": "tin-1",
                        "ts": 1700000100000_i64
                    }]
                }),
                "msg_poll",
            )
            .await
            .unwrap();
        assert!(receive.coordinator.handle_poll_batch_at(
            poll::PollBatchInfo {
                via: "msg_poll",
                stats: init_stats,
                cursor_advanced: true,
            },
            base_now,
            t0,
        ));
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 1);

        let gen2 = receive.coordinator.ws_resync.next_connection();
        {
            let mut ws = receive.ws.lock().unwrap();
            ws.state = "connected";
            ws.connected_at = Some(base_now);
        }

        let cd_msg_stats = receive
            .ingress
            .handle_from_with_stats(
                json!({
                    "msgs": [{
                        "msgId": "m-still-cooldown",
                        "uidFrom": "peer-1",
                        "idTo": "fake-own",
                        "content": "tin-2",
                        "ts": 1700000101000_i64
                    }]
                }),
                "msg_poll",
            )
            .await
            .unwrap();
        assert!(!receive.coordinator.handle_poll_batch_at(
            poll::PollBatchInfo {
                via: "msg_poll",
                stats: cd_msg_stats,
                cursor_advanced: true,
            },
            base_now + 15.0,
            t0 + Duration::from_secs(15),
        ));
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 1);

        let call_stats = receive
            .ingress
            .handle_from_with_stats(
                json!({
                    "controls": [{
                        "content": {
                            "act_type": "voip",
                            "data": {
                                "act": "request",
                                "callId": 82001,
                                "callerId": "peer-call-cd",
                                "callType": 0,
                                "ts": (crate::auth::now() - 1.0) * 1000.0
                            }
                        }
                    }]
                }),
                "ctrl_poll",
            )
            .await
            .unwrap();
        assert_eq!(receive.calls.store.find(82001).unwrap().status, "incoming");
        assert!(receive.coordinator.handle_poll_batch_at(
            poll::PollBatchInfo {
                via: "ctrl_poll",
                stats: call_stats,
                cursor_advanced: true,
            },
            base_now + 15.0,
            t0 + Duration::from_secs(15),
        ));
        assert!(receive.coordinator.ws_resync.is_stale(gen2));
        assert_eq!(receive.status()["ws"]["deaf_reconnects"], 2);

        let call_log = std::fs::read_to_string(root.0.join("calltrace/82001.log")).unwrap();
        assert!(call_log.contains("stage=ws_deaf"), "{call_log}");
        assert!(call_log.contains("source=ctrl_poll"), "{call_log}");
        assert!(call_log.contains("event_kind=call"), "{call_log}");
        assert!(call_log.contains("action=reconnect"), "{call_log}");
        assert!(call_log.contains("reason=poll_before_ws"), "{call_log}");
        assert!(call_log.contains("cooldown_bypass=true"), "{call_log}");
        assert!(!call_log.contains("action=skip"), "{call_log}");
        assert!(!call_log.contains("reason=cooldown"), "{call_log}");

        receive.stop();
    }
}
