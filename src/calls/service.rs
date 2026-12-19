use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicU32, AtomicU64, Ordering}}, time::{Duration, Instant}};

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::{CallRole, CallStore, MediaEvent, MediaOptions, MediaTransport, RelayInfo, answer_mode::AnswerModes, trace::{self, CallTrace}};
use crate::{events::EventHub, webhooks::Webhooks, zalo::{chat::{self, Chat}, contacts::{self, ContactBook}}};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoViewError { NoLiveCall, NoVideo, TooManyViewers }

const CODEC: &str = "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]";
const MAX_INCOMING_AGE: f64 = 120.0;
static CALL_COUNTER:AtomicU32=AtomicU32::new(0);

fn video_tier_label(w: u64, h: u64) -> &'static str {
    let short = w.min(h);
    if short >= 720 { "720p" }
    else if short >= 540 { "540p" }
    else if short >= 360 { "360p" }
    else if short > 0 { "240p" }
    else { "-" }
}


#[derive(Clone, Debug, PartialEq)]
pub struct CallEvent {
    pub action: String,
    pub call_id: u32,
    pub caller_id: String,
    pub caller_name: String,
    pub call_type: i64,
    pub session_id: String,
    pub codec: Option<String>,
    pub rtp_address: String,
    pub rtcp_address: String,
    pub timestamp: Option<f64>,
    pub raw: Value,
    /// B4: cờ needACK của event (Android đọc vào sFX, LIM §6). Ralo trước đây giữ `raw` nhưng chưa trích cờ.
    pub need_ack: bool,
    /// B4: command ACK đã mapping theo bảng LIM §6 (chỉ khi `need_ack`); None = chưa mapping / ngoài whitelist.
    pub ack_command: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct IncomingOffer {
    pub caller_id: String,
    pub session_id: String,
    pub codec: String,
    pub rtp_address: String,
    pub rtcp_address: String,
    pub call_type: i64,
    pub received_at: f64,
    pub signal_ts: Option<f64>,
    pub ringring_sent: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CallBatchReport {
    pub fresh_events: usize,
    pub first_call_id: Option<u32>,
    pub delay_ms: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupStatus {
    pub ws_state: &'static str,
    pub ws_up_s: Option<u64>,
    pub ws_hb: u64,
    pub ctrl_polls: u64,
    pub msg_polls: u64,
    pub keepalive_ok: u64,
    pub login_refresh: u64,
    pub backfill_done: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct VideoUpgradeState {
    direction: &'static str,
    status: &'static str,
    reason: Option<String>,
    at: f64,
    expires_at: f64,
    timeout_s: u64,
    token: u64,
}

impl VideoUpgradeState {
    fn to_json(&self) -> Value {
        json!({
            "direction": self.direction,
            "status": self.status,
            "reason": self.reason,
            "at": self.at,
            "requested_at": self.at,
            "expires_at": self.expires_at,
            "timeout_s": self.timeout_s,
        })
    }
}

fn parse_control_reason(json_payload: Option<&str>) -> Option<String> {
    let raw = json_payload?.trim();
    if raw.is_empty() {
        return None;
    }
    let val = serde_json::from_str::<Value>(raw).ok()?;
    val.get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn trace_reason_token(reason: Option<&str>) -> String {
    match reason {
        Some("HomeApp") | Some("home_app") => "home_app".to_owned(),
        Some("RejectSwitchVideo") | Some("reject_switch_video") => "reject_switch_video".to_owned(),
        Some(other) => trace::safe_reason(other),
        None => "loi_tin_hieu".to_owned(),
    }
}

/// TTL khóa chống trùng (giây) — khớp `ZALO_PC_INCOMING_MAX_AGE` mặc định 120 s
/// (docs/HOP-DONG.md): request phát lại trong 120 s sau khởi động lại vẫn là trùng.
const DEDUP_TTL_SECS: f64 = 120.0;
/// Số khóa chống trùng giữ tối đa trong bộ nhớ (và trên đĩa).
const DEDUP_MAX_ENTRIES: usize = 4000;
/// Tệp lưu bền khóa chống trùng, đặt cạnh `answer_mode.json` trong cùng thư mục dữ liệu.
const DEDUP_FILE: &str = "call_dedup.json";

/// Một khóa chống trùng đã thấy: `at` đơn điệu để cắt theo TTL trong bộ nhớ,
/// `wall` (giây wall-clock) để nạp lại sau khởi động lại, `via` là kênh nhận đầu tiên.
struct DedupEntry { at: Instant, wall: f64, via: String }

#[derive(Default)]
struct EventDedup {
    seen: HashMap<String, DedupEntry>,
    ended: HashMap<u32, (Instant, f64)>,
    path: PathBuf,
}

impl EventDedup {
    /// Nạp khóa đã lưu bền từ `dir/call_dedup.json`; chỉ giữ mục còn trong TTL.
    /// Tệp thiếu/hỏng, mục hỏng, mục quá hạn → bỏ qua, không bao giờ làm hỏng khởi động.
    /// Mục quá hạn trong tệp được dọn khỏi đĩa ngay lúc nạp để tệp không phình.
    fn load(dir: &Path) -> Self {
        let path = dir.join(DEDUP_FILE);
        let mut seen: HashMap<String, DedupEntry> = HashMap::new();
        let mut ended = HashMap::new();
        let now = crate::auth::now();
        let mut total = 0usize;
        if let Some(entries) = std::fs::read(&path).ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| value.as_array().cloned())
        {
            total = entries.len();
            for entry in entries {
                let Some(wall) = entry["t"].as_f64() else { continue };
                let age = now - wall;
                if !(0.0..DEDUP_TTL_SECS).contains(&age) { continue; }
                let at = Instant::now() - Duration::from_secs_f64(age);
                if let Some(id) = entry["ended"].as_u64().and_then(|id| u32::try_from(id).ok()) {
                    ended.insert(id, (at, wall));
                } else if let (Some(key), Some(via)) = (entry["k"].as_str(), entry["v"].as_str()) {
                    seen.insert(key.to_owned(), DedupEntry { at, wall, via: via.to_owned() });
                }
            }
        }
        let this = Self { seen, ended, path };
        if total > this.seen.len() + this.ended.len() {
            // Tệp có mục quá hạn/hỏng: ghi lại chỉ phần còn dùng được.
            let _ = this.save();
        }
        this
    }

    /// Ghi toàn bộ khóa còn trong TTL ra đĩa (ghi nguyên tử, quyền 0600 — theo mẫu
    /// `AnswerModes`). Trả `None` khi chưa cấu hình đường dẫn (bản sao test-only),
    /// `Some(false)` khi ghi lỗi — chống trùng trong bộ nhớ vẫn chạy, người gọi ghi vết.
    fn save(&self) -> Option<bool> {
        if self.path.as_os_str().is_empty() { return None; }
        let now = crate::auth::now();
        let entries: Vec<Value> = self.seen.iter()
            .filter(|(_, entry)| (0.0..DEDUP_TTL_SECS).contains(&(now - entry.wall)))
            .map(|(key, entry)| json!({"k": key, "t": entry.wall, "v": entry.via}))
            .chain(self.ended.iter()
                .filter(|(_, (_, wall))| (0.0..DEDUP_TTL_SECS).contains(&(now - wall)))
                .map(|(id, (_, wall))| json!({"ended": id, "t": wall})))
            .collect();
        let bytes = serde_json::to_vec(&Value::Array(entries)).ok()?;
        Some(crate::storage::write_private_atomic(&self.path, &bytes).is_ok())
    }

    fn note_end(&mut self, call_id: u32, at: Instant, wall: f64) {
        let ttl = Duration::from_secs_f64(DEDUP_TTL_SECS);
        self.ended.retain(|_, (at, _)| at.elapsed() < ttl);
        if !self.ended.contains_key(&call_id) && self.ended.len() >= DEDUP_MAX_ENTRIES
            && let Some(oldest) = self.ended.iter().min_by_key(|(_, (at, _))| *at).map(|(id, _)| *id)
        {
            self.ended.remove(&oldest);
        }
        self.ended.insert(call_id, (at, wall));
    }

    fn ended(&self, call_id: u32) -> bool {
        self.ended.get(&call_id).is_some_and(|(at, _)| at.elapsed().as_secs_f64() < DEDUP_TTL_SECS)
    }
}



/// B4: command ACK đã mapping theo bảng LIM §6 (codex-muse/ralo-thong-tin-apk-codex.md):
/// Ringing→407, Answer ACK→408, End call→409, Switch-to-video→412; chỉ khi cờ needACK
/// (Android đọc vào sFX) bật. Không mở rộng sang cancel/hold khi chưa thấy nhánh sFX==1 gọi 423.
/// "request" Ralo = sự kiện làm máy đổ chuông (Ringing 407) — ánh xạ này chưa có capture
/// PC/Ralo trực tiếp chứng minh, ghi rõ để kiểm bằng capture thật trước khi bật transport thật.
/// 408/412 dùng "call ID hiện tại", không phải pkX của event (LIM §6) — chi tiết cho bên gửi ACK.
fn ack_command_for(norm_action: &str, need_ack: bool) -> Option<u64> {
    if !need_ack { return None; }
    match norm_action {
        "request" => Some(407),
        "answerack" => Some(408),
        "end" | "endcall" | "groupend" | "groupendcall" => Some(409),
        "audiotovideo" | "requestaudio2video" => Some(412),
        _ => None,
    }
}

fn parse_bool_flag(value: &Value) -> bool {
    value.as_i64() == Some(1) || value.as_u64() == Some(1) || value.as_str() == Some("1") || value.as_bool() == Some(true)
}

/// Ngủ `delay`; trả false nếu cuộc gọi kết thúc trước (bên gửi huỷ bị thả hoặc phát tín hiệu) ⇒ bộ hẹn phải thoát ngay.
async fn sleep_or_cancelled(delay: Duration, mut cancel: tokio::sync::watch::Receiver<()>) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(delay) => true,
        _ = cancel.changed() => false,
    }
}

#[derive(Clone)]
pub enum CallSignaling {
    Pc(Arc<Chat>),
    Mobile(Arc<crate::mobile::call::MobileCallSignaling>),
}

impl CallSignaling {
    pub fn own(&self) -> String {
        match self {
            Self::Pc(chat) => chat.own(),
            Self::Mobile(sig) => sig.effective_own(),
        }
    }

    pub fn device(&self) -> &str {
        match self {
            Self::Pc(chat) => chat.device(),
            Self::Mobile(_) => "",
        }
    }

    pub fn is_active(&self) -> bool {
        match self {
            Self::Pc(chat) => chat.is_active(),
            Self::Mobile(sig) => sig.is_active(),
        }
    }

    pub fn is_mobile(&self) -> bool {
        matches!(self, Self::Mobile(_))
    }

    pub fn mobile(&self) -> Option<Arc<crate::mobile::call::MobileCallSignaling>> {
        match self {
            Self::Mobile(sig) => Some(Arc::clone(sig)),
            Self::Pc(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn pc_chat(&self) -> Option<Arc<Chat>> {
        match self {
            Self::Pc(chat) => Some(Arc::clone(chat)),
            Self::Mobile(_) => None,
        }
    }

    pub async fn voicecall(&self, path: &str, body: Value) -> Result<Value, chat::Error> {
        match self {
            Self::Pc(chat) => chat.voicecall(path, body).await,
            Self::Mobile(sig) => sig.voicecall(path, body).await,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientAudioMetrics {
    pub spk_buf_ms: Option<u64>,
    pub spk_target_ms: Option<u64>,
    pub spk_underruns: Option<u64>,
    pub spk_silence_ms: Option<u64>,
    pub spk_plc_ms: Option<u64>,
    pub spk_dropped_late: Option<u64>,
    pub spk_rate_milli: Option<u64>,
    pub mic_chunk_ms: Option<u64>,
    pub mic_chunks_sent: Option<u64>,
    pub mic_dropped_local: Option<u64>,
    pub mic_recoveries: Option<u64>,
    pub mic_rtt_ms: Option<u64>,
}

impl ClientAudioMetrics {
    fn fields(&self) -> [(&'static str, Option<u64>); 12] {
        [
            ("spk_buf_ms", self.spk_buf_ms),
            ("spk_target_ms", self.spk_target_ms),
            ("spk_underruns", self.spk_underruns),
            ("spk_silence_ms", self.spk_silence_ms),
            ("spk_plc_ms", self.spk_plc_ms),
            ("spk_dropped_late", self.spk_dropped_late),
            ("spk_rate_milli", self.spk_rate_milli),
            ("mic_chunk_ms", self.mic_chunk_ms),
            ("mic_chunks_sent", self.mic_chunks_sent),
            ("mic_dropped_local", self.mic_dropped_local),
            ("mic_recoveries", self.mic_recoveries),
            ("mic_rtt_ms", self.mic_rtt_ms),
        ]
    }

    fn merge_from(&mut self, other: ClientAudioMetrics) {
        if let Some(v) = other.spk_buf_ms { self.spk_buf_ms = Some(v); }
        if let Some(v) = other.spk_target_ms { self.spk_target_ms = Some(v); }
        if let Some(v) = other.spk_underruns { self.spk_underruns = Some(v); }
        if let Some(v) = other.spk_silence_ms { self.spk_silence_ms = Some(v); }
        if let Some(v) = other.spk_plc_ms { self.spk_plc_ms = Some(v); }
        if let Some(v) = other.spk_dropped_late { self.spk_dropped_late = Some(v); }
        if let Some(v) = other.spk_rate_milli { self.spk_rate_milli = Some(v); }
        if let Some(v) = other.mic_chunk_ms { self.mic_chunk_ms = Some(v); }
        if let Some(v) = other.mic_chunks_sent { self.mic_chunks_sent = Some(v); }
        if let Some(v) = other.mic_dropped_local { self.mic_dropped_local = Some(v); }
        if let Some(v) = other.mic_recoveries { self.mic_recoveries = Some(v); }
        if let Some(v) = other.mic_rtt_ms { self.mic_rtt_ms = Some(v); }
    }

    fn merge_into_json(&self, obj: &mut serde_json::Map<String, Value>) {
        for (k, v) in self.fields() {
            if let Some(val) = v {
                obj.insert(k.to_owned(), json!(val));
            }
        }
    }

    fn format_detail(&self) -> String {
        let mut parts = Vec::new();
        for (k, v) in self.fields() {
            if let Some(val) = v {
                parts.push(format!("{k}={val}"));
            }
        }
        parts.join(" ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoAnswerDecision {
    Accept { delay_s: u64 },
    Skip { reason: &'static str },
}

pub fn evaluate_auto_answer(
    settings: &Value,
    call_type: &str,
    caller_id: &str,
    caller_aliases: &[String],
    contact_status: &str,
) -> AutoAnswerDecision {
    if settings["auto_answer"].as_bool() != Some(true) {
        return AutoAnswerDecision::Skip { reason: "disabled" };
    }
    if call_type == "group" {
        return AutoAnswerDecision::Skip { reason: "group_call_unsupported" };
    }
    let delay_s: u64 = settings["auto_answer_delay"]
        .as_u64()
        .or_else(|| {
            settings["auto_answer_delay"]
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.round_ties_even().max(0.0) as u64)
        })
        .unwrap_or(2)
        .min(60);
    match settings["auto_answer_scope"].as_str().unwrap_or("all") {
        "all" => AutoAnswerDecision::Accept { delay_s },
        "contacts" => {
            if contact_status == "friend" {
                AutoAnswerDecision::Accept { delay_s }
            } else {
                AutoAnswerDecision::Skip { reason: "not_in_contacts" }
            }
        }
        "selected" => {
            let caller_trimmed = caller_id.trim();
            let matched = settings["auto_answer_allowlist"]
                .as_array()
                .is_some_and(|arr| {
                    arr.iter().filter_map(Value::as_str).any(|raw| {
                        let entry = raw.trim();
                        !entry.is_empty()
                            && ((!caller_trimmed.is_empty() && entry == caller_trimmed)
                                || caller_aliases.iter().any(|a| a.trim() == entry))
                    })
                });
            if matched {
                AutoAnswerDecision::Accept { delay_s }
            } else {
                AutoAnswerDecision::Skip { reason: "not_in_allowlist" }
            }
        }
        _ => AutoAnswerDecision::Skip { reason: "invalid_scope" },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendPcmError {
    NoMedia,
    MicInUse,
}

const MIC_OWNER_LEASE: Duration = Duration::from_secs(3);

struct EndedAudioSummary {
    duration: u64,
    counters: Value,
    srtp_key_probe: Option<String>,
    ended_at: Instant,
}

pub struct CallService {
    pub store: Arc<CallStore>,
    signaling: CallSignaling,
    hooks: Arc<Webhooks>,
    events: Arc<EventHub>,
    own: String,
    offers: Mutex<HashMap<u32, IncomingOffer>>,
    incoming_raw:Mutex<HashMap<u32,Value>>,
    event_dedup: Mutex<EventDedup>,
    ws_seen_actions: Mutex<HashMap<(u32, String), Instant>>,
    /// B4: sink nhận ACK (mock trong test / transport thật sau này). Mặc định None = transport
    /// ACK chưa mapping — production không gửi gì, chỉ ghi trace ack_unmapped.
    ack_sink: Mutex<Option<Arc<dyn Fn(&CallEvent, u64) + Send + Sync>>>,
    batch_gate:Mutex<()>,
    answer_gate: AsyncMutex<()>,
    answering: Mutex<HashSet<u32>>,
    answered_results: Mutex<HashMap<u32, Value>>,
    media: Option<Arc<dyn MediaTransport>>,
    min_ring: Duration,
    connect_wait:Duration,
    select_timeout:Duration,
    ring_timeout:Duration,
    incoming_ring_timeout:Duration,
    answer_order:u8,
    answer_retry:bool,
    early_p2p:bool,
    modes:Arc<AnswerModes>,
    trace:Arc<CallTrace>,
    media_sessions:Mutex<HashMap<u32,(RelayInfo,CallRole,Arc<()>)>>,
    connected:Mutex<HashMap<u32,tokio::sync::watch::Sender<bool>>>,
    device_options:Mutex<HashMap<u32,Value>>,
    media_state:Mutex<HashMap<u32,super::media::MediaState>>,
    contacts:Mutex<Option<Arc<ContactBook>>>,
    id_map:Mutex<Option<Arc<crate::mobile::id_map::IdMapStore>>>,
    devices:Mutex<Option<(Arc<super::devices::Devices>, String)>>,
    client_audio_metrics:Mutex<HashMap<u32, ClientAudioMetrics>>,
    ended_audio_summaries:Mutex<HashMap<u32, EndedAudioSummary>>,
    call_gains:Mutex<HashMap<u32,(Option<u64>,Option<u64>)>>,
    pcm_rem:Mutex<HashMap<u32,Vec<u8>>>,
    mic_owner:Mutex<HashMap<u32,(String,Instant)>>,
    /// Bên gửi huỷ theo cuộc gọi cho các bộ hẹn giờ đang ngủ (xem `call_cancel_rx`); thả khi cuộc gọi kết thúc.
    call_cancel:Mutex<HashMap<u32,tokio::sync::watch::Sender<()>>>,
    video_upgrade: Mutex<HashMap<u32, VideoUpgradeState>>,
    video_upgrade_seq: AtomicU64,
    pub(crate) video_upgrade_timeout: Duration,
    started_at: Instant,
    calls_seen: AtomicU64,
    startup_probe: Mutex<Option<Arc<dyn Fn() -> StartupStatus + Send + Sync>>>,
}

struct AnsweringGuard<'a> {
    service: &'a CallService,
    call_id: u32,
}

impl<'a> AnsweringGuard<'a> {
    fn new(service: &'a CallService, call_id: u32) -> Self {
        service.answering.lock().unwrap().insert(call_id);
        Self { service, call_id }
    }
}

impl Drop for AnsweringGuard<'_> {
    fn drop(&mut self) {
        self.service.answering.lock().unwrap().remove(&self.call_id);
    }
}

struct OutgoingGuard<'a> {
    service: &'a CallService,
    call_id: u32,
    armed: bool,
}

impl Drop for OutgoingGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.service.finish(self.call_id, "request_aborted");
        }
    }
}

struct AnswerMediaGuard<'a> {
    service: &'a CallService,
    call_id: u32,
    armed: bool,
}

impl Drop for AnswerMediaGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.service.stop_media(self.call_id);
        }
    }
}

impl CallService {
    pub fn new(chat: Arc<Chat>, hooks: Arc<Webhooks>, events: Arc<EventHub>, media: Option<Arc<dyn MediaTransport>>, dir: &Path) -> Arc<Self> {
        Self::new_with_trace(chat, hooks, events, media, dir, Arc::new(CallTrace::new(dir)))
    }

    pub fn new_with_trace(chat: Arc<Chat>, hooks: Arc<Webhooks>, events: Arc<EventHub>, media: Option<Arc<dyn MediaTransport>>, dir: &Path, trace: Arc<CallTrace>) -> Arc<Self> {
        chat.set_call_trace(trace.clone());
        Self::new_with_signaling(CallSignaling::Pc(chat), hooks, events, media, dir, trace)
    }

    pub fn new_mobile(
        signaling: Arc<crate::mobile::call::MobileCallSignaling>,
        hooks: Arc<Webhooks>,
        events: Arc<EventHub>,
        media: Option<Arc<dyn MediaTransport>>,
        dir: &Path,
        trace: Arc<CallTrace>,
    ) -> Arc<Self> {
        Self::new_with_signaling(CallSignaling::Mobile(signaling), hooks, events, media, dir, trace)
    }

    pub fn mobile_signaling(&self) -> Option<Arc<crate::mobile::call::MobileCallSignaling>> {
        self.signaling.mobile()
    }

    fn new_with_signaling(
        signaling: CallSignaling,
        hooks: Arc<Webhooks>,
        events: Arc<EventHub>,
        media: Option<Arc<dyn MediaTransport>>,
        dir: &Path,
        trace: Arc<CallTrace>,
    ) -> Arc<Self> {
        Arc::new(Self { own: signaling.own(), signaling, hooks, events, store: Arc::new(CallStore::default()),
            offers: Mutex::new(HashMap::new()),incoming_raw:Mutex::new(HashMap::new()), event_dedup: Mutex::new(EventDedup::load(dir)),ws_seen_actions: Mutex::new(HashMap::new()),ack_sink:Mutex::new(None),batch_gate:Mutex::new(()),
            answer_gate: AsyncMutex::new(()), answering: Mutex::new(HashSet::new()), answered_results: Mutex::new(HashMap::new()), media,
            min_ring:env_seconds("ZALO_PC_INCOMING_MIN_RING_SECONDS",3.0,15.0),connect_wait:env_seconds("ZALO_PC_INCOMING_CONNECT_WAIT",3.0,30.0),
            select_timeout:env_seconds("ZALO_PC_RELAY_SELECT_TIMEOUT",5.0,30.0),ring_timeout:Duration::from_secs(super::RING_TIMEOUT_SECONDS),
            incoming_ring_timeout:env_seconds("ZALO_PC_INCOMING_RING_TIMEOUT",60.0,300.0),
            answer_order:[("ZALO_PC_INCOMING_ANSWER_FIRST",1),("ZALO_PC_INCOMING_ANSWER_PARALLEL",2),("ZALO_PC_INCOMING_ANSWER_AFTER_INIT",3)]
                .into_iter().find_map(|(flag,mode)|(std::env::var(flag).as_deref()==Ok("1")).then_some(mode)).unwrap_or(0),
            answer_retry:std::env::var("ZALO_PC_INCOMING_ANSWER_RETRY").as_deref()==Ok("1"),
            early_p2p:std::env::var("ZALO_PC_INCOMING_EARLY_P2P").as_deref()==Ok("1"),
            modes:Arc::new(AnswerModes::new(dir)),trace,media_sessions:Mutex::new(HashMap::new()),connected:Mutex::new(HashMap::new()),device_options:Mutex::new(HashMap::new()),media_state:Mutex::new(HashMap::new()),
            contacts:Mutex::new(None),id_map:Mutex::new(None),devices:Mutex::new(None),client_audio_metrics:Mutex::new(HashMap::new()),ended_audio_summaries:Mutex::new(HashMap::new()),call_gains:Mutex::new(HashMap::new()),pcm_rem:Mutex::new(HashMap::new()),mic_owner:Mutex::new(HashMap::new()),call_cancel:Mutex::new(HashMap::new()),
            video_upgrade: Mutex::new(HashMap::new()),
            video_upgrade_seq: AtomicU64::new(0),
            video_upgrade_timeout: Duration::from_secs(30),
            started_at: Instant::now(),
            calls_seen: AtomicU64::new(0),
            startup_probe: Mutex::new(None),
        })
    }

    pub fn trace(&self) -> &Arc<CallTrace> { &self.trace }

    fn is_answering(&self, call_id: u32) -> bool {
        self.answering.lock().unwrap().contains(&call_id)
    }

    /// Bộ hẹn giờ theo cuộc gọi (đổ chuông, tự nhận video…) chờ trên kênh này; `finish`/`cleanup_superseded` thả bên gửi ⇒ mọi bộ hẹn còn ngủ
    /// thức dậy và thoát ngay, thay vì ngủ hết hạn (`auto_video_delay` không có trần) dù cuộc gọi đã kết thúc.
    fn call_cancel_rx(&self, call_id: u32) -> tokio::sync::watch::Receiver<()> {
        let mut map = self.call_cancel.lock().unwrap();
        if map.len() >= 64 {
            map.retain(|id, _| self.store.find(*id).is_some_and(|call| call.live()));
        }
        map.entry(call_id).or_insert_with(|| tokio::sync::watch::channel(()).0).subscribe()
    }

    fn cancel_call_timers(&self, call_id: u32) {
        self.call_cancel.lock().unwrap().remove(&call_id);
    }

    #[cfg(test)]
    fn call_cancel_len(&self) -> usize {
        self.call_cancel.lock().unwrap().len()
    }

    #[cfg(test)]
    pub fn with_min_ring(self: &Arc<Self>, duration: Duration) -> Arc<Self> {
        Arc::new(Self { own: self.own.clone(), signaling: self.signaling.clone(), hooks: self.hooks.clone(), events: self.events.clone(),
            store: self.store.clone(), offers: Mutex::new(self.offers.lock().unwrap().clone()),incoming_raw:Mutex::new(self.incoming_raw.lock().unwrap().clone()),
            event_dedup: Mutex::new(EventDedup::default()),ws_seen_actions: Mutex::new(HashMap::new()),ack_sink:Mutex::new(self.ack_sink.lock().unwrap().clone()),batch_gate:Mutex::new(()), answer_gate: AsyncMutex::new(()), answering: Mutex::new(HashSet::new()), answered_results: Mutex::new(HashMap::new()),
            media: self.media.clone(), min_ring: duration,connect_wait:Duration::ZERO,select_timeout:self.select_timeout,ring_timeout:self.ring_timeout,
            incoming_ring_timeout:self.incoming_ring_timeout,
            answer_order:self.answer_order,answer_retry:self.answer_retry,early_p2p:self.early_p2p,
            modes:self.modes.clone(),trace:self.trace.clone(),media_sessions:Mutex::new(HashMap::new()),connected:Mutex::new(HashMap::new()),device_options:Mutex::new(HashMap::new()),media_state:Mutex::new(HashMap::new()),
            contacts:Mutex::new(self.contacts.lock().unwrap().clone()),id_map:Mutex::new(self.id_map.lock().unwrap().clone()),devices:Mutex::new(self.devices.lock().unwrap().clone()),client_audio_metrics:Mutex::new(HashMap::new()),ended_audio_summaries:Mutex::new(HashMap::new()),call_gains:Mutex::new(HashMap::new()),pcm_rem:Mutex::new(HashMap::new()),mic_owner:Mutex::new(HashMap::new()),call_cancel:Mutex::new(HashMap::new()),
            video_upgrade: Mutex::new(HashMap::new()),
            video_upgrade_seq: AtomicU64::new(self.video_upgrade_seq.load(Ordering::Acquire)),
            video_upgrade_timeout: self.video_upgrade_timeout,
            started_at: self.started_at,
            calls_seen: AtomicU64::new(self.calls_seen.load(Ordering::Acquire)),
            startup_probe: Mutex::new(self.startup_probe.lock().unwrap().clone()),
        })
    }

    pub fn set_ack_sink(&self, sink: Arc<dyn Fn(&CallEvent, u64) + Send + Sync>) {
        *self.ack_sink.lock().unwrap() = Some(sink);
    }

    /// B4: cho event đã mapping ACK một cơ hội báo nhận TRƯỚC khi dedup/tuổi chặn tác động trạng thái.
    /// Gọi ở đầu vòng xử lý mỗi event trong handle_batch_from — kể cả event trùng. Khi chưa có
    /// sink (transport ACK chưa mapping) thì không gửi gì, chỉ ghi trace để nghiên cứu sau.
    fn maybe_ack(&self, event: &CallEvent, via: &str) {
        let Some(command) = event.ack_command else { return; };
        if let Some(sink) = self.ack_sink.lock().unwrap().as_ref() {
            sink(event, command);
        } else {
            self.trace.note(event.call_id, "ack_unmapped", &format!("via={via} command={command} need_ack=true transport=chua_mapping"));
        }
    }

    pub fn set_contacts(&self, book: Arc<ContactBook>) {
        *self.contacts.lock().unwrap() = Some(book);
    }

    pub fn set_id_map(&self, id_map: Arc<crate::mobile::id_map::IdMapStore>) {
        *self.id_map.lock().unwrap() = Some(id_map);
    }

    pub fn set_devices(&self, devices: Arc<super::devices::Devices>, client: &str) {
        *self.devices.lock().unwrap() = Some((devices, client.to_owned()));
    }

    pub fn record_client_audio_metrics(&self, call_id: u32, metrics: ClientAudioMetrics) {
        self.record_client_audio_metrics_stage(call_id, metrics, true);
    }

    pub fn record_client_audio_metrics_stage(&self, call_id: u32, metrics: ClientAudioMetrics, is_final: bool) {
        if call_id == 0 {
            return;
        }
        let ended = self.store.find(call_id).is_some_and(|c| !c.live());
        if ended {
            let detail = {
                let mut summaries = self.ended_audio_summaries.lock().unwrap();
                let now = Instant::now();
                summaries.retain(|_, s| now.saturating_duration_since(s.ended_at) <= Duration::from_secs(60));
                if let Some(summary) = summaries.get_mut(&call_id) {
                    if !summary.counters.is_object() {
                        summary.counters = json!({});
                    }
                    if let Some(obj) = summary.counters.as_object_mut() {
                        metrics.merge_into_json(obj);
                    }
                    if is_final {
                        Some(media_summary_detail(
                            summary.duration,
                            &summary.counters,
                            summary.srtp_key_probe.as_deref(),
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(detail) = detail {
                self.trace.note(call_id, "media_summary", &detail);
            }
            return;
        }
        let mut map = self.client_audio_metrics.lock().unwrap();
        if map.len() >= 64 && !map.contains_key(&call_id) {
            map.retain(|id, _| self.store.find(*id).is_some_and(|call| call.live()));
        }
        map.entry(call_id).or_default().merge_from(metrics);
    }

    fn caller_aliases(&self, call_type: &str, caller_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let trimmed = caller_id.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_owned());
        }
        let id_map = self.id_map.lock().unwrap().clone();
        if let Some(map) = id_map {
            let kind = if call_type == "group" {
                crate::mobile::id_map::IdKind::Group
            } else {
                crate::mobile::id_map::IdKind::User
            };
            for alias in map.alias_ids(kind, trimmed) {
                if !alias.is_empty() && !out.iter().any(|existing| existing == &alias) {
                    out.push(alias);
                }
            }
        }
        out
    }

    fn maybe_schedule_auto_answer(self: &Arc<Self>, call_id: u32, call_type: &str, caller_id: &str) {
        let Some((devices, client)) = self.devices.lock().unwrap().clone() else {
            return;
        };
        let settings = devices.get(&client);
        let aliases = self.caller_aliases(call_type, caller_id);
        let contact_status = self.contact_status(call_type, caller_id);
        let scope_raw = settings["auto_answer_scope"].as_str().unwrap_or("all");
        let scope_tok = if matches!(scope_raw, "all" | "contacts" | "selected") {
            scope_raw
        } else {
            "invalid"
        };
        match evaluate_auto_answer(&settings, call_type, caller_id, &aliases, contact_status) {
            AutoAnswerDecision::Skip { reason } => {
                if reason != "disabled" {
                    self.trace.note(
                        call_id,
                        "auto_rule_eval",
                        &format!("rule=auto_answer scope={scope_tok} reason={reason}"),
                    );
                    self.trace.note(
                        call_id,
                        "auto_answer_decision",
                        &format!("rule=auto_answer action=skip accept=false reason={reason}"),
                    );
                }
            }
            AutoAnswerDecision::Accept { delay_s } => {
                self.trace.note(
                    call_id,
                    "auto_rule_eval",
                    &format!("rule=auto_answer scope={scope_tok} delay_s={delay_s}"),
                );
                let cancel = self.call_cancel_rx(call_id);
                let weak = Arc::downgrade(self);
                let call_type = call_type.to_owned();
                let caller_id = caller_id.to_owned();
                tokio::spawn(async move {
                    if delay_s > 0 {
                        if !sleep_or_cancelled(Duration::from_secs(delay_s), cancel).await {
                            if let Some(service) = weak.upgrade() {
                                service.trace.note(
                                    call_id,
                                    "auto_answer_decision",
                                    "rule=auto_answer action=skip accept=false reason=call_ended_before_delay",
                                );
                            }
                            return;
                        }
                    }
                    let Some(service) = weak.upgrade() else {
                        return;
                    };
                    if !service.store.find(call_id).is_some_and(|c| c.status == "incoming") {
                        service.trace.note(
                            call_id,
                            "auto_answer_decision",
                            "rule=auto_answer action=skip accept=false reason=call_ended_before_delay",
                        );
                        return;
                    }
                    let Some((latest_devices, latest_client)) = service.devices.lock().unwrap().clone() else {
                        return;
                    };
                    let latest_settings = latest_devices.get(&latest_client);
                    let latest_aliases = service.caller_aliases(&call_type, &caller_id);
                    let latest_status = service.contact_status(&call_type, &caller_id);
                    if let AutoAnswerDecision::Skip { reason } = evaluate_auto_answer(
                        &latest_settings,
                        &call_type,
                        &caller_id,
                        &latest_aliases,
                        latest_status,
                    ) {
                        service.trace.note(
                            call_id,
                            "auto_answer_decision",
                            &format!("rule=auto_answer action=skip accept=false reason={reason}"),
                        );
                        return;
                    }
                    if let Err(err) = service
                        .answer_with(
                            Some(call_id),
                            &json!({"source": "auto_answer", "rule": "auto_answer"}),
                        )
                        .await
                    {
                        service.trace.note(
                            call_id,
                            "auto_answer_decision",
                            &format!("rule=auto_answer action=skip accept=false reason={}", trace::safe_reason(err.error())),
                        );
                    }
                });
            }
        }
    }

    fn canonical_thread(&self, call_type: &str, raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let id_map = self.id_map.lock().unwrap().clone();
        match id_map {
            Some(map) => {
                let kind = if call_type == "group" {
                    crate::mobile::id_map::IdKind::Group
                } else {
                    crate::mobile::id_map::IdKind::User
                };
                map.canonical_id(kind, trimmed)
            }
            None => trimmed.to_owned(),
        }
    }

    pub fn set_startup_probe(&self, probe: Arc<dyn Fn() -> StartupStatus + Send + Sync>) {
        *self.startup_probe.lock().unwrap() = Some(probe);
    }

    fn startup_detail(&self, calls_seen: u64) -> String {
        let uptime_s = self.started_at.elapsed().as_secs();
        let media_ready = self.media.is_some();
        let contacts_ready = self.contacts.lock().unwrap().as_ref().is_some_and(|book| book.ready());
        let probe = self.startup_probe.lock().unwrap().clone();
        let st = probe.map(|f| f());
        match st {
            Some(st) => {
                let ws_state = if st.ws_state.is_empty() { "-" } else { st.ws_state };
                let ws_up_s = st.ws_up_s.map_or_else(|| "-".to_owned(), |s| s.to_string());
                format!(
                    "uptime_s={uptime_s} calls_seen={calls_seen} media_ready={media_ready} contacts_ready={contacts_ready} \
                     ws_state={ws_state} ws_up_s={ws_up_s} ws_hb={} ctrl_polls={} msg_polls={} keepalive_ok={} login_refresh={} backfill_done={}",
                    st.ws_hb, st.ctrl_polls, st.msg_polls, st.keepalive_ok, st.login_refresh, st.backfill_done
                )
            }
            None => format!(
                "uptime_s={uptime_s} calls_seen={calls_seen} media_ready={media_ready} contacts_ready={contacts_ready} \
                 ws_state=- ws_up_s=- ws_hb=0 ctrl_polls=0 msg_polls=0 keepalive_ok=0 login_refresh=0 backfill_done=false"
            ),
        }
    }

    fn contact_status(&self, call_type: &str, thread_id: &str) -> &'static str {
        if call_type == "group" { return "group"; }
        self.contacts.lock().unwrap().as_ref()
            .map_or("unknown", |book| book.contact_status("user", thread_id, &self.own))
    }

    fn resolve_peer(&self, call_type: &str, thread_id: &str, candidate: &str) -> String {
        let kind = if call_type == "group" { "group" } else { "user" };
        let book = self.contacts.lock().unwrap().clone();
        if self.signaling.is_mobile() && kind == "group" {
            if let Some(name) = book.as_ref().and_then(|b| b.name("group", thread_id)) {
                return name;
            }
            if contacts::is_valid_display_name(candidate, thread_id) {
                return candidate.trim().to_owned();
            }
            return contacts::fallback_group_name(&[], thread_id);
        }
        if contacts::is_valid_display_name(candidate, thread_id) {
            return candidate.trim().to_owned();
        }
        if let Some(book) = book {
            return book.display_name(kind, thread_id, &self.own, candidate);
        }
        contacts::placeholder_for(kind, "unknown").to_owned()
    }

    pub fn effective_gain(&self, call_id: u32, settings: &Value) -> (u64, u64) {
        let explicit = self.call_gains.lock().unwrap().get(&call_id).copied().unwrap_or((None, None));
        let pick = |explicit_val: Option<u64>, key: &str| -> u64 {
            if let Some(v) = explicit_val { return v; }
            let raw = settings[key].as_u64().unwrap_or(0);
            if raw == 0 { 100 } else { raw }
        };
        (pick(explicit.0, "mic_gain"), pick(explicit.1, "speaker_gain"))
    }

    pub fn parse_events(batch: &Value) -> Vec<CallEvent> {
        voip_controls(batch).filter_map(|control| {
            let content = &control["content"];
            let root = as_object(&content["data"])?;
            let layers = super::relay::layers(&root);
            let signal = CallSignal::from_layers(content, &layers);
            Self::parse_event(root, &layers, signal)
        }).collect()
    }

    fn parse_event(root: Value, layers: &[Value], signal: CallSignal) -> Option<CallEvent> {
        let CallSignal { action, call_id, timestamp } = signal;
        let call_id = call_id?;
        if action.is_empty() { return None; }
        let caller = field(layers, &["uidN", "callerId", "uidFrom", "fromId", "hostCall"]).and_then(|value|value_text(&value)).unwrap_or_default();
        if action == "request" && caller.is_empty() { return None; }
        let call_type = event_call_type(layers);
        let session_id = field(layers, &["session", "sessId"])
            .and_then(|value| value_text(&value))
            .filter(|s| !s.is_empty())
            .unwrap_or_default();
        let rtp = event_address(layers, true);
        let rtcp = event_address(layers, false);
        // B4: trích cờ needACK (dạng tường minh needACK/needAck, hoặc sFX đã parse sẵn của Android).
        let need_ack = field(layers, &["needACK", "needAck", "sFX"]).is_some_and(|v| parse_bool_flag(&v));
        let ack_command = ack_command_for(&action.replace('_', "").replace('-', "").to_ascii_lowercase(), need_ack);
        Some(CallEvent { action, call_id, caller_id: caller,
            caller_name: field(layers, &["callerName", "caller_name", "name", "displayName"]).and_then(|value|value_text(&value)).unwrap_or_default(),
            call_type, session_id,
            codec: event_codec(layers),
            rtp_address: rtp.clone(), rtcp_address: if rtcp.is_empty() { rtp } else { rtcp }, timestamp, raw: root, need_ack, ack_command })
    }

    /// Process call controls identically whether they arrived through WS or either poll.
    pub fn handle_batch(self: &Arc<Self>, batch: &Value) {
        self.handle_batch_from(batch, "ingress");
    }

    pub fn handle_batch_from(self: &Arc<Self>, batch: &Value, via: &str) {
        self.handle_batch_from_at(batch, via, crate::auth::now());
    }

    fn note_ws_action(&self, call_id: u32, norm: &str) {
        let ttl = Duration::from_secs_f64(DEDUP_TTL_SECS);
        let mut seen = self.ws_seen_actions.lock().unwrap();
        seen.retain(|_, at| at.elapsed() < ttl);
        if seen.len() >= 512 {
            if let Some(oldest) = seen.iter().min_by_key(|(_, at)| **at).map(|(k, _)| k.clone()) {
                seen.remove(&oldest);
            }
        }
        seen.insert((call_id, norm.to_owned()), Instant::now());
    }

    fn was_seen_by_ws(&self, call_id: u32, norm: &str) -> bool {
        let ttl = Duration::from_secs_f64(DEDUP_TTL_SECS);
        let seen = self.ws_seen_actions.lock().unwrap();
        seen.get(&(call_id, norm.to_owned())).is_some_and(|at| at.elapsed() < ttl)
    }

    pub(crate) fn handle_batch_from_at(self: &Arc<Self>, batch: &Value, via: &str, received_at: f64) {
        let _ = self.handle_batch_from_at_report(batch, via, received_at);
    }

    pub(crate) fn handle_batch_from_at_report(self: &Arc<Self>, batch: &Value, via: &str, received_at: f64) -> CallBatchReport {
        if !self.signaling.is_active() { return CallBatchReport::default(); }
        let _batch = self.batch_gate.lock().unwrap();
        let ws_cmd = batch["_ws_cmd"].as_u64();
        let cmd = ws_cmd.map_or_else(|| "-".into(), |cmd| cmd.to_string());
        let sub = batch["_ws_sub"].as_u64().map_or_else(|| "-".into(), |sub| sub.to_string());
        let mut report = CallBatchReport::default();
        let mut requested_in_batch: HashSet<u32> = HashSet::new();
        let mut cancelled_in_batch: HashSet<u32> = HashSet::new();
        for control in voip_controls(batch) {
            let content = &control["content"];
            let root = as_object(&content["data"]);
            let layers = root.as_ref().map_or_else(Vec::new, super::relay::layers);
            let mut signal = CallSignal::from_layers(content, &layers);
            let norm = signal.action.replace('_', "").replace('-', "").to_ascii_lowercase();
            let is_reject = matches!(norm.as_str(),
                "reject" | "rejectcall" | "decline" | "declinecall" | "timeout" | "calltimeout" | "groupreject" | "groupbusy");
            let is_cancel = matches!(norm.as_str(),
                "cancel" | "cancelcall" | "end" | "endcall" | "groupcancel" | "groupcancelcall" | "groupend" | "groupendcall");
            let seconds = signal_timestamp_seconds(signal.timestamp).or_else(|| {
                [content, control, batch].into_iter()
                    .find_map(|value| signal_timestamp_seconds(signal_timestamp(&value["ts"])))
            });
            if signal_timestamp_seconds(signal.timestamp).is_none() {
                signal.timestamp = seconds;
            }
            let event_delay_ms = seconds.map(|ts| ((received_at - ts) * 1000.0).round() as i64);
            let request_timing = if matches!(norm.as_str(), "request" | "grouprequest") {
                let delay_ms = event_delay_ms.map_or_else(|| "-".into(), |ms| ms.to_string());
                format!("cmd={cmd} sub={sub} delay_ms={delay_ms}")
            } else {
                String::new()
            };
            let call_id = signal.call_id.unwrap_or_default();
            if let Some(ref root_obj) = root
                && root_obj.get("act").is_none()
                && let Some(reason_code) = root_obj
                    .get("reason")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse::<u64>().ok()))
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&c| matches!(c, 2 | 7 | 8 | 10 | 11))
                && let Some(cid) = signal.call_id
            {
                let json_payload = root_obj.get("data").and_then(|v| match v {
                    Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                    Value::Object(_) => Some(v.to_string()),
                    _ => None,
                });
                self.handle_peer_control(cid, via, reason_code, json_payload.as_deref());
                continue;
            }
            let Some(event) = root.and_then(|root| Self::parse_event(root, &layers, signal)) else {
                if request_timing.is_empty() {
                    self.trace.note(call_id, "signal_rx", &format!("via={via} cmd={cmd} sub={sub} act={} parsed=false", safe_act(&norm)));
                } else {
                    self.trace.note(call_id, "incoming_request", &format!("via={via} {request_timing} ignored=true parsed=false"));
                }
                continue;
            };
            self.maybe_ack(&event, via);
            if via == "ws" {
                self.note_ws_action(event.call_id, &norm);
            }
            if let Some(first_via) = self.duplicate(&event, is_reject || is_cancel, via) {
                if !request_timing.is_empty() {
                    self.trace.note(
                        event.call_id,
                        "incoming_request",
                        &format!(
                            "via={via} ignored=true reason=duplicate same_raw=true first_via={} {request_timing}",
                            safe_act(&first_via)
                        ),
                    );
                }
                continue;
            }
            if via != "ws" {
                let is_stale_incoming = matches!(norm.as_str(), "request" | "grouprequest")
                    && seconds.is_some_and(|s| {
                        let max_age = env_seconds("ZALO_PC_INCOMING_MAX_AGE", MAX_INCOMING_AGE, 86400.0).as_secs_f64();
                        max_age > 0.0 && (crate::auth::now() - s) > max_age
                    });
                let is_dup_of_ws = self.was_seen_by_ws(event.call_id, &norm)
                    || (matches!(norm.as_str(), "request" | "grouprequest") && self.store.has_call(event.call_id));
                if !is_dup_of_ws && !is_stale_incoming {
                    report.fresh_events += 1;
                    if report.first_call_id.is_none() {
                        report.first_call_id = Some(event.call_id);
                        report.delay_ms = event_delay_ms;
                    }
                }
            }
            if matches!(norm.as_str(), "request" | "grouprequest") {
                let cid = event.call_id;
                let reason = if cancelled_in_batch.contains(&cid) {
                    Some("zalo_cancelled_in_batch")
                } else if self.event_dedup.lock().unwrap().ended(cid) {
                    Some("zalo_cancelled")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    self.trace.note(
                        cid,
                        "incoming_request",
                        &format!("via={via} {request_timing} ignored=true reason={reason}"),
                    );
                    continue;
                }
            }
            match norm.as_str() {
                "request" => {
                    let cid = event.call_id;
                    let was_new = !self.store.has_call(cid);
                    self.incoming_request(event, via, ws_cmd, &request_timing);
                    if was_new && self.store.has_call(cid) {
                        requested_in_batch.insert(cid);
                    }
                }
                "grouprequest" => {
                    let layers = super::relay::layers(&event.raw);
                    let raw_group = field(&layers, &["groupId", "group_id", "grid", "gid"])
                        .and_then(|value| value_text(&value))
                        .unwrap_or_else(|| event.caller_id.clone());
                    let group = self.canonical_thread("group", &raw_group);
                    let peer = self.resolve_peer("group", &group, &event.caller_name);
                    if let Some(entry) = self.store.group_incoming(event.call_id, &peer, &group, crate::auth::now()) {
                        self.trace.note(
                            event.call_id,
                            "incoming_request",
                            &format!("via={via} call_type=group {request_timing} peer={} unsupported=group", trace::mask_middle(&peer)),
                        );
                        self.changed(&entry, "incoming");
                        self.arm_incoming_timeout(event.call_id);
                        self.maybe_schedule_auto_answer(event.call_id, "group", &group);
                    } else {
                        self.trace.note(event.call_id, "incoming_request", &format!("via={via} {request_timing} ignored=true reason=duplicate"));
                    }
                    requested_in_batch.insert(event.call_id);
                }
                "ringring" => {
                    self.trace.note(event.call_id, "ringring", &format!("via={via} direction=rx"));
                }
                "answer" | "accept" => {
                    let cur_status = self.store.find(event.call_id).map(|c| c.status).unwrap_or_else(|| "none".into());
                    if cur_status == "incoming" && !self.is_answering(event.call_id) {
                        self.trace.note(
                            event.call_id,
                            "accepted_elsewhere",
                            &format!("via={via} act={} status=incoming", safe_act(&event.action)),
                        );
                        self.finish(event.call_id, "answered_elsewhere");
                    } else {
                        self.trace.note(
                            event.call_id,
                            "signal_rx",
                            &format!("via={via} act={} status={cur_status}", safe_act(&event.action)),
                        );
                        if norm == "answer" && cur_status == "sent" {
                            self.peer_answer(event.call_id);
                        }
                    }
                }
                "answerack" => {
                    let cur_status = self.store.find(event.call_id).map(|c| c.status).unwrap_or_else(|| "none".into());
                    if cur_status == "incoming" && !self.is_answering(event.call_id) {
                        self.trace.note(
                            event.call_id,
                            "accepted_elsewhere",
                            &format!("via={via} act=answerack status=incoming"),
                        );
                        self.finish(event.call_id, "answered_elsewhere");
                    } else {
                        self.trace.note(
                            event.call_id,
                            "answer_ack",
                            &format!("via={via} direction=rx status={cur_status}"),
                        );
                    }
                }
                "busy" | "callbusy" | "busycall" => {
                    let cur_status = self.store.find(event.call_id).map(|c| c.status).unwrap_or_else(|| "none".into());
                    self.trace.note(
                        event.call_id,
                        "busy",
                        &format!("via={via} direction=rx act={} status={cur_status}", safe_act(&event.action)),
                    );
                    if matches!(cur_status.as_str(), "incoming" | "sent") {
                        self.finish(event.call_id, "busy");
                    }
                }
                _ if is_reject => {
                    cancelled_in_batch.insert(event.call_id);
                    let same_batch = requested_in_batch.contains(&event.call_id);
                    let cancel_reason = if same_batch { "zalo_cancelled_in_batch" } else { "zalo_cancelled" };
                    let cur_status = self.store.find(event.call_id).map(|c| c.status).unwrap_or_else(|| "none".into());
                    self.trace.note(
                        event.call_id,
                        "cancel_remote",
                        &format!("via={via} act={} prev_status={cur_status} same_batch={same_batch} reason={cancel_reason}", safe_act(&event.action)),
                    );
                    if cur_status == "incoming" {
                        let reason = if norm.contains("timeout") {
                            "ring_timeout"
                        } else if norm.contains("busy") {
                            "busy"
                        } else {
                            "rejected_elsewhere"
                        };
                        self.finish(event.call_id, reason);
                    } else if cur_status == "sent" {
                        self.peer_end(event.call_id, "cancel");
                    }
                }
                "onoffcamera" => {
                    let layers = super::relay::layers(&event.raw);
                    if let Some(on) = layers.iter().rev().find_map(|v| v["type"].as_i64().or_else(|| v["type"].as_str()?.parse().ok())).filter(|n| matches!(n, 0 | 1)) {
                        self.trace.note(event.call_id, "video_signal", &format!("via={via} act=onoffcamera on={}", on == 1));
                        self.peer_video(event.call_id, on == 1, true);
                        if let Some(media) = &self.media {
                            let on = media.snapshot(event.call_id).and_then(|state| state.video).is_some_and(|video| video["alive"] == true);
                            let _ = media.camera_state(event.call_id, on);
                        }
                    }
                }
                "audiotovideo" | "requestaudio2video" => {
                    let layers = super::relay::layers(&event.raw);
                    let reason_code = event
                        .raw
                        .get("reason")
                        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse::<u64>().ok()))
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|&c| matches!(c, 2 | 7 | 8 | 10 | 11));
                    let status = field(&layers, &["status"])
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
                    let code = reason_code.unwrap_or_else(|| match status {
                        Some(2) => super::wire::CTRL_VIDEO_UPGRADE_ACCEPT,
                        Some(3) => super::wire::CTRL_VIDEO_UPGRADE_REJECT,
                        _ => super::wire::CTRL_VIDEO_UPGRADE_REQUEST,
                    });
                    let json_payload = event.raw.get("data").and_then(|v| match v {
                        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
                        Value::Object(_) => Some(v.to_string()),
                        _ => None,
                    });
                    self.trace.note(
                        event.call_id,
                        "video_signal",
                        &format!("via={via} act={} status={}", safe_act(&event.action), status.unwrap_or(1)),
                    );
                    self.handle_peer_control(event.call_id, via, code, json_payload.as_deref());
                }
                _ if is_cancel => {
                    cancelled_in_batch.insert(event.call_id);
                    let same_batch = requested_in_batch.contains(&event.call_id);
                    let before = self.store.find(event.call_id);
                    let prev_status = before.as_ref().map(|c| c.status.as_str()).unwrap_or("none");
                    let layers = super::relay::layers(&event.raw);
                    let code_part = field(&layers, &["status", "reason", "endReason"])
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok()))
                        .map(|c| format!(" status={c}"))
                        .unwrap_or_default();
                    let stage = if norm.contains("cancel") || prev_status == "incoming" {
                        "cancel_remote"
                    } else {
                        "signal_rx"
                    };
                    let batch_part = if stage == "cancel_remote" {
                        let cancel_reason = if same_batch { "zalo_cancelled_in_batch" } else { "zalo_cancelled" };
                        format!(" same_batch={same_batch} reason={cancel_reason}")
                    } else {
                        String::new()
                    };
                    self.trace.note(
                        event.call_id,
                        stage,
                        &format!("via={via} act={} prev_status={prev_status}{code_part}{batch_part}", safe_act(&event.action)),
                    );
                    self.peer_end(event.call_id, &event.action);
                }
                _ => {
                    let cur_status = self.store.find(event.call_id).map(|c| c.status).unwrap_or_else(|| "none".into());
                    self.trace.note(
                        event.call_id,
                        "signal_rx",
                        &format!("via={via} act={} status={cur_status} ignored=true", safe_act(&event.action)),
                    );
                }
            }
        }
        report
    }

    fn duplicate(&self, event: &CallEvent, ends_call: bool, via: &str) -> Option<String> {
        let key = crate::auth::digest(&format!("{}|{}|{}", event.action, event.call_id, event.raw));
        let mut dedup = self.event_dedup.lock().unwrap();
        dedup.seen.retain(|_, entry| entry.at.elapsed() < Duration::from_secs_f64(DEDUP_TTL_SECS));
        if let Some(entry) = dedup.seen.get(&key) {
            return Some(entry.via.clone());
        }
        if dedup.seen.len() >= DEDUP_MAX_ENTRIES {
            if let Some(oldest) = dedup.seen.iter().min_by_key(|(_, entry)| entry.at).map(|(key, _)| key.clone()) {
                dedup.seen.remove(&oldest);
            }
        }
        let at = Instant::now();
        let wall = crate::auth::now();
        dedup.seen.insert(key, DedupEntry { at, wall, via: via.to_owned() });
        if ends_call {
            // Ghi mốc kết thúc cùng khóa trùng để khởi động lại không nạp thiếu một trong hai.
            dedup.note_end(event.call_id, at, wall);
        }
        // Lưu bền ngay khi ghi nhận khóa mới để tiến trình chết/khởi động lại giữa
        // chừng vẫn nhận ra bản phát lại; lỗi ghi không chặn xử lý cuộc gọi.
        let persisted = dedup.save();
        drop(dedup);
        if persisted == Some(false) {
            self.trace.note_general("dedup_persist", "ok=false reason=persist_failed");
        }
        None
    }

    fn incoming_request(self: &Arc<Self>, event: CallEvent, via: &str, ws_cmd: Option<u64>, timing: &str) {
        if self.store.has_call(event.call_id) {
            let prev_raw = self.incoming_raw.lock().unwrap().get(&event.call_id).cloned();
            let shape = incoming_shape_detail(&event.raw, ws_cmd);
            let cmp = if let Some(prev) = prev_raw {
                let prev_ls = super::relay::layers(&prev);
                let cur_ls = super::relay::layers(&event.raw);
                let prev_rtp = event_address(&prev_ls, true);
                let prev_sess = field(&prev_ls, &["session", "sessId"])
                    .and_then(|v| value_text(&v))
                    .unwrap_or_default();
                let same_rtp = prev_rtp == event.rtp_address;
                let same_sess = prev_sess == event.session_id;
                let same_srtp = super::relay::srtp_mode(&prev_ls) == super::relay::srtp_mode(&cur_ls)
                    && field(&prev_ls, &["srtpKey", "srtp_key"]) == field(&cur_ls, &["srtpKey", "srtp_key"]);
                let same_uid = field(&prev_ls, &["uidTo"]).and_then(|v| super::relay::u32_id(&v))
                    == field(&cur_ls, &["uidTo"]).and_then(|v| super::relay::u32_id(&v))
                    && field(&prev_ls, &["uidFrom"]).and_then(|v| super::relay::u32_id(&v))
                        == field(&cur_ls, &["uidFrom"]).and_then(|v| super::relay::u32_id(&v));
                format!(" same_raw=false same_rtp={same_rtp} same_sess={same_sess} same_srtp={same_srtp} same_uid={same_uid}")
            } else {
                String::new()
            };
            self.trace.note(
                event.call_id,
                "incoming_request",
                &format!("via={via} ignored=true reason=duplicate{cmp} {timing} {shape}"),
            );
            return;
        }
        if let Some(seconds) = signal_timestamp_seconds(event.timestamp) {
            let max_age = env_seconds("ZALO_PC_INCOMING_MAX_AGE", MAX_INCOMING_AGE, 86400.0).as_secs_f64();
            let age = crate::auth::now() - seconds;
            if max_age > 0.0 && age > max_age {
                self.trace.note(event.call_id, "incoming_request", &format!("via={via} {timing} ignored=true reason=stale_event age_s={age:.0}"));
                return;
            }
        }
        let now = crate::auth::now();
        let call_type = if event.call_type == 1 { "video" } else { "user" };
        let canon_caller_id = self.canonical_thread(call_type, &event.caller_id);
        if contacts::is_valid_display_name(&event.caller_name, &canon_caller_id) {
            let book = self.contacts.lock().unwrap().clone();
            if let Some(book) = book {
                book.remember_profile(&canon_caller_id, &event.caller_name);
            }
        }
        let peer = self.resolve_peer(call_type, &canon_caller_id, &event.caller_name);
        let live = self.live_calls();
        let busy_active = {
            let sessions = self.media_sessions.lock().unwrap();
            live.iter().find_map(|c| {
                let cid = c.call_id.parse::<u32>().ok()?;
                (matches!(c.status.as_str(), "sent" | "answered") && sessions.contains_key(&cid)).then_some(cid)
            })
        };
        if let Some(active_id) = busy_active {
            self.trace.note(event.call_id, "incoming_request", &format!("via={via} call_type={call_type} {timing} ignored=true reason=busy"));
            if let Some(entry) = self.store.busy(event.call_id, &peer, &canon_caller_id, call_type, now) {
                self.trace.note(
                    event.call_id,
                    "busy",
                    &format!("via={via} active_call_id={active_id} call_type={call_type}"),
                );
                self.changed(&entry, "ended");
                {
                    let signaling = self.signaling.clone();
                    let trace = self.trace.clone();
                    let busy_caller_id = canon_caller_id.clone();
                    tokio::spawn(async move {
                        let r1 = signaling.voicecall("cancel", json!({"callerId":busy_caller_id,"callId":event.call_id,"callType":if call_type == "video" { 3 } else { 1 },"status":0,"imei":signaling.device()})).await;
                        let r2 = signaling.voicecall("endcall", json!({"uidTo":busy_caller_id,"callId":event.call_id,"status":3,"imei":signaling.device()})).await;
                        let detail = match (&r1, &r2) {
                            (Ok(_), Ok(_)) => "async=true signal=cancel_endcall ok=true".into(),
                            (Err(e), _) | (_, Err(e)) => format!("async=true signal=cancel_endcall ok=false {}", chat_error_detail(e)),
                        };
                        trace.note(event.call_id, "busy", &detail);
                    });
                }
            }
            return;
        }
        for old in &live {
            if let Ok(old_id) = old.call_id.parse::<u32>() {
                self.trace.note(old_id, "supersede", &format!("by_call_id={} via={via}", event.call_id));
                self.trace.note(event.call_id, "supersede", &format!("replaced_call_id={old_id} via={via}"));
                self.finish(old_id, "superseded_by_new_call");
            }
        }
        let (entry, superseded) = self.store.incoming_taking_superseded(event.call_id, &peer, &canon_caller_id, call_type, now);
        for old in &superseded {
            self.cleanup_superseded(old);
        }
        let Some(entry) = entry else {
            self.trace.note(event.call_id, "incoming_request", &format!("via={via} {timing} ignored=true reason=duplicate"));
            return;
        };
        let calls_seen = self.calls_seen.fetch_add(1, Ordering::AcqRel) + 1;
        let startup_detail = self.startup_detail(calls_seen);
        let shape_detail = incoming_shape_detail(&event.raw, ws_cmd);
        self.trace.note(
            event.call_id,
            "incoming_request",
            &format!(
                "via={via} call_type={call_type} {timing} peer={} has_rtp={} rtp={} has_session={} session_len={} {shape_detail} {startup_detail}",
                trace::mask_middle(&peer),
                !event.rtp_address.is_empty(),
                trace::safe_relay_addr(&event.rtp_address),
                !event.session_id.is_empty(),
                event.session_id.len(),
            ),
        );
        self.answered_results.lock().unwrap().remove(&event.call_id);
        self.incoming_raw.lock().unwrap().insert(event.call_id, event.raw.clone());
        let auto_caller_id = canon_caller_id.clone();
        self.offers.lock().unwrap().insert(event.call_id, IncomingOffer {
            caller_id: canon_caller_id,
            session_id: event.session_id,
            codec: event.codec.unwrap_or_else(|| CODEC.into()),
            rtp_address: event.rtp_address,
            rtcp_address: event.rtcp_address,
            call_type: event.call_type,
            received_at: now,
            signal_ts: signal_timestamp_seconds(event.timestamp),
            ringring_sent: false,
        });
        self.changed(&entry, "incoming");
        self.arm_incoming_timeout(event.call_id);
        let call_id = event.call_id;
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            if let Some(service) = weak.upgrade() {
                let _ = service.ring_incoming(call_id, "async").await;
            }
        });
        self.maybe_schedule_auto_answer(event.call_id, call_type, &auto_caller_id);
    }

    async fn ring_incoming(&self, call_id: u32, mode: &str) -> Result<(), CallServiceError> {
        let (caller_id, mut cancel) = {
            // Chờ cả batch, vì cancel có thể đứng ngay sau request trong cùng gói.
            let _batch = self.batch_gate.lock().unwrap();
            let mut signals = self.call_cancel.lock().unwrap();
            self.require_incoming(call_id)?;
            let offers = self.offers.lock().unwrap();
            let offer = offers.get(&call_id).ok_or(CallServiceError::Business("no_incoming_call"))?;
            if offer.ringring_sent {
                self.trace.note(call_id, "ringring", "already_sent=true");
                return Ok(());
            }
            let cancel = signals.entry(call_id).or_insert_with(|| tokio::sync::watch::channel(()).0).subscribe();
            (offer.caller_id.clone(), cancel)
        };
        self.require_incoming(call_id)?;
        let mut body = json!({"callerId":caller_id,"callId":call_id,"status":0,"imei":self.signaling.device()});
        if self.signaling.is_mobile() {
            let raw = self.incoming_raw.lock().unwrap().get(&call_id).cloned().unwrap_or(Value::Null);
            let force = std::env::var("ZALO_PC_INCOMING_SRTP").unwrap_or_default();
            body["srtpMode"] = json!(mobile_incoming_srtp_mode(&raw, &force));
        }
        let result = tokio::select! {
            biased;
            _ = cancel.changed() => return Err(CallServiceError::Business("no_incoming_call")),
            result = self.signaling.voicecall("ringring", body) => result,
        };
        self.require_incoming(call_id)?;
        match result {
            Ok(_) => {
                if let Some(offer) = self.offers.lock().unwrap().get_mut(&call_id) {
                    offer.ringring_sent = true;
                }
                self.trace.note(call_id, "ringring", &format!("{mode}=true ok=true"));
            }
            Err(err) => self.trace.note(call_id, "ringring", &format!("{mode}=true ok=false {}", chat_error_detail(&err))),
        }
        Ok(())
    }

    fn peer_answer(self:&Arc<Self>, call_id: u32) {
        self.peer_answer_source(call_id,"sync");
    }

    fn peer_answer_source(self:&Arc<Self>,call_id:u32,source:&str) {
        self.transition_peer_answer(call_id,source,false);
    }

    fn transition_peer_answer(self:&Arc<Self>,call_id:u32,source:&str,allow_incoming:bool) {
        let Some(before) = self.store.find(call_id) else { return; };
        if before.status!="sent"&&!(allow_incoming&&before.status=="incoming") { return; }
        let Some((entry,changed)) = self.store.transition_answered(call_id, source, crate::auth::now()) else { return; };
        if !changed{return;}
        self.trace.note(call_id, "peer_answer", &format!("source={source} direction={} prev_status={}", before.direction, before.status));
        if let Some(media)=&self.media {media.mark_answered(call_id);}
        self.auto_media_devices(call_id);
        self.changed(&entry, "answered");
        if !allow_incoming||before.direction=="out" {
            let signaling = self.signaling.clone(); let peer = before.thread_id;
            let imei = signaling.device().to_owned();
            let trace = self.trace.clone();
            tokio::spawn(async move {
                match signaling.voicecall("answerack", json!({"calleeId":peer,"callId":call_id,"status":0,"imei":imei})).await {
                    Ok(_) => trace.note(call_id, "answer_ack", "ok=true"),
                    Err(err) => trace.note(call_id, "answer_ack", &format!("ok=false {}", chat_error_detail(&err))),
                }
            });
        }
    }

    pub fn mark_answered_api(self:&Arc<Self>,requested:Option<u32>)->Option<Value> {
        let target = match requested {
            // «incoming» phải được: HA báo đã nghe cuộc gọi ĐẾN qua /api/call/answered (test m7_ops). Chỉ chặn cuộc đã kết thúc/không liên quan.
            Some(id) => self.store.find(id).filter(|call| matches!(call.status.as_str(), "incoming" | "sent" | "answered")),
            None => self.store.active(),
        }?;
        let call_id=target.call_id.parse::<u32>().ok()?;
        self.transition_peer_answer(call_id,"api",true);
        let entry=self.store.find(call_id).filter(|call|call.status=="answered")?;
        Some(json!({"ok":true,"call_id":call_id,"status":entry.status,"answered_at":entry.answered_at,"answer_source":entry.answer_source}))
    }

    fn peer_end(&self, call_id: u32, action: &str) {
        let Some(before) = self.store.find(call_id) else { return; };
        let reason = if before.status == "incoming" { "missed" }
            else if action.to_ascii_lowercase().contains("cancel") { "peer_declined" } else { "peer_ended" };
        self.finish(call_id,reason);
    }

    fn arm_incoming_timeout(self: &Arc<Self>, call_id: u32) {
        if self.incoming_ring_timeout.is_zero() { return; }
        let weak = Arc::downgrade(self);
        let delay = self.incoming_ring_timeout;
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let cancel = self.call_cancel_rx(call_id);
            runtime.spawn(async move {
                if !sleep_or_cancelled(delay, cancel).await { return; }
                let Some(service) = weak.upgrade() else { return; };
                while service.is_answering(call_id) {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                if service.store.find(call_id).is_none_or(|entry| entry.status != "incoming") { return; }
                if let Some(entry) = service.finish(call_id, "ring_timeout") {
                    service.trace.note(call_id, "ring_timeout", &format!("direction=in timeout_ms={} call_type={}", delay.as_millis(), entry.call_type));
                }
            });
        }
    }

    /// Bản ghi cuộc gọi (`chat.recommended`: `recommened.calltime` / `recommened.misscall`) xác nhận cuộc gọi đã kết thúc ở thiết bị khác.
    pub fn handle_call_record(&self, call_id: u32, missed: bool) {
        let Some(before) = self.store.find(call_id) else { return; };
        if before.status != "incoming" { return; }
        let reason = if missed { "missed" } else { "answered_elsewhere" };
        let stage = if missed { "cancel_remote" } else { "accepted_elsewhere" };
        self.trace.note(call_id, stage, &format!("via=call_record missed={missed} reason={reason}"));
        self.finish(call_id, reason);
    }

    fn cleanup_superseded(&self, entry: &super::CallEntry) {
        let Ok(call_id) = entry.call_id.parse::<u32>() else { return; };
        self.cancel_call_timers(call_id);
        let final_media = self.media.as_ref().and_then(|m| m.snapshot(call_id));
        self.offers.lock().unwrap().remove(&call_id);
        self.incoming_raw.lock().unwrap().remove(&call_id);
        self.media_sessions.lock().unwrap().remove(&call_id);
        self.connected.lock().unwrap().remove(&call_id);
        self.device_options.lock().unwrap().remove(&call_id);
        self.media_state.lock().unwrap().remove(&call_id);
        self.call_gains.lock().unwrap().remove(&call_id);
        self.pcm_rem.lock().unwrap().remove(&call_id);
        self.mic_owner.lock().unwrap().remove(&call_id);
        self.client_audio_metrics.lock().unwrap().remove(&call_id);
        self.answered_results.lock().unwrap().remove(&call_id);
        self.video_upgrade.lock().unwrap().remove(&call_id);
        if let Some(media) = &self.media {
            let _ = media.stop(call_id);
        }
        let final_counters = self
            .media
            .as_ref()
            .and_then(|m| m.diagnostics(call_id))
            .or_else(|| final_media.as_ref().map(|s| s.counters.clone()))
            .unwrap_or(Value::Null);
        self.changed_with_counters(entry, "ended", Some(&final_counters));
    }

    fn finish(&self,call_id:u32,reason:&str)->Option<super::CallEntry> {
        let entry=self.store.end(call_id,reason,crate::auth::now())?;
        self.cancel_call_timers(call_id);
        let final_media=self.media.as_ref().and_then(|m|m.snapshot(call_id));
        self.offers.lock().unwrap().remove(&call_id);self.incoming_raw.lock().unwrap().remove(&call_id);
        self.media_sessions.lock().unwrap().remove(&call_id);self.connected.lock().unwrap().remove(&call_id);
        self.device_options.lock().unwrap().remove(&call_id);self.media_state.lock().unwrap().remove(&call_id);
        self.call_gains.lock().unwrap().remove(&call_id);self.pcm_rem.lock().unwrap().remove(&call_id);
        self.mic_owner.lock().unwrap().remove(&call_id);
        let client_audio = self.client_audio_metrics.lock().unwrap().remove(&call_id);
        self.answered_results.lock().unwrap().remove(&call_id);
        self.video_upgrade.lock().unwrap().remove(&call_id);
        self.video_upgrade.lock().unwrap().remove(&call_id);
        if let Some(media)=&self.media {let _=media.stop(call_id);}
        let mut final_counters = self
            .media
            .as_ref()
            .and_then(|m| m.diagnostics(call_id))
            .or_else(|| final_media.as_ref().map(|s| s.counters.clone()))
            .unwrap_or(Value::Null);
        if let Some(ca) = client_audio {
            if !final_counters.is_object() {
                final_counters = json!({});
            }
            if let Some(obj) = final_counters.as_object_mut() {
                ca.merge_into_json(obj);
            }
        }
        {
            let c = &final_counters;
            let has_video = c["video_mode"].is_string()
                || c["video_tx"].as_u64().unwrap_or(0) > 0
                || c["video_frames_tx"].as_u64().unwrap_or(0) > 0
                || c["video_keyframes_tx"].as_u64().unwrap_or(0) > 0
                || c["video_rtcp_blocks"].as_u64().unwrap_or(0) > 0
                || c["video_rtcp_nack"].as_u64().unwrap_or(0) > 0
                || c["video_rtcp_pli"].as_u64().unwrap_or(0) > 0;
            if has_video {
                let mode = c["video_mode"].as_str().unwrap_or("-");
                let w = c["video_w"].as_u64().unwrap_or(0);
                let h = c["video_h"].as_u64().unwrap_or(0);
                let fps = c["video_fps"].as_u64().unwrap_or(0);
                let kbps = c["video_kbps"].as_u64().map_or_else(|| "-".to_owned(), |k| k.to_string());
                let tier = video_tier_label(w, h);
                let reason = c["video_reason"].as_str().unwrap_or("-");
                let target_tier = c["video_target_tier"].as_str().unwrap_or("-");
                let target_kbps = c["video_target_kbps"].as_u64().map_or_else(|| "-".to_owned(), |k| k.to_string());
                let target_fps = c["video_target_fps"].as_u64().map_or_else(|| "-".to_owned(), |f| f.to_string());
                let target_level = c["video_target_level"].as_u64().map_or_else(|| "-".to_owned(), |l| l.to_string());
                self.trace.note(
                    call_id,
                    "video_source",
                    &format!(
                        "mode={mode} w={w} h={h} fps={fps} kbps={kbps} video_tx={} video_frames_tx={} video_keyframes_tx={} rtcp_blocks={} rtcp_loss={} rtcp_nack={} rtcp_pli={} rtcp_jitter={} level={} restarts={} pli_restarts={} tier={tier} reason={reason} target_tier={target_tier} target_kbps={target_kbps} target_fps={target_fps} target_level={target_level}",
                        c["video_tx"].as_u64().unwrap_or(0),
                        c["video_frames_tx"].as_u64().unwrap_or(0),
                        c["video_keyframes_tx"].as_u64().unwrap_or(0),
                        c["video_rtcp_blocks"].as_u64().unwrap_or(0),
                        c["video_rtcp_loss"].as_u64().unwrap_or(0),
                        c["video_rtcp_nack"].as_u64().unwrap_or(0),
                        c["video_rtcp_pli"].as_u64().unwrap_or(0),
                        c["video_rtcp_jitter"].as_u64().unwrap_or(0),
                        c["video_level"].as_u64().unwrap_or(0),
                        c["video_restarts"].as_u64().unwrap_or(0),
                        c["video_pli_restarts"].as_u64().unwrap_or(0),
                    ),
                );
            }
        }
        self.changed_with_counters(&entry, "ended", Some(&final_counters));
        {
            if let Some(status)=logend_status(&entry) {
                let signaling=self.signaling.clone();let partner=entry.thread_id.clone();let role=entry.direction!="in";
                let duration=entry.answered_at.map(|at|(entry.ended_at.unwrap_or(at)-at).max(0.0).round() as u64).unwrap_or(0);
                let state=final_media.unwrap_or_default();
                let rx_pkts=state.counters["rtp_rx"].as_u64().unwrap_or(0);
                let tx_pkts=state.counters["rtp_tx"].as_u64().unwrap_or(0);
                let logdata=json!({"Codec":["opus/16000/1","20"],"NewZRTC":1,"RxTotalPkt":rx_pkts,
                    "TxTotalPkt":tx_pkts,"SrtpMode":u8::from(state.srtp_wired),"sysInfo":"zalo-rs"}).to_string();
                let trace=self.trace.clone();
                if let Ok(runtime)=tokio::runtime::Handle::try_current(){runtime.spawn(async move {
                    let res=signaling.voicecall("logendcall",json!({"call_id":call_id,"partner_id":partner,"status":status,"logdata":logdata,"duration":duration,"role":role,"imei":signaling.device()})).await;
                    let detail=match res {
                        Ok(_) => format!("status={status} duration={duration} rx={rx_pkts} tx={tx_pkts} ok=true"),
                        Err(ref err) => format!("status={status} duration={duration} rx={rx_pkts} tx={tx_pkts} ok=false {}", chat_error_detail(err)),
                    };
                    trace.note(call_id, "logendcall", &detail);
                });}
            }
        }
        Some(entry)
    }

    pub fn shutdown(&self) {
        for call in self.live_calls(){self.finish(call.call_id.parse().unwrap(),"session_ended");}
    }

    fn live_calls(&self)->Vec<super::CallEntry> {
        self.store.snapshot()["calls"].as_array().into_iter().flatten().filter_map(|v|serde_json::from_value::<super::CallEntry>(v.clone()).ok())
            .filter(|call|super::LIVE_STATUSES.contains(&call.status.as_str())).collect()
    }

    pub fn snapshot(&self)->Value {
        let mut value=self.store.snapshot();
        if let Some(calls)=value["calls"].as_array_mut(){for call in calls {
            let raw_tid=call["thread_id"].as_str().unwrap_or("").to_owned();
            let kind=call["type"].as_str().unwrap_or("user").to_owned();
            let tid=self.canonical_thread(&kind,&raw_tid);
            if tid!=raw_tid { call["thread_id"]=json!(tid); }
            let cur_peer=call["peer"].as_str().unwrap_or("").to_owned();
            call["peer"]=json!(self.resolve_peer(&kind,&tid,&cur_peer));
            if call["status"]=="incoming" {
                let started_at = call["started_at"].as_f64().unwrap_or(0.0);
                let signal_ts = call["call_id"]
                    .as_str()
                    .and_then(|s| s.parse::<u32>().ok())
                    .and_then(|id| self.offers.lock().unwrap().get(&id).and_then(|o| o.signal_ts));
                let ring_started = signal_ts
                    .filter(|ts| *ts <= started_at && (started_at - *ts) <= MAX_INCOMING_AGE)
                    .unwrap_or(started_at);
                let remaining = (ring_started + self.min_ring.as_secs_f64() - crate::auth::now()).max(0.0);
                call["answer_wait"]=json!((remaining*10.0).round()/10.0);
            }
            if let Some(id)=call["call_id"].as_str().and_then(|s|s.parse::<u32>().ok()) {
                if self.media_sessions.lock().unwrap().contains_key(&id) {
                    let state=self.media.as_ref().and_then(|m|m.snapshot(id)).unwrap_or_else(||self.media_state.lock().unwrap().get(&id).cloned().unwrap_or_default());
                    let settings=self.call_devices(id,super::devices::defaults());
                    let (mic_gain,speaker_gain)=self.effective_gain(id,&settings);
                    call["media"]=json!({"srtp":if state.srtp_wired{"wired"}else{"not-wired"},"mic":state.mic,"speaker":state.speaker,"video":state.video,
                        "video_viewers":state.video_viewers,
                        "gain":{"mic":mic_gain,"speaker":speaker_gain},"settling":false});
                    if let Some(token)=state.audio_token {call["media"]["audio_token"]=json!(token);}
                    if let Some(token)=state.video_token {call["media"]["video_token"]=json!(token);}
                    if let Some(video)=state.peer_video {call["media"]["peer_video"]=video;}
                    if state.ffmpeg_missing {
                        call["media"]["ffmpeg_missing"]=json!(true);
                        call["media"]["video_error"]=json!("video_ffmpeg_missing");
                    }
                    if state.counters.is_object(){call["media"]["counters"]=state.counters;}
                }
            }
        }}
        let active_id=value["active"]["call_id"].as_str().map(str::to_owned);
        if let Some(active_id)=active_id {
            if let Some(active)=value["calls"].as_array().and_then(|calls|calls.iter().find(|call|call["call_id"]==active_id)).cloned(){value["active"]=active;}
        }
        value
    }

    fn changed(&self, entry: &super::CallEntry, suffix: &str) {
        self.changed_with_counters(entry, suffix, None);
    }

    fn changed_with_counters(&self, entry: &super::CallEntry, suffix: &str, counters: Option<&Value>) {
        if matches!(entry.status.as_str(), "ended" | "error") {
            if let Ok(call_id) = entry.call_id.parse::<u32>() {
                let fallback = if counters.is_none() {
                    self.media
                        .as_ref()
                        .and_then(|m| m.diagnostics(call_id))
                        .unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                let final_counters = counters.unwrap_or(&fallback);
                let duration = entry
                    .answered_at
                    .map(|at| (entry.ended_at.unwrap_or(at) - at).max(0.0).round() as u64)
                    .unwrap_or(0);
                let srtp_key_probe = self.trace.take_srtp_key_probe_summary(call_id);
                {
                    let mut summaries = self.ended_audio_summaries.lock().unwrap();
                    let now = Instant::now();
                    if summaries.len() >= 32 {
                        summaries.retain(|_, s| now.saturating_duration_since(s.ended_at) <= Duration::from_secs(60));
                    }
                    summaries.insert(
                        call_id,
                        EndedAudioSummary {
                            duration,
                            counters: final_counters.clone(),
                            srtp_key_probe: srtp_key_probe.clone(),
                            ended_at: now,
                        },
                    );
                }
                self.trace.note(
                    call_id,
                    "media_summary",
                    &media_summary_detail(duration, final_counters, srtp_key_probe.as_deref()),
                );
            }
        }
        self.trace.record(entry,suffix);
        let now = crate::auth::now();
        let tid = self.canonical_thread(&entry.call_type, &entry.thread_id);
        let peer = self.resolve_peer(&entry.call_type, &tid, &entry.peer);
        self.events.publish_for(&self.own, json!({"type":"call","at":now}));
        let mut payload = json!({"event":"call","type":format!("call.{suffix}"),"account_id":self.own,"account":self.own,"sent_at":now as u64,
            "call_id":entry.call_id,"thread_id":tid,"peer":peer,"call_type":entry.call_type,
            "status":entry.status,"started_at":entry.started_at,"ended_at":entry.ended_at});
        if !entry.detail.is_empty() { payload["detail"]=json!(entry.detail);payload["end_reason"] = json!(entry.detail); }
        if suffix=="incoming" {payload["contact_status"]=json!(self.contact_status(&entry.call_type,&tid));payload["call_type_raw"]=json!(if entry.call_type=="video"{1}else{0});}
        if entry.call_type=="group"{payload["group"]=json!(true);payload["group_id"]=json!(tid);}
        if !entry.answer_source.is_empty() { payload["answer_source"] = json!(entry.answer_source); }
        self.hooks.enqueue("call", payload);
    }

    fn peer_video(self:&Arc<Self>,id:u32,enabled:bool,request:bool) {
        let Some(call)=self.store.find(id).filter(|call|call.status=="answered")else{return;};
        let changed=call.diag["peer_video"]!=json!(enabled);
        self.store.diagnostic(id,json!({"peer_video":enabled}));
        if request {if let Some(media)=&self.media{media.peer_video_state(id,enabled);}}
        if changed {self.events.publish_for(&self.own,json!({"type":"call","at":crate::auth::now()}));if enabled&&request&&call.call_type!="video"{self.video_request(id);}}
    }
    fn video_request(self:&Arc<Self>,id:u32) {
        let Some(call)=self.store.find(id).filter(|call|call.status=="answered")else{return;};
        let request_token = self.video_upgrade.lock().unwrap().get(&id)
            .filter(|st| st.direction == "in" && st.status == "pending").map(|st| st.token);
        let Some(request_token) = request_token else {
            self.handle_peer_control(id, "camera", super::wire::CTRL_VIDEO_UPGRADE_REQUEST, None);
            return;
        };
        self.events.publish_for(&self.own,json!({"type":"call","at":crate::auth::now()}));
        let tid = self.canonical_thread(&call.call_type, &call.thread_id);
        let peer=self.resolve_peer(&call.call_type,&tid,&call.peer);
        let contact_status=self.contact_status(&call.call_type,&tid);
        self.hooks.enqueue("call",json!({"event":"call","type":"call.answered","account_id":self.own,"account":self.own,"sent_at":crate::auth::now() as u64,
            "call_id":call.call_id,"thread_id":tid,"peer":peer,"call_type":call.call_type,"status":"video_request",
            "started_at":call.started_at,"ended_at":call.ended_at,"answer_source":call.answer_source,"contact_status":contact_status}));
        let settings=self.call_devices(id,Value::Null);
        let enabled = settings["auto_video_on_request"] == true;
        let delay_s = settings["auto_video_delay"].as_u64().unwrap_or(0);
        self.trace.note(id, "auto_rule_eval", &format!("rule=auto_video_on_request enabled={enabled} delay_s={delay_s}"));
        if enabled {
            let at=call.answered_at;
            let weak=Arc::downgrade(self);
            let cancel=self.call_cancel_rx(id);
            tokio::spawn(async move {
                if !sleep_or_cancelled(Duration::from_secs(delay_s), cancel).await { return; }
                let Some(service)=weak.upgrade() else{return;};
                if service.store.find(id).is_some_and(|entry|entry.status=="answered"&&entry.answered_at==at) {
                    let settings=service.call_devices(id,Value::Null);
                    let res=service.respond_video_upgrade_for(id,true,None,Some(settings),Some(request_token)).await;
                    service.trace.note(id, "auto_answer_decision", &format!("rule=auto_video_on_request action=accept_video ok={}", res.is_ok()));
                } else {
                    service.trace.note(id, "auto_answer_decision", "rule=auto_video_on_request action=skip reason=call_ended");
                }
            });
        }
    }

    pub async fn request(self: &Arc<Self>, body: &Value) -> Result<Value, CallServiceError> {
        let raw_callee = body.get("callee_id").and_then(Value::as_str).unwrap_or("").trim();
        if raw_callee.is_empty() {
            self.trace.note_general("outgoing_request", "ok=false reason=thieu_callee_id");
            return Err(CallServiceError::Bad("thieu callee_id"));
        }
        let req_type = body.get("type").filter(|v| !v.is_null()).and_then(Value::as_str).unwrap_or("user");
        if req_type == "group" {
            self.trace.note_general("outgoing_request", "ok=false call_type=group reason=group_call_unsupported");
            return Err(CallServiceError::Unsupported("group_call_unsupported"));
        }
        if !matches!(req_type, "user" | "video") {
            self.trace.note_general("outgoing_request", "ok=false reason=loi_cau_hinh");
            return Err(CallServiceError::Bad("type phai la user|video|group"));
        }
        CALL_COUNTER.fetch_max(crate::auth::now() as u32,Ordering::Relaxed);
        let call_id=loop {
            let id=CALL_COUNTER.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|old|old.checked_add(1)).map_err(|_|CallServiceError::BadGateway("call_id_exhausted"))?+1;
            if !self.store.has_call(id){break id;}
        };
        let call_type = if body["video"] == true || req_type == "video" { "video" } else { "user" };
        let callee_owned = self.canonical_thread(call_type, raw_callee);
        let callee = callee_owned.as_str();
        let type_request = if call_type == "video" { 3 } else { 1 };
        let raw_peer = body.get("peer_name").and_then(Value::as_str).unwrap_or("");
        let peer = self.resolve_peer(call_type, callee, raw_peer);
        let has_codec = body.get("codec").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        let codec = body.get("codec").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(CODEC);
        self.trace.note(
            call_id,
            "outgoing_request",
            &format!("call_type={call_type} type_request={type_request} peer={} has_codec={has_codec}", trace::mask_middle(&peer)),
        );
        let request_body = json!({"calleeId":callee,"callId":call_id,"codec":codec,"typeRequest":type_request,"imei":self.signaling.device()});
        let allocation = match self.signaling.voicecall("requestcall", request_body).await {
            Ok(data) => data,
            Err(error) => {
                let detail = chat_error_detail(&error);
                self.trace.note(call_id, "outgoing_11300", &format!("ok=false {detail}"));
                self.trace.note(call_id, "error", &format!("from=outgoing_11300 {detail}"));
                let mut entry = self.store.error(call_id, &peer, callee, call_type, public_error(&error), crate::auth::now());
                entry.error_kind=classify_error(&error).into();self.store.error_kind(call_id,&entry.error_kind);
                self.changed(&entry, "error");
                return Err(CallServiceError::Upstream(error));
            }
        };
        if !self.signaling.is_active(){
            self.trace.note(call_id, "error", "from=outgoing_11300 reason=chua_dang_nhap");
            return Err(CallServiceError::Upstream(chat::Error::LoggedOut));
        }
        if let Some(status_code) = allocation.get("status").and_then(Value::as_i64).filter(|status| *status != 0) {
            self.trace.note(call_id, "outgoing_11300", &format!("code={status_code} ok=false reason=server_rejected"));
            self.trace.note(call_id, "error", &format!("from=outgoing_11300 code={status_code} reason=server_rejected"));
            let mut entry = self.store.error(call_id, &peer, callee, call_type, "server_rejected", crate::auth::now());
            entry.error_kind="server_rejected".into();self.store.error_kind(call_id,"server_rejected");
            self.changed(&entry, "error");
            return Err(CallServiceError::BadGateway("server_rejected"));
        }
        let alloc_code = allocation.get("status").and_then(Value::as_i64).unwrap_or(0);
        let alloc_preview = super::relay::allocation(&allocation);
        self.trace.note(
            call_id,
            "outgoing_11300",
            &format!(
                "code={alloc_code} ok=true has_relay={} rtp={} backups={} has_session={} has_local_session={} has_peer_session={}",
                alloc_preview.is_some(),
                alloc_preview.as_ref().map_or_else(|| "-".into(), |r| trace::safe_relay_addr(&r.rtp_address)),
                alloc_preview.as_ref().map_or(0, |r| r.backup_relays.len()),
                alloc_preview.as_ref().is_some_and(|r| !r.session_id.is_empty()),
                alloc_preview.as_ref().is_some_and(|r| r.local_session.is_some()),
                alloc_preview.as_ref().is_some_and(|r| r.peer_session.is_some()),
            ),
        );
        let prev_live = self.live_calls();
        let mut prev_hints: HashMap<u32, (String, String)> = HashMap::new();
        for active in &prev_live {
            if let Ok(old_id) = active.call_id.parse::<u32>() {
                if self.signaling.is_mobile() {
                    prev_hints.insert(old_id, self.call_relay_hint(old_id));
                }
                self.trace.note(old_id, "supersede", &format!("by_call_id={call_id}"));
                self.trace.note(call_id, "supersede", &format!("replaced_call_id={old_id}"));
                self.finish(old_id, "superseded_by_new_call");
            }
        }
        let (entry, extra_superseded) = self.store.outgoing_taking_superseded(call_id, &peer, callee, call_type, crate::auth::now());
        for old in &extra_superseded {
            if self.signaling.is_mobile()
                && let Ok(old_id) = old.call_id.parse::<u32>()
            {
                prev_hints.entry(old_id).or_insert_with(|| self.call_relay_hint(old_id));
            }
            self.cleanup_superseded(old);
        }
        let mut outgoing_guard = OutgoingGuard { service: self, call_id, armed: true };
        let shape = describe_shape(&allocation);
        for active in prev_live.iter().chain(extra_superseded.iter()) {
            if active.call_type != "group" {
                let hint = active
                    .call_id
                    .parse::<u32>()
                    .ok()
                    .and_then(|id| prev_hints.get(&id).cloned())
                    .unwrap_or_default();
                let _ = self.send_end_with(active, hint).await;
            }
        }
        if !self.signaling.is_active() || !self.store.find(call_id).is_some_and(|e| e.status == "sent") {
            if !self.signaling.is_active() {
                let _ = self.finish(call_id, "session_ended");
            }
            outgoing_guard.armed = false;
            return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":"request_aborted","ended_reason":"request_aborted"}));
        }
        let mut request_sent = false;
        let mut request_error = String::new();
        let mut rejected=false;
        if let Some(mut relay) = super::relay::allocation(&allocation) {
            if relay.session_id.is_empty()||relay.local_session.is_none(){
                self.trace.note(call_id, "relay_info", "has_relay=false reason=thieu_phien_media");
                self.trace.note(call_id, "outgoing_result", "request_sent=false reason=thieu_phien_media");
                self.store.request_result(call_id,false,"thieu_phien_media");
                self.finish(call_id, "thieu_phien_media");
                outgoing_guard.armed = false;
                return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":"thieu_phien_media","ended_reason":"thieu_phien_media"}));
            }
            let server_key=relay.srtp_key.is_some();
            relay.srtp_key=relay.srtp_key.or_else(||super::relay::key_from_session(&relay.session_id));
            let env_mode=std::env::var("ZALO_PC_SRTP").unwrap_or_default();let mode=body["srtp"].as_str().filter(|s|!s.is_empty()).unwrap_or(if env_mode.is_empty(){"sess"}else{&env_mode});
            if !server_key&&mode=="off"{relay.srtp_key=None;}
            if !server_key&&mode=="key" {let mut key=vec![0u8;30];getrandom::fill(&mut key).map_err(|_|CallServiceError::BadGateway("khong_tao_duoc_khoa_media"))?;relay.srtp_key=Some(key);}
            let is_mobile = self.signaling.is_mobile();
            if is_mobile {
                relay.is_mobile = true;
                relay.srtp_fallback_plain = relay.srtp_key.is_some();
                relay.codec = codec.to_owned();
            }
            self.trace.note(
                call_id,
                "relay_info",
                &format!(
                    "role=caller rtp={} rtcp={} backups={} srtp_mode={mode} has_srtp={} has_session=true session_len={}",
                    trace::safe_relay_addr(&relay.rtp_address),
                    trace::safe_relay_addr(&relay.rtcp_address),
                    relay.backup_relays.len(),
                    relay.srtp_key.is_some(),
                    relay.session_id.len(),
                ),
            );
            if self.media.is_some() {
                if let Err(error)=self.start_media(call_id,&relay,CallRole::Caller,true) {
                    let diag = self.build_relay_diag(call_id, &relay, CallRole::Caller, Some(error.error()));
                    self.trace.note(
                        call_id,
                        "relay_timeout",
                        &format_relay_timeout_note(0, CallRole::Caller, &relay, false, Some(error.error()), &diag),
                    );
                    self.trace.note(call_id, "outgoing_result", &format!("request_sent=false reason={}", trace::safe_reason(error.error())));
                    self.store.request_result(call_id,false,error.error());
                    self.finish(call_id, error.error());
                    outgoing_guard.armed = false;
                    return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":error.error(),"ended_reason":error.error()}));
                }
                let sel_t0 = Instant::now();
                match self.wait_relay_selected(call_id, self.select_timeout).await {
                    Ok(Some(endpoint)) => {
                        let resolved = super::relay::resolve_11301_addresses(&allocation, &endpoint);
                        relay.rtp_address = resolved.rtp_address;
                        relay.rtcp_address = resolved.rtcp_address;
                        self.trace.note(
                            call_id,
                            "relay_selected",
                            &format!(
                                "ok=true rtp={} rtcp={} wait_ms={}",
                                trace::safe_relay_addr(&relay.rtp_address),
                                trace::safe_relay_addr(&relay.rtcp_address),
                                sel_t0.elapsed().as_millis(),
                            ),
                        );
                        self.store.diagnostic(call_id, json!({"relay_selected": true, "relay_select_timeout": false}));
                    }
                    Ok(None) => {
                        self.trace.note(
                            call_id,
                            "relay_selected",
                            &format!("ok=true mode=immediate rtp={} wait_ms={}", trace::safe_relay_addr(&relay.rtp_address), sel_t0.elapsed().as_millis()),
                        );
                    }
                    Err(()) => {
                        let diag = self.build_relay_diag(call_id, &relay, CallRole::Caller, None);
                        self.trace.note(
                            call_id,
                            "relay_timeout",
                            &format_relay_timeout_note(self.select_timeout.as_millis(), CallRole::Caller, &relay, false, None, &diag),
                        );
                        self.trace.note(
                            call_id,
                            "fallback",
                            &format!("action=use_allocated_relay rtp={}", trace::safe_relay_addr(&relay.rtp_address)),
                        );
                        self.store.diagnostic(call_id, json!({"relay_selected": false, "relay_select_timeout": true, "relay_diag": diag}));
                    }
                }
                if !self.signaling.is_active() || !self.store.find(call_id).is_some_and(|e| matches!(e.status.as_str(), "sent" | "answered")) {
                    if !self.signaling.is_active() {
                        let _ = self.finish(call_id, "session_ended");
                    }
                    outgoing_guard.armed = false;
                    return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":"request_aborted","ended_reason":"request_aborted"}));
                }
            }
            let env_profile=std::env::var("ZALO_PC_EXTEND_PROFILE").unwrap_or_else(|_|"native".into());let profile=body["extend_profile"].as_str().filter(|s|!s.is_empty()).unwrap_or(&env_profile);
            let extend = if is_mobile {
                let raw_ext = super::relay::mobile_extend_with(
                    &relay,
                    call_type == "video",
                    false,
                    &Value::Null,
                    &super::relay::ExtendOptions::default(),
                );
                if !server_key && mode == "key" {
                    if let Some(key) = &relay.srtp_key {
                        let mut val: Value = serde_json::from_str(&raw_ext).unwrap();
                        val["srtpKey"] = json!(base64::engine::general_purpose::STANDARD.encode(key));
                        val.to_string()
                    } else {
                        raw_ext
                    }
                } else {
                    raw_ext
                }
            } else {
                super::relay::extend(&relay,profile,call_type=="video",false,&Value::Null,!server_key&&mode=="key")
            };
            self.trace.note(
                call_id,
                "outgoing_11301",
                &format!(
                    "op=send rtp={} rtcp={} profile={profile} session_len={}",
                    trace::safe_relay_addr(&relay.rtp_address),
                    trace::safe_relay_addr(&relay.rtcp_address),
                    relay.session_id.len(),
                ),
            );
            let request = json!({"calleeId":callee,"rtcpAddress":relay.rtcp_address,"rtpAddress":relay.rtp_address,
                "codec":codec,"session":relay.session_id,"callId":call_id,"imei":self.signaling.device(),"extendData":extend,"subCommand":3});
            let step2 = self.signaling.voicecall("request", request).await;
            if !self.store.find(call_id).is_some_and(|e| matches!(e.status.as_str(), "sent" | "answered")) {
                if step2.as_ref().is_ok_and(|r| !Self::request_step_rejected(r)) {
                    let _ = self.send_cancel(call_id, callee, call_type).await;
                }
                outgoing_guard.armed = false;
                return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":"request_aborted","ended_reason":"request_aborted"}));
            }
            match step2 {
                Ok(response) => {
                    rejected=Self::request_step_rejected(&response);request_sent=!rejected;
                    if rejected {
                        request_error="server_rejected".into();
                    } else if let Some(media)=&self.media {
                        let _=media.set_hold_media(call_id,false);
                        self.trace.note(call_id, "media_hold", "hold=false");
                    }
                    let code = response.get("status").or_else(|| response.get("error_code")).and_then(Value::as_i64).unwrap_or(0);
                    self.trace.note(call_id, "outgoing_11301", &format!("op=resp code={code} ok={request_sent} rejected={rejected}"));
                }
                Err(error) => {
                    rejected=matches!(error,chat::Error::Crypto(crate::zalo::crypto::Error::Inner(_)|crate::zalo::crypto::Error::Outer(_)));
                    request_error=public_error(&error).into();
                    self.trace.note(call_id, "outgoing_11301", &format!("op=resp ok=false rejected={rejected} {}", chat_error_detail(&error)));
                }
            }
        } else {
            request_error = "thieu_relay_info".into();
            self.trace.note(call_id, "relay_info", "has_relay=false reason=thieu_relay_info");
        }
        self.trace.note(
            call_id,
            "outgoing_result",
            &format!(
                "request_sent={request_sent} rejected={rejected}{}",
                if request_error.is_empty() { String::new() } else { format!(" reason={}", trace::safe_reason(&request_error)) }
            ),
        );
        self.store.request_result(call_id, request_sent, &request_error);
        if rejected {
            self.changed(&self.store.find(call_id).unwrap_or(entry), "sent");
            self.trace.note(call_id, "error", "from=outgoing_11301 reason=server_rejected");
            self.finish(call_id,"server_rejected");
            outgoing_guard.armed = false;
            let _=self.send_cancel(call_id,callee,call_type).await;
            return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":request_error,"ended_reason":"server_rejected"}));
        }
        if !request_sent {
            self.finish(call_id, &request_error);
            outgoing_guard.armed = false;
            return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":request_error,"ended_reason":request_error}));
        }
        let latest = self.store.find(call_id).unwrap_or(entry);
        if latest.status == "sent" {
            self.changed(&latest, "sent");
            self.arm_ring_timeout(call_id);
        }
        outgoing_guard.armed = false;
        Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":request_sent,"request_error":request_error}))
    }

    fn arm_ring_timeout(self: &Arc<Self>, call_id: u32) {
        let weak = Arc::downgrade(self);
        let delay=self.ring_timeout;
        let cancel=self.call_cancel_rx(call_id);
        tokio::spawn(async move {
            if !sleep_or_cancelled(delay, cancel).await { return; }
            let Some(service) = weak.upgrade() else { return; };
            if service.store.find(call_id).is_none_or(|entry| entry.status != "sent") { return; }
            if let Some(entry) = service.finish(call_id, "ring_timeout") {
                service.trace.note(call_id, "ring_timeout", &format!("timeout_ms={} call_type={}", delay.as_millis(), entry.call_type));
                {
                    let _=service.send_cancel(call_id,&entry.thread_id,&entry.call_type).await;
                }
            }
        });
    }

    pub async fn answer(self: &Arc<Self>, requested: Option<u32>) -> Result<Value, CallServiceError> {
        self.answer_with(requested,&Value::Null).await
    }

    pub async fn answer_with(self: &Arc<Self>, requested: Option<u32>,body:&Value) -> Result<Value, CallServiceError> {
        // Native answerVoiceCall also carries a rejection (11303 status=3).
        // Dispatch before allocation/media/answer so declining cannot accept.
        if body["status"].as_i64().or_else(||body["status"].as_str()?.parse().ok()) == Some(3) {
            return self.reject(requested).await;
        }
        let resolved_id = requested.or_else(|| {
            self.store.active()
                .filter(|call| call.direction == "in" && matches!(call.status.as_str(), "incoming" | "answered"))
                .and_then(|call| call.call_id.parse::<u32>().ok())
        });
        let requested_codec = match body.get("codec") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.is_empty() => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => {
                if let Some(cid) = resolved_id.filter(|id| self.store.has_call(*id)) {
                    self.trace.note(cid, "codec_negotiated", "ok=false reason=codec_khong_hop_le");
                    self.trace.note(cid, "error", "from=codec_negotiate reason=codec_khong_hop_le");
                }
                return Err(CallServiceError::Bad("codec phai la chuoi"));
            }
        };
        let has_codec = requested_codec.is_some();
        if let Some(cid) = resolved_id {
            self.trace.note(
                cid,
                "answer_request",
                &format!("requested={} has_codec={has_codec}", requested.is_some()),
            );
        }
        let gate_t0 = Instant::now();
        let _guard = self.answer_gate.lock().await;
        if let Some(call_id) = resolved_id {
            let is_answered = self.store.find(call_id).is_some_and(|call| call.direction == "in" && call.status == "answered");
            if is_answered {
                if let Some(mut result) = self.answered_results.lock().unwrap().get(&call_id).cloned() {
                    self.trace.note(call_id, "answer_gate", &format!("already=true wait_ms={}", gate_t0.elapsed().as_millis()));
                    result["already"] = json!(true); return Ok(result);
                }
            }
        }
        let target = match requested {
            Some(id) => self.store.find(id).filter(|call| call.status == "incoming"),
            None => serde_json::from_value::<super::CallEntry>(self.store.snapshot()["active"].clone()).ok().filter(|call| call.status == "incoming"),
        };
        let Some(target) = target else {
            let detail = format!(
                "ok=false wait_ms={} requested={} reason=no_incoming_call",
                gate_t0.elapsed().as_millis(),
                requested.map_or_else(|| "-".into(), |id| id.to_string()),
            );
            if let Some(cid) = resolved_id.or(requested).filter(|id| self.store.has_call(*id)) {
                self.trace.note(cid, "answer_gate", &detail);
            } else {
                self.trace.note_general("answer_gate", &detail);
            }
            return Err(CallServiceError::Business("no_incoming_call"));
        };
        let call_id = target.call_id.parse::<u32>().map_err(|_| CallServiceError::Business("no_incoming_call"))?;
        if target.call_type == "group" {
            self.trace.note(call_id, "answer_gate", &format!("ok=false wait_ms={} call_type=group reason=group_call_unsupported", gate_t0.elapsed().as_millis()));
            return Err(CallServiceError::Unsupported("group_call_unsupported"));
        }
        if resolved_id != Some(call_id) {
            self.trace.note(
                call_id,
                "answer_request",
                &format!("requested={} has_codec={has_codec}", requested.is_some()),
            );
        }
        if let Some(src) = body.get("source").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let rule = body.get("rule").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(src);
            self.trace.note(call_id, "auto_rule_eval", &format!("rule={} source={}", safe_act(rule), safe_act(src)));
        }
        self.trace.note(call_id, "answer_gate", &format!("acquired=true wait_ms={} call_type={}", gate_t0.elapsed().as_millis(), target.call_type));
        let ring_started = self.offers.lock().unwrap().get(&call_id)
            .and_then(|o| o.signal_ts)
            .filter(|ts| *ts <= target.started_at && (target.started_at - *ts) <= MAX_INCOMING_AGE)
            .unwrap_or(target.started_at);
        let remaining = (ring_started + self.min_ring.as_secs_f64() - crate::auth::now()).max(0.0);
        self.trace.note(
            call_id,
            "min_ring_wait",
            &format!("wait_ms={} min_ring_ms={}", (remaining * 1000.0).round() as u64, self.min_ring.as_millis()),
        );
        if remaining > 0.0 { tokio::time::sleep(Duration::from_secs_f64(remaining)).await; }
        if let Err(err) = self.require_incoming(call_id) {
            self.trace.note(call_id, "min_ring_wait", "aborted=true reason=no_incoming_call");
            return Err(err);
        }
        let offer = self.offers.lock().unwrap().get(&call_id).cloned().ok_or(CallServiceError::Business("no_incoming_call"))?;
        let negotiated_codec = match super::relay::negotiate_codec_with(&offer.codec, requested_codec) {
            Ok(codec) => codec,
            Err(reason) => {
                self.trace.note(call_id, "codec_negotiated", &format!("ok=false reason={reason}"));
                self.trace.note(call_id, "error", &format!("from=codec_negotiate reason={reason}"));
                return Err(CallServiceError::Unsupported(reason));
            }
        };
        self.ring_incoming(call_id, "sync").await?;
        let raw=self.incoming_raw.lock().unwrap().get(&call_id).cloned().unwrap_or(Value::Null);
        let mode=self.modes.resolve(std::env::var("ZALO_PC_INCOMING_HOLD_MEDIA").ok().as_deref(),std::env::var("ZALO_PC_INCOMING_ANSWER_EARLY_BODY").ok().as_deref());
        let mode_src = if mode.step.is_some() { "auto" } else { "env" };
        self.trace.note(
            call_id,
            "answer_mode",
            &format!(
                "step={} hold={} early={} source={mode_src} order={} retry={}",
                mode.step.map_or_else(|| "-".into(), |s| s.to_string()),
                mode.hold,
                mode.early,
                self.answer_order,
                self.answer_retry,
            ),
        );
        let callee_enabled = self.signaling.is_mobile() || std::env::var("ZALO_PC_INCOMING_CALLEE").as_deref() != Ok("0");
        let has_event_relay=callee_enabled&&!offer.rtp_address.is_empty()&&!offer.session_id.is_empty();
        if self.signaling.is_mobile() && !has_event_relay {
            self.trace.note(call_id, "req11300", "skipped=true mobile=true reason=thieu_relay_info");
            self.trace.note(call_id, "error", "from=req11300 reason=thieu_relay_info");
            return Err(CallServiceError::BadGateway("thieu_relay_info"));
        }
        let skip=has_event_relay&&(self.signaling.is_mobile()||std::env::var("ZALO_PC_INCOMING_SKIP_11300").as_deref()==Ok("1"));
        let mut allocation = if skip {
            self.trace.note(call_id, "req11300", "skipped=true reason=event_relay");
            Value::Null
        } else {
            match self.signaling.voicecall("requestcall", json!({"calleeId":offer.caller_id,"callId":call_id,"codec":&negotiated_codec,"typeRequest":1,"imei":self.signaling.device()})).await {
                Ok(val) => {
                    let code = val.get("status").and_then(Value::as_i64).unwrap_or(0);
                    let alloc_preview = super::relay::allocation(&val);
                    self.trace.note(
                        call_id,
                        "req11300",
                        &format!(
                            "code={code} ok=true has_relay={} backups={} has_session={}",
                            alloc_preview.is_some(),
                            alloc_preview.as_ref().map_or(0, |r| r.backup_relays.len()),
                            alloc_preview.as_ref().is_some_and(|r| !r.session_id.is_empty()),
                        ),
                    );
                    val
                }
                Err(err) => {
                    let detail = chat_error_detail(&err);
                    self.trace.note(call_id, "req11300", &format!("ok=false {detail}"));
                    self.trace.note(call_id, "error", &format!("from=req11300 {detail}"));
                    return Err(CallServiceError::Upstream(err));
                }
            }
        };
        if !self.signaling.is_active(){
            self.trace.note(call_id, "error", "from=req11300 reason=chua_dang_nhap");
            return Err(CallServiceError::Upstream(chat::Error::LoggedOut));
        }
        if let Err(err) = self.require_incoming(call_id) {
            self.trace.note(call_id, "req11300", "aborted=true reason=no_incoming_call");
            return Err(err);
        }
        let is_mobile = self.signaling.is_mobile();
        let mut allocated=super::relay::allocation(&allocation).unwrap_or_default();
        let alloc_had_explicit_key = allocated.srtp_key.is_some();
        // Negotiate the key once, independently of which relay variant starts.
        let allocated_incoming = if is_mobile {
            super::relay::incoming_mobile(&raw, &allocated)
        } else {
            super::relay::incoming(&raw, &allocated)
        };
        allocated.srtp_key=allocated_incoming.srtp_key.clone();
        allocated.srtp_key_candidates=allocated_incoming.srtp_key_candidates.clone();
        allocated.srtp_auto_plain=allocated_incoming.srtp_auto_plain;
        allocated.srtp_fallback_plain=allocated_incoming.srtp_fallback_plain;
        allocated.is_mobile=allocated_incoming.is_mobile;
        allocated.codec = negotiated_codec.clone();
        let event_relay=if has_event_relay {
            let mut ev = allocated_incoming;
            ev.codec = negotiated_codec.clone();
            Some(ev)
        }else{
            None
        };
        let use_event=event_relay.is_some()&&std::env::var("ZALO_PC_INCOMING_RELAY").as_deref()!=Ok("alloc");
        let mut relay=if use_event{event_relay.clone().unwrap()}else{allocated.clone()};
        if relay.rtp_address.is_empty(){if let Some(event)=event_relay.clone(){relay=event;}}
        relay.codec = negotiated_codec.clone();
        let raw_ls = super::relay::layers(&raw);
        let force = std::env::var("ZALO_PC_INCOMING_SRTP").unwrap_or_default();
        let (ev_srtp_mode, ev_srtp_mode_src, forced_key) = apply_incoming_srtp_decision(
            &mut relay,
            &raw,
            is_mobile,
            &force,
            &offer.session_id,
            &allocated.session_id,
        );
        let mut role=if has_event_relay&&relay.session_id==offer.session_id{CallRole::Callee}else{CallRole::Caller};
        let ev_local = field(&raw_ls, &["uidTo"]).and_then(|v| super::relay::u32_id(&v));
        let ev_peer = field(&raw_ls, &["uidFrom"]).and_then(|v| super::relay::u32_id(&v));
        let is_event_src = has_event_relay && relay.session_id == offer.session_id;
        let local_src = if is_event_src && ev_local.is_some() {
            "event"
        } else if relay.local_session.is_some() {
            "alloc"
        } else {
            "none"
        };
        let peer_src = if is_event_src && ev_peer.is_some() {
            "event"
        } else if relay.peer_session.is_some() {
            "alloc"
        } else {
            "none"
        };
        let local_match = ev_local
            .zip(allocated.local_session)
            .map_or("-", |(a, b)| if a == b { "true" } else { "false" });
        let peer_match = ev_peer
            .zip(allocated.peer_session)
            .map_or("-", |(a, b)| if a == b { "true" } else { "false" });
        let key_src = if forced_key.is_some() {
            "forced"
        } else if ev_srtp_mode == Some(0) {
            "srtp_off"
        } else if super::relay::has_explicit_key(&raw_ls) {
            "event_key"
        } else if alloc_had_explicit_key {
            "alloc_key"
        } else if relay.srtp_key.is_some() {
            "session"
        } else {
            "none"
        };
        let decision_key_src = if let Some(forced) = &forced_key {
            if forced.is_none() { "none" }
            else if force == "alloc" { "session_alloc" }
            else { "session_relay" }
        } else {
            super::relay::incoming_key_src(&relay)
        };
        let decision_mode = match ev_srtp_mode { Some(0) => "0", Some(_) => "1", None => "none" };
        self.trace.note(call_id, "srtp_decision", &format!(
            "mode={decision_mode} mode_src={ev_srtp_mode_src} key_src={decision_key_src}",
        ));
        self.trace.note(call_id, "offer_shape", &format!("keys={}", super::relay::offer_shape(&raw)));
        let srtp_mode_str = ev_srtp_mode.map_or_else(|| "-".into(), |m| m.to_string());
        self.trace.note(
            call_id,
            "relay_info",
            &format!(
                "source={} role={} rtp={} rtcp={} backups={} has_session={} session_len={} has_srtp={} has_event_relay={} has_alloc_relay={} local_src={local_src} peer_src={peer_src} local_match={local_match} peer_match={peer_match} key_src={key_src} srtp_mode={srtp_mode_str}",
                if is_event_src { "event" } else { "alloc" },
                role_str(role),
                trace::safe_relay_addr(&relay.rtp_address),
                trace::safe_relay_addr(&relay.rtcp_address),
                relay.backup_relays.len(),
                !relay.session_id.is_empty(),
                relay.session_id.len(),
                relay.srtp_key.is_some(),
                has_event_relay,
                !allocated.rtp_address.is_empty(),
            ),
        );
        if relay.rtp_address.is_empty()||relay.rtcp_address.is_empty()||relay.session_id.is_empty(){
            self.trace.note(call_id, "error", "from=relay_info reason=thieu_relay_info");
            return Err(CallServiceError::Business("thieu_relay_info"));
        }
        let experiment=if role==CallRole::Callee&&self.media.is_some() {self.answer_order}else{0};
        let make_body=|relay:&RelayInfo,codec:&str,extend:String|json!({"callerId":offer.caller_id,"callId":call_id,"status":0,
            "codec":codec,"rtcpAddress":relay.rtcp_address,"rtpAddress":relay.rtp_address,
            "session_id":relay.session_id,"extendData":extend,"subCommand":3});
        let experimental_body=|relay:&RelayInfo| {
            let opts = super::relay::ExtendOptions::from_env();
            let mut extend = if is_mobile {
                super::relay::mobile_extend_with(relay, target.call_type == "video", true, &raw, &opts)
            } else {
                super::relay::native_extend_with(relay, target.call_type == "video", true, &raw, &opts)
            };
            if self.early_p2p {
                let hosts=super::p2p::hosts();
                if let Some(port)=self.media.as_ref().and_then(|m|m.configure_p2p(call_id,&raw,&hosts)) {
                    let mut data:Value=serde_json::from_str(&extend).unwrap();
                    super::p2p::advertise(&mut data,&hosts,port);
                    extend=data.to_string();
                }
            }
            make_body(relay,&negotiated_codec,extend)
        };
        let mut early_response=None;
        let mut media_guard = AnswerMediaGuard { service: self, call_id, armed: false };
        let mut _answering_guard: Option<AnsweringGuard<'_>> = None;
        if experiment == 0 {
            if self.media.is_some() {
                let hold = has_event_relay && mode.hold;
                let mut first_diag: Option<Value> = None;
                let mut selected = match self.start_media(call_id, &relay, role, hold) {
                    Ok(()) => {
                        media_guard.armed = true;
                        let sel_t0 = Instant::now();
                        let res = self.wait_relay_selected(call_id, self.select_timeout).await;
                        let wait_ms = sel_t0.elapsed().as_millis();
                        match &res {
                            Ok(Some(ep)) => self.trace.note(
                                call_id,
                                "relay_selected",
                                &format!(
                                    "ok=true rtp={} rtcp={} sid8={} wait_ms={wait_ms}",
                                    trace::safe_relay_addr(&ep.rtp_address),
                                    trace::safe_relay_addr(&ep.rtcp_address),
                                    super::relay::session_hash8(&relay.session_id),
                                ),
                            ),
                            Ok(None) => self.trace.note(
                                call_id,
                                "relay_selected",
                                &format!("ok=true mode=immediate rtp={} sid8={} wait_ms={wait_ms}", trace::safe_relay_addr(&relay.rtp_address), super::relay::session_hash8(&relay.session_id)),
                            ),
                            Err(()) => {
                                let diag = self.build_relay_diag(call_id, &relay, role, None);
                                self.trace.note(
                                    call_id,
                                    "relay_timeout",
                                    &format_relay_timeout_note(self.select_timeout.as_millis(), role, &relay, false, None, &diag),
                                );
                                first_diag = Some(diag);
                            }
                        }
                        res
                    }
                    Err(err) => {
                        self.trace.note(call_id, "media_error", &format!("from=media_start reason={}", err.error()));
                        let diag = self.build_relay_diag(call_id, &relay, role, Some(err.error()));
                        self.trace.note(
                            call_id,
                            "relay_timeout",
                            &format_relay_timeout_note(0, role, &relay, false, Some(err.error()), &diag),
                        );
                        first_diag = Some(diag);
                        Err(())
                    }
                };
                if selected.is_err() {
                    self.stop_media(call_id);
                    media_guard.armed = false;
                    if role == CallRole::Callee && allocated.rtp_address.is_empty() && skip && !self.signaling.is_mobile() {
                        if let Err(err) = self.require_incoming(call_id) {
                            self.trace.note(call_id, "fallback", "aborted=true reason=no_incoming_call");
                            return Err(err);
                        }
                        self.trace.note(call_id, "fallback", "action=lazy_req11300");
                        allocation = match self.signaling.voicecall("requestcall", json!({"calleeId":offer.caller_id,"callId":call_id,"codec":&negotiated_codec,"typeRequest":1,"imei":self.signaling.device()})).await {
                            Ok(val) => {
                                let code = val.get("status").and_then(Value::as_i64).unwrap_or(0);
                                self.trace.note(call_id, "req11300", &format!("fallback=true code={code} ok=true"));
                                val
                            }
                            Err(err) => {
                                let detail = chat_error_detail(&err);
                                self.trace.note(call_id, "req11300", &format!("fallback=true ok=false {detail}"));
                                self.trace.note(call_id, "error", &format!("from=fallback_req11300 {detail}"));
                                return Err(CallServiceError::Upstream(err));
                            }
                        };
                        if !self.signaling.is_active() {
                            self.trace.note(call_id, "error", "from=fallback reason=chua_dang_nhap");
                            return Err(CallServiceError::Upstream(chat::Error::LoggedOut));
                        }
                        if let Err(err) = self.require_incoming(call_id) {
                            self.trace.note(call_id, "fallback", "aborted=true reason=no_incoming_call");
                            return Err(err);
                        }
                        if let Some(mut next_alloc) = super::relay::allocation(&allocation) {
                            let next_incoming = if is_mobile {
                                super::relay::incoming_mobile(&raw, &next_alloc)
                            } else {
                                super::relay::incoming(&raw, &next_alloc)
                            };
                            next_alloc.srtp_key = next_incoming.srtp_key;
                            next_alloc.srtp_key_candidates = next_incoming.srtp_key_candidates;
                            next_alloc.srtp_auto_plain = next_incoming.srtp_auto_plain;
                            next_alloc.srtp_fallback_plain = next_incoming.srtp_fallback_plain;
                            next_alloc.is_mobile = next_incoming.is_mobile;
                            next_alloc.codec = negotiated_codec.clone();
                            allocated = next_alloc;
                        }
                    }
                    let fallback = if role == CallRole::Callee {
                        (!allocated.rtp_address.is_empty() && !allocated.rtcp_address.is_empty() && !allocated.session_id.is_empty()).then(|| allocated.clone())
                    } else {
                        event_relay.clone()
                    };
                    let Some(fallback) = fallback else {
                        let diag = first_diag.unwrap_or_else(|| self.build_relay_diag(call_id, &relay, role, None));
                        self.trace.note(call_id, "fallback", "available=false reason=khong_chon_duoc_relay");
                        self.trace.note(call_id, "error", "from=fallback reason=khong_chon_duoc_relay");
                        return Err(CallServiceError::BadGatewayDiag("khong_chon_duoc_relay", diag));
                    };
                    role = if fallback.session_id == offer.session_id { CallRole::Callee } else { CallRole::Caller };
                    relay = fallback;
                    relay.codec = negotiated_codec.clone();
                    if let Some(key) = &forced_key {
                        relay.srtp_key = if force == "alloc" { super::relay::key_from_session(&allocated.session_id) } else { key.clone() };
                        relay.srtp_key_candidates.clear();
                    }
                    relay.srtp_auto_plain = !super::relay::has_srtp_mode(&raw_ls) && relay.srtp_key.is_some();
                    relay.is_mobile = is_mobile;
                    relay.srtp_fallback_plain = is_mobile && relay.srtp_key.is_some();
                    self.trace.note(
                        call_id,
                        "fallback",
                        &format!(
                            "available=true next_role={} next_rtp={} backups={}",
                            role_str(role),
                            trace::safe_relay_addr(&relay.rtp_address),
                            relay.backup_relays.len(),
                        ),
                    );
                    if let Err(err) = self.require_incoming(call_id) {
                        self.trace.note(call_id, "fallback", "aborted=true reason=no_incoming_call");
                        return Err(err);
                    }
                    let mut second_diag: Option<Value> = None;
                    selected = match self.start_media(call_id, &relay, role, hold) {
                        Ok(()) => {
                            media_guard.armed = true;
                            let sel_t0 = Instant::now();
                            let res = self.wait_relay_selected(call_id, self.select_timeout).await;
                            let wait_ms = sel_t0.elapsed().as_millis();
                            match &res {
                                Ok(Some(ep)) => self.trace.note(
                                    call_id,
                                    "relay_selected",
                                    &format!(
                                        "fallback=true ok=true rtp={} rtcp={} sid8={} wait_ms={wait_ms}",
                                        trace::safe_relay_addr(&ep.rtp_address),
                                        trace::safe_relay_addr(&ep.rtcp_address),
                                        super::relay::session_hash8(&relay.session_id),
                                    ),
                                ),
                                Ok(None) => self.trace.note(
                                    call_id,
                                    "relay_selected",
                                    &format!("fallback=true ok=true mode=immediate rtp={} sid8={} wait_ms={wait_ms}", trace::safe_relay_addr(&relay.rtp_address), super::relay::session_hash8(&relay.session_id)),
                                ),
                                Err(()) => {
                                    let diag = self.build_relay_diag(call_id, &relay, role, None);
                                    self.trace.note(
                                        call_id,
                                        "relay_timeout",
                                        &format_relay_timeout_note(self.select_timeout.as_millis(), role, &relay, true, None, &diag),
                                    );
                                    second_diag = Some(diag);
                                }
                            }
                            res
                        }
                        Err(err) => {
                            self.trace.note(call_id, "media_error", &format!("fallback=true from=media_start reason={}", err.error()));
                            let diag = self.build_relay_diag(call_id, &relay, role, Some(err.error()));
                            self.trace.note(
                                call_id,
                                "relay_timeout",
                                &format_relay_timeout_note(0, role, &relay, true, Some(err.error()), &diag),
                            );
                            second_diag = Some(diag);
                            Err(())
                        }
                    };
                    if selected.is_err() {
                        self.stop_media(call_id);
                        media_guard.armed = false;
                        let mut diag = second_diag.unwrap_or_else(|| self.build_relay_diag(call_id, &relay, role, None));
                        if let Some(prev) = first_diag {
                            diag["first_attempt"] = prev;
                        }
                        self.trace.note(call_id, "error", "from=fallback reason=khong_chon_duoc_relay");
                        return Err(CallServiceError::BadGatewayDiag("khong_chon_duoc_relay", diag));
                    }
                }
                if let Err(err) = self.require_incoming(call_id) {
                    self.stop_media(call_id);
                    media_guard.armed = false;
                    self.trace.note(call_id, "answer_gate", "aborted=true after=relay_selected reason=no_incoming_call");
                    return Err(err);
                }
                if let Ok(Some(endpoint)) = selected {
                    relay.rtp_address = endpoint.rtp_address;
                    relay.rtcp_address = endpoint.rtcp_address;
                }
            }
        } else {
            let mut start_transport=|relay:&mut RelayInfo,role:&mut CallRole|->Result<(),CallServiceError>{
                if self.media.is_none(){return Ok(());}
                let hold=has_event_relay&&mode.hold&&!matches!(experiment,1|2);
                if let Err(error)=self.start_media(call_id,relay,*role,hold) {
                    self.trace.note(call_id, "media_error", &format!("from=media_start order={experiment} reason={}", error.error()));
                    let diag = self.build_relay_diag(call_id, relay, *role, Some(error.error()));
                    self.trace.note(
                        call_id,
                        "relay_timeout",
                        &format_relay_timeout_note(0, *role, relay, false, Some(error.error()), &diag),
                    );
                    let fallback=if *role==CallRole::Callee {(!allocated.rtp_address.is_empty()).then(||allocated.clone())}else{event_relay.clone()};
                    let Some(fallback)=fallback else{
                        self.trace.note(call_id, "fallback", "available=false reason=khong_chon_duoc_relay");
                        return Err(error);
                    };
                    *role=if fallback.session_id==offer.session_id {CallRole::Callee}else{CallRole::Caller};
                    *relay=fallback;
                    relay.codec = negotiated_codec.clone();
                    if let Some(key)=&forced_key{
                        relay.srtp_key=key.clone();
                        relay.srtp_key_candidates.clear();
                    }
                    relay.srtp_auto_plain = !super::relay::has_srtp_mode(&raw_ls) && relay.srtp_key.is_some();
                    relay.is_mobile = is_mobile;
                    relay.srtp_fallback_plain = is_mobile && relay.srtp_key.is_some();
                    self.trace.note(call_id, "fallback", &format!("available=true next_role={} next_rtp={}", role_str(*role), trace::safe_relay_addr(&relay.rtp_address)));
                    if let Err(error2)=self.start_media(call_id,relay,*role,hold) {
                        let diag2 = self.build_relay_diag(call_id, relay, *role, Some(error2.error()));
                        self.trace.note(
                            call_id,
                            "relay_timeout",
                            &format_relay_timeout_note(0, *role, relay, true, Some(error2.error()), &diag2),
                        );
                        return Err(error2);
                    }
                }
                media_guard.armed = true;
                Ok(())
            };
            _answering_guard = Some(AnsweringGuard::new(self, call_id));
            match experiment {
                1=>{
                    let exp_body = experimental_body(&relay);
                    early_response=Some(self.experimental_answer(call_id, role, true, experiment, &relay.rtp_address, &relay.rtcp_address, relay.session_id.len(), exp_body).await);
                    self.require_incoming(call_id)?;
                    start_transport(&mut relay,&mut role)?;
                }
                2=>{
                    let exp_body=experimental_body(&relay);
                    let (snap_role, snap_rtp, snap_rtcp, snap_slen) = (role, relay.rtp_address.clone(), relay.rtcp_address.clone(), relay.session_id.len());
                    let (early,started)=tokio::join!(
                        self.experimental_answer(call_id, snap_role, true, experiment, &snap_rtp, &snap_rtcp, snap_slen, exp_body),
                        async{start_transport(&mut relay,&mut role)}
                    );
                    started?;
                    early_response=Some(early);
                }
                3=>{
                    start_transport(&mut relay,&mut role)?;
                    if let Some(mut sent)=self.media.as_ref().and_then(|m|m.initial_init(call_id)) {
                        if tokio::time::timeout(Duration::from_secs(2),sent.wait_for(|value|*value)).await.is_ok_and(|r|r.is_ok()) {
                            let exp_body = experimental_body(&relay);
                            early_response=Some(self.experimental_answer(call_id, role, true, experiment, &relay.rtp_address, &relay.rtcp_address, relay.session_id.len(), exp_body).await);
                        }
                    }
                }
                _=>start_transport(&mut relay,&mut role)?,
            }
        }
        let early=mode.early&&has_event_relay;
        // P0-3: cong tac A/B doc tu bien moi truong, chi o lop bien (answer_with); mac dinh tat.
        let opts = super::relay::ExtendOptions::from_env();
        let mut extend = if is_mobile {
            super::relay::mobile_extend_with(&relay, target.call_type == "video", early, &raw, &opts)
        } else {
            super::relay::native_extend_with(&relay, target.call_type == "video", early, &raw, &opts)
        };
        if role==CallRole::Callee&&early_response.is_none() {
            let hosts=super::p2p::hosts();
            if let Some(port)=self.media.as_ref().and_then(|media|media.configure_p2p(call_id,&raw,&hosts)) {
                let mut data:Value=serde_json::from_str(&extend).unwrap();
                super::p2p::advertise(&mut data,&hosts,port);
                extend=data.to_string();
            }
        }
        if _answering_guard.is_none() {
            _answering_guard = Some(AnsweringGuard::new(self, call_id));
        }
        let response = match early_response {
            Some(response)=>response,
            None=>self.experimental_answer(call_id, role, early, experiment, &relay.rtp_address, &relay.rtcp_address, relay.session_id.len(), make_body(&relay,&negotiated_codec,extend)).await,
        };
        // Release on every HTTP result, including errors; Init/ping remain independent.
        if let Some(media)=&self.media {
            let _=media.set_hold_media(call_id,false);
            self.trace.note(call_id, "media_hold", "hold=false");
        }
        let warning = match response {
            Ok(ref val) => {
                if Self::request_step_rejected(val) {
                    let code = val.get("error_code").or_else(|| val.get("status")).and_then(Value::as_i64).unwrap_or(0);
                    self.trace.note(call_id, "answer_result", &format!("code={code} ok=false rejected=true"));
                    self.trace.note(call_id, "error", "from=answer11303 reason=server_rejected");
                    self.stop_media(call_id);
                    media_guard.armed = false;
                    return Err(CallServiceError::Business("server_rejected"));
                }
                let code = val.get("error_code").or_else(|| val.get("status")).and_then(Value::as_i64).unwrap_or(0);
                self.trace.note(call_id, "answer_result", &format!("code={code} ok=true"));
                None
            }
            Err(chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101))) | chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(-101)))) => {
                self.trace.note(call_id, "answer_result", "code=-101 ok=false warning=zalo_answer_-101");
                self.trace.note(call_id, "error", "from=answer11303 code=-101 reason=zalo_answer_-101");
                Some("zalo_answer_-101")
            }
            Err(error) => {
                let detail = chat_error_detail(&error);
                self.trace.note(call_id, "answer_result", &format!("ok=false {detail}"));
                self.trace.note(call_id, "error", &format!("from=answer11303 {detail}"));
                self.stop_media(call_id);
                media_guard.armed = false;
                return Err(CallServiceError::Upstream(error));
            }
        };
        if let Some((prev, next)) = self.modes.record_next(mode, warning.is_some())
            && prev != next
        {
            let reason = if warning.is_some() { "zalo_answer_-101" } else { "recovered" };
            self.trace.note(call_id, "answer_mode", &format!("step_changed={prev}->{next} reason={reason}"));
        }
        let Some(mut entry) = self.store.answered(call_id, "api", crate::auth::now()) else {
            self.stop_media(call_id);
            media_guard.armed = false;
            self.trace.note(call_id, "error", "from=answer_complete reason=no_incoming_call");
            return Err(CallServiceError::Business("no_incoming_call"));
        };
        media_guard.armed = false;
        if let Some(media)=&self.media {media.mark_answered(call_id);}
        if warning.is_some(){self.trace.record(&entry,"warning");}
        if let Some(src) = body.get("source").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let rule = body.get("rule").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(src);
            self.trace.note(call_id, "auto_answer_decision", &format!("rule={} action=answer accept=true", safe_act(rule)));
        }
        if body.get("source").and_then(Value::as_str) == Some("auto_answer") {
            if let Some((latest_devices, latest_client)) = self.devices.lock().unwrap().clone() {
                let latest_settings = latest_devices.get(&latest_client);
                let auto_mic = latest_settings["auto_mic"] != false;
                let mic_url = latest_settings["mic_url"].as_str().unwrap_or("");
                let speaker_url = latest_settings["speaker_url"].as_str().unwrap_or("");
                let auto_browser_mic = auto_mic && (mic_url.is_empty() || mic_url == "browser");
                let auto_browser_speaker = speaker_url.is_empty();
                if let Some(updated) = self.store.diagnostic(
                    call_id,
                    json!({
                        "auto_answered": true,
                        "auto_mic": auto_mic,
                        "auto_browser_mic": auto_browser_mic,
                        "auto_browser_speaker": auto_browser_speaker,
                    }),
                ) {
                    entry = updated;
                }
                self.remember_devices(call_id, latest_settings);
                self.auto_media_devices(call_id);
            }
        }
        self.changed(&entry, "answered");
        self.offers.lock().unwrap().remove(&call_id);
        let start=Instant::now();
        let receiver=self.connected.lock().unwrap().get(&call_id).map(|tx|tx.subscribe());
        let connected=if let Some(mut rx)=receiver {
            if *rx.borrow(){true}else{tokio::time::timeout(self.connect_wait,rx.wait_for(|connected|*connected)).await.is_ok_and(|result|result.is_ok())}
        }else{false};
        let wait_ms = start.elapsed().as_millis() as u64;
        self.trace.note(call_id, "connect_wait", &format!("connected={connected} wait_ms={wait_ms}"));
        let mut result = json!({"ok":true,"call_id":call_id,"status":entry.status,"answered_at":entry.answered_at,
            "answer_source":entry.answer_source,"connected":connected,"connect_wait_ms":wait_ms,"answer_mode":mode.step});
        if let Some(warning) = warning { result["warning"] = json!(warning); }
        let mut answered=self.answered_results.lock().unwrap();if answered.len()>=64{if let Some(id)=answered.keys().copied().min(){answered.remove(&id);}}answered.insert(call_id, result.clone());
        Ok(result)
    }

    async fn wait_relay_selected(&self, call_id: u32, timeout: Duration) -> Result<Option<super::RelayEndpoint>, ()> {
        let Some(mut rx) = self.media.as_ref().and_then(|media| media.relay_selected(call_id)) else {
            return Ok(None);
        };
        if let Some(endpoint) = rx.borrow().clone() {
            return Ok(Some(endpoint));
        }
        match tokio::time::timeout(timeout, rx.wait_for(|endpoint| endpoint.is_some())).await {
            Ok(Ok(value)) => Ok((*value).clone()),
            _ => Err(()),
        }
    }

    fn request_step_rejected(response: &Value) -> bool {
        response.get("status").and_then(Value::as_i64).is_some_and(|status| status != 0)
            || response.get("error_code").and_then(Value::as_i64).is_some_and(|code| code != 0)
            || response.get("ok").and_then(Value::as_bool) == Some(false)
    }

    /// Danh gia mot buoc tin hieu 11303: chi Ok khi tra ve Ok VA khong mang business code loi.
    /// Tra (ok, loi): loi la "" khi ok, "server_rejected" khi body mang business code, public_error khi loi tang duoi.
    fn signal_step_ok(result: &Result<Value, chat::Error>) -> (bool, &'static str) {
        match result {
            Ok(val) if Self::request_step_rejected(val) => (false, "server_rejected"),
            Ok(_) => (true, ""),
            Err(err) => (false, public_error(err)),
        }
    }

    fn require_incoming(&self,call_id:u32)->Result<(),CallServiceError>{
        if self.store.find(call_id).is_some_and(|entry|entry.status=="incoming"){Ok(())}else{Err(CallServiceError::Business("no_incoming_call"))}
    }

    async fn experimental_answer(
        &self,
        call_id: u32,
        role: CallRole,
        early: bool,
        order: u8,
        rtp: &str,
        rtcp: &str,
        session_len: usize,
        body: Value,
    ) -> Result<Value, chat::Error> {
        // P0-0: ghi vết payload 11303 đã gửi (platform/packetMode/srtpMode/gcc/spTcp/tpType,
        // codec tuple, số relay, sid8) — session/key chỉ hash rút gọn, không ghi IP thô.
        let extend:Value=body.get("extendData").and_then(Value::as_str).and_then(|v|serde_json::from_str(v).ok()).unwrap_or(Value::Null);
        let extend_keys=extend.as_object().map(|m|m.keys().cloned().collect::<Vec<_>>().join(",")).filter(|v|!v.is_empty()).unwrap_or_else(||"-".into());
        let codec_raw=body.get("codec").and_then(Value::as_str).unwrap_or("");
        let codec_len=codec_raw.len();
        let extend_p2p=u8::from(extend["sP2P"]==1);
        let extend_servers=extend["serverAddr"].as_array().map_or(0,Vec::len);
        let sid8=super::relay::session_hash8(body.get("session_id").and_then(Value::as_str).unwrap_or(""));
        let num=|v:&Value|v.as_u64().map_or_else(||"-".into(),|n|n.to_string());
        let (codec_pt,codec_ptime)=serde_json::from_str::<Value>(codec_raw).ok().and_then(|v|v.as_array().and_then(|a|a.first().cloned())).and_then(|e|super::relay::parse_codec_tuple(&e)).map_or((112,20),|t|(t.payload,t.frm_ptime));
        self.trace.note(
            call_id,
            "answer_payload",
            &format!(
                "platform={} packet_mode={} srtp_mode={} gcc_mode={} gcc_audio={} gcc_svlr={} sp_tcp={} tp_type={} relays={extend_servers} sid8={sid8} codec_pt={codec_pt} codec_rate=16000 codec_ch=1 codec_ptime={codec_ptime} extend_keys={extend_keys} codec_len={codec_len}",
                num(&extend["platform"]),num(&extend["packetMode"]),num(&extend["srtpMode"]),num(&extend["gccMode"]),num(&extend["gccAudio"]),num(&extend["gccSVLR"]),num(&extend["spTcp"]),num(&extend["tpType"]),
            ),
        );
        self.trace.note(
            call_id,
            "codec_negotiated",
            &format!("codec_name=opus/16000/1 codec_pt={codec_pt} codec_rate=16000 codec_ch=1 codec_ptime={codec_ptime}"),
        );
        self.trace.note(
            call_id,
            "crypto_mode",
            &format!("srtp_mode={} sid8={sid8} session_len={session_len}", num(&extend["srtpMode"])),
        );
        self.trace.note(
            call_id,
            "answer11303",
            &format!(
                "role={} early={early} order={order} rtp={} rtcp={} session_len={session_len} sid8={sid8} codec_len={codec_len} extend_keys={extend_keys} extend_p2p={extend_p2p} extend_servers={extend_servers}",
                role_str(role),
                trace::safe_relay_addr(rtp),
                trace::safe_relay_addr(rtcp),
            ),
        );
        match self.signaling.voicecall("answer", body.clone()).await {
            Err(chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101)) | crate::zalo::crypto::Error::Outer(Some(-101)))) if self.answer_retry => {
                self.trace.note(call_id, "answer11303", "retry=1 code=-101");
                self.signaling.voicecall("answer", body).await
            }
            response => response,
        }
    }

    fn stop_media(&self,call_id:u32) {
        self.media_sessions.lock().unwrap().remove(&call_id);self.connected.lock().unwrap().remove(&call_id);
        self.call_gains.lock().unwrap().remove(&call_id);self.pcm_rem.lock().unwrap().remove(&call_id);
        if let Some(media)=&self.media{let _=media.stop(call_id);}
    }

    pub async fn reject(&self, requested: Option<u32>) -> Result<Value, CallServiceError> {
        let target = match requested {
            Some(id) => self.store.find(id).filter(|entry| entry.direction == "in" && entry.status == "incoming"),
            None => self.store.active().filter(|entry| entry.direction == "in" && entry.status == "incoming"),
        };
        let Some(target) = target else {
            let detail = format!("ok=false requested={} reason=no_incoming_call", requested.map_or_else(|| "-".into(), |id| id.to_string()));
            if let Some(cid) = requested.filter(|id| self.store.has_call(*id)) {
                self.trace.note(cid, "reject_request", &detail);
            } else {
                self.trace.note_general("reject_request", &detail);
            }
            return Err(CallServiceError::Business("no_incoming_call"));
        };
        let call_id = target.call_id.parse::<u32>().map_err(|_| CallServiceError::Business("no_incoming_call"))?;
        let offer = self.offers.lock().unwrap().remove(&call_id).unwrap_or_default();
        self.trace.note(call_id, "reject_request", &format!("call_type={} has_session={}", target.call_type, !offer.session_id.is_empty()));
        self.finish(call_id,"user_rejected").ok_or(CallServiceError::Business("no_incoming_call"))?;
        if self.signaling.is_mobile() {
            let partner_id = if offer.caller_id.is_empty() {
                target.thread_id.clone()
            } else {
                offer.caller_id
            };
            let answer = self.signaling.voicecall("answer", json!({
                "callerId": &partner_id,
                "callId": call_id,
                "status": 3,
                "session_id": offer.session_id,
                "codec": "",
                "extendData": "",
            })).await;
            let (zalo_ok, zalo_error) = Self::signal_step_ok(&answer);
            self.trace.note(
                call_id,
                "reject_request",
                &format!(
                    "mobile=true signal=answer_status3 zalo_ok={zalo_ok}{}",
                    if zalo_error.is_empty() { String::new() } else { format!(" reason={}", trace::safe_reason(zalo_error)) }
                ),
            );
            let signaling = self.signaling.clone();
            let trace = self.trace.clone();
            tokio::spawn(async move {
                let res = signaling.voicecall("logendcall", json!({
                    "call_id": call_id,
                    "partner_id": partner_id,
                    "status": 158,
                    "duration": 0,
                    "role": false,
                })).await;
                let detail = match res {
                    Ok(_) => "status=158 duration=0 mobile=true ok=true".into(),
                    Err(ref err) => format!("status=158 duration=0 mobile=true ok=false {}", chat_error_detail(err)),
                };
                trace.note(call_id, "logendcall", &detail);
            });
            return Ok(json!({"ok":true,"ended_call_id":call_id,"zalo_ok":zalo_ok,"zalo_error":zalo_error}));
        }
        let answer = self.signaling.voicecall("answer", json!({"callerId":offer.caller_id,"callId":call_id,"status":3,"codec":"[]\n",
            "rtcpAddress":"","rtpAddress":"","session_id":offer.session_id,"extendData":"{}\n","subCommand":3})).await;
        let (mut zalo_ok, mut zalo_error) = Self::signal_step_ok(&answer);
        if zalo_ok {
            self.trace.note(call_id, "reject_request", "signal=11303_status3 zalo_ok=true");
        } else {
            self.trace.note(call_id, "fallback", "from=reject_11303 action=cancel_and_endcall");
            let cancelled = self.signaling.voicecall("cancel", json!({"callerId":offer.caller_id,"callId":call_id,"callType":if target.call_type == "video" { 3 } else { 1 },"status":0,"imei":self.signaling.device()})).await;
            let ended_peer = self.signaling.voicecall("endcall", json!({"uidTo":offer.caller_id,"callId":call_id,"status":3,"imei":self.signaling.device()})).await;
            let (cancel_ok, cancel_err) = Self::signal_step_ok(&cancelled);
            let (end_ok, end_err) = Self::signal_step_ok(&ended_peer);
            zalo_ok = cancel_ok && end_ok;
            if !zalo_ok { zalo_error = if !cancel_ok { cancel_err } else { end_err }; }
            self.trace.note(
                call_id,
                "reject_request",
                &format!(
                    "signal=cancel_endcall zalo_ok={zalo_ok}{}",
                    if zalo_error.is_empty() { String::new() } else { format!(" reason={}", trace::safe_reason(zalo_error)) }
                ),
            );
        }
        Ok(json!({"ok":true,"ended_call_id":call_id,"zalo_ok":zalo_ok,"zalo_error":zalo_error}))
    }

    pub async fn end(&self, requested: Option<u32>) -> Result<Value, CallServiceError> {
        let target = match requested {
            Some(id) => self.store.find(id).filter(|entry| super::LIVE_STATUSES.contains(&entry.status.as_str())),
            None => self.store.active(),
        };
        let Some(target) = target else {
            let detail = format!("ok=false requested={} reason=no_live_call", requested.map_or_else(|| "-".into(), |id| id.to_string()));
            if let Some(cid) = requested.filter(|id| self.store.has_call(*id)) {
                self.trace.note(cid, "hangup_request", &detail);
            } else {
                self.trace.note_general("hangup_request", &detail);
            }
            return Ok(json!({"ok":true,"ended_call_id":null,"zalo_endcall_ok":false,"zalo_error":"no_live_call"}));
        };
        let call_id = target.call_id.parse::<u32>().map_err(|_| CallServiceError::Business("no_live_call"))?;
        self.trace.note(call_id, "hangup_request", &format!("direction={} prev_status={}", target.direction, target.status));
        let relay_hint = if self.signaling.is_mobile() {
            self.call_relay_hint(call_id)
        } else {
            (String::new(), String::new())
        };
        if self.finish(call_id,"user_end").is_none(){
            self.trace.note(call_id, "hangup_request", "ok=false reason=no_live_call");
            return Ok(json!({"ok":true,"ended_call_id":null,"zalo_endcall_ok":false,"zalo_error":"no_live_call"}));
        }
        let result=self.send_end_with(&target, relay_hint).await;
        let sig_name = if target.status == "sent" { "cancel" } else { "endcall" };
        match &result {
            Ok(_) => self.trace.note(call_id, "hangup_request", &format!("signal={sig_name} zalo_ok=true")),
            Err(err) => self.trace.note(call_id, "hangup_request", &format!("signal={sig_name} zalo_ok=false {}", chat_error_detail(err))),
        }
        Ok(json!({"ok":true,"ended_call_id":call_id,"zalo_endcall_ok":result.is_ok(),"zalo_error":result.err().map(|err|public_error(&err)).unwrap_or_default()}))
    }

    fn call_relay_hint(&self, call_id: u32) -> (String, String) {
        if let Some((relay, _, _)) = self.media_sessions.lock().unwrap().get(&call_id)
            && (!relay.session_id.is_empty() || !relay.rtp_address.is_empty())
        {
            return (relay.session_id.clone(), relay.rtp_address.clone());
        }
        if let Some(offer) = self.offers.lock().unwrap().get(&call_id)
            && (!offer.session_id.is_empty() || !offer.rtp_address.is_empty())
        {
            return (offer.session_id.clone(), offer.rtp_address.clone());
        }
        if let Some(sig) = self.signaling.mobile()
            && let Some(ctx) = sig.context_for(call_id)
        {
            return (ctx.session_id, ctx.rtp_address);
        }
        (String::new(), String::new())
    }

    async fn send_cancel(&self,call_id:u32,partner_id:&str,call_type:&str)->Result<Value,chat::Error>{
        let mut body = json!({"callerId":self.own,"callId":call_id,"callType":if call_type == "video" { 3 } else { 1 },"status":0,"imei":self.signaling.device()});
        if self.signaling.is_mobile() && !partner_id.is_empty() {
            body["calleeId"] = json!(partner_id);
        }
        self.signaling.voicecall("cancel", body).await
    }
    #[allow(dead_code)]
    async fn send_end(&self,entry:&super::CallEntry)->Result<Value,chat::Error>{
        self.send_end_with(entry, (String::new(), String::new())).await
    }
    async fn send_end_with(&self,entry:&super::CallEntry,relay_hint:(String,String))->Result<Value,chat::Error>{
        let call_id=entry.call_id.parse::<u32>().unwrap();
        if entry.status=="sent" || (entry.direction=="out" && entry.answered_at.is_none()){
            self.send_cancel(call_id,&entry.thread_id,&entry.call_type).await
        } else if self.signaling.is_mobile() {
            let (mut session_id, mut rtp_address) = relay_hint;
            if session_id.is_empty() && rtp_address.is_empty() {
                (session_id, rtp_address) = self.call_relay_hint(call_id);
            }
            let mut body = json!({"uidTo":entry.thread_id,"callId":call_id,"status":3,"imei":self.signaling.device()});
            if !session_id.is_empty() {
                body["session_id"] = json!(session_id);
            }
            if !rtp_address.is_empty() {
                body["rtpAddress"] = json!(rtp_address);
            }
            self.signaling.voicecall("endcall", body).await
        } else {
            self.signaling.voicecall("endcall",json!({"uidTo":entry.thread_id,"callId":call_id,"status":3,"imei":self.signaling.device()})).await
        }
    }

    fn call_role_str(&self, call: &super::CallEntry) -> &'static str {
        if call.direction == "in" { "callee" } else { "caller" }
    }

    fn media_response(&self, call_id: u32, settings: &Value) -> Value {
        let (mic_gain, speaker_gain) = self.effective_gain(call_id, settings);
        let state = self
            .media
            .as_ref()
            .and_then(|m| m.snapshot(call_id))
            .unwrap_or_else(|| self.media_state.lock().unwrap().get(&call_id).cloned().unwrap_or_default());
        let mut resp = json!({
            "ok": true,
            "call_id": call_id,
            "mic": state.mic,
            "speaker": state.speaker,
            "video": state.video,
            "video_viewers": state.video_viewers,
            "gain": {"mic": mic_gain, "speaker": speaker_gain}
        });
        if state.ffmpeg_missing {
            resp["ffmpeg_missing"] = json!(true);
            resp["video_error"] = json!("video_ffmpeg_missing");
        }
        resp
    }

    fn has_pending_outgoing_video_upgrade(&self, call_id: u32) -> bool {
        self.video_upgrade
            .lock()
            .unwrap()
            .get(&call_id)
            .is_some_and(|st| st.direction == "out" && st.status == "pending")
    }

    fn finish_outgoing_video_upgrade(&self, call_id: u32, status: &'static str, reason: Option<String>) -> Option<VideoUpgradeState> {
        let mut map = self.video_upgrade.lock().unwrap();
        let state = map.get_mut(&call_id)?;
        let now = crate::auth::now();
        if state.direction != "out" || state.status != "pending" || state.expires_at <= now {
            return None;
        }
        state.status = status;
        state.reason = reason;
        state.at = now;
        Some(state.clone())
    }

    fn start_home_camera_if_configured(
        &self,
        call_id: u32,
        settings_override: Option<Value>,
        target: &str,
    ) {
        let mut settings = settings_override.unwrap_or_else(|| self.call_devices(call_id, Value::Null));
        if super::devices::select_camera_url(&settings).is_none() {
            if let Some(standby_cam) = settings["standby"]["camera_url"].as_str().filter(|s| !s.is_empty()) {
                settings["camera_url"] = json!(standby_cam);
            }
        }
        let Some(cam_url) = super::devices::select_camera_url(&settings) else {
            return;
        };
        if cam_url.is_empty() {
            return;
        }
        let Some(media) = &self.media else {
            return;
        };
        if media
            .snapshot(call_id)
            .and_then(|s| s.video)
            .is_some_and(|v| v["alive"] == true)
        {
            return;
        }
        if let Ok(state) = media.control(
            call_id,
            &super::media::MediaCommand {
                action: "start".into(),
                target: target.into(),
                settings: settings.clone(),
            },
        ) {
            self.media_state.lock().unwrap().insert(call_id, state);
            self.remember_devices(call_id, settings);
        }
    }

    pub(crate) fn handle_peer_control(
        self: &Arc<Self>,
        call_id: u32,
        via: &str,
        code: u32,
        json_payload: Option<&str>,
    ) {
        let Some(call) = self.store.find(call_id).filter(|c| c.status == "answered") else {
            return;
        };
        let role = self.call_role_str(&call);
        let now = crate::auth::now();
        match code {
            super::wire::CTRL_VIDEO_UPGRADE_REQUEST => {
                if call.call_type == "video" {
                    self.trace.note(
                        call_id,
                        "video_upgrade",
                        &format!("via={via} act=skip code=2 direction=in reason=already_video"),
                    );
                    return;
                }
                let parsed_reason = parse_control_reason(json_payload);
                let trace_reason = parsed_reason
                    .as_deref()
                    .map(|r| trace_reason_token(Some(r)))
                    .unwrap_or_else(|| "home_app".to_owned());
                let token = self.video_upgrade_seq.fetch_add(1, Ordering::AcqRel) + 1;
                let timeout = self.video_upgrade_timeout;
                let timeout_s = timeout.as_secs();
                let expires_at = now + timeout.as_secs_f64();
                let state = VideoUpgradeState {
                    direction: "in",
                    status: "pending",
                    reason: parsed_reason.or_else(|| Some("HomeApp".to_owned())),
                    at: now,
                    expires_at,
                    timeout_s,
                    token,
                };
                {
                    let mut map = self.video_upgrade.lock().unwrap();
                    if map.get(&call_id).is_some_and(|st| {
                        st.direction == "in" && (st.status == "pending" || st.status == "accepted"
                            || (st.status == "rejected" && (now - st.at) < 1.0))
                    }) {
                        return;
                    }
                    map.insert(call_id, state.clone());
                }
                self.store.diagnostic(call_id, json!({"video_upgrade": state.to_json()}));
                self.trace.note(
                    call_id,
                    "video_upgrade",
                    &format!("via={via} act=request code=2 direction=in role={role} reason={trace_reason}"),
                );
                self.events.publish_for(&self.own, json!({
                    "type": "video_upgrade_request",
                    "at": now,
                    "requested_at": now,
                    "expires_at": expires_at,
                    "timeout_s": timeout_s,
                    "call_id": call.call_id,
                    "direction": "in",
                    "status": "pending",
                    "reason": state.reason,
                }));
                self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
                self.video_request(call_id);
                let weak = Arc::downgrade(self);
                let cancel = self.call_cancel_rx(call_id);
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move {
                        if !sleep_or_cancelled(timeout, cancel).await {
                            return;
                        }
                        if let Some(service) = weak.upgrade() {
                            service.expire_video_upgrade(call_id, token);
                        }
                    });
                }
            }
            super::wire::CTRL_VIDEO_UPGRADE_ACCEPT => {
                let Some(state) = self.finish_outgoing_video_upgrade(call_id, "accepted", None) else {
                    return;
                };
                self.store.set_call_type(call_id, "video");
                if let Some(media) = &self.media {
                    media.peer_video_state(call_id, true);
                }
                self.store.diagnostic(
                    call_id,
                    json!({"video_upgrade": state.to_json(), "video_accepted": true, "peer_video": true}),
                );
                self.trace.note(
                    call_id,
                    "video_upgrade",
                    &format!("via={via} act=accept code=10 direction=out role={role} ok=true"),
                );
                self.start_home_camera_if_configured(call_id, None, "video");
                self.events.publish_for(&self.own, json!({
                    "type": "video_upgrade_response",
                    "at": now,
                    "requested_at": now,
                    "call_id": call.call_id,
                    "direction": "out",
                    "status": "accepted",
                    "accepted": true,
                    "reason": Value::Null,
                }));
                self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
            }
            super::wire::CTRL_VIDEO_UPGRADE_REJECT => {
                if call.call_type == "video" || !self.has_pending_outgoing_video_upgrade(call_id) {
                    return;
                }
                let parsed_reason = parse_control_reason(json_payload)
                    .unwrap_or_else(|| "RejectSwitchVideo".to_owned());
                let trace_reason = trace_reason_token(Some(&parsed_reason));
                let Some(state) = self.finish_outgoing_video_upgrade(call_id, "rejected", Some(parsed_reason.clone())) else {
                    return;
                };
                self.store.diagnostic(call_id, json!({"video_upgrade": state.to_json()}));
                self.trace.note(
                    call_id,
                    "video_upgrade",
                    &format!("via={via} act=reject code=11 direction=out role={role} reason={trace_reason} ok=true"),
                );
                self.events.publish_for(&self.own, json!({
                    "type": "video_upgrade_response",
                    "at": now,
                    "requested_at": now,
                    "call_id": call.call_id,
                    "direction": "out",
                    "status": "rejected",
                    "accepted": false,
                    "reason": parsed_reason,
                }));
                self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
            }
            super::wire::CTRL_CAMERA_ON | super::wire::CTRL_CAMERA_OFF => {
                // Non-relay (cmd-421 WS without "act") uses code/reason 8 for peer video acceptance, so relay and mobile_socket treat CTRL_CAMERA_OFF as off.
                let camera_on = code == super::wire::CTRL_CAMERA_ON || !matches!(via, "relay" | "mobile_socket");
                if let Some(state) = camera_on.then(|| self.finish_outgoing_video_upgrade(call_id, "accepted", None)).flatten() {
                    self.store.set_call_type(call_id, "video");
                    self.store.diagnostic(
                        call_id,
                        json!({"video_upgrade": state.to_json(), "video_accepted": true}),
                    );
                    self.trace.note(
                        call_id,
                        "video_upgrade",
                        &format!("via={via} act=peer_camera code={code} direction=out role={role} ok=true"),
                    );
                    self.peer_video(call_id, true, false);
                    if let Some(media) = &self.media {
                        media.peer_video_state(call_id, true);
                    }
                    self.start_home_camera_if_configured(call_id, None, "video");
                    self.events.publish_for(&self.own, json!({
                        "type": "video_upgrade_response",
                        "at": now,
                        "requested_at": now,
                        "call_id": call.call_id,
                        "direction": "out",
                        "status": "accepted",
                        "accepted": true,
                        "reason": Value::Null,
                    }));
                    self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
                } else if camera_on {
                    self.peer_video(call_id, true, false);
                    if let Some(media) = &self.media {
                        media.peer_video_state(call_id, true);
                    }
                } else {
                    self.peer_video(call_id, false, false);
                    if let Some(media) = &self.media {
                        media.peer_video_state(call_id, false);
                    }
                }
            }
            _ => {
                self.trace.note(
                    call_id,
                    "video_upgrade",
                    &format!("via={via} act=unknown code={code} role={role}"),
                );
            }
        }
    }

    fn expire_video_upgrade(self: &Arc<Self>, call_id: u32, token: u64) {
        let Some(call) = self.store.find(call_id).filter(|c| c.status == "answered") else {
            return;
        };
        let role = self.call_role_str(&call);
        let now = crate::auth::now();
        let updated = {
            let mut map = self.video_upgrade.lock().unwrap();
            let Some(state) = map.get_mut(&call_id) else {
                return;
            };
            if state.status != "pending" || state.token != token {
                return;
            }
            state.status = "timeout";
            state.reason = Some(
                if state.direction == "in" { "user_timeout" } else { "peer_timeout" }.to_owned(),
            );
            state.at = now;
            state.clone()
        };
        self.store.diagnostic(call_id, json!({"video_upgrade": updated.to_json()}));
        if updated.direction == "in" {
            let ok = self.media.as_ref().is_some_and(|m| {
                m.send_control(
                    call_id,
                    super::wire::CTRL_VIDEO_UPGRADE_REJECT as u8,
                    Some(super::wire::VIDEO_UPGRADE_REJECT_JSON),
                )
                .is_ok()
            });
            self.trace.note(
                call_id,
                "video_upgrade",
                &format!("via=timer act=timeout direction=in code=11 role={role} reason=user_timeout queued={ok}"),
            );
            if self.signaling.is_mobile() {
                let signaling = self.signaling.clone();
                let callee_id = call.thread_id.clone();
                tokio::spawn(async move {
                    let _ = signaling
                        .voicecall(
                            "conf",
                            json!({
                                "calleeId": callee_id,
                                "callId": call_id,
                                "isOnCam": 0,
                                "isOnMic": -1,
                                "reasonCode": 11,
                                "data": super::wire::VIDEO_UPGRADE_REJECT_JSON,
                            }),
                        )
                        .await;
                });
            }
        } else {
            self.trace.note(
                call_id,
                "video_upgrade",
                &format!("via=timer act=timeout direction=out role={role} reason=peer_timeout"),
            );
        }
        self.events.publish_for(&self.own, json!({
            "type": "video_upgrade_response",
            "at": now,
            "requested_at": now,
            "call_id": call.call_id,
            "direction": updated.direction,
            "status": "timeout",
            "accepted": false,
            "reason": updated.reason,
        }));
        self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
    }

    pub async fn request_video_upgrade(self: &Arc<Self>, call_id: u32) -> Result<Value, CallServiceError> {
        let call = self
            .store
            .find(call_id)
            .filter(|call| call.status == "answered")
            .ok_or(CallServiceError::Business("chua_nghe_may"))?;
        let role = self.call_role_str(&call);
        let settings = self.call_devices(call_id, super::devices::defaults());
        if call.call_type == "video" {
            self.trace.note(
                call_id,
                "video_upgrade",
                &format!("via=relay act=request code=2 direction=out role={role} ok=true skipped=true reason=already_video"),
            );
            return Ok(self.media_response(call_id, &settings));
        }
        let media = self
            .media
            .as_ref()
            .ok_or(CallServiceError::Business("media_transport_chua_san_sang"))?;
        let now = crate::auth::now();
        let timeout = self.video_upgrade_timeout;
        let timeout_s = timeout.as_secs();
        let expires_at = now + timeout.as_secs_f64();
        let (token, state, prev_state) = {
            let mut map = self.video_upgrade.lock().unwrap();
            if map.get(&call_id).is_some_and(|st| st.status == "pending") {
                drop(map);
                self.trace.note(
                    call_id,
                    "video_upgrade",
                    &format!("via=relay act=request code=2 direction=out role={role} ok=false reason=already_pending"),
                );
                return Err(CallServiceError::Conflict("already_pending"));
            }
            let token = self.video_upgrade_seq.fetch_add(1, Ordering::AcqRel) + 1;
            let state = VideoUpgradeState {
                direction: "out",
                status: "pending",
                reason: Some("HomeApp".to_owned()),
                at: now,
                expires_at,
                timeout_s,
                token,
            };
            let prev_state = map.insert(call_id, state.clone());
            (token, state, prev_state)
        };
        if media
            .send_control(
                call_id,
                super::wire::CTRL_VIDEO_UPGRADE_REQUEST as u8,
                Some(super::wire::VIDEO_UPGRADE_REQUEST_JSON),
            )
            .is_err()
        {
            let mut map = self.video_upgrade.lock().unwrap();
            if map.get(&call_id).is_some_and(|st| st.token == token) {
                if let Some(prev) = prev_state {
                    map.insert(call_id, prev);
                } else {
                    map.remove(&call_id);
                }
            }
            drop(map);
            self.trace.note(
                call_id,
                "video_upgrade",
                &format!("via=relay act=request code=2 direction=out role={role} ok=false reason=media_control_failed"),
            );
            return Err(CallServiceError::Business("media_control_failed"));
        }
        self.store.diagnostic(call_id, json!({"video_upgrade": state.to_json()}));
        self.trace.note(
            call_id,
            "video_upgrade",
            &format!("via=relay act=request code=2 direction=out role={role} queued=true"),
        );
        if self.signaling.is_mobile() {
            let signaling = self.signaling.clone();
            let trace = self.trace.clone();
            let uid_to = call.thread_id.clone();
            tokio::spawn(async move {
                let res = signaling.voicecall(
                    "requestaudio2video",
                    json!({"uidTo": uid_to, "callId": call_id, "status": 1}),
                ).await;
                let detail = match res {
                    Ok(_) => "via=mobile act=requestaudio2video ok=true".into(),
                    Err(ref err) => format!("via=mobile act=requestaudio2video ok=false {}", chat_error_detail(err)),
                };
                trace.note(call_id, "video_upgrade", &detail);
            });
        }
        self.events.publish_for(&self.own, json!({
            "type": "video_upgrade_request",
            "at": now,
            "requested_at": now,
            "expires_at": expires_at,
            "timeout_s": timeout_s,
            "call_id": call.call_id,
            "direction": "out",
            "status": "pending",
            "reason": state.reason,
        }));
        self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
        let weak = Arc::downgrade(self);
        let cancel = self.call_cancel_rx(call_id);
        tokio::spawn(async move {
            if !sleep_or_cancelled(timeout, cancel).await {
                return;
            }
            if let Some(service) = weak.upgrade() {
                service.expire_video_upgrade(call_id, token);
            }
        });
        Ok(self.media_response(call_id, &settings))
    }

    pub async fn respond_video_upgrade(
        self: &Arc<Self>,
        call_id: u32,
        accept: bool,
        reason: Option<&str>,
        settings: Option<Value>,
    ) -> Result<Value, CallServiceError> {
        self.respond_video_upgrade_for(call_id, accept, reason, settings, None).await
    }

    async fn respond_video_upgrade_for(
        self: &Arc<Self>, call_id: u32, accept: bool, reason: Option<&str>,
        settings: Option<Value>, expected_token: Option<u64>,
    ) -> Result<Value, CallServiceError> {
        let call = self
            .store
            .find(call_id)
            .filter(|call| call.status == "answered")
            .ok_or(CallServiceError::Business("chua_nghe_may"))?;
        let role = self.call_role_str(&call);
        let now = crate::auth::now();
        let media = self
            .media
            .as_ref()
            .ok_or(CallServiceError::Business("media_transport_chua_san_sang"))?;
        let reason_str = reason.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("RejectSwitchVideo");
        let payload_json = if reason_str == "RejectSwitchVideo" {
            super::wire::VIDEO_UPGRADE_REJECT_JSON.to_owned()
        } else {
            json!({"reason": reason_str}).to_string()
        };
        let state = {
            let mut map = self.video_upgrade.lock().unwrap();
            let pending = map.get_mut(&call_id)
                .filter(|st| st.direction == "in" && st.status == "pending"
                    && st.expires_at > crate::auth::now()
                    && expected_token.is_none_or(|token| token == st.token))
                .ok_or(CallServiceError::Conflict("no_pending_video_upgrade"))?;
            let code = if accept { super::wire::CTRL_VIDEO_UPGRADE_ACCEPT } else { super::wire::CTRL_VIDEO_UPGRADE_REJECT };
            media.send_control(call_id, code as u8, if accept { None } else { Some(&payload_json) })
                .map_err(|_| {
                    let act = if accept { "accept" } else { "reject" };
                    self.trace.note(call_id, "video_upgrade", &format!(
                        "via=relay act={act} code={code} direction=in role={role} queued=false reason=media_control_failed"));
                    CallServiceError::Business("media_control_failed")
                })?;
            pending.status = if accept { "accepted" } else { "rejected" };
            pending.reason = if accept { None } else { Some(reason_str.to_owned()) };
            pending.at = now;
            pending.clone()
        };
        if self.signaling.is_mobile() {
            let signaling = self.signaling.clone();
            let trace = self.trace.clone();
            let callee_id = call.thread_id.clone();
            let reason_code: u8 = if accept { 10 } else { 11 };
            let data = if accept { String::new() } else { payload_json.clone() };
            tokio::spawn(async move {
                let res = signaling.voicecall(
                    "conf",
                    json!({
                        "calleeId": callee_id,
                        "callId": call_id,
                        "isOnCam": u8::from(accept),
                        "isOnMic": -1,
                        "reasonCode": reason_code,
                        "data": data,
                    }),
                ).await;
                let detail = match res {
                    Ok(_) => format!("via=mobile act=conf accept={accept} ok=true"),
                    Err(ref err) => format!("via=mobile act=conf accept={accept} ok=false {}", chat_error_detail(err)),
                };
                trace.note(call_id, "video_upgrade", &detail);
            });
        }
        if accept {
            self.store.set_call_type(call_id, "video");
            media.peer_video_state(call_id, true);
            self.store.diagnostic(
                call_id,
                json!({"video_upgrade": state.to_json(), "video_accepted": true, "peer_video": true}),
            );
            self.trace.note(
                call_id,
                "video_upgrade",
                &format!("via=relay act=accept code=10 direction=in role={role} queued=true"),
            );
            if let Some(ref s) = settings {
                self.remember_devices(call_id, s.clone());
            }
            self.start_home_camera_if_configured(call_id, settings.clone(), "accept_video");
            self.events.publish_for(&self.own, json!({
                "type": "video_upgrade_response",
                "at": now,
                "requested_at": now,
                "call_id": call.call_id,
                "direction": "in",
                "status": "accepted",
                "accepted": true,
                "reason": Value::Null,
            }));
            self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
            let effective_settings = settings
                .unwrap_or_else(|| self.call_devices(call_id, super::devices::defaults()));
            Ok(self.media_response(call_id, &effective_settings))
        } else {
            self.store.diagnostic(call_id, json!({"video_upgrade": state.to_json()}));
            let trace_reason = trace_reason_token(Some(reason_str));
            self.trace.note(
                call_id,
                "video_upgrade",
                &format!("via=relay act=reject code=11 direction=in role={role} reason={trace_reason} queued=true"),
            );
            self.events.publish_for(&self.own, json!({
                "type": "video_upgrade_response",
                "at": now,
                "requested_at": now,
                "call_id": call.call_id,
                "direction": "in",
                "status": "rejected",
                "accepted": false,
                "reason": reason_str,
            }));
            self.events.publish_for(&self.own, json!({"type": "call", "at": now}));
            let effective_settings = settings
                .unwrap_or_else(|| self.call_devices(call_id, super::devices::defaults()));
            Ok(self.media_response(call_id, &effective_settings))
        }
    }

    pub async fn upgrade_video(self: &Arc<Self>, call_id: u32) -> Result<(), CallServiceError> {
        self.request_video_upgrade(call_id).await.map(|_| ())
    }

    pub fn active_call(&self, requested: Option<u32>) -> Option<super::CallEntry> {
        match requested {
            Some(id)=>self.store.find(id).filter(|call|matches!(call.status.as_str(),"sent"|"answered"|"incoming")),
            None=>self.store.active(),
        }
    }

    pub fn trace_list(&self)->Value { self.trace.list(&self.store) }
    pub fn trace_read(&self,call_id:&str)->Option<String> { self.trace.read(call_id) }

    pub fn call_devices(&self,call_id:u32,defaults:Value)->Value {self.device_options.lock().unwrap().get(&call_id).cloned().unwrap_or(defaults)}
    pub fn remember_devices(&self,call_id:u32,settings:Value) {self.device_options.lock().unwrap().insert(call_id,settings);}
    pub fn auto_media_devices(self:&Arc<Self>,call_id:u32) {
        let Some(call)=self.store.find(call_id).filter(|call|call.status=="answered") else{return;};
        let Some(mut settings)=self.device_options.lock().unwrap().get(&call_id).cloned()else{return;};
        let has_camera = super::devices::select_camera_url(&settings).is_some_and(|url| url != "browser");
        let auto_mic = settings["auto_mic"] != false;
        let has_audio = ["mic_url","speaker_url"].iter().any(|key| {
            let skip_mic = *key == "mic_url" && !auto_mic;
            !skip_mic && settings[*key].as_str().is_some_and(|s|!s.is_empty()&&s!="off")
        });
        self.trace.note(
            call_id,
            "auto_rule_eval",
            &format!("rule=auto_media_devices call_type={} has_camera={has_camera} auto_mic={auto_mic} has_audio={has_audio}", call.call_type),
        );
        if call.call_type=="video"&&has_camera {
            self.trace.note(call_id, "auto_answer_decision", "rule=auto_video action=schedule_video delay_s=2");
            let camera=settings.clone();
            let at=call.answered_at;
            let weak=Arc::downgrade(self);
            let cancel=self.call_cancel_rx(call_id);
            tokio::spawn(async move {
                if !sleep_or_cancelled(Duration::from_secs(2), cancel).await { return; }
                let Some(service)=weak.upgrade() else{return;};
                if service.store.find(call_id).is_some_and(|entry|entry.status=="answered"&&entry.answered_at==at)
                    &&super::devices::select_camera_url(&service.call_devices(call_id,Value::Null))==super::devices::select_camera_url(&camera) {
                    let res=service.control_media(call_id,"start","video",camera).await;
                    service.trace.note(call_id, "auto_answer_decision", &format!("rule=auto_video action=start_video ok={}", res.is_ok()));
                }
            });
        }
        if !auto_mic {settings["mic_url"]=json!("");}
        settings["camera_url"]=json!(""); // Automatic device activation here is audio-only.
        if let Some(obj)=settings.as_object_mut(){obj.remove("camera_sub_url");}
        if !["mic_url","speaker_url"].iter().any(|key|settings[*key].as_str().is_some_and(|s|!s.is_empty()&&s!="off")){
            self.trace.note(call_id, "auto_answer_decision", "rule=auto_media_devices action=skip");
            return;
        }
        if let Some(media)=&self.media {
            match media.control(call_id,&super::media::MediaCommand {action:"start".into(),target:"both".into(),settings}) {
                Ok(state) => {
                    self.media_state.lock().unwrap().insert(call_id,state);
                    self.trace.note(call_id, "auto_answer_decision", "rule=auto_media_devices action=start_audio ok=true");
                }
                Err(_) => {
                    self.trace.note(call_id, "media_error", "from=auto_media_devices reason=media_control_failed");
                }
            }
        }
    }
    pub async fn control_media(self:&Arc<Self>,call_id:u32,action:&str,target:&str,settings:Value)->Result<Value,CallServiceError> {
        let call=self.store.find(call_id).filter(|call|matches!(call.status.as_str(),"sent"|"incoming"|"answered")).ok_or(CallServiceError::Business("no_live_call"))?;
        if action=="start"&&call.status!="answered"{
            self.trace.note(call_id, "media_control", &format!("action={action} target={target} ok=false reason=chua_nghe_may"));
            return Err(CallServiceError::Business("chua_nghe_may"));
        }
        if action=="start"&&target=="upgrade"&&call.call_type!="video" {
            self.remember_devices(call_id, settings);
            return self.request_video_upgrade(call_id).await;
        }
        if action=="start"&&target=="accept_video" {
            return self.respond_video_upgrade(call_id, true, None, Some(settings)).await;
        }
        if !matches!(action,"status"|"standby") {
            if let Some(media)=&self.media {
                let state=media.control(call_id,&super::media::MediaCommand {action:action.into(),target:target.into(),settings:settings.clone()})
                    .map_err(|_| {
                        self.trace.note(call_id, "media_error", &format!("from=media_control action={action} target={target} reason=media_control_failed"));
                        CallServiceError::Business("media_control_failed")
                    })?;
                self.media_state.lock().unwrap().insert(call_id,state);
            }else if action=="start"{
                self.trace.note(call_id, "media_error", &format!("from=media_control action={action} target={target} reason=media_transport_chua_san_sang"));
                return Err(CallServiceError::Business("media_transport_chua_san_sang"));
            }
        }
        if action=="gain" {
            let mut gains=self.call_gains.lock().unwrap();
            let entry=gains.entry(call_id).or_insert((None,None));
            match target {
                "mic"=>entry.0=settings["mic_gain"].as_u64(),
                "speaker"=>entry.1=settings["speaker_gain"].as_u64(),
                _=>{}
            }
        }
        let mut remembered=settings.clone();
        if action=="stop"&&matches!(target,"video"|"both") {
            // A manual stop during the two-second automatic start delay cancels it.
            remembered["camera_url"]=json!("");
            if let Some(obj)=remembered.as_object_mut(){obj.remove("camera_sub_url");}
        }
        self.remember_devices(call_id,remembered);
        self.trace.note(call_id, "media_control", &format!("action={action} target={target} ok=true"));
        Ok(self.media_response(call_id, &settings))
    }

    pub fn media_start(self: &Arc<Self>, call_id: u32) -> Result<(), CallServiceError> {
        self.store.find(call_id).filter(|call| call.status == "answered").ok_or(CallServiceError::Business("chua_nghe_may"))?;
        if self.media.is_none() { return Err(CallServiceError::Business("media_transport_chua_san_sang")); }
        if !self.media_sessions.lock().unwrap().contains_key(&call_id){return Err(CallServiceError::Business("chua_co_media"));}
        Ok(())
    }

    fn start_media(self: &Arc<Self>, call_id: u32, relay: &RelayInfo, role: CallRole, hold: bool) -> Result<(), CallServiceError> {
        let Some(media) = &self.media else { return Ok(()); };
        self.trace.note(
            call_id,
            "media_start",
            &format!(
                "role={} hold={hold} rtp={} backups={} has_srtp={}",
                role_str(role),
                trace::safe_relay_addr(&relay.rtp_address),
                relay.backup_relays.len(),
                relay.srtp_key.is_some(),
            ),
        );
        let (connected,_)=tokio::sync::watch::channel(false);
        self.connected.lock().unwrap().insert(call_id,connected);
        let generation=Arc::new(());
        self.media_sessions.lock().unwrap().insert(call_id,(relay.clone(),role,generation.clone()));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        if media.start(call_id, relay, role, MediaOptions { enabled: true, hold_media: hold, init_all_relays: std::env::var("ZALO_PC_INCOMING_INIT_ALL").as_deref()==Ok("1") }, tx).is_err(){
            self.stop_media(call_id);
            self.trace.note(call_id, "media_error", "from=media_start reason=media_start_failed");
            return Err(CallServiceError::BadGateway("media_start_failed"));
        }
        if media.send_init(call_id).is_err(){
            self.stop_media(call_id);
            self.trace.note(call_id, "media_error", "from=media_init reason=media_init_failed");
            return Err(CallServiceError::BadGateway("media_init_failed"));
        }
        // P0-0: relay đã đăng ký với worker — ghi vết tuple đã đóng băng (sid8, role, RTP/RTCP), không ghi session/IP/khóa thô.
        self.trace.note(
            call_id,
            "relay_registration",
            &format!(
                "role={} rtp={} rtcp={} sid8={} backups={} has_srtp={}",
                role_str(role),
                trace::safe_relay_addr(&relay.rtp_address),
                trace::safe_relay_addr(&relay.rtcp_address),
                super::relay::session_hash8(&relay.session_id),
                relay.backup_relays.len(),
                relay.srtp_key.is_some(),
            ),
        );
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                let Some(service) = weak.upgrade() else { return; };
                if !service.media_sessions.lock().unwrap().get(&call_id).is_some_and(|(_,_,active)|Arc::ptr_eq(active,&generation)){return;}
                match event {
                    MediaEvent::FirstPhonePacket => {
                        // Kèm ghi vết từng relay lúc có gói đầu của điện thoại — để so với cuộc dead_media (30/11).
                        let diag = service.media.as_ref().and_then(|m| m.diagnostics(call_id));
                        let rd = diag.as_ref().map(relay_detail).unwrap_or_default();
                        let idx = diag.as_ref().and_then(|c| c["relay_selected"].as_u64()).unwrap_or(0);
                        service.trace.note(call_id, "first_media", &format!("ok=true relay_idx={idx} {rd}"));
                        if let Some(tx)=service.connected.lock().unwrap().get(&call_id){tx.send_replace(true);}
                        if service.store.find(call_id).is_some_and(|entry|entry.direction=="out"){service.peer_answer_source(call_id,"media");}
                    },
                    MediaEvent::PeerEnded => {
                        service.trace.note(call_id, "signal_rx", "via=media_bye act=end");
                        service.peer_end(call_id, "end");
                    }
                    MediaEvent::MediaLost => {
                        let before = service.store.find(call_id);
                        if before.as_ref().is_some_and(|entry| entry.direction == "in") {
                            let pre_snap = service.media.as_ref().and_then(|m| m.snapshot(call_id));
                            let relay_hint = if service.signaling.is_mobile() {
                                service.call_relay_hint(call_id)
                            } else {
                                (String::new(), String::new())
                            };
                            if service.finish(call_id, "dead_media").is_some() {
                                let counters = service
                                    .media
                                    .as_ref()
                                    .and_then(|m| m.diagnostics(call_id))
                                    .or_else(|| pre_snap.as_ref().map(|s| s.counters.clone()))
                                    .unwrap_or(Value::Null);
                                let cnt = |k: &str| counters[k].as_u64().unwrap_or(0);
                                let calls_seen = service.calls_seen.load(Ordering::Acquire);
                                let startup_detail = service.startup_detail(calls_seen);
                                // Từng relay: chỉ số:họ:đã-join(j/-):init gửi/type02 nhận/tổng nhận — để biết điện thoại có gửi tới relay nào không (30/11: 3 cuộc rx=0).
                                // Mỗi relay một mục NGẮN «rN=<họ 4|6><j|-><init>/<type02>/<nhận>» — chuỗi gộp dài bị sanitize_bare_value che thành <an> (đo 30/11 cuộc 724406693).
                                let relay_detail = relay_detail(&counters);
                                let srtp_diag = counters["srtp_fail_reason"]
                                    .as_str()
                                    .filter(|r| !r.is_empty() && *r != "-")
                                    .map(|reason| {
                                        format!(
                                            " srtp_fail_reason={reason} srtp_fail_len={} srtp_fail_b0={} srtp_fail_pt={} srtp_fail_hdr={} srtp_fail_tag32={} srtp_fail_plain_opus={}",
                                            cnt("srtp_fail_len"),
                                            cnt("srtp_fail_b0"),
                                            cnt("srtp_fail_pt"),
                                            cnt("srtp_fail_hdr"),
                                            counters["srtp_fail_tag32"].as_bool().unwrap_or(false),
                                            counters["srtp_fail_plain_opus"].as_bool().unwrap_or(false),
                                        )
                                    })
                                    .unwrap_or_default();
                                service.trace.note(
                                    call_id,
                                    "dead_media",
                                    &format!(
                                        "direction=in reason=dead_media rx_total={} rtp_rx={} rtp_tx={} rtp_rx_dropped={} rtp_rx_ssrc_mismatch={} rtp_rx_srtp_fail={} rtcp_rx={} rtcp_tx={} video_rx={} video_bad={} type02_rx={} ping_reply_rx={} unknown_rx={} setup_init_tx={} alt_join_tx={} relay_selected_idx={} relay_switched={} send_errors={} recv_errors={} {relay_detail} {startup_detail}{srtp_diag}",
                                        cnt("rx_total"),
                                        cnt("rtp_rx"),
                                        cnt("rtp_tx"),
                                        cnt("rtp_rx_dropped"),
                                        cnt("rtp_rx_ssrc_mismatch"),
                                        cnt("rtp_rx_srtp_fail"),
                                        cnt("rtcp_rx"),
                                        cnt("rtcp_tx"),
                                        cnt("video_rx"),
                                        cnt("video_bad"),
                                        cnt("type02_rx"),
                                        cnt("ping_reply_rx"),
                                        cnt("unknown_rx"),
                                        cnt("setup_init_tx"),
                                        cnt("alt_join_tx"),
                                        cnt("relay_selected"),
                                        cnt("relay_switched"),
                                        cnt("send_errors"),
                                        cnt("recv_errors"),
                                    ),
                                );
                                {
                                    if let Some(before) = before {
                                        let _ = service.send_end_with(&before, relay_hint).await;
                                    }
                                }
                            }
                        }
                    }
                    MediaEvent::RelayDropped { index } => {
                        service.trace.note(call_id, "media_error", &format!("from=relay_dropped index={index}"));
                        service.store.diagnostic(call_id, json!({"relay_dropped":index}));
                    }
                    MediaEvent::PeerVideo { enabled } => {
                        service.trace.note(call_id, "video_signal", &format!("via=media peer_video={enabled}"));
                        if enabled && service.has_pending_outgoing_video_upgrade(call_id) {
                            service.handle_peer_control(call_id, "media", super::wire::CTRL_CAMERA_ON, None);
                        } else {
                            service.peer_video(call_id, enabled, false);
                        }
                    }
                    MediaEvent::PeerControl { code, json } => {
                        service.handle_peer_control(call_id, "relay", code, json.as_deref());
                    }
                    MediaEvent::ControlSent { code, attempt, ok } => {
                        service.trace.note(call_id, "video_upgrade",
                            &format!("via=relay act=send code={code} attempt={attempt} ok={ok}"));
                    }
                    MediaEvent::LocalCamera { enabled } => {
                        let Some(call)=service.store.find(call_id).filter(|entry|entry.status=="answered") else{continue;};
                        service.trace.note(call_id, "video_signal", &format!("via=media local_camera={enabled}"));
                        {
                            let signaling=service.signaling.clone();
                            tokio::spawn(async move {
                                let _=signaling.voicecall("conf",json!({"calleeId":call.thread_id,"callId":call_id,
                                    "isOnCam":u8::from(enabled),"isOnMic":-1,"data":""})).await;
                            });
                        }
                    }
                    MediaEvent::VideoFfmpegMissing => {
                        service.trace.note(call_id, "video_ffmpeg_missing", "reason=khong_tim_thay_ffmpeg");
                        service.store.diagnostic(call_id, json!({"video_ffmpeg_missing": true}));
                        service.events.publish_for(&service.own, json!({"type":"call","at":crate::auth::now()}));
                    }
                    MediaEvent::VideoSource {
                        info,
                        tx_packets,
                        tx_frames,
                        tx_keyframes,
                        rtcp_blocks,
                        rtcp_loss,
                        rtcp_nack,
                        rtcp_pli,
                        rtcp_jitter,
                    } => {
                        let mode = if info.passthrough { "passthrough" } else { "transcode" };
                        let kbps = info.kbps.map_or_else(|| "-".to_owned(), |k| k.to_string());
                        let tier = video_tier_label(u64::from(info.width), u64::from(info.height));
                        let reason = info.reason.unwrap_or("-");
                        let target_tier = info.target_tier.unwrap_or("-");
                        let target_kbps = info.target_kbps.map_or_else(|| "-".to_owned(), |k| k.to_string());
                        let target_fps = info.target_fps.map_or_else(|| "-".to_owned(), |f| f.to_string());
                        let target_level = info.target_level.map_or_else(|| "-".to_owned(), |l| l.to_string());
                        service.trace.note(
                            call_id,
                            "video_source",
                            &format!(
                                "mode={mode} w={} h={} fps={} kbps={kbps} video_tx={tx_packets} video_frames_tx={tx_frames} video_keyframes_tx={tx_keyframes} rtcp_blocks={rtcp_blocks} rtcp_loss={rtcp_loss} rtcp_nack={rtcp_nack} rtcp_pli={rtcp_pli} rtcp_jitter={rtcp_jitter} level={} restarts={} pli_restarts={} tier={tier} reason={reason} target_tier={target_tier} target_kbps={target_kbps} target_fps={target_fps} target_level={target_level}",
                                info.width, info.height, info.fps, info.level, info.restarts, info.pli_restarts,
                            ),
                        );
                    }
                    MediaEvent::VideoReceive { packets, assembled, frames, keys, dropped, damaged, bad, lost,
                        reordered, late, pli, nack_tx, nack_rx, rtx_hit, decoded, decode_fps_milli, decode_errors } => {
                        let nack_supported = if rtx_hit > 0 {
                            "yes"
                        } else if nack_tx > 0 {
                            "pending"
                        } else {
                            "unknown"
                        };
                        service.trace.note(call_id, "video_receive", &format!(
                            "video_rx={packets} video_assembled_rx={assembled} video_frames_rx={frames} video_keyframes_rx={keys} video_dropped_rx={dropped} video_damaged_rx={damaged} video_bad_rx={bad} video_seq_lost={lost} video_reordered_rx={reordered} video_late_rx={late} video_pli_tx={pli} video_nack_tx={nack_tx} nack_supported={nack_supported} video_decoded={decoded} decode_fps_milli={decode_fps_milli} decode_errors={decode_errors} video_nack_rx={nack_rx} video_rtx_hit={rtx_hit}"));
                    }
                    MediaEvent::VideoDecode { on, viewers, reason } => {
                        let mode = if on { "on" } else { "off" };
                        service.trace.note(
                            call_id,
                            "video_decode",
                            &format!("mode={mode} on={on} nguoi_xem={viewers} reason={reason}"),
                        );
                    }
                    MediaEvent::VideoDecodeStall {
                        decoded,
                        stdout_bytes,
                        stdin_frames,
                        stall_ms,
                        restarts,
                        stderr,
                    } => {
                        let err_tok = if stderr.is_empty() { "-" } else { stderr.as_str() };
                        service.trace.note(
                            call_id,
                            "video_decode_stall",
                            &format!(
                                "video_decoded={decoded} stdout_bytes={stdout_bytes} stdin_frames={stdin_frames} stall_ms={stall_ms} restarts={restarts} ffmpeg_stderr={err_tok}"
                            ),
                        );
                    }
                    MediaEvent::SrtpAuto { result, packets } => {
                        service.trace.note(call_id, "srtp_auto", &format!("result={result} packets={packets}"));
                    }
                    MediaEvent::SrtpFallback { stream, pt, packets } => {
                        service.trace.note(
                            call_id,
                            "srtp_fallback",
                            &format!("stream={stream} from=srtp to=plain pt={pt} packets={packets}"),
                        );
                    }
                    MediaEvent::SrtpKeyProbe { tried, ok, packets } => {
                        service.trace.note(call_id, "srtp_key_probe", &format!("tried={} ok={ok} packets={packets}", tried.join(",")));
                    }
                    MediaEvent::AudioStats {
                        mic_chunks_rx,
                        mic_late_60ms,
                        mic_gap_samples,
                        mic_queue_depth,
                        mic_dropped,
                        rtp_rx,
                        rtp_tx,
                        audio_plc_frames,
                        audio_fec_frames,
                        jitter_target_ms,
                        jitter_dropped_late,
                        jitter_reordered,
                    } => {
                        let client_metrics = service
                            .client_audio_metrics
                            .lock()
                            .unwrap()
                            .get(&call_id)
                            .cloned()
                            .unwrap_or_default();
                        let mut detail = format!(
                            "mic_chunks_rx={mic_chunks_rx} mic_late_60ms={mic_late_60ms} mic_gap_samples={mic_gap_samples} mic_queue_depth={mic_queue_depth} mic_dropped={mic_dropped} rtp_rx={rtp_rx} rtp_tx={rtp_tx} audio_plc_frames={audio_plc_frames} audio_fec_frames={audio_fec_frames} jitter_target_ms={jitter_target_ms} jitter_dropped_late={jitter_dropped_late} jitter_reordered={jitter_reordered}"
                        );
                        let client_part = client_metrics.format_detail();
                        if !client_part.is_empty() {
                            detail.push(' ');
                            detail.push_str(&client_part);
                        }
                        service.trace.note(call_id, "audio_stats", &detail);
                    }
                }
            }
        });
        Ok(())
    }

    pub fn send_audio(&self, call_id: u32, bytes: &[u8]) -> Result<(), CallServiceError> {
        self.store.find(call_id).filter(|call| call.status == "answered").ok_or(CallServiceError::Business("chua_nghe_may"))?;
        let media=self.media.as_ref().ok_or(CallServiceError::Business("media_transport_chua_san_sang"))?;
        media.send_audio(call_id, bytes).map_err(|_| CallServiceError::BadGateway("media_send_failed"))?;
        Ok(())
    }
    pub fn subscribe_audio(&self,token:&str)->Option<tokio::sync::broadcast::Receiver<Vec<u8>>>{self.media.as_ref()?.subscribe_audio(token)}
    pub fn send_pcm(&self, id: u32, pcm: &[u8]) -> Result<usize, super::media::MediaError> {
        self.send_pcm_from(id, pcm, None, false)
            .map_err(|_| super::media::MediaError::Control)
    }
    pub fn send_pcm_from(
        &self,
        id: u32,
        pcm: &[u8],
        client_id: Option<&str>,
        takeover: bool,
    ) -> Result<usize, SendPcmError> {
        let media = self.media.as_ref().ok_or(SendPcmError::NoMedia)?;
        let active = self.media_sessions.lock().unwrap().contains_key(&id) || media.snapshot(id).is_some();
        if !active {
            return Err(SendPcmError::NoMedia);
        }
        let owner = client_id.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("");
        let switched = {
            let mut owners = self.mic_owner.lock().unwrap();
            let now = Instant::now();
            let switched = match owners.get(&id) {
                Some((cur, last_at))
                    if cur != owner && now.saturating_duration_since(*last_at) < MIC_OWNER_LEASE =>
                {
                    if !takeover {
                        return Err(SendPcmError::MicInUse);
                    }
                    true
                }
                Some((cur, _)) => cur != owner,
                None => false,
            };
            owners.insert(id, (owner.to_owned(), now));
            switched
        };
        let mut rems = self.pcm_rem.lock().unwrap();
        if switched {
            rems.remove(&id);
        }
        let mut buf = rems.remove(&id).unwrap_or_default();
        buf.extend_from_slice(pcm);
        let frames = buf.len() / 640;
        let full = frames * 640;
        if full > 0 {
            for piece in buf[..full].chunks(64000) {
                media.send_pcm(id, piece).map_err(|_| SendPcmError::NoMedia)?;
            }
        }
        let rem = buf.split_off(full);
        if !rem.is_empty() && (self.media_sessions.lock().unwrap().contains_key(&id) || media.snapshot(id).is_some()) {
            rems.insert(id, rem);
        }
        Ok(frames)
    }
    /// Khung JPEG từ webcam trình duyệt; NoSource ⇒ chưa có cuộc gọi hoặc cuộc gọi không dùng camera trình duyệt (409).
    pub fn video_in(&self,id:u32,jpeg:&[u8])->Result<(),super::browser_cam::FeedError> {
        let media=self.media.as_ref().ok_or(super::browser_cam::FeedError::NoSource)?;
        let active=self.media_sessions.lock().unwrap().contains_key(&id)||media.snapshot(id).is_some();
        if !active {return Err(super::browser_cam::FeedError::NoSource);}
        media.video_in(id,jpeg)
    }
    pub fn video_snapshot(&self,requested:Option<u32>)->Option<Option<Vec<u8>>>{
        let id=self.active_call(requested)?.call_id.parse().unwrap();
        let jpeg=self.media.as_ref().and_then(|media|media.video_snapshot(id)).flatten();
        self.active_call(Some(id))?;
        Some(jpeg)
    }
    pub fn subscribe_video(&self,token:&str)->Option<super::media::VideoViewer>{self.media.as_ref()?.subscribe_video(token)}
    pub fn subscribe_video_for_call(&self,requested:Option<u32>)->Result<super::media::VideoViewer,VideoViewError> {
        let call=self.active_call(requested).ok_or(VideoViewError::NoLiveCall)?;
        let id:u32=call.call_id.parse().map_err(|_|VideoViewError::NoLiveCall)?;
        let media=self.media.as_ref().ok_or(VideoViewError::NoVideo)?;
        let token=media.snapshot(id).and_then(|state|state.video_token).ok_or(VideoViewError::NoVideo)?;
        media.subscribe_video(&token).ok_or(VideoViewError::TooManyViewers)
    }
    pub fn subscribe_video_raw(&self, token: &str) -> Option<super::media::RawVideoViewer> {
        self.media.as_ref()?.subscribe_video_raw(token)
    }
    pub fn subscribe_video_raw_for_call(&self, requested: Option<u32>) -> Result<super::media::RawVideoViewer, VideoViewError> {
        let call = self.active_call(requested).ok_or(VideoViewError::NoLiveCall)?;
        let id: u32 = call.call_id.parse().map_err(|_| VideoViewError::NoLiveCall)?;
        let media = self.media.as_ref().ok_or(VideoViewError::NoVideo)?;
        let token = media.snapshot(id).and_then(|state| state.video_token).ok_or(VideoViewError::NoVideo)?;
        media.subscribe_video_raw(&token).ok_or(VideoViewError::TooManyViewers)
    }
    pub fn self_video_snapshot(&self, requested: Option<u32>) -> Option<Option<Vec<u8>>> {
        let id: u32 = self.active_call(requested)?.call_id.parse().ok()?;
        let jpeg = self.media.as_ref().and_then(|media| media.self_video_snapshot(id)).flatten();
        self.active_call(Some(id))?;
        Some(jpeg)
    }
    pub fn subscribe_self_video_for_call(&self, requested: Option<u32>) -> Result<super::media::VideoViewer, VideoViewError> {
        let call = self.active_call(requested).ok_or(VideoViewError::NoLiveCall)?;
        let id: u32 = call.call_id.parse().map_err(|_| VideoViewError::NoLiveCall)?;
        let media = self.media.as_ref().ok_or(VideoViewError::NoVideo)?;
        media.subscribe_self_video(id).ok_or(VideoViewError::NoVideo)
    }
    fn build_relay_diag(&self, call_id: u32, relay: &RelayInfo, role: CallRole, start_error: Option<&str>) -> Value {
        let raw = self.media.as_ref().and_then(|m| {
            m.diagnostics(call_id).or_else(|| m.snapshot(call_id).map(|s| s.counters))
        });
        let num = |k: &str| raw.as_ref().and_then(|v| v[k].as_u64()).unwrap_or(0);
        let opt_str = |k: &str| raw.as_ref().and_then(|v| v[k].as_str()).filter(|s| !s.is_empty()).map(str::to_owned);
        let families: Vec<String> = raw.as_ref()
            .and_then(|v| v["relay_addr_family"].as_array())
            .filter(|arr| !arr.is_empty())
            .map(|arr| arr.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_else(|| {
                let mut fams = Vec::new();
                if let Some(addr) = super::wire::address(&relay.rtp_address) {
                    fams.push(if addr.is_ipv4() { "v4".into() } else { "v6".into() });
                }
                for ep in &relay.backup_relays {
                    if let Some(addr) = super::wire::address(&ep.rtp_address) {
                        fams.push(if addr.is_ipv4() { "v4".into() } else { "v6".into() });
                    }
                }
                fams
            });
        let mut diag = json!({
            "role": role_str(role),
            "probe_tx": num("probe_tx"),
            "setup_init_tx": num("setup_init_tx"),
            "send_errors": num("send_errors"),
            "last_send_error": opt_str("last_send_error"),
            "type02_rx": num("type02_rx"),
            "unknown_rx": num("unknown_rx"),
            "recv_errors": num("recv_errors"),
            "last_recv_error": opt_str("last_recv_error"),
            "rx_total": num("rx_total"),
            "relay_addr_family": families,
            "local_bind": opt_str("local_bind"),
            "bind_error": opt_str("bind_error"),
        });
        if let Some(relays) = raw.as_ref().and_then(|v| v["relays"].as_array()).filter(|a| !a.is_empty()) {
            diag["relays"] = Value::Array(relays.clone());
        }
        if let Some(err) = start_error.filter(|s| !s.is_empty()) {
            diag["start_error"] = json!(err);
        }
        diag["hint"] = json!(classify_relay_diag(&diag));
        diag
    }
}

