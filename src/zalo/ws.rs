//! Codec và vòng nghe viết lại theo ws_events.py/ws_listener.py; không ghi payload.
use std::{
    collections::BTreeMap,
    io::Read,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    time::Duration,
};

use aes::{Aes128, Aes192, Aes256};
use aes_gcm::{AesGcm, aead::{Aead, KeyInit, Payload, consts::U16}};
use base64::{Engine as _, engine::general_purpose::{STANDARD, STANDARD_NO_PAD}};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream, sync::{mpsc, watch}, time::{Instant, timeout}};
use tokio_tungstenite::{client_async_tls_with_config, tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig}};

use super::http::{Error as HttpError, ZaloEndpoints};

pub const DEFAULT_PING_SECONDS: u64 = 60;
pub const MAX_PAYLOAD: usize = 2 * 1024 * 1024;
/// Trần hàng đợi khung gửi đi (ack đồng bộ…); đầy thì `try_send` bỏ khung thay vì tích tụ vô hạn trong RAM.
pub const OUTBOUND_CAPACITY: usize = 64;
/// Trần số loại cmd khác nhau được đếm trong Status.counts (cmd do máy chủ gửi, kiểu u16) — không để map phình theo dữ liệu bên ngoài.
const MAX_COUNTED_CMDS: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Frame, Encoding, Key, Decrypt, Inflate, TooLarge, Network, HelloTimeout, PongTimeout, Duplicate, Kicked, Target, Resync }

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Không đưa lỗi TLS/WS gốc (có thể chứa URL/header/payload) vào trạng thái.
        f.write_str(match self {
            Self::Frame => "khung_ws_khong_hop_le", Self::Encoding => "ma_ws_khong_hop_le",
            Self::Key => "khoa_ws_khong_hop_le", Self::Decrypt => "khong_giai_ma_duoc_ws",
            Self::Inflate => "khong_giai_nen_duoc_ws", Self::TooLarge => "khung_ws_qua_lon",
            Self::Network => "loi_ket_noi_ws", Self::HelloTimeout => "ws_thieu_hello",
            Self::PongTimeout => "ws_thieu_pong", Self::Duplicate => "ws_trung_ket_noi",
            Self::Kicked => "ws_bi_da", Self::Target => "url_zalo_bi_chan",
            Self::Resync => "ws_dong_bo_lai",
        })
    }
}

#[derive(Clone)]
pub struct ResyncSignal {
    next_seq: Arc<AtomicU64>,
    active_gen: Arc<AtomicU64>,
    stale_tx: Arc<watch::Sender<u64>>,
    _keep_rx: Arc<watch::Receiver<u64>>,
}

impl Default for ResyncSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl ResyncSignal {
    pub fn new() -> Self {
        let (tx, rx) = watch::channel(0u64);
        Self {
            next_seq: Arc::new(AtomicU64::new(0)),
            active_gen: Arc::new(AtomicU64::new(0)),
            stale_tx: Arc::new(tx),
            _keep_rx: Arc::new(rx),
        }
    }

    pub fn request_through(&self, conn_gen: u64) {
        self.stale_tx.send_if_modified(|cur| {
            if conn_gen > *cur {
                *cur = conn_gen;
                true
            } else {
                false
            }
        });
    }

    pub fn request_current(&self) {
        let current = self.active_gen.load(Ordering::Acquire);
        if current > 0 {
            self.request_through(current);
        }
    }

    pub fn request_current_if_active(&self) -> bool {
        let current = self.active_gen.load(Ordering::Acquire);
        if current == 0 {
            return false;
        }
        self.stale_tx.send_if_modified(|cur| {
            if current > *cur {
                *cur = current;
                true
            } else {
                false
            }
        })
    }

    pub fn next_connection(&self) -> u64 {
        let next = self.next_seq.fetch_add(1, Ordering::AcqRel).saturating_add(1);
        self.active_gen.store(next, Ordering::Release);
        next
    }

    pub fn clear_active(&self, conn_gen: u64) {
        let _ = self
            .active_gen
            .compare_exchange(conn_gen, 0, Ordering::AcqRel, Ordering::Acquire);
    }

    pub fn is_stale(&self, conn_gen: u64) -> bool {
        *self.stale_tx.borrow() >= conn_gen
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.stale_tx.subscribe()
    }
}

pub fn encode(cmd: u16, sub: u8, body: &Value) -> Vec<u8> {
    let mut out = vec![1, cmd as u8, (cmd >> 8) as u8, sub];
    out.extend(serde_json::to_vec(body).unwrap());
    out
}

pub fn parse(raw: &[u8]) -> Result<(u16, u8, Value), Error> {
    if raw.len() > MAX_PAYLOAD { return Err(Error::TooLarge); }
    if raw.len() < 4 || raw[0] != 1 { return Err(Error::Frame); }
    let body = if raw.len() == 4 { Value::Null } else { serde_json::from_slice(&raw[4..]).map_err(|_| Error::Frame)? };
    Ok((u16::from_le_bytes([raw[1], raw[2]]), raw[3], body))
}