pub(crate) fn classify_relay_diag(counters: &Value) -> &'static str {
    if counters["bind_error"].as_str().is_some_and(|s| !s.is_empty()) {
        return "không mở được cổng UDP";
    }
    let probe_tx = counters["probe_tx"].as_u64().unwrap_or(0);
    let send_errors = counters["send_errors"].as_u64().unwrap_or(0);
    let type02_rx = counters["type02_rx"].as_u64().unwrap_or(0);
    let unknown_rx = counters["unknown_rx"].as_u64().unwrap_or(0);
    let recv_errors = counters["recv_errors"].as_u64().unwrap_or(0);
    if send_errors > 0 && probe_tx == 0 {
        return "không gửi được gói UDP ra relay (lỗi mạng/quyền/IPv6)";
    }
    if type02_rx > 0 {
        return "lỗi logic chọn relay";
    }
    if unknown_rx > 0 || recv_errors > 0 {
        return "nhận gói lạ hoặc lỗi đọc từ relay (không phải type-02)";
    }
    "đường UDP ra relay không thông (NAT/tường lửa/IPv6)"
}

fn format_relay_timeout_note(
    timeout_ms: u128,
    role: CallRole,
    relay: &RelayInfo,
    fallback: bool,
    start_error: Option<&str>,
    diag: &Value,
) -> String {
    let mut parts = Vec::new();
    if fallback { parts.push("fallback=true".to_owned()); }
    parts.push(format!("timeout_ms={timeout_ms}"));
    parts.push(format!("role={}", role_str(role)));
    parts.push(format!("rtp={}", trace::safe_relay_addr(&relay.rtp_address)));
    if let Some(err) = start_error.filter(|s| !s.is_empty()) {
        parts.push(format!("start_error={}", trace::safe_reason(err)));
    }
    parts.push(format!("probe_tx={}", diag["probe_tx"].as_u64().unwrap_or(0)));
    parts.push(format!("send_errors={}", diag["send_errors"].as_u64().unwrap_or(0)));
    parts.push(format!("type02_rx={}", diag["type02_rx"].as_u64().unwrap_or(0)));
    parts.push(format!("unknown_rx={}", diag["unknown_rx"].as_u64().unwrap_or(0)));
    parts.push(format!("recv_errors={}", diag["recv_errors"].as_u64().unwrap_or(0)));
    parts.push(format!("rx_total={}", diag["rx_total"].as_u64().unwrap_or(0)));
    let fam = diag["relay_addr_family"].as_array()
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(","))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "-".into());
    parts.push(format!("relay_addr_family={fam}"));
    parts.push(format!("local_bind={}", diag["local_bind"].as_str().unwrap_or("-")));
    if let Some(e) = diag["bind_error"].as_str().filter(|s| !s.is_empty()) {
        parts.push(format!("bind_error={}", e.replace(' ', "_")));
    }
    if let Some(e) = diag["last_send_error"].as_str().filter(|s| !s.is_empty()) {
        parts.push(format!("last_send_error={}", e.replace(' ', "_")));
    }
    if let Some(e) = diag["last_recv_error"].as_str().filter(|s| !s.is_empty()) {
        parts.push(format!("last_recv_error={}", e.replace(' ', "_")));
    }
    parts.push(format!("hint={}", diag["hint"].as_str().unwrap_or("")));
    parts.join(" ")
}

fn role_str(role: CallRole) -> &'static str {
    match role {
        CallRole::Caller => "caller",
        CallRole::Callee => "callee",
    }
}

/// Ép nguồn khóa SRTP theo `ZALO_PC_INCOMING_SRTP` (P0-4): offer `srtpMode=0` thì chặn mọi
/// ép khóa từ session (worker và answer cùng 0); chỉ "off" vẫn được phép vì nó chỉ xóa khóa.
fn forced_srtp_key(force: &str, offer_srtp_off: bool, offer_session: &str, alloc_session: &str) -> Option<Option<Vec<u8>>> {
    if offer_srtp_off && force != "off" { return None; }
    match force {
        "off" => Some(None),
        "event" => Some(super::relay::key_from_session(offer_session)),
        "alloc" => Some(super::relay::key_from_session(alloc_session)),
        _ => None,
    }
}

/// Ép nguồn khóa SRTP theo `ZALO_PC_INCOMING_SRTP` chỉ cho đường PC;
/// đường ĐT bỏ qua biến ép PC để 407, 402/3 và worker ĐT dùng chung một quyết định.
fn incoming_forced_srtp_key(
    is_mobile: bool,
    force: &str,
    offer_srtp_off: bool,
    offer_session: &str,
    alloc_session: &str,
) -> Option<Option<Vec<u8>>> {
    if is_mobile {
        return None;
    }
    forced_srtp_key(force, offer_srtp_off, offer_session, alloc_session)
}