fn b64(text: &str) -> Result<Vec<u8>, Error> {
    let text = text.trim();
    STANDARD.decode(text).or_else(|_| STANDARD_NO_PAD.decode(text.trim_end_matches('='))).map_err(|_| Error::Encoding)
}

fn inflate(raw: &[u8]) -> Result<Vec<u8>, Error> {
    let readers: [Box<dyn Read + '_>; 3] = [
        Box::new(flate2::read::ZlibDecoder::new(raw)), Box::new(flate2::read::GzDecoder::new(raw)),
        Box::new(flate2::read::DeflateDecoder::new(raw)),
    ];
    for reader in readers {
        let mut out = Vec::new();
        let result = reader.take(MAX_PAYLOAD as u64 + 1).read_to_end(&mut out);
        if out.len() > MAX_PAYLOAD { return Err(Error::TooLarge); }
        if result.is_ok() { return Ok(out); }
    }
    Err(Error::Inflate)
}

pub fn decode(body: &Value, key: Option<&[u8]>) -> Result<Value, Error> {
    let data = body["data"].as_str().ok_or(Error::Frame)?;
    if data.len() > MAX_PAYLOAD { return Err(Error::TooLarge); }
    let enc = body["encrypt"].as_u64().filter(|n| *n <= 3).ok_or(Error::Encoding)?;
    let mut bytes = if enc == 0 { data.as_bytes().to_vec() } else {
        let text = if enc == 1 { data.to_owned() } else {
            percent_encoding::percent_decode_str(data).decode_utf8().map_err(|_| Error::Encoding)?.into_owned()
        };
        b64(&text)?
    };
    if matches!(enc, 2 | 3) {
        let key = key.ok_or(Error::Key)?;
        if bytes.len() < 48 { return Err(Error::Decrypt); }
        let iv = aes_gcm::Nonce::<U16>::from_slice(&bytes[..16]);
        let payload = Payload { aad: &bytes[16..32], msg: &bytes[32..] };
        macro_rules! decrypt { ($aes:ty) => {
            AesGcm::<$aes, U16>::new_from_slice(key).map_err(|_| Error::Key)?.decrypt(iv, payload).map_err(|_| Error::Decrypt)?
        }; }
        bytes = match key.len() { 16 => decrypt!(Aes128), 24 => decrypt!(Aes192), 32 => decrypt!(Aes256), _ => return Err(Error::Key) };
    }
    if matches!(enc, 1 | 2) { bytes = inflate(&bytes)?; }
    serde_json::from_slice(&bytes).map_err(|_| Error::Encoding)
}

#[derive(Clone)]
pub struct Options {
    pub urls: Vec<String>, pub cookie: String, pub user_agent: String, pub identity: (i64, i64),
    pub ping: Duration, pub hello: Duration, pub standdown: Duration, pub backoff: Duration,
    pub max_backoff: Duration, pub retries: usize,
}