fn apply_incoming_srtp_decision(
    relay: &mut RelayInfo,
    raw: &Value,
    is_mobile: bool,
    force: &str,
    offer_session: &str,
    alloc_session: &str,
) -> (Option<i64>, String, Option<Option<Vec<u8>>>) {
    let raw_ls = super::relay::layers(raw);
    let (ev_srtp_mode, ev_srtp_mode_src) = if is_mobile {
        super::relay::mobile_srtp_mode_with_source(raw)
    } else {
        (super::relay::srtp_mode(&raw_ls), super::relay::srtp_mode_source(raw))
    };
    let forced_key = incoming_forced_srtp_key(
        is_mobile,
        force,
        ev_srtp_mode == Some(0),
        offer_session,
        alloc_session,
    );
    if let Some(key) = &forced_key {
        relay.srtp_key = key.clone();
        relay.srtp_key_candidates.clear();
    }
    relay.srtp_auto_plain = !super::relay::has_srtp_mode(&raw_ls) && relay.srtp_key.is_some();
    relay.is_mobile = is_mobile;
    relay.srtp_fallback_plain = is_mobile && relay.srtp_key.is_some();
    (ev_srtp_mode, ev_srtp_mode_src, forced_key)
}

fn mobile_incoming_srtp_mode(raw: &Value, force: &str) -> i64 {
    let mut preview = super::relay::incoming_mobile(raw, &RelayInfo::default());
    let _ = apply_incoming_srtp_decision(&mut preview, raw, true, force, "", "");
    i64::from(preview.srtp_key.is_some())
}

fn safe_act(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(32)
        .collect();
    if clean.is_empty() { "unknown".into() } else { clean }
}

fn zalo_error_code(error: &chat::Error) -> Option<i64> {
    match error {
        chat::Error::Crypto(crate::zalo::crypto::Error::Inner(code) | crate::zalo::crypto::Error::Outer(code)) => *code,
        _ => None,
    }
}

fn chat_error_detail(error: &chat::Error) -> String {
    let reason = trace::safe_reason(public_error(error));
    match error {
        chat::Error::Status(status) => format!("http_status={status} reason={reason}"),
        _ => match zalo_error_code(error) {
            Some(code) => format!("code={code} reason={reason}"),
            None => format!("reason={reason}"),
        },
    }
}

fn env_seconds(key:&str,default:f64,max:f64)->Duration {
    Duration::from_secs_f64(std::env::var(key).ok().and_then(|v|v.parse::<f64>().ok()).filter(|n|n.is_finite()).unwrap_or(default).clamp(0.0,max))
}

fn logend_status(entry:&super::CallEntry)->Option<u16> {
    if entry.call_type=="group"||entry.detail.starts_with("superseded")||entry.detail=="busy_rejected"{return None;}
    if entry.answered_at.is_some(){return Some(50);}
    if entry.direction=="in" {return None;}
    Some(if entry.detail.starts_with("peer_declined"){160}else{103})
}