impl Options {
    pub fn new(urls: Vec<String>, cookie: String, user_agent: String, identity: (i64, i64), ping: Duration) -> Self {
        Self { urls, cookie, user_agent, identity, ping, hello: Duration::from_secs(20),
            standdown: Duration::from_secs(1800), backoff: Duration::from_secs(5),
            max_backoff: Duration::from_secs(60), retries: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CloseInfo {
    pub code: u16,
    pub reason: String,
    pub at: f64,
}

fn sanitize_reason(raw: &str) -> String {
    raw.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(60)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub struct Status {
    pub state: &'static str,
    pub reconnects: usize,
    pub duplicates: usize,
    pub(crate) duplicate_limit_reached: bool,
    pub decode_errors: usize,
    pub events: usize,
    pub last_error: String,
    pub counts: BTreeMap<u16, usize>,
    pub routed_sync: usize,
    pub routed_ctrl: usize,
    pub connected_at: Option<f64>,
    pub last_rx: Option<f64>,
    pub last_pong: Option<f64>,
    pub last_event_at: Option<f64>,
    pub last_close: Option<CloseInfo>,
    pub ping_seconds: f64,
    pub kicked: bool,
    pub heartbeats: u64,
    pub deaf_reconnects: usize,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            state: "idle",
            reconnects: 0,
            duplicates: 0,
            duplicate_limit_reached: false,
            decode_errors: 0,
            events: 0,
            last_error: String::new(),
            counts: BTreeMap::new(),
            routed_sync: 0,
            routed_ctrl: 0,
            connected_at: None,
            last_rx: None,
            last_pong: None,
            last_event_at: None,
            last_close: None,
            ping_seconds: DEFAULT_PING_SECONDS as f64,
            kicked: false,
            heartbeats: 0,
            deaf_reconnects: 0,
        }
    }
}

impl Status {
    pub fn active(&self) -> bool {
        if self.state != "connected" {
            return false;
        }
        let latest = match (self.last_pong, self.last_rx) {
            (Some(a), Some(b)) => a.max(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => return false,
        };
        let window = (self.ping_seconds * 2.5).max(5.0);
        (crate::auth::now() - latest) < window
    }

    pub fn last_event_ago_at(&self, now: f64) -> Option<u64> {
        self.last_event_at.map(|t| (now - t).max(0.0) as u64)
    }

    /// Seconds of silence on the CURRENT connected WS session: measured from max(connected_at, last_event_at),
    /// so reconnecting resets the silence clock without erasing historical last_event_at.
    pub fn current_silence_secs(&self, now: f64) -> Option<f64> {
        if self.state != "connected" {
            return None;
        }
        let anchor = match (self.connected_at, self.last_event_at) {
            (Some(c), Some(e)) => c.max(e),
            (Some(c), None) => c,
            (None, _) => return None,
        };
        Some((now - anchor).max(0.0))
    }

    pub fn to_status_json(&self) -> Value {
        let now = crate::auth::now();
        let mut events_map = serde_json::Map::new();
        for (cmd, count) in &self.counts {
            events_map.insert(cmd.to_string(), json!(count));
        }
        let connected_for = if self.state == "connected" {
            self.connected_at.map(|t| (now - t).max(0.0) as u64).unwrap_or(0)
        } else {
            0
        };
        let last_event_ago = self.last_event_ago_at(now);
        json!({
            "state": self.state,
            "active": self.active(),
            "connected_for": connected_for,
            "events": Value::Object(events_map),
            "events_total": self.events,
            "routed": { "sync": self.routed_sync, "ctrl": self.routed_ctrl },
            "decode_errors": self.decode_errors,
            "reconnects": self.reconnects,
            "deaf_reconnects": self.deaf_reconnects,
            "duplicates": self.duplicates,
            "kicked": self.kicked,
            "last_close": self.last_close,
            "last_error": self.last_error,
            "last_event_ago": last_event_ago,
            "ping_seconds": self.ping_seconds,
        })
    }

    pub fn off_json(ping_seconds: f64) -> Value {
        Self { state: "off", ping_seconds, ..Self::default() }.to_status_json()
    }
}

impl Serialize for Status {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_status_json().serialize(serializer)
    }
}

struct StateHook<F> {
    last: Mutex<&'static str>,
    callback: F,
}

impl<F: Fn(&'static str, &str) + Send + Sync> StateHook<F> {
    fn notify(&self, state: &'static str, note: &str) {
        let changed = {
            let mut last = self.last.lock().unwrap();
            if *last == state && state != "disabled" {
                false
            } else {
                *last = state;
                true
            }
        };
        // Nhật ký chẩn đoán KẾT NỐI (bản Rust trước đây không ghi gì: tin ngừng về mà không biết WebSocket đứt lúc nào). Chỉ ghi lúc ĐỔI trạng thái,
        // kèm mã lỗi ngắn (không có URL/khoá/nội dung).
        if changed { eprintln!("[ws] {} trạng thái={state} ghi_chú={note}", crate::auth::now() as u64); }
        if changed {
            (self.callback)(state, note);
        }
    }
}

pub async fn listen(endpoints: ZaloEndpoints, options: Options, events: mpsc::Sender<Value>, status: Arc<Mutex<Status>>) {
    listen_with_hooks(endpoints, options, events, status, |_, _| {}).await;
}

pub async fn listen_with_hooks<F>(
    endpoints: ZaloEndpoints,
    options: Options,
    events: mpsc::Sender<Value>,
    status: Arc<Mutex<Status>>,
    on_state: F,
) where
    F: Fn(&'static str, &str) + Send + Sync + 'static,
{
    listen_with_outbound(endpoints, options, events, status, None, on_state).await;
}

pub async fn listen_with_outbound<F>(
    endpoints: ZaloEndpoints,
    options: Options,
    events: mpsc::Sender<Value>,
    status: Arc<Mutex<Status>>,
    outbound_slot: Option<Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>>,
    on_state: F,
) where
    F: Fn(&'static str, &str) + Send + Sync + 'static,
{
    listen_with_outbound_mapped(endpoints, options, events, status, outbound_slot, |v| v, on_state).await;
}

pub async fn listen_with_outbound_mapped<T, M, F>(
    endpoints: ZaloEndpoints,
    options: Options,
    events: mpsc::Sender<T>,
    status: Arc<Mutex<Status>>,
    outbound_slot: Option<Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>>,
    map_event: M,
    on_state: F,
) where
    T: Send + 'static,
    M: Fn(Value) -> T + Send + Sync,
    F: Fn(&'static str, &str) + Send + Sync + 'static,
{
    listen_with_outbound_resync(
        endpoints,
        options,
        events,
        status,
        outbound_slot,
        None,
        |_| (),
        move |_, v, _| map_event(v),
        on_state,
    )
    .await;
}

pub async fn listen_with_outbound_resync<T, S, Init, M, F>(
    endpoints: ZaloEndpoints,
    options: Options,
    events: mpsc::Sender<T>,
    status: Arc<Mutex<Status>>,
    outbound_slot: Option<Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>>,
    resync: Option<ResyncSignal>,
    init_session: Init,
    map_event: M,
    on_state: F,
) where
    T: Send + 'static,
    S: Send + Sync,
    Init: Fn(u64) -> S + Send + Sync,
    M: Fn(&S, Value, f64) -> T + Send + Sync,
    F: Fn(&'static str, &str) + Send + Sync + 'static,
{
    status.lock().unwrap().ping_seconds = options.ping.as_secs_f64();
    let hook = StateHook { last: Mutex::new("idle"), callback: on_state };
    if options.urls.is_empty() {
        status.lock().unwrap().state = "disabled";
        hook.notify("disabled", "khong co dia chi ws");
        return;
    }
    struct ActiveConnGuard<'a>(Option<&'a ResyncSignal>, u64);
    impl Drop for ActiveConnGuard<'_> {
        fn drop(&mut self) {
            if let Some(sig) = self.0 {
                sig.clear_active(self.1);
            }
        }
    }

    let mut attempt = 0;
    let mut index = 0;
    let mut duplicates = 0;
    let mut conn_gen: u64 = 0;
    loop {
        if events.is_closed() {
            status.lock().unwrap().state = "disabled";
            hook.notify("disabled", "kenh_nhan_da_dong");
            return;
        }
        conn_gen = if let Some(sig) = &resync {
            sig.next_connection()
        } else {
            conn_gen.saturating_add(1)
        };
        let _active_guard = ActiveConnGuard(resync.as_ref(), conn_gen);
        let session_ctx = init_session(conn_gen);
        status.lock().unwrap().state = "connecting";
        hook.notify("connecting", "");
        let began = Instant::now();
        let result = connection_with_outbound(
            &endpoints,
            &options,
            &options.urls[index % options.urls.len()],
            &events,
            &status,
            &hook,
            outbound_slot.clone(),
            conn_gen,
            resync.as_ref(),
            &session_ctx,
            &map_event,
        )
        .await;
        drop(_active_guard);
        if events.is_closed() {
            status.lock().unwrap().state = "disabled";
            hook.notify("disabled", "kenh_nhan_da_dong");
            return;
        }
        if matches!(result, Err(Error::Resync)) {
            duplicates = 0;
            {
                let mut state = status.lock().unwrap();
                state.state = "connecting";
                state.reconnects += 1;
                state.last_error = Error::Resync.to_string();
            }
            index = index.wrapping_add(1);
            continue;
        }
        let error = result.err().unwrap_or(Error::Network);
        let err_text = error.to_string();
        { let mut state = status.lock().unwrap(); state.last_error = err_text.clone(); }
        let delay = match error {
            Error::Kicked => {
                {
                    let mut state = status.lock().unwrap();
                    state.state = "disabled";
                    state.kicked = true;
                }
                hook.notify("disabled", "bi da (3003)");
                return;
            }
            Error::Duplicate => {
                duplicates += 1;
                let reached_limit = {
                    let mut state = status.lock().unwrap();
                    state.duplicates += 1;
                    if duplicates >= 3 {
                        state.state = "disabled";
                        state.duplicate_limit_reached = true;
                        true
                    } else {
                        state.state = "standdown";
                        false
                    }
                };
                if reached_limit {
                    hook.notify("disabled", "bi trung ket noi");
                    return;
                }
                hook.notify("standdown", "co ket noi khac");
                options.standdown
            }
            _ => {
                duplicates = 0;
                if began.elapsed() >= Duration::from_secs(120) { attempt = 0; }
                attempt += 1;
                let exhausted = {
                    let mut state = status.lock().unwrap();
                    if options.retries > 0 && attempt >= options.retries {
                        state.state = "disabled";
                        true
                    } else {
                        state.state = "backoff";
                        state.reconnects += 1;
                        index += 1;
                        false
                    }
                };
                if exhausted {
                    hook.notify("disabled", &err_text);
                    return;
                }
                hook.notify("backoff", &err_text);
                options.backoff.saturating_mul(1u32 << (attempt - 1).min(6)).min(options.max_backoff)
            }
        };
        tokio::time::sleep(delay).await;
    }
}

/// Gói mang trạng thái «đã đọc» của chính tài khoản (đọc ở điện thoại/thiết bị khác) — cùng các khoá ingress::self_seen_events đọc.
fn carries_read_state(payload: &Value) -> bool {
    ["clearUnreads", "clearUnreadInfo"].iter().any(|k| payload.get(*k).is_some_and(|v| !v.is_null()))
        || payload["statusMap"].get("clearUnreads").is_some()
        || payload["statusMap"].as_str().is_some_and(|s| s.contains("clearUnreads"))
}

fn carries_messages(payload: &Value) -> bool {
    ["msgs", "pageMsgs", "groupMsgs"]
        .iter()
        .any(|k| payload.get(*k).and_then(Value::as_array).is_some_and(|a| !a.is_empty()))
}

fn carries_controls(payload: &Value) -> bool {
    payload
        .get("controls")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
}

fn is_mycloud_config(payload: &Value) -> bool {
    payload.get("mycloudMedia").is_some()
}

pub(crate) fn mask_id(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    let len = t.chars().count();
    if len <= 4 {
        return "*".repeat(len);
    }
    let tail: String = t.chars().skip(len - 4).collect();
    format!("…{tail}")
}

pub(crate) fn media_sync_trace_line(cmd: u16, payload: &Value, routed: bool) -> String {
    let msg_info = &payload["msgInfo"];
    let media_info = &payload["mediaInfo"];
    let text_or_dash = |v: &Value| {
        let s = super::cursor::text(v);
        if s.is_empty() { "-".to_string() } else { s }
    };
    let action = text_or_dash(&payload["action"]);
    let action_type = text_or_dash(&payload["actionType"]);
    let dest_type = text_or_dash(&msg_info["destType"]);
    let msg_type = super::cursor::text(&msg_info["msgType"]);
    let is_e2ee: u8 = if crate::ingress::is_e2ee_flag(msg_info) { 1 } else { 0 };
    let glb = mask_id(&super::cursor::text(&msg_info["glbMsgId"]));
    let cli = mask_id(&super::cursor::text(&msg_info["cliMsgId"]));
    let ts_raw = super::cursor::text(&msg_info["ts"]);
    let ts = if ts_raw.is_empty() { text_or_dash(&payload["ts"]) } else { ts_raw };
    let size = text_or_dash(&media_info["mediaSize"]);
    let routed_num: u8 = if routed { 1 } else { 0 };
    format!("[ws] media_sync cmd={cmd} action={action} actionType={action_type} destType={dest_type} msgType={msg_type:?} isE2EE={is_e2ee} glb={glb:?} cli={cli:?} ts={ts} size={size} routed={routed_num}")
}

pub(crate) fn should_log_unknown_structure(payload: &Value) -> bool {
    !(carries_read_state(payload)
        || carries_messages(payload)
        || carries_controls(payload)
        || crate::ingress::carries_media_sync(payload)
        || is_mycloud_config(payload))
}

pub(crate) fn ws_event_payload(cmd: u16, sub: u8, decoded: &Value) -> Option<Value> {
    let raw_data = &decoded["data"];
    let parsed_str = raw_data.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
    let effective = parsed_str.as_ref().unwrap_or(raw_data);
    let mut payload = if effective.is_object() {
        effective.clone()
    } else if effective.is_array() {
        json!({"items": effective})
    } else {
        return None;
    };
    // 524 (đo thật 27/11 19:35, đọc nhóm trên điện thoại): {clearUnreads:[{idTo,isGroup,lastMsgId,ts,type}], seens, groupSeens, …}
    // 504 (đo thật 28/11 07:00:30, cùng dạng 524): {clearUnreads:[{idTo,isGroup,lastMsgId,ts,type}], delivereds, seens…} — trước đây bị bỏ qua.
    if matches!(cmd, 502 | 504 | 510 | 511 | 522 | 524 | 601 | 602 | 603 | 610 | 611 | 612)
        || carries_controls(&payload)
        || crate::ingress::carries_actionable_media_sync(&payload)
    {
        payload["_ws_cmd"] = json!(cmd);
        payload["_ws_sub"] = json!(sub);
    }
    Some(payload)
}

pub(crate) fn pong_timeout_limit(ping: Duration) -> Duration {
    ping.saturating_mul(5) / 2
}

pub(crate) fn keepalive_frame(now_ms: u64) -> Vec<u8> {
    encode(2, 1, &json!({"eventId": now_ms}))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeartbeatAction {
    Wait,
    SendKeepalive,
    PongTimeout,
}

pub(crate) struct HeartbeatTracker {
    ping: Duration,
    last_pong: Instant,
    next_ping: Instant,
}

impl HeartbeatTracker {
    pub(crate) fn new(ping: Duration, now: Instant) -> Self {
        Self {
            ping,
            last_pong: now,
            next_ping: now + ping,
        }
    }

    pub(crate) fn next_ping(&self) -> Instant {
        self.next_ping
    }

    pub(crate) fn on_hello(&mut self, now: Instant) {
        self.last_pong = now;
        self.next_ping = now + self.ping;
    }

    pub(crate) fn on_pong(&mut self, now: Instant) {
        self.last_pong = now;
    }

    pub(crate) fn poll_due(&mut self, now: Instant) -> HeartbeatAction {
        if now.saturating_duration_since(self.last_pong) >= pong_timeout_limit(self.ping) {
            return HeartbeatAction::PongTimeout;
        }
        if now < self.next_ping {
            return HeartbeatAction::Wait;
        }
        self.next_ping = now + self.ping;
        HeartbeatAction::SendKeepalive
    }
}

struct OutboundGuard(Option<Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>>);

impl Drop for OutboundGuard {
    fn drop(&mut self) {
        if let Some(slot) = &self.0 {
            *slot.lock().unwrap() = None;
        }
    }
}

async fn connect_via_proxy(proxy_url: &str, target_host: &str, target_port: u16) -> Result<TcpStream, Error> {
    let proxy = reqwest::Url::parse(proxy_url).map_err(|_| Error::Network)?;
    if proxy.scheme() != "http" {
        return Err(Error::Network);
    }
    let proxy_host = proxy.host_str().ok_or(Error::Network)?;
    let proxy_port = proxy.port_or_known_default().unwrap_or(80);
    let addrs = tokio::net::lookup_host((proxy_host, proxy_port)).await.map_err(|_| Error::Network)?;
    let mut stream = None;
    for addr in addrs {
        if let Ok(Ok(socket)) = timeout(Duration::from_secs(3), TcpStream::connect(addr)).await {
            stream = Some(socket);
            break;
        }
    }
    let mut stream = stream.ok_or(Error::Network)?;
    let target = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if !proxy.username().is_empty() || proxy.password().is_some() {
        let user = percent_encoding::percent_decode_str(proxy.username())
            .decode_utf8()
            .map_err(|_| Error::Network)?;
        let pass = percent_encoding::percent_decode_str(proxy.password().unwrap_or(""))
            .decode_utf8()
            .map_err(|_| Error::Network)?;
        let creds = STANDARD.encode(format!("{user}:{pass}"));
        req.push_str(&format!("Proxy-Authorization: Basic {creds}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.map_err(|_| Error::Network)?;

    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        if head.len() >= 8192 {
            return Err(Error::Network);
        }
        let n = stream.read(&mut byte).await.map_err(|_| Error::Network)?;
        if n == 0 {
            return Err(Error::Network);
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let line_end = head.windows(2).position(|w| w == b"\r\n").ok_or(Error::Network)?;
    let status_line = std::str::from_utf8(&head[..line_end]).map_err(|_| Error::Network)?;
    let mut parts = status_line.split_whitespace();
    let proto = parts.next().unwrap_or("");
    let status = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/") || status != "200" {
        return Err(Error::Network);
    }
    Ok(stream)
}

async fn connection<F: Fn(&'static str, &str) + Send + Sync>(
    endpoints: &ZaloEndpoints,
    options: &Options,
    base: &str,
    events: &mpsc::Sender<Value>,
    status: &Mutex<Status>,
    hook: &StateHook<F>,
) -> Result<(), Error> {
    connection_with_outbound(endpoints, options, base, events, status, hook, None, 0, None, &(), &|_, v, _| v).await
}

async fn connection_with_outbound<T, S, M, F>(
    endpoints: &ZaloEndpoints,
    options: &Options,
    base: &str,
    events: &mpsc::Sender<T>,
    status: &Mutex<Status>,
    hook: &StateHook<F>,
    outbound_slot: Option<Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>>,
    conn_gen: u64,
    resync: Option<&ResyncSignal>,
    session_ctx: &S,
    map_event: &M,
) -> Result<(), Error>
where
    T: Send + 'static,
    S: Send + Sync,
    M: Fn(&S, Value, f64) -> T + Send + Sync,
    F: Fn(&'static str, &str) + Send + Sync,
{
    let mut url = endpoints.ws_url(base).map_err(|_| Error::Target)?;
    let has_type = url.query_pairs().any(|(k, _)| k == "zpw_type");
    let has_ver = url.query_pairs().any(|(k, _)| k == "zpw_ver");
    let pairs: Vec<_> = url.query_pairs().filter(|(k, _)| k != "t").map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    url.set_query(None);
    { let mut query = url.query_pairs_mut();
      query.extend_pairs(pairs);
      if !has_type { query.append_pair("zpw_type", &options.identity.0.to_string()); }
      if !has_ver { query.append_pair("zpw_ver", &options.identity.1.to_string()); }
      query.append_pair("t", &((crate::auth::now() * 1000.0) as u64).to_string()); }
    url.set_fragment(None);
    let connect = async {
        let addresses = endpoints.ws_addresses(url.as_str()).await.map_err(|error| if error == HttpError::BlockedUrl { Error::Target } else { Error::Network })?;
        // Dùng đúng địa chỉ vừa kiểm; TLS vẫn xác minh hostname từ request.
        let stream = if let Some(proxy_url) = endpoints.active_proxy() {
            let target_host = url.host_str().ok_or(Error::Target)?;
            let target_port = url.port_or_known_default().ok_or(Error::Target)?;
            connect_via_proxy(&proxy_url, target_host, target_port).await?
        } else {
            let mut socket = None;
            for address in addresses {
                if let Ok(Ok(connected)) = timeout(Duration::from_secs(3), TcpStream::connect(address)).await {
                    socket = Some(connected);
                    break;
                }
            }
            socket.ok_or(Error::Network)?
        };
        let mut request = url.as_str().into_client_request().map_err(|_| Error::Target)?;
        for (name, value) in [("Origin", "https://chat.zalo.me"), ("Cookie", options.cookie.as_str()),
            ("User-Agent", options.user_agent.as_str()), ("Accept-Language", "vi"), ("Cache-Control", "no-cache"), ("Pragma", "no-cache")] {
            request.headers_mut().insert(tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().map_err(|_| Error::Target)?);
        }
        let config = WebSocketConfig { max_message_size: Some(MAX_PAYLOAD), max_frame_size: Some(MAX_PAYLOAD), ..WebSocketConfig::default() };
        client_async_tls_with_config(request, stream, Some(config), None).await.map_err(|_| Error::Network)
    };
    let (mut socket, _) = timeout(Duration::from_secs(10), connect).await.map_err(|_| Error::Network)??;
    if resync.is_some_and(|r| r.is_stale(conn_gen)) {
        return Err(Error::Resync);
    }
    {
        let now = crate::auth::now();
        let mut state = status.lock().unwrap();
        state.last_rx = Some(now);
        state.last_pong = Some(now);
    }
    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(OUTBOUND_CAPACITY);
    let _outbound_guard = OutboundGuard(outbound_slot.clone());
    let mut key: Option<Vec<u8>> = None;
    let hello_deadline = Instant::now() + options.hello;
    let mut tracker = HeartbeatTracker::new(options.ping, Instant::now());
    let mut resync_rx = resync.map(ResyncSignal::subscribe);
    loop {
        tokio::select! {
            biased;
            _ = async {
                if let Some(rx) = resync_rx.as_mut() {
                    let _ = rx.wait_for(|v| *v >= conn_gen).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => return Err(Error::Resync),
            _ = tokio::time::sleep_until(hello_deadline), if key.is_none() => return Err(Error::HelloTimeout),
            Some(frame) = out_rx.recv(), if key.is_some() => {
                socket.send(Message::Binary(frame)).await.map_err(|_| Error::Network)?;
            }
            _ = tokio::time::sleep_until(tracker.next_ping()), if key.is_some() => {
                match tracker.poll_due(Instant::now()) {
                    HeartbeatAction::PongTimeout => return Err(Error::PongTimeout),
                    HeartbeatAction::SendKeepalive => {
                        socket.send(Message::Ping(Vec::new())).await.map_err(|_| Error::Network)?;
                        socket.send(Message::Binary(keepalive_frame((crate::auth::now() * 1000.0) as u64))).await.map_err(|_| Error::Network)?;
                        {
                            let mut state = status.lock().unwrap();
                            state.heartbeats = state.heartbeats.saturating_add(1);
                        }
                    }
                    HeartbeatAction::Wait => {}
                }
            }
            frame = socket.next() => {
                match frame.ok_or(Error::Network)?.map_err(|_| Error::Network)? {
                    Message::Pong(_) => {
                        tracker.on_pong(Instant::now());
                        let now = crate::auth::now();
                        let mut state = status.lock().unwrap();
                        state.last_pong = Some(now);
                        state.last_rx = Some(now);
                    }
                    Message::Ping(bytes) => {
                        status.lock().unwrap().last_rx = Some(crate::auth::now());
                        socket.send(Message::Pong(bytes)).await.map_err(|_| Error::Network)?;
                    }
                    Message::Close(close) => {
                        let now = crate::auth::now();
                        let code = close.as_ref().map(|c| u16::from(c.code)).unwrap_or(1000);
                        let reason = close.as_ref().map(|c| sanitize_reason(&c.reason)).unwrap_or_default();
                        status.lock().unwrap().last_close = Some(CloseInfo { code, reason, at: now });
                        return Err(match code { 3000 => Error::Duplicate, 3003 => Error::Kicked, _ => Error::Network });
                    }
                    Message::Binary(raw) => {
                        let now = crate::auth::now();
                        status.lock().unwrap().last_rx = Some(now);
                        let (cmd, sub, body) = match parse(&raw) {
                            Ok(frame) => frame,
                            Err(_) => { status.lock().unwrap().decode_errors += 1; continue; }
                        };
                        {
                            let mut state = status.lock().unwrap();
                            if state.counts.len() < MAX_COUNTED_CMDS || state.counts.contains_key(&cmd) { *state.counts.entry(cmd).or_insert(0) += 1; }
                        }
                        // Chẩn đoán đồng bộ «đã đọc ở thiết bị khác» (27/11: mark_seen theo cmd 502/522 chưa từng thấy trong thực tế):
                        // ghi LOẠI gói (cmd/sub/cỡ), không nội dung; bỏ gói tin nhắn thường (501/521/551) và giữ kết nối (1, 2).
                        if !matches!(cmd, 1 | 2 | 501 | 521 | 551) {
                            let khoa: Vec<&str> = body.as_object().map(|o| o.keys().map(|k| k.as_str()).collect()).unwrap_or_default();
                            eprintln!("[ws] goi cmd={cmd} sub={sub} khoa={khoa:?} co={}", body.to_string().len());
                        }
                        if cmd == 3000 {
                            status.lock().unwrap().last_close = Some(CloseInfo { code: 3000, reason: "cmd_3000".into(), at: now });
                            return Err(Error::Duplicate);
                        }
                        if cmd == 3003 {
                            status.lock().unwrap().last_close = Some(CloseInfo { code: 3003, reason: "cmd_3003".into(), at: now });
                            return Err(Error::Kicked);
                        }
                        if (cmd, sub) == (1, 1) {
                            let decoded = b64(body["key"].as_str().ok_or(Error::Key)?)?;
                            if !matches!(decoded.len(), 16 | 24 | 32) { return Err(Error::Key); }
                            key = Some(decoded);
                            if let Some(slot) = &outbound_slot {
                                *slot.lock().unwrap() = Some(out_tx.clone());
                            }
                            tracker.on_hello(Instant::now());
                            {
                                let mut state = status.lock().unwrap();
                                state.state = "connected";
                                state.connected_at = Some(now);
                                state.last_rx = Some(now);
                                state.last_pong = Some(now);
                                state.last_error.clear();
                                state.kicked = false;
                            }
                            hook.notify("connected", "");
                        } else if cmd == 2 {
                            tracker.on_pong(Instant::now());
                            status.lock().unwrap().last_pong = Some(now);
                        } else if matches!(cmd, 501 | 502 | 504 | 510 | 511 | 521 | 522 | 524 | 551 | 601 | 602 | 603 | 610 | 611 | 612) {
                            match decode(&body, key.as_deref()) {
                                Ok(decoded) => {
                                    if let Some(payload) = ws_event_payload(cmd, sub, &decoded) {
                                        status.lock().unwrap().last_event_at = Some(now);
                                        events.send(map_event(session_ctx, payload, now)).await.map_err(|_| Error::Network)?;
                                        let mut state = status.lock().unwrap();
                                        state.events += 1;
                                        if matches!(cmd, 501 | 510 | 511 | 551 | 521) {
                                            state.routed_sync += 1;
                                        } else {
                                            state.routed_ctrl += 1;
                                        }
                                    } else {
                                        status.lock().unwrap().decode_errors += 1;
                                    }
                                }
                                _ => status.lock().unwrap().decode_errors += 1,
                            }
                        } else if !matches!(cmd, 1 | 2) {
                            // Định tuyến THEO NỘI DUNG, không theo số cmd: Zalo báo «đã đọc ở thiết bị khác» qua nhiều số gói
                            // (đo thật 28/11: 524, 504, rồi 613) và đồng bộ media/ảnh (620, …) tuỳ thuộc cấu trúc nội dung.
                            if let Ok(decoded) = decode(&body, key.as_deref()) {
                                if let Some(payload) = ws_event_payload(cmd, sub, &decoded) {
                                    let is_media_sync = crate::ingress::carries_media_sync(&payload);
                                    let route_media_sync = is_media_sync && crate::ingress::carries_actionable_media_sync(&payload);
                                    if is_media_sync {
                                        eprintln!("{}", media_sync_trace_line(cmd, &payload, route_media_sync));
                                    } else if should_log_unknown_structure(&payload) {
                                        eprintln!("[ws] cau_truc cmd={cmd} {}", cau_truc(&decoded, 0));
                                    }
                                    if carries_read_state(&payload)
                                        || carries_messages(&payload)
                                        || carries_controls(&payload)
                                        || route_media_sync
                                    {
                                        let is_msg = carries_messages(&payload) || route_media_sync;
                                        status.lock().unwrap().last_event_at = Some(now);
                                        events.send(map_event(session_ctx, payload, now)).await.map_err(|_| Error::Network)?;
                                        let mut state = status.lock().unwrap();
                                        state.events += 1;
                                        if is_msg {
                                            state.routed_sync += 1;
                                        } else {
                                            state.routed_ctrl += 1;
                                        }
                                    }
                                } else {
                                    eprintln!("[ws] cau_truc cmd={cmd} {}", cau_truc(&decoded, 0));
                                }
                            }
                        }
                    }
                    _ => (),
                }
            }
        }
    }
}

/// Mô tả cấu trúc JSON để chẩn đoán: tên khoá + kiểu; chuỗi chỉ ghi khi là trường loại hành động (act, act_type, type, cmd, …) và ngắn.
pub(crate) fn cau_truc(v: &Value, sau: usize) -> String {
    const LOAI: [&str; 8] = ["act", "act_type", "action", "type", "cmd", "event", "msgType", "actType"];
    if sau > 3 { return "…".into(); }
    match v {
        Value::Object(o) => format!("{{{}}}", o.iter().take(14).map(|(k, x)| match x {
            Value::String(t) if LOAI.contains(&k.as_str()) && t.len() <= 32 => format!("{k}={t:?}"),
            Value::String(t) if t.trim_start().starts_with('{') || t.trim_start().starts_with('[') =>
                serde_json::from_str::<Value>(t).map(|j| format!("{k}:json{}", cau_truc(&j, sau + 1))).unwrap_or_else(|_| format!("{k}:str")),
            _ => format!("{k}:{}", cau_truc(x, sau + 1)),
        }).collect::<Vec<_>>().join(",")),
        Value::Array(a) => format!("[{}×{}]", a.len(), a.first().map(|x| cau_truc(x, sau + 1)).unwrap_or_default()),
        Value::String(_) => "str".into(), Value::Number(_) => "num".into(), Value::Bool(_) => "bool".into(), Value::Null => "null".into(),
    }
}

#[cfg(test)]
mod tests;