#[derive(Debug)]
pub enum CallServiceError { Bad(&'static str), Unsupported(&'static str), Business(&'static str), Conflict(&'static str), BadGateway(&'static str), BadGatewayDiag(&'static str, Value), Upstream(chat::Error) }

impl CallServiceError {
    pub fn error(&self) -> &str { match self { Self::Bad(code)|Self::Unsupported(code)|Self::Business(code)|Self::Conflict(code)|Self::BadGateway(code)|Self::BadGatewayDiag(code, _)=>code,Self::Upstream(error)=>public_error(error) } }
    pub fn diag(&self) -> Option<&Value> { match self { Self::BadGatewayDiag(_, diag) => Some(diag), _ => None } }
}

fn public_error(error: &chat::Error) -> &'static str {
    match error {
        chat::Error::LoggedOut => "chua_dang_nhap",
        chat::Error::Http(crate::zalo::http::Error::BlockedUrl) => "url_zalo_bi_chan",
        chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(-101))) | chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101))) => "zalo_answer_-101",
        _ => "loi_tin_hieu_zalo",
    }
}

fn classify_error(error:&chat::Error)->&'static str {
    match error {
        chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101))|crate::zalo::crypto::Error::Outer(Some(-101)))=>"already_answered",
        chat::Error::Crypto(crate::zalo::crypto::Error::Inner(_)|crate::zalo::crypto::Error::Outer(_))=>"server_rejected",
        chat::Error::Http(crate::zalo::http::Error::Timeout)=>"timeout",
        chat::Error::Http(crate::zalo::http::Error::Network)=>"network",_=>"unknown",
    }
}

fn describe_shape(value: &Value) -> String {
    match value {
        Value::Object(object) => format!("object({})", object.keys().cloned().collect::<Vec<_>>().join(",")),
        Value::Array(array) => format!("array({})", array.len()), Value::String(text) => format!("string({})", text.len()),
        Value::Null => "null".into(), Value::Bool(_) => "bool".into(), Value::Number(_) => "number".into(),
    }
}

fn as_object(value: &Value) -> Option<Value> {
    if value.is_object() { return Some(value.clone()); }
    value.as_str().and_then(|raw| serde_json::from_str::<Value>(raw).ok()).filter(Value::is_object)
}

fn value_text(value: &Value) -> Option<String> {
    match value { Value::String(text) => Some(text.clone()), Value::Number(number) => Some(number.to_string()), _ => None }
}

struct CallSignal {
    action: String,
    call_id: Option<u32>,
    timestamp: Option<f64>,
}

impl CallSignal {
    fn from_layers(content: &Value, layers: &[Value]) -> Self {
        Self {
            action: field(layers, &["act", "type"])
                .or_else(|| content.get("act").cloned())
                .and_then(|act| value_text(&act))
                .unwrap_or_default(),
            call_id: field(layers, &["callId", "call_id", "id"]).and_then(call_id),
            timestamp: field(layers, &["ts"]).as_ref().and_then(signal_timestamp),
        }
    }
}

fn voip_controls(batch: &Value) -> impl Iterator<Item = &Value> {
    batch["controls"].as_array().into_iter().flatten()
        .filter(|control| control["content"]["act_type"] == "voip")
}

fn signal_timestamp(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.parse().ok())
}

fn signal_timestamp_seconds(timestamp: Option<f64>) -> Option<f64> {
    timestamp
        .map(|ts| if ts > 1e11 { ts / 1000.0 } else { ts })
        .filter(|ts| ts.is_finite() && *ts > 1e9)
}

fn field(layers: &[Value], keys: &[&str]) -> Option<Value> {
    layers.iter().flat_map(|layer| keys.iter().filter_map(|key| layer.get(*key))).find(|value| !value.is_null() && value.as_str() != Some("")).cloned()
}

fn call_id(value: Value) -> Option<u32> {
    value.as_u64().or_else(||value.as_str()?.trim().parse::<u64>().ok()).filter(|id| (1..=u32::MAX as u64).contains(id)).map(|id|id as u32)
}

fn event_call_type(layers: &[Value]) -> i64 {
    for layer in layers {
        if let Some(extend) = layer.get("extendData").and_then(|v| v.as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).or_else(||Some(v.clone()))) {
            if let Some(kind) = extend.get("callType").and_then(|v|v.as_i64().or_else(||v.as_str()?.parse::<i64>().ok())) { return kind; }
        }
        if let Some(kind) = layer.get("callType").and_then(|v|v.as_i64().or_else(||v.as_str()?.parse::<i64>().ok())) { return kind; }
    }
    0
}

fn event_codec(layers: &[Value]) -> Option<String> {
    let mut found: Option<&Value> = None;
    for layer in layers {
        if let Some(value) = layer.get("codec") {
            if found.is_none() {
                found = Some(value);
            }
            match value {
                Value::String(text) if !text.trim().is_empty() => return Some(text.clone()),
                Value::Array(items) if !items.is_empty() => return Some(value.to_string()),
                _ => {}
            }
        }
    }
    found.map(|value| match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    })
}

fn event_address(layers: &[Value], rtp: bool) -> String {
    let names = if rtp { ["rtpAddress", "rtpIP", "rtpServer"] } else { ["rtcpAddress", "rtcpIP", "rtcpServer"] };
    if let Some(value) = field(layers, &names).and_then(|value|value_text(&value)).filter(|value|!value.is_empty()) { return value; }
    for layer in layers {
        for key in ["servers", "serverAddr", "server", "rtp"] {
            if let Some(items) = layer.get(key).and_then(Value::as_array) {
                for item in items {
                    if item.is_object() {
                        let value = if rtp { item.get("rtpaddr").or_else(||item.get("rtp")).or_else(||item.get("ip")).or_else(||item.get("addr")) }
                            else { item.get("rtcpaddr").or_else(||item.get("rtcp")).or_else(||item.get("ip")).or_else(||item.get("addr")) };
                        if let Some(value) = value.and_then(value_text).filter(|value|!value.is_empty()) { return value; }
                    } else if let Some(value) = value_text(item).filter(|value|!value.is_empty()) { return value; }
                }
            }
        }
    }
    String::new()
}

fn safe_key_list(v: &Value) -> String {
    let Some(obj) = v.as_object() else { return "-".into(); };
    let mut keys: Vec<String> = obj
        .keys()
        .map(|k| {
            if k.len() <= 96
                && k.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'[' | b']')
                })
            {
                trace::safe_offer_path(k)
            } else {
                "_".into()
            }
        })
        .filter(|k| !k.is_empty())
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let mut joined = String::new();
    for k in keys.into_iter().take(10) {
        let extra = if joined.is_empty() { k.len() } else { 1 + k.len() };
        if joined.len() + extra > 80 {
            break;
        }
        if !joined.is_empty() {
            joined.push(',');
        }
        joined.push_str(&k);
    }
    if joined.is_empty() { "-".into() } else { joined }
}

fn incoming_shape_detail(raw: &Value, ws_cmd: Option<u64>) -> String {
    let ls = super::relay::layers(raw);
    let has_uid_to = field(&ls, &["uidTo"]).and_then(|v| super::relay::u32_id(&v)).is_some();
    let has_uid_from = field(&ls, &["uidFrom"]).and_then(|v| super::relay::u32_id(&v)).is_some();
    let srtp_mode = super::relay::srtp_mode(&ls).map_or_else(|| "-".into(), |m| m.to_string());
    let has_explicit_key = super::relay::has_explicit_key(&ls);
    let server_result_cnt = ls
        .iter()
        .filter_map(|l| l.get("serverResult").and_then(Value::as_array))
        .map(|a| a.iter().filter(|r| r["rtt"].is_number()).count())
        .sum::<usize>();
    let has_p2p = ls
        .iter()
        .any(|l| l.get("sP2P") == Some(&json!(1)) || l.get("p2p").and_then(Value::as_array).is_some_and(|a| !a.is_empty()));
    let ext_obj = ls
        .iter()
        .find_map(|l| l.get("extendData").and_then(as_object))
        .unwrap_or(Value::Null);
    let mut parts = Vec::new();
    if let Some(cmd) = ws_cmd {
        parts.push(format!("ws_cmd={cmd}"));
    }
    parts.push(format!("has_uid_to={has_uid_to}"));
    parts.push(format!("has_uid_from={has_uid_from}"));
    parts.push(format!("srtp_mode={srtp_mode}"));
    parts.push(format!("has_explicit_key={has_explicit_key}"));
    parts.push(format!("server_result_cnt={server_result_cnt}"));
    parts.push(format!("has_p2p={has_p2p}"));
    parts.push(format!("raw_keys={}", safe_key_list(raw)));
    parts.push(format!("ext_keys={}", safe_key_list(&ext_obj)));
    parts.join(" ")
}

/// Mỗi relay một mục NGẮN «rN=<họ 4|6><j|-><init>/<type02>/<nhận>» — chuỗi gộp dài bị sanitize_bare_value che thành <an> (đo 30/11 cuộc 724406693).
fn relay_detail(counters: &Value) -> String {
    counters["relays"].as_array().map(|rs| rs.iter().map(|r| format!(
        "r{}={}{}{}/{}/{}",
        r["index"].as_u64().unwrap_or(0),
        if r["family"].as_str().unwrap_or("").contains('6') {"6"} else {"4"},
        if r["joined"].as_bool().unwrap_or(false) {"j"} else {"-"},
        r["probe_tx"].as_u64().unwrap_or(0), r["type02_rx"].as_u64().unwrap_or(0), r["rx_total"].as_u64().unwrap_or(0),
    )).collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

fn media_summary_detail(duration: u64, counters: &Value, srtp_key_probe: Option<&str>) -> String {
    let cnt = |key: &str| counters[key].as_u64().unwrap_or(0);
    let relay_count = counters["relays"].as_array().map_or(0, Vec::len);
    let safe_token = |key: &str| {
        counters[key]
            .as_str()
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 32
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
            .unwrap_or("-")
    };
    let probe_ok = counters["srtp_key_probe_ok"]
        .as_bool()
        .map_or_else(|| "-".to_owned(), |value| value.to_string());
    let probe_packets = counters["srtp_key_probe_packets"]
        .as_u64()
        .map_or_else(|| "-".to_owned(), |value| value.to_string());
    let probe_result = match safe_token("srtp_key_probe_result") {
        "-" => srtp_key_probe.unwrap_or("-"),
        value => value,
    };
    let mut detail = format!(
        "duration_s={duration} rtp_rx={} rtp_tx={} video_rx={} relay_selected={} relay_switched={} relay_count={relay_count} {} srtp_key_src={} srtp_key_probe={probe_result} srtp_key_probe_ok={probe_ok} srtp_key_probe_packets={probe_packets}",
        cnt("rtp_rx"),
        cnt("rtp_tx"),
        cnt("video_rx"),
        cnt("relay_selected"),
        cnt("relay_switched"),
        relay_detail(counters),
        safe_token("srtp_key_src"),
    );
    for key in [
        "video_nack_tx",
        "video_nack_rx",
        "video_rtx_hit",
        "audio_plc_frames",
        "audio_fec_frames",
        "jitter_target_ms",
        "jitter_dropped_late",
        "jitter_reordered",
        "mic_chunks_rx",
        "mic_late_60ms",
        "mic_gap_samples",
        "mic_queue_depth",
        "mic_dropped",
        "spk_buf_ms",
        "spk_target_ms",
        "spk_underruns",
        "spk_silence_ms",
        "spk_plc_ms",
        "spk_dropped_late",
        "spk_rate_milli",
        "mic_recoveries",
        "mic_chunk_ms",
        "mic_chunks_sent",
        "mic_dropped_local",
        "mic_rtt_ms",
        "video_encoder_restarts",
        "pli_to_idr_ms",
        "bwe_kbps",
        "twcc_rx_fb",
        "rtt_ms",
    ] {
        if let Some(val) = counters[key].as_u64() {
            detail.push(' ');
            detail.push_str(key);
            detail.push('=');
            detail.push_str(&val.to_string());
        }
    }
    for key in ["fwd", "unk"] {
        if let Some(value) = counters[key]
            .as_str()
            .filter(|v| !v.is_empty() && *v != "-" && !v.bytes().any(|b| b.is_ascii_whitespace()))
        {
            detail.push(' ');
            detail.push_str(key);
            detail.push('=');
            detail.push_str(value);
        }
    }
    detail
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::{State,Request},response::IntoResponse,routing::get,Json,Router};
    use crate::{test_support::{FakeZalo,Fixture},zalo::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session}};

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    #[test]
    fn media_summary_includes_compact_relay_counts() {
        let detail = media_summary_detail(
            6,
            &json!({
                "rtp_rx": 10,
                "rtp_tx": 8,
                "video_rx": 2,
                "relay_selected": 1,
                "relay_switched": 1,
                "relays": [{"index": 2, "family": "IPv6", "joined": true, "probe_tx": 4, "type02_rx": 3, "rx_total": 10}],
                "srtp_key_src": "probe",
                "srtp_key_probe_ok": true,
                "srtp_key_probe_packets": 5
            }),
            Some("ok=true packets=5"),
        );
        assert!(detail.contains("duration_s=6"));
        assert!(detail.contains("rtp_rx=10 rtp_tx=8 video_rx=2"));
        assert!(detail.contains("relay_selected=1 relay_switched=1 relay_count=1"));
        assert!(detail.split_whitespace().any(|field| field == "r2=6j4/3/10"));
        assert!(detail.contains("srtp_key_src=probe srtp_key_probe=ok=true packets=5 srtp_key_probe_ok=true srtp_key_probe_packets=5"));
    }

    #[test]
    fn media_summary_includes_fwd_and_unk_and_survives_sanitize() {
        let base = json!({
            "rtp_rx": 10,
            "rtp_tx": 8,
            "video_rx": 2,
            "relay_selected": 1,
            "relay_switched": 1,
            "relays": [{"index": 0, "family": "IPv4", "joined": true, "probe_tx": 3, "type02_rx": 2, "rx_total": 4}],
            "srtp_key_src": "probe",
            "srtp_key_probe_ok": true,
            "srtp_key_probe_packets": 5
        });
        let without = media_summary_detail(6, &base, Some("ok=true packets=5"));
        assert!(!without.contains("fwd="), "{without}");
        assert!(!without.contains("unk="), "{without}");

        let fwd = "k1:n20:b0a0b0c0d:c3:t1,k102:n48:b-:c1:t3";
        let unk = "9:4,15:1;t9:n24:baabbccdd";
        let mut with_counters = base;
        with_counters["fwd"] = json!(fwd);
        with_counters["unk"] = json!(unk);
        let with_detail = media_summary_detail(6, &with_counters, Some("ok=true packets=5"));
        assert!(with_detail.contains(&format!(" fwd={fwd}")), "{with_detail}");
        assert!(with_detail.contains(&format!(" unk={unk}")), "{with_detail}");

        let sanitized = trace::sanitize_detail(&with_detail);
        assert!(sanitized.contains(&format!("fwd={fwd}")), "{sanitized}");
        assert!(sanitized.contains(&format!("unk={unk}")), "{sanitized}");
        assert!(!sanitized.contains("<an>"), "{sanitized}");
    }

    #[test]
    fn media_summary_full_cap_fwd_and_unk_survive_sanitize() {
        let fwd = (0u16..16)
            .map(|i| {
                let hex28 = format!("{i:02x}").repeat(28);
                format!(
                    "k{}:n48:b{hex28}:c{}:t{}",
                    100u16 + i,
                    u32::from(i) + 1,
                    u64::from(i) * 2
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let unk_hist = (0u8..8)
            .map(|i| format!("{}:{}", 200u8 + i, u32::from(i) + 1))
            .collect::<Vec<_>>()
            .join(",");
        let unk_sigs = (0u8..8)
            .map(|i| {
                let hex16 = format!("{:02x}", 0x10u8 + i).repeat(16);
                format!("t{}:n64:b{hex16}", 200u8 + i)
            })
            .collect::<Vec<_>>()
            .join(",");
        let unk = format!("{unk_hist};{unk_sigs}");
        let counters = json!({
            "rtp_rx": 100,
            "rtp_tx": 90,
            "video_rx": 20,
            "relay_selected": 1,
            "relay_switched": 1,
            "relays": [
                {"index": 0, "family": "IPv4", "joined": true, "probe_tx": 10, "type02_rx": 5, "rx_total": 20},
                {"index": 1, "family": "IPv6", "joined": false, "probe_tx": 4, "type02_rx": 2, "rx_total": 6}
            ],
            "srtp_key_src": "probe",
            "srtp_key_probe_ok": true,
            "srtp_key_probe_packets": 5,
            "fwd": fwd,
            "unk": unk
        });
        let detail = media_summary_detail(120, &counters, Some("ok=true packets=5"));
        assert!(detail.len() > 1536, "expected full-cap summary > 1536 chars, got {}", detail.len());

        let sanitized = trace::sanitize_detail(&detail);
        assert!(!sanitized.contains("<an>"), "{sanitized}");
        assert!(sanitized.contains(&format!("fwd={fwd}")), "{sanitized}");
        assert!(sanitized.contains(&format!("unk={unk}")), "{sanitized}");
        assert!(sanitized.ends_with(&format!("unk={unk}")), "{sanitized}");
    }

    #[test]
    fn media_summary_includes_p0_nack_fec_plc_and_jitter_counters() {
        let counters = json!({
            "rtp_rx": 100,
            "rtp_tx": 90,
            "video_rx": 20,
            "relay_selected": 1,
            "relay_switched": 0,
            "relays": [{"index": 0, "family": "IPv4", "joined": true, "probe_tx": 3, "type02_rx": 2, "rx_total": 4}],
            "srtp_key_src": "probe",
            "srtp_key_probe_ok": true,
            "srtp_key_probe_packets": 5,
            "video_nack_tx": 11,
            "video_nack_rx": 3,
            "video_rtx_hit": 7,
            "audio_plc_frames": 13,
            "audio_fec_frames": 17,
            "jitter_target_ms": 60,
            "jitter_dropped_late": 2
        });
        let detail = media_summary_detail(15, &counters, Some("ok=true packets=5"));
        let sanitized = trace::sanitize_detail(&detail);
        assert!(!sanitized.contains("<an>"), "{sanitized}");
        for expected in [
            "video_nack_tx=11",
            "video_nack_rx=3",
            "video_rtx_hit=7",
            "audio_plc_frames=13",
            "audio_fec_frames=17",
            "jitter_target_ms=60",
            "jitter_dropped_late=2",
        ] {
            assert!(detail.contains(expected), "missing {expected} in:\n{detail}");
            assert!(sanitized.contains(expected), "missing {expected} in:\n{sanitized}");
        }
    }

    struct StubMedia {
        diagnostics: Value,
    }

    impl MediaTransport for StubMedia {
        fn start(
            &self,
            _call_id: u32,
            _relay: &RelayInfo,
            _role: CallRole,
            _options: MediaOptions,
            _events: tokio::sync::mpsc::UnboundedSender<MediaEvent>,
        ) -> Result<(), crate::calls::MediaError> {
            Ok(())
        }
        fn send_init(&self, _: u32) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn diagnostics(&self, _call_id: u32) -> Option<Value> {
            Some(self.diagnostics.clone())
        }
    }

    #[derive(Clone,Default)]
    struct Wire { requests: Arc<Mutex<Vec<(String,Value,String,String)>>> }

    async fn fake_signal(State(wire):State<Wire>, request:Request)->axum::response::Response {
        let uri=request.uri().clone();
        let cookie=request.headers().get(axum::http::header::COOKIE).unwrap().to_str().unwrap().to_owned();
        let parsed=reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
        let query:HashMap<_,_>=parsed.query_pairs().into_owned().collect();
        let params=query["params"].clone();
        let body=crypto::postlogin(&json!({"data":params}),KEY).unwrap();
        let path=uri.path().to_owned();
        wire.requests.lock().unwrap().push((path.clone(),body,query.get("zpw_type").cloned().unwrap_or_default(),cookie));
        let response=if path.ends_with("requestcall") { json!({"sessId":"synthetic-relay-session","fromId":21,"toId":22,"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"}]}) } else { json!({"ok":true}) };
        Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":response})).unwrap()})).into_response()
    }

    async fn service_with_media(media: Option<Arc<dyn MediaTransport>>) -> (Arc<CallService>, Wire, Fixture, FakeZalo) {
        let root=Fixture::new();
        let wire=Wire::default();
        let server=FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}",get(fake_signal)).with_state(wire.clone())).await;
        let endpoints=ZaloEndpoints::loopback(server.addr);
        let mut http=ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap();http.session_cookie("zpw_sek","fake-cookie").unwrap();
        let session:Session=serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":KEY,"device_id":"synthetic-device","uid":"fake-own","client":"pc"})).unwrap();
        let chat=Arc::new(Chat::new(Arc::new(http),endpoints,session,(24,697),Arc::new(std::sync::atomic::AtomicBool::new(true)),Arc::new(crate::zalo::file_async::FileAsync::default())));
        let hooks=Webhooks::open(&root.0,&json!({}));
        let service=CallService::new(chat,hooks,Arc::new(EventHub::default()),media,&root.0);
        (service,wire,root,server)
    }

    async fn service()->(Arc<CallService>,Wire,Fixture,FakeZalo) {
        service_with_media(None).await
    }

    #[tokio::test]
    async fn ws_cancel_before_poll_request_and_duplicate_cancel_never_rings() {
        let (service, _wire, root, _server) = service().await;
        let control = |act: &str, id: u32| json!({"content": {"act_type": "voip", "data": {
            "act": act, "callId": id, "callerId": "fake-peer", "ts": crate::auth::now() * 1000.0
        }}});
        let cancel = control("cancel", 92);
        service.handle_batch_from(&json!({"controls": [cancel.clone()]}), "ws");
        assert!(service.store.find(92).is_none());

        service.handle_batch_from(
            &json!({"controls": [control("request", 92), cancel, control("request", 93)]}),
            "ctrl_poll",
        );
        assert!(service.store.find(92).is_none());
        assert_eq!(service.store.find(93).unwrap().status, "incoming");
        let log = std::fs::read_to_string(root.0.join("calltrace/92.log")).unwrap();
        assert!(log.contains("ignored=true reason=zalo_cancelled"), "{log}");
    }

    #[tokio::test]
    async fn ws_cancel_before_restart_blocks_poll_request_with_duplicate_cancel() {
        let (service, _wire, root, _server) = service().await;
        let control = |act: &str| json!({"content": {"act_type": "voip", "data": {
            "act": act, "callId": 94, "callerId": "fake-peer", "ts": crate::auth::now() * 1000.0
        }}});
        let cancel = control("cancel");
        service.handle_batch_from(&json!({"controls": [cancel.clone()]}), "ws");
        let (chat, hooks, events) = (service.signaling.pc_chat().unwrap(), service.hooks.clone(), service.events.clone());
        drop(service);

        let restarted = CallService::new(chat, hooks, events, None, &root.0);
        restarted.handle_batch_from(&json!({"controls": [control("request"), cancel]}), "ctrl_poll");
        assert!(restarted.store.find(94).is_none());
        let log = std::fs::read_to_string(root.0.join("calltrace/94.log")).unwrap();
        assert!(log.contains("ignored=true reason=zalo_cancelled"), "{log}");
    }

    #[tokio::test]
    async fn good_call_finish_records_media_summary_with_relays() {
        let media: Arc<dyn MediaTransport> = Arc::new(StubMedia {
            diagnostics: json!({
                "rtp_rx": 10,
                "rtp_tx": 8,
                "video_rx": 2,
                "relay_selected": 1,
                "relay_switched": 1,
                "relays": [
                    {"index": 0, "family": "IPv4", "joined": true, "probe_tx": 3, "type02_rx": 2, "rx_total": 4},
                    {"index": 1, "family": "IPv6", "joined": true, "probe_tx": 4, "type02_rx": 3, "rx_total": 10}
                ],
                "srtp_key_src": "probe",
                "srtp_key_probe_ok": true,
                "srtp_key_probe_packets": 5
            }),
        });
        let (service, _wire, root, _server) = service_with_media(Some(media)).await;
        let service = service.with_min_ring(Duration::ZERO);
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip",
            "data":json!({"act":"request","callId":91,"callerId":"fake-peer",
                "session":"synthetic-session","codec":CODEC,
                "rtpAddress":"127.0.0.1:4300","rtcpAddress":"127.0.0.1:4301"}).to_string()}}]}));
        service.answer(Some(91)).await.unwrap();
        service.trace().note(91, "srtp_key_probe", "ok=true packets=5");
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip",
            "data":"{\"act\":\"end_call\",\"callId\":91}"}}]}));
        assert_eq!(service.store.find(91).unwrap().detail, "peer_ended");
        let log = std::fs::read_to_string(root.0.join("calltrace/91.log")).unwrap();
        let summary = log
            .lines()
            .find(|line| line.contains(" stage=media_summary "))
            .unwrap_or_else(|| panic!("missing media_summary in {log}"));
        assert!(summary.contains("rtp_rx=10 rtp_tx=8 video_rx=2"), "{summary}");
        assert!(summary.contains("relay_selected=1 relay_switched=1 relay_count=2"), "{summary}");
        assert!(summary.contains(" r0=4j3/2/4 r1=6j4/3/10 "), "{summary}");
        assert!(summary.contains(" srtp_key_src=probe srtp_key_probe=ok=true packets=5 "), "{summary}");
        assert!(summary.ends_with(" srtp_key_probe_ok=true srtp_key_probe_packets=5"), "{summary}");
        assert!(
            log.lines().any(|line| line.ends_with(" stage=srtp_key_probe ok=true packets=5")),
            "{log}"
        );
        assert!(log.contains("status=ended event=ended reason=peer_ended"), "{log}");
    }

    #[test]
    fn media_summary_shows_explicit_srtp_key_src_and_masks_long_key_values() {
        let detail = media_summary_detail(
            40,
            &json!({
                "rtp_rx": 100,
                "rtp_tx": 90,
                "video_rx": 0,
                "relay_selected": 0,
                "relay_switched": 0,
                "relays": [{"index": 0, "family": "IPv4", "joined": true, "probe_tx": 1, "type02_rx": 1, "rx_total": 100}],
                "srtp_key_src": "explicit",
                "srtp_key_probe_ok": true,
                "srtp_key_probe_packets": 3
            }),
            Some("ok=true packets=3"),
        );
        let sanitized = trace::sanitize_detail(&detail);
        assert!(
            sanitized.contains("srtp_key_src=explicit srtp_key_probe=ok=true packets=3 srtp_key_probe_ok=true srtp_key_probe_packets=3"),
            "{sanitized}"
        );
        assert!(!sanitized.contains("srtp_key_src=<an>"), "{sanitized}");

        let masked = trace::sanitize_detail(
            "srtp_key_src=MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY= srtp_key_probe=ExplicitMasterKey16Salt14Bytes",
        );
        assert_eq!(masked, "srtp_key_src=<an> srtp_key_probe=<an>");
    }

    #[tokio::test]
    async fn busy_and_requestcall_error_record_media_summary() {
        let media: Arc<dyn MediaTransport> = Arc::new(StubMedia { diagnostics: json!({}) });
        let (service, _wire, root, _server) = service_with_media(Some(media)).await;
        let service = service.with_min_ring(Duration::ZERO);
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip",
            "data":json!({"act":"request","callId":93,"callerId":"fake-peer",
                "session":"synthetic-session","codec":CODEC,
                "rtpAddress":"127.0.0.1:4300","rtcpAddress":"127.0.0.1:4301"}).to_string()}}]}));
        service.answer(Some(93)).await.unwrap();
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip",
            "data":json!({"act":"request","callId":94,"callerId":"fake-peer-2",
                "session":"synthetic-session-2","codec":CODEC}).to_string()}}]}));
        assert_eq!(service.store.find(94).unwrap().detail, "busy_rejected");
        let busy_log = std::fs::read_to_string(root.0.join("calltrace/94.log")).unwrap();
        assert!(busy_log.contains("stage=busy"), "{busy_log}");
        assert!(busy_log.contains("stage=media_summary"), "{busy_log}");
        assert!(busy_log.contains("status=ended event=ended reason=busy_rejected"), "{busy_log}");
        service.shutdown();

        async fn fail_signal() -> axum::response::Response {
            Json(json!({"error_code": -1, "error_message": "boom"})).into_response()
        }
        let err_root = Fixture::new();
        let err_server = FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}", get(fail_signal))).await;
        let endpoints = ZaloEndpoints::loopback(err_server.addr);
        let mut http = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
        http.session_cookie("zpw_sek", "fake-cookie").unwrap();
        let session: Session = serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":KEY,"device_id":"synthetic-device","uid":"fake-own","client":"pc"})).unwrap();
        let chat = Arc::new(Chat::new(Arc::new(http), endpoints, session, (24, 697), Arc::new(std::sync::atomic::AtomicBool::new(true)), Arc::new(crate::zalo::file_async::FileAsync::default())));
        let hooks = Webhooks::open(&err_root.0, &json!({}));
        let err_service = CallService::new(chat, hooks, Arc::new(EventHub::default()), None, &err_root.0);
        let err = err_service.request(&json!({"callee_id": "fake-peer"})).await;
        assert!(err.is_err());
        let calls = err_service.store.snapshot()["calls"].as_array().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["status"], "error");
        let err_id = calls[0]["call_id"].as_str().unwrap();
        let err_log = std::fs::read_to_string(err_root.0.join(format!("calltrace/{err_id}.log"))).unwrap();
        assert!(err_log.contains("stage=media_summary"), "{err_log}");
        assert!(err_log.contains("status=error event=error"), "{err_log}");
    }

    #[tokio::test]
    async fn answer_status_three_is_reject_not_accept() {
        let (service, wire, _root, _server) = service().await;
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip",
            "data":json!({"act":"request","callId":79,"callerId":"fake-peer",
                "session":"synthetic-session","codec":CODEC}).to_string()}}]}));
        service.answer_with(Some(79), &json!({"status":3})).await.unwrap();
        assert_eq!(service.store.find(79).unwrap().detail, "user_rejected");
        let signals = wire.requests.lock().unwrap().clone();
        let answers: Vec<_> = signals.iter().filter(|(p,_,_,_)|p.ends_with("answer")).collect();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].1["status"], 3);
        assert!(!signals.iter().any(|(p,_,_,_)|p.ends_with("requestcall")));
    }

    #[tokio::test]
    async fn standby_then_reject_keeps_ringing_and_sends_only_rejection() {
        let (service, wire, _root, _server) = service().await;
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip",
            "data":json!({"act":"request","callId":78,"callerId":"fake-peer",
                "session":"synthetic-session","codec":CODEC}).to_string()}}]}));
        service.control_media(78, "standby", "both", json!({})).await.unwrap();
        tokio::time::sleep(Duration::from_millis(3100)).await;
        assert_eq!(service.store.find(78).unwrap().status, "incoming");
        assert!(!wire.requests.lock().unwrap().iter().any(|(p,_,_,_)|p.ends_with("answer")));
        service.answer_with(Some(78), &json!({"status":"3"})).await.unwrap();
        let signals = wire.requests.lock().unwrap().clone();
        let answers: Vec<_> = signals.iter().filter(|(p,_,_,_)|p.ends_with("answer")).collect();
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].1["status"], 3);
        assert!(!signals.iter().any(|(p,_,_,_)|p.ends_with("endcall")));
        assert_eq!(service.store.find(78).unwrap().detail, "user_rejected");
    }

    #[tokio::test]
    async fn incoming_trace_masks_dynamic_root_and_extend_data_keys() {
        let (service, _wire, root, _server) = service().await;
        let data = json!({"act":"request","callId":804,"callerId":"fake-peer",
            "session":"synthetic-session","codec":CODEC,"0901234567":"root-secret",
            "extendData":{"0901234567":"nested-secret"}});
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip",
            "data":data.to_string()}}]}));
        let log = std::fs::read_to_string(root.0.join("calltrace/804.log")).unwrap();
        assert!(log.contains("stage=incoming_request"), "{log}");
        assert!(
            log.contains("raw_keys=_,act,callId,callerId,codec,extendData,session"),
            "{log}"
        );
        assert!(log.contains("ext_keys=_"), "{log}");
        for secret in ["0901234567", "root-secret", "nested-secret"] {
            assert!(!log.contains(secret), "leaked `{secret}` in {log}");
        }
        service.shutdown();
    }

    #[test]
    fn parses_nested_ctrl_events_and_relay_info_without_guessing_ids() {
        let batch=json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","params":json!({"callId":"123","callerId":"fake-peer","callerName":"Caller","session":"synthetic-session","codec":"synthetic-codec","rtpAddress":"127.0.0.1:4200","rtcpAddress":"127.0.0.1:4201","extendData":{"callType":1}}).to_string()}).to_string()}}]});
        let parsed=CallService::parse_events(&batch);assert_eq!(parsed.len(),1);
        assert_eq!((parsed[0].call_id,parsed[0].caller_id.as_str(),parsed[0].call_type),(123,"fake-peer",1));
        assert_eq!(parsed[0].rtp_address,"127.0.0.1:4200");assert_eq!(parsed[0].session_id,"synthetic-session");
        assert!(CallService::parse_events(&json!({"controls":[{"content":{"act_type":"voip","data":"{\"act\":\"request\",\"callId\":0,\"callerId\":\"fake\"}"}}]})).is_empty());
        let relay=super::super::relay::allocation(&json!({"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"}],"sessId":"synthetic-session"})).unwrap();
        assert_eq!(relay.rtcp_address,"127.0.0.1:4201");
    }

    #[test]
    fn p0_forced_srtp_key_blocked_when_offer_says_srtp_off() {
        // P0-4: offer srtpMode=0 thi worker va answer cung 0 — khong ep khoa tu session.
        let offer = "offer-session-0123456789abcdefghij";
        let alloc = "alloc-session-0123456789abcdefghij";
        assert_eq!(forced_srtp_key("event", true, offer, alloc), None);
        assert_eq!(forced_srtp_key("alloc", true, offer, alloc), None);
        // "off" van duoc phep vi no chi xoa khoa (da la None).
        assert_eq!(forced_srtp_key("off", true, offer, alloc), Some(None));
        // Offer khong tat SRTP: ep khoa nhu cu.
        assert_eq!(forced_srtp_key("event", false, offer, alloc), Some(Some(b"offer-session-0123456789abcdef".to_vec())));
        assert_eq!(forced_srtp_key("alloc", false, offer, alloc), Some(Some(b"alloc-session-0123456789abcdef".to_vec())));
        assert_eq!(forced_srtp_key("", false, offer, alloc), None);
    }

    #[test]
    fn mobile_incoming_srtp_decision_matches_407_402_worker_even_when_pc_env_off() {
        let offer_sess = "offer-session-0123456789abcdefghijklmnop";
        let alloc_sess = "alloc-session-0123456789abcdefghijklmnop";
        let offer = json!({
            "session": offer_sess,
            "rtpAddress": "1.2.3.4:4400",
            "zrtc_config": {
                "srtpMode": 1,
                "srtpKey": "ExplicitMasterKey16Salt14Bytes"
            },
            "extendData": {"srtpMode": 1}
        });

        // (a) Mobile SRTP offer with force="off": 407, 402/3, and worker all keep SRTP=1.
        assert_eq!(mobile_incoming_srtp_mode(&offer, "off"), 1);
        let mut mobile_relay = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
        let (mode, _, forced) = apply_incoming_srtp_decision(
            &mut mobile_relay,
            &offer,
            true,
            "off",
            offer_sess,
            "",
        );
        assert_eq!(mode, Some(1));
        assert_eq!(forced, None);
        assert!(mobile_relay.srtp_key.is_some());
        assert!(mobile_relay.srtp_fallback_plain);
        let mobile_ext: Value = serde_json::from_str(&super::super::relay::mobile_extend_with(
            &mobile_relay,
            false,
            true,
            &offer,
            &super::super::relay::ExtendOptions::default(),
        ))
        .unwrap();
        assert_eq!(mobile_ext["srtpMode"], 1);

        // (b) Mobile offer with extendData.srtpMode=0 even when zrtc_config has srtpMode=1 + explicit key.
        let offer_off = json!({
            "session": offer_sess,
            "rtpAddress": "1.2.3.4:4400",
            "zrtc_config": {
                "srtpMode": 1,
                "srtpKey": "ExplicitMasterKey16Salt14Bytes"
            },
            "extendData": {"srtpMode": 0}
        });
        for force in ["event", "alloc"] {
            assert_eq!(mobile_incoming_srtp_mode(&offer_off, force), 0);
            let mut mobile_off_relay =
                super::super::relay::incoming_mobile(&offer_off, &RelayInfo::default());
            let (mode_off, _, forced_off) = apply_incoming_srtp_decision(
                &mut mobile_off_relay,
                &offer_off,
                true,
                force,
                offer_sess,
                alloc_sess,
            );
            assert_eq!(mode_off, Some(0));
            assert_eq!(forced_off, None);
            assert!(mobile_off_relay.srtp_key.is_none());
            let ext_off: Value = serde_json::from_str(&super::super::relay::mobile_extend_with(
                &mobile_off_relay,
                false,
                true,
                &offer_off,
                &super::super::relay::ExtendOptions::default(),
            ))
            .unwrap();
            assert_eq!(ext_off["srtpMode"], 0);
        }

        // (c) PC path (is_mobile=false) with force="off" clears key and advertises srtpMode=0.
        let mut pc_relay = super::super::relay::incoming(&offer, &RelayInfo::default());
        let (_, _, forced_pc) = apply_incoming_srtp_decision(
            &mut pc_relay,
            &offer,
            false,
            "off",
            offer_sess,
            "",
        );
        assert_eq!(forced_pc, Some(None));
        assert!(pc_relay.srtp_key.is_none());
        let pc_ext: Value = serde_json::from_str(&super::super::relay::native_extend(
            &pc_relay,
            false,
            true,
            &offer,
        ))
        .unwrap();
        assert_eq!(pc_ext["srtpMode"], 0);
    }

    #[tokio::test]
    async fn outgoing_then_incoming_answer_and_peer_end_use_fake_voicecall_signals() {
        let (service,wire,_root,_server)=service().await;
        let outgoing=service.request(&json!({"callee_id":"fake-outgoing-peer","peer_name":"Synthetic peer"})).await.unwrap();
        let outgoing_id=outgoing["call_id"].as_u64().unwrap();assert!(outgoing_id<=u32::MAX as u64);assert_eq!(outgoing["request_sent"],true);
        let incoming=json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":77,"callerId":"fake-incoming-peer","callerName":"Synthetic caller","session":"synthetic-session","codec":CODEC,"rtpAddress":"127.0.0.1:4300","rtcpAddress":"127.0.0.1:4301"}).to_string()}}]});
        service.handle_batch(&incoming);service.handle_batch(&incoming);
        assert_eq!(service.store.snapshot()["calls"].as_array().unwrap().iter().filter(|call|call["call_id"]=="77").count(),1);
        let answer=service.with_min_ring(Duration::ZERO).answer(Some(77)).await.unwrap();
        assert_eq!(answer["ok"],true);assert_eq!(answer["connected"],false);
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip","data":"{\"act\":\"end_call\",\"callId\":77}"}}]}));
        assert_eq!(service.store.find(77).unwrap().detail,"peer_ended");
        tokio::time::timeout(Duration::from_secs(2),async {loop {
            if wire.requests.lock().unwrap().iter().any(|(path,_,_,_)|path.ends_with("logendcall")){break;}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }}).await.unwrap();
        let signals=wire.requests.lock().unwrap().clone();
        let history:Vec<_>=signals.iter().filter(|(path,_,_,_)|path.ends_with("logendcall")).collect();assert_eq!(history.len(),1);
        assert_eq!(history[0].1["call_id"],77);assert_eq!(history[0].1["status"],50);assert_eq!(history[0].1["role"],false);
        let counters:Value=serde_json::from_str(history[0].1["logdata"].as_str().unwrap()).unwrap();assert_eq!(counters["RxTotalPkt"],0);assert_eq!(counters["TxTotalPkt"],0);
        assert!(signals.iter().any(|(path,body,identity,cookie)|path.ends_with("requestcall")&&body["calleeId"]=="fake-outgoing-peer"&&identity=="24"&&cookie=="zpw_sek=fake-cookie"));
        assert!(signals.iter().any(|(path,body,_,_)|path.ends_with("request")&&body["callId"]==outgoing_id));
        assert!(signals.iter().any(|(path,body,_,_)|path.ends_with("answer")&&body["callId"]==77&&body["session_id"]=="synthetic-session"));
        assert!(signals.iter().any(|(path,body,_,_)|path.ends_with("ringring")&&body["callId"]==77));
        assert!(signals.iter().filter(|(path,_,_,_)|path.ends_with("requestcall")).all(|(_,body,_,_)|!body.to_string().contains("synthetic-session")));
    }

    #[test]
    fn m10_parse_events_preserves_present_empty_and_wrong_type_codec() {
        let make_batch = |data: Value| {
            json!({"controls": [{"content": {"act_type": "voip", "data": data.to_string()}}]})
        };

        let absent = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 201,
            "callerId": "fake-peer"
        })));
        assert_eq!(absent.len(), 1);
        assert_eq!(absent[0].codec, None);

        let empty = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 202,
            "callerId": "fake-peer",
            "codec": ""
        })));
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].codec.as_deref(), Some(""));

        let pcma_array = json!([{"name": "pcma/8000/1", "payload": 8}]);
        let array_ev = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 203,
            "callerId": "fake-peer",
            "codec": pcma_array
        })));
        assert_eq!(array_ev.len(), 1);
        assert_eq!(array_ev[0].codec, Some(pcma_array.to_string()));

        let null_ev = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 204,
            "callerId": "fake-peer",
            "codec": Value::Null
        })));
        assert_eq!(null_ev.len(), 1);
        assert_eq!(null_ev[0].codec.as_deref(), Some(""));

        let num_ev = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 205,
            "callerId": "fake-peer",
            "codec": 123
        })));
        assert_eq!(num_ev.len(), 1);
        assert_eq!(num_ev[0].codec.as_deref(), Some("123"));
    }

    #[test]
    fn m10_parse_events_consistent_layer_order_for_string_and_array_codec() {
        let make_batch = |data: Value| {
            json!({"controls": [{"content": {"act_type": "voip", "data": data.to_string()}}]})
        };
        let opus_array = json!([{"name": "opus/16000/1", "payload": 112, "frmPtime": 20}]);
        let pcma_array = json!([{"name": "pcma/8000/1", "payload": 8}]);

        let null_outer_obj_params = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 211,
            "callerId": "fake-peer",
            "codec": Value::Null,
            "params": {"codec": opus_array.clone()}
        })));
        assert_eq!(null_outer_obj_params.len(), 1);
        assert_eq!(null_outer_obj_params[0].codec, Some(opus_array.to_string()));

        let null_outer_str_params = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 212,
            "callerId": "fake-peer",
            "codec": Value::Null,
            "params": json!({"codec": opus_array.clone()}).to_string()
        })));
        assert_eq!(null_outer_str_params.len(), 1);
        assert_eq!(null_outer_str_params[0].codec, Some(opus_array.to_string()));

        for (cid, outer) in [(213_u32, json!("")), (214_u32, json!([])), (219_u32, json!("   "))] {
            let ev = CallService::parse_events(&make_batch(json!({
                "act": "request",
                "callId": cid,
                "callerId": "fake-peer",
                "codec": outer,
                "params": {"codec": opus_array.clone()}
            })));
            assert_eq!(ev.len(), 1, "cid={cid}");
            assert_eq!(ev[0].codec, Some(opus_array.to_string()), "cid={cid}");
        }

        let outer_pcma_wins = CallService::parse_events(&make_batch(json!({
            "act": "request",
            "callId": 215,
            "callerId": "fake-peer",
            "codec": pcma_array.clone(),
            "params": {"codec": CODEC}
        })));
        assert_eq!(outer_pcma_wins.len(), 1);
        assert_eq!(outer_pcma_wins[0].codec, Some(pcma_array.to_string()));

        for (cid, inner_bad) in [(216_u32, json!([])), (217_u32, json!("")), (218_u32, json!(123))] {
            let ev = CallService::parse_events(&make_batch(json!({
                "act": "request",
                "callId": cid,
                "callerId": "fake-peer",
                "codec": Value::Null,
                "params": {"codec": inner_bad}
            })));
            assert_eq!(ev.len(), 1, "cid={cid}");
            assert_eq!(ev[0].codec.as_deref(), Some(""), "cid={cid}");
        }
    }

    #[tokio::test]
    async fn resolve_peer_group_preserves_pc_priority_and_uses_mobile_branch_only_for_mobile() {
        let book = Arc::new(ContactBook::default());
        book.update_contacts(&json!({
            "groups": {
                "rows": [
                    {"id": "7400000000000005911", "name": "Tên Cũ Trong Danh Bạ"}
                ]
            }
        }));

        let (pc_service, _wire, _root, _server) = service().await;
        pc_service.set_contacts(Arc::clone(&book));
        assert_eq!(
            pc_service.resolve_peer("group", "7400000000000005911", "Tên Sự Kiện Mới"),
            "Tên Sự Kiện Mới"
        );
        assert_eq!(
            pc_service.resolve_peer("group", "7400000000000005999", ""),
            contacts::placeholder_for("group", "unknown")
        );

        let mob_events = Arc::new(EventHub::default());
        let rt = Arc::new(crate::mobile::MobileRuntime::new(
            _root.0.clone(),
            _root.0.join("proxy.json"),
            Arc::clone(&mob_events),
            Some("100".to_owned()),
        ));
        let sig = Arc::new(crate::mobile::call::MobileCallSignaling::new(
            Arc::clone(&rt),
            "100".to_owned(),
        ));
        let mob_service = CallService::new_mobile(
            sig,
            Webhooks::open(&_root.0, &json!({})),
            mob_events,
            None,
            &_root.0,
            Arc::new(CallTrace::new(&_root.0)),
        );
        mob_service.set_contacts(book);
        assert_eq!(
            mob_service.resolve_peer("group", "7400000000000005911", "Tên Sự Kiện Mới"),
            "Tên Cũ Trong Danh Bạ"
        );
        assert_eq!(
            mob_service.resolve_peer("group", "7400000000000005999", ""),
            contacts::fallback_group_name(&[], "7400000000000005999")
        );
    }

    #[test]
    fn evaluate_auto_answer_covers_all_scopes_group_and_clamping() {
        assert_eq!(
            evaluate_auto_answer(&json!({"auto_answer": false}), "user", "123", &[], "friend"),
            AutoAnswerDecision::Skip { reason: "disabled" }
        );
        assert_eq!(
            evaluate_auto_answer(&json!({"auto_answer": true, "auto_answer_delay": 99}), "user", "123", &[], "unknown"),
            AutoAnswerDecision::Accept { delay_s: 60 }
        );
        assert_eq!(
            evaluate_auto_answer(&json!({"auto_answer": true, "auto_answer_delay": 0, "auto_answer_scope": "all"}), "group", "g1", &[], "group"),
            AutoAnswerDecision::Skip { reason: "group_call_unsupported" }
        );
        assert_eq!(
            evaluate_auto_answer(&json!({"auto_answer": true, "auto_answer_scope": "contacts"}), "user", "123", &[], "friend"),
            AutoAnswerDecision::Accept { delay_s: 2 }
        );
        assert_eq!(
            evaluate_auto_answer(&json!({"auto_answer": true, "auto_answer_scope": "contacts"}), "user", "123", &[], "stranger"),
            AutoAnswerDecision::Skip { reason: "not_in_contacts" }
        );
        let selected = json!({
            "auto_answer": true,
            "auto_answer_delay": 3,
            "auto_answer_scope": "selected",
            "auto_answer_allowlist": [" 999 ", "888"]
        });
        assert_eq!(
            evaluate_auto_answer(&selected, "user", "999", &[], "unknown"),
            AutoAnswerDecision::Accept { delay_s: 3 }
        );
        assert_eq!(
            evaluate_auto_answer(&selected, "user", "111", &["888".to_owned()], "unknown"),
            AutoAnswerDecision::Accept { delay_s: 3 }
        );
        assert_eq!(
            evaluate_auto_answer(&selected, "user", "111", &["222".to_owned()], "friend"),
            AutoAnswerDecision::Skip { reason: "not_in_allowlist" }
        );
        assert_eq!(
            evaluate_auto_answer(
                &json!({"auto_answer": true, "auto_answer_scope": "selected", "auto_answer_allowlist": []}),
                "user",
                "111",
                &[],
                "friend"
            ),
            AutoAnswerDecision::Skip { reason: "not_in_allowlist" }
        );
        assert_eq!(
            evaluate_auto_answer(&json!({"auto_answer": true, "auto_answer_scope": "bogus"}), "user", "111", &[], "friend"),
            AutoAnswerDecision::Skip { reason: "invalid_scope" }
        );
    }

    #[test]
    fn media_summary_includes_bidirectional_audio_metrics() {
        let counters = json!({
            "rtp_rx": 100,
            "rtp_tx": 95,
            "video_rx": 0,
            "relay_selected": 0,
            "relay_switched": 0,
            "relays": [{"index": 0, "family": "IPv4", "joined": true, "probe_tx": 2, "type02_rx": 1, "rx_total": 10}],
            "srtp_key_src": "probe",
            "srtp_key_probe_ok": true,
            "srtp_key_probe_packets": 3,
            "mic_chunks_rx": 250,
            "mic_late_60ms": 4,
            "mic_gap_samples": 640,
            "mic_queue_depth": 2,
            "mic_dropped": 1,
            "spk_buf_ms": 80,
            "spk_target_ms": 60,
            "spk_underruns": 2,
            "spk_silence_ms": 40,
            "spk_plc_ms": 20,
            "spk_dropped_late": 3,
            "spk_rate_milli": 1002,
            "mic_recoveries": 1,
            "mic_chunk_ms": 20,
            "mic_chunks_sent": 249,
            "mic_dropped_local": 5,
            "mic_rtt_ms": 17
        });
        let detail = media_summary_detail(10, &counters, Some("ok=true packets=3"));
        let sanitized = trace::sanitize_detail(&detail);
        assert!(!sanitized.contains("<an>"), "{sanitized}");
        for expected in [
            "mic_chunks_rx=250",
            "mic_late_60ms=4",
            "mic_gap_samples=640",
            "mic_queue_depth=2",
            "mic_dropped=1",
            "spk_buf_ms=80",
            "spk_target_ms=60",
            "spk_underruns=2",
            "spk_silence_ms=40",
            "spk_plc_ms=20",
            "spk_dropped_late=3",
            "spk_rate_milli=1002",
            "mic_recoveries=1",
            "mic_chunk_ms=20",
            "mic_chunks_sent=249",
            "mic_dropped_local=5",
            "mic_rtt_ms=17",
        ] {
            assert!(detail.contains(expected), "missing {expected} in:\n{detail}");
            assert!(sanitized.contains(expected), "missing {expected} in:\n{sanitized}");
        }
    }

    #[tokio::test]
    async fn auto_answer_accepts_delay_zero_and_records_decision_and_diag() {
        let media: Arc<dyn MediaTransport> = Arc::new(StubMedia { diagnostics: json!({}) });
        let (base, _wire, root, _server) = service_with_media(Some(media)).await;
        let service = base.with_min_ring(Duration::ZERO);
        let devices = Arc::new(crate::calls::devices::Devices::open(&root.0));
        devices
            .update("pc", &json!({"auto_answer": true, "auto_answer_delay": 0, "auto_answer_scope": "all"}))
            .unwrap();
        service.set_devices(devices, "pc");

        let req = json!({"controls": [{"content": {"act_type": "voip", "data": {
            "act": "request",
            "callId": 5001,
            "callerId": "peer-5001",
            "session": "synthetic-session-5001",
            "rtpAddress": "127.0.0.1:4200",
            "rtcpAddress": "127.0.0.1:4201",
            "ts": crate::auth::now() * 1000.0
        }}}]});
        service.handle_batch_from(&req, "ws");

        tokio::time::timeout(Duration::from_secs(3), async {
            while service
                .store
                .find(5001)
                .is_none_or(|c| c.status != "answered" || c.diag["auto_answered"] != true)
            {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();

        let entry = service.store.find(5001).unwrap();
        assert_eq!(entry.diag["auto_answered"], true);
        let log = service.trace_read("5001").unwrap();
        assert!(log.contains("stage=auto_answer_decision rule=auto_answer action=answer accept=true"), "{log}");
    }

    #[tokio::test]
    async fn auto_answer_skips_when_call_ended_before_delay_elapses() {
        let media: Arc<dyn MediaTransport> = Arc::new(StubMedia { diagnostics: json!({}) });
        let (base, wire, root, _server) = service_with_media(Some(media)).await;
        let service = base.with_min_ring(Duration::ZERO);
        let devices = Arc::new(crate::calls::devices::Devices::open(&root.0));
        devices
            .update("pc", &json!({"auto_answer": true, "auto_answer_delay": 5, "auto_answer_scope": "all"}))
            .unwrap();
        service.set_devices(devices, "pc");

        let req = json!({"controls": [{"content": {"act_type": "voip", "data": {
            "act": "request",
            "callId": 5002,
            "callerId": "peer-5002",
            "session": "synthetic-session-5002",
            "rtpAddress": "127.0.0.1:4200",
            "rtcpAddress": "127.0.0.1:4201",
            "ts": crate::auth::now() * 1000.0
        }}}]});
        service.handle_batch_from(&req, "ws");
        assert_eq!(service.store.find(5002).unwrap().status, "incoming");

        service.finish(5002, "cancel_remote");
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert_eq!(service.store.find(5002).unwrap().status, "ended");
        let answer_sent = wire.requests.lock().unwrap().iter().any(|(path, _, _, _)| path.ends_with("answer"));
        assert!(!answer_sent, "must not send answer after call ended before delay");
        let log = service.trace_read("5002").unwrap();
        assert!(log.contains("reason=call_ended_before_delay"), "{log}");
    }

    #[tokio::test]
    async fn auto_answer_skips_group_call_with_unsupported_reason() {
        let (service, wire, root, _server) = service().await;
        let devices = Arc::new(crate::calls::devices::Devices::open(&root.0));
        devices
            .update("pc", &json!({"auto_answer": true, "auto_answer_delay": 0, "auto_answer_scope": "all"}))
            .unwrap();
        service.set_devices(devices, "pc");

        let req = json!({"controls": [{"content": {"act_type": "voip", "data": {
            "act": "grouprequest",
            "callId": 5003,
            "groupId": "group-5003",
            "callerId": "peer-5003",
            "ts": crate::auth::now() * 1000.0
        }}}]});
        service.handle_batch_from(&req, "ws");
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(service.store.find(5003).unwrap().status, "incoming");
        let answer_sent = wire.requests.lock().unwrap().iter().any(|(path, _, _, _)| path.ends_with("answer"));
        assert!(!answer_sent, "group call must never be auto-answered");
        let log = service.trace_read("5003").unwrap();
        assert!(log.contains("reason=group_call_unsupported"), "{log}");
    }

    #[tokio::test]
    async fn send_pcm_from_enforces_single_mic_owner_and_supports_takeover() {
        struct RecordingPcmMedia {
            chunks: Mutex<Vec<Vec<u8>>>,
        }
        impl MediaTransport for RecordingPcmMedia {
            fn start(
                &self,
                _call_id: u32,
                _relay: &RelayInfo,
                _role: CallRole,
                _options: MediaOptions,
                _events: tokio::sync::mpsc::UnboundedSender<MediaEvent>,
            ) -> Result<(), crate::calls::MediaError> {
                Ok(())
            }
            fn send_init(&self, _: u32) -> Result<(), crate::calls::MediaError> { Ok(()) }
            fn set_hold_media(&self, _: u32, _: bool) -> Result<(), crate::calls::MediaError> { Ok(()) }
            fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), crate::calls::MediaError> { Ok(()) }
            fn stop(&self, _: u32) -> Result<(), crate::calls::MediaError> { Ok(()) }
            fn snapshot(&self, _call_id: u32) -> Option<crate::calls::media::MediaState> {
                Some(crate::calls::media::MediaState::default())
            }
            fn send_pcm(&self, _call_id: u32, pcm: &[u8]) -> Result<(), crate::calls::MediaError> {
                self.chunks.lock().unwrap().push(pcm.to_vec());
                Ok(())
            }
        }

        let media = Arc::new(RecordingPcmMedia { chunks: Mutex::new(Vec::new()) });
        let (service, _wire, _root, _server) = service_with_media(Some(media.clone())).await;

        let mut a_chunk = vec![1u8; 640];
        a_chunk.extend_from_slice(&[2u8; 100]);
        assert_eq!(service.send_pcm_from(4242, &a_chunk, Some("phone-1"), false), Ok(1));
        assert_eq!(media.chunks.lock().unwrap().len(), 1);
        assert_eq!(media.chunks.lock().unwrap()[0], vec![1u8; 640]);

        let b_chunk = [3u8; 640];
        assert_eq!(
            service.send_pcm_from(4242, &b_chunk, Some("pc-1"), false),
            Err(SendPcmError::MicInUse)
        );
        assert_eq!(media.chunks.lock().unwrap().len(), 1);
        assert_eq!(service.pcm_rem.lock().unwrap().get(&4242).map(Vec::len), Some(100));

        assert_eq!(service.send_pcm_from(4242, &b_chunk, Some("pc-1"), true), Ok(1));
        assert_eq!(media.chunks.lock().unwrap().len(), 2);
        assert_eq!(media.chunks.lock().unwrap()[1], vec![3u8; 640]);
        assert!(service.pcm_rem.lock().unwrap().get(&4242).is_none());

        let a_next = [4u8; 640];
        assert_eq!(
            service.send_pcm_from(4242, &a_next, Some("phone-1"), false),
            Err(SendPcmError::MicInUse)
        );
    }

    #[tokio::test]
    async fn late_final_client_audio_metrics_merges_into_ended_media_summary() {
        let media: Arc<dyn MediaTransport> = Arc::new(StubMedia {
            diagnostics: json!({
                "rtp_rx": 25,
                "rtp_tx": 20,
                "mic_chunks_rx": 15
            }),
        });
        let (base, _wire, root, _server) = service_with_media(Some(media)).await;
        let service = base.with_min_ring(Duration::ZERO);
        let devices = Arc::new(crate::calls::devices::Devices::open(&root.0));
        devices
            .update("pc", &json!({"auto_answer": true, "auto_answer_delay": 0, "auto_answer_scope": "all"}))
            .unwrap();
        service.set_devices(devices, "pc");

        let req = json!({"controls": [{"content": {"act_type": "voip", "data": {
            "act": "request",
            "callId": 5004,
            "callerId": "peer-5004",
            "session": "synthetic-session-5004",
            "rtpAddress": "127.0.0.1:4200",
            "rtcpAddress": "127.0.0.1:4201",
            "ts": crate::auth::now() * 1000.0
        }}}]});
        service.handle_batch_from(&req, "ws");

        tokio::time::timeout(Duration::from_secs(3), async {
            while service.store.find(5004).is_none_or(|c| c.status != "answered") {
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();

        service.finish(5004, "peer_ended");
        let initial_log = service.trace_read("5004").unwrap();
        let initial_summary = initial_log
            .lines()
            .rev()
            .find(|line| line.contains("stage=media_summary"))
            .unwrap();
        assert!(initial_summary.contains("rtp_rx=25"), "{initial_summary}");
        assert!(initial_summary.contains("mic_chunks_rx=15"), "{initial_summary}");
        assert!(!initial_summary.contains("spk_underruns="), "{initial_summary}");

        service.record_client_audio_metrics_stage(
            5004,
            ClientAudioMetrics {
                spk_buf_ms: Some(72),
                spk_underruns: Some(2),
                spk_silence_ms: Some(120),
                ..Default::default()
            },
            true,
        );
        let updated_log = service.trace_read("5004").unwrap();
        let updated_summary = updated_log
            .lines()
            .rev()
            .find(|line| line.contains("stage=media_summary"))
            .unwrap();
        assert!(updated_summary.contains("rtp_rx=25"), "{updated_summary}");
        assert!(updated_summary.contains("mic_chunks_rx=15"), "{updated_summary}");
        assert!(updated_summary.contains("spk_buf_ms=72"), "{updated_summary}");
        assert!(updated_summary.contains("spk_underruns=2"), "{updated_summary}");
        assert!(updated_summary.contains("spk_silence_ms=120"), "{updated_summary}");
    }
}

#[cfg(test)]
#[path="signaling_tests.rs"]
mod signaling_tests;
