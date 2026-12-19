use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, OpenOptions},
    io::Write,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

use crate::{
    calls::{CallEntry, CallStore},
    storage,
};

pub const GENERAL_ID: &str = "_chung";
const MAX_BYTES: usize = 6 * 1024 * 1024;
const KEEP_GOOD: usize = 30;
const KEEP_BAD: usize = 30;
const MAX_DETAIL_CHARS: usize = 3072;
/// Tổng dung lượng tối đa của các nhật ký cuộc gọi (không tính cuộc đang diễn ra): ngoài trần số tệp (KEEP_*) còn có trần byte.
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// Nhật ký cuộc gọi quá tuổi này bị xóa (trừ cuộc đang diễn ra).
const MAX_AGE: Duration = Duration::from_secs(30 * 86400);
/// Tập call_id «đã ghi dòng audio/video đầu tiên» chỉ được phép phình tới ngưỡng này trước khi tỉa theo `started`.
const MAX_LOGGED_IDS: usize = 64;
const MAX_CLOSED_CALLS: usize = 4096;

struct TraceState {
    started: HashMap<u32, (Instant, bool)>,
    closed_calls: HashSet<u32>,
    closed_order: VecDeque<u32>,
    srtp_key_probe: HashMap<u32, String>,
    general_started: Option<Instant>,
    audio_in_logged: HashSet<u32>,
    video_in_logged: HashSet<u32>,
}

pub struct CallTrace {
    root: PathBuf,
    state: Mutex<TraceState>,
    keep: usize,
    keep_bad: usize,
    max: usize,
    max_total: u64,
}

/// Tỉa các tập audio/video «đã ghi» (cuộc không bao giờ gửi sự kiện kết thúc sẽ để lại id mãi mãi): chỉ giữ id còn trong `started`.
fn trim_logged(state: &mut TraceState) {
    let started = &state.started;
    if state.audio_in_logged.len() > MAX_LOGGED_IDS { state.audio_in_logged.retain(|id| started.contains_key(id)); }
    if state.video_in_logged.len() > MAX_LOGGED_IDS { state.video_in_logged.retain(|id| started.contains_key(id)); }
}

fn mark_call_open(state: &mut TraceState, call_id: u32) {
    state.closed_calls.remove(&call_id);
}

fn mark_call_closed(state: &mut TraceState, call_id: u32) {
    if state.closed_calls.insert(call_id) {
        state.closed_order.push_back(call_id);
    }
    while state.closed_order.len() > MAX_CLOSED_CALLS {
        if let Some(oldest) = state.closed_order.pop_front() {
            if !state.closed_order.contains(&oldest) {
                state.closed_calls.remove(&oldest);
            }
        }
    }
}

fn srtp_probe_summary(detail: &str) -> Option<String> {
    let ok = detail
        .split_whitespace()
        .find_map(|part| part.strip_prefix("ok="))
        .filter(|value| matches!(*value, "true" | "false"))?;
    let packets = detail
        .split_whitespace()
        .find_map(|part| part.strip_prefix("packets="))
        .filter(|value| value.bytes().all(|b| b.is_ascii_digit()))?;
    Some(format!("ok={ok} packets={packets}"))
}

impl CallTrace {
    pub fn new(data_dir: &Path) -> Self {
        let value = |name: &str, default: usize| {
            std::env::var(name)
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(default)
        };
        let this = Self {
            root: data_dir.join("calltrace"),
            state: Mutex::new(TraceState {
                started: HashMap::new(),
                closed_calls: HashSet::new(),
                closed_order: VecDeque::new(),
                srtp_key_probe: HashMap::new(),
                general_started: None,
                audio_in_logged: HashSet::new(),
                video_in_logged: HashSet::new(),
            }),
            keep: value("ZALO_PC_CALLTRACE_KEEP", KEEP_GOOD),
            keep_bad: value("ZALO_PC_CALLTRACE_KEEP_BAD", KEEP_BAD),
            max: value("ZALO_PC_CALLTRACE_MAX_KB", MAX_BYTES / 1024).min(MAX_BYTES / 1024) * 1024,
            max_total: (value("ZALO_PC_CALLTRACE_TOTAL_MB", (MAX_TOTAL_BYTES / (1024 * 1024)) as usize) as u64).clamp(1, 1024) * 1024 * 1024,
        };
        // Dọn một lần lúc khởi động (trước đây chỉ dọn khi có cuộc gọi mới): tệp quá tuổi/quá trần/mồ côi/tạm sót không nằm lại vô hạn.
        if this.keep > 0 { this.prune(&[]); }
        this
    }

    #[cfg(test)]
    pub(crate) fn with_limits(data_dir: &Path, keep: usize, keep_bad: usize, max: usize) -> Self {
        Self {
            root: data_dir.join("calltrace"),
            state: Mutex::new(TraceState {
                started: HashMap::new(),
                closed_calls: HashSet::new(),
                closed_order: VecDeque::new(),
                srtp_key_probe: HashMap::new(),
                general_started: None,
                audio_in_logged: HashSet::new(),
                video_in_logged: HashSet::new(),
            }),
            keep,
            keep_bad,
            max,
            max_total: MAX_TOTAL_BYTES,
        }
    }

    pub fn enabled(&self) -> bool {
        self.keep > 0
    }

    pub fn keep(&self) -> usize {
        self.keep
    }

    pub fn should_log_audio_in(&self, call_id: u32) -> bool {
        if self.keep == 0 || call_id == 0 {
            return false;
        }
        self.state.lock().unwrap().audio_in_logged.insert(call_id)
    }

    pub fn should_log_video_in(&self, call_id: u32) -> bool {
        if self.keep == 0 || call_id == 0 {
            return false;
        }
        self.state.lock().unwrap().video_in_logged.insert(call_id)
    }

    pub(crate) fn take_srtp_key_probe_summary(&self, call_id: u32) -> Option<String> {
        self.state.lock().unwrap().srtp_key_probe.remove(&call_id)
    }

    pub fn record(&self, entry: &CallEntry, event: &str) {
        let Ok(call_id) = entry.call_id.parse::<u32>() else { return; };
        if call_id == 0 || self.keep == 0 {
            return;
        }
        let event = match event {
            "incoming" | "sent" | "answered" | "ended" | "error" | "warning" => event,
            _ => "update",
        };
        if storage::private_dir(&self.root).is_err() {
            return;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut guard = self.state.lock().unwrap();
        let done = matches!(entry.status.as_str(), "ended" | "error");
        let path = self.root.join(format!("{call_id}.log"));
        let was_closed = guard.closed_calls.contains(&call_id);
        if done && was_closed && !path.exists() {
            return;
        }
        if done {
            mark_call_closed(&mut guard, call_id);
            guard.srtp_key_probe.remove(&call_id);
        } else {
            mark_call_open(&mut guard, call_id);
        }
        let (t, done) = {
            let state = guard.started.entry(call_id).or_insert_with(|| (Instant::now(), false));
            state.1 = done;
            (state.0.elapsed().as_secs_f64(), state.1)
        };
        let day = now.as_secs() % 86400;
        let millis = now.subsec_millis();
        let line = format!(
            "{:02}:{:02}:{:02}.{:03} +{t:.3}s call call_id={call_id} status={} event={}{}\n",
            day / 3600,
            day / 60 % 60,
            day % 60,
            millis,
            entry.status,
            event,
            if entry.detail.is_empty() {
                String::new()
            } else {
                format!(" reason={}", safe_reason(&entry.detail))
            }
        );
        let Ok((_, created_new)) = append_private_line(&path, line.as_bytes(), self.max) else {
            return;
        };
        if is_bad(entry) || event == "warning" {
            let loi_path = self.root.join(format!("{call_id}.loi"));
            let reason = safe_reason(&entry.detail);
            if !loi_path.exists() || (!entry.detail.is_empty() && reason != "loi_tin_hieu") {
                let _ = storage::write_private_atomic(&loi_path, format!("{reason}\n").as_bytes());
            }
        }
        if created_new || done {
            let active = guard
                .started
                .iter()
                .filter(|(_, (_, done))| !done)
                .map(|(id, _)| *id)
                .collect::<Vec<_>>();
            self.prune(&active);
            if done {
                guard.audio_in_logged.remove(&call_id);
                guard.video_in_logged.remove(&call_id);
            }
            guard
                .started
                .retain(|id, (_, done)| !*done || self.root.join(format!("{id}.log")).exists());
            trim_logged(&mut guard);
        }
    }

    pub fn note(&self, call_id: u32, stage: &str, detail: &str) {
        if self.keep == 0 {
            return;
        }
        if call_id == 0 {
            self.note_general(stage, detail);
            return;
        }
        let stage = safe_stage(stage);
        let clean = sanitize_detail(detail);
        if storage::private_dir(&self.root).is_err() {
            return;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut guard = self.state.lock().unwrap();
        let path = self.root.join(format!("{call_id}.log"));
        let was_closed = guard.closed_calls.contains(&call_id);
        if was_closed && !path.exists() {
            return;
        }
        if stage == "srtp_key_probe" {
            if let Some(summary) = srtp_probe_summary(&clean) {
                guard.srtp_key_probe.insert(call_id, summary);
            }
        }
        let (t, done) = {
            let state = guard.started.entry(call_id).or_insert_with(|| (Instant::now(), true));
            (state.0.elapsed().as_secs_f64(), state.1)
        };
        if done {
            mark_call_closed(&mut guard, call_id);
        } else {
            mark_call_open(&mut guard, call_id);
        }
        let day = now.as_secs() % 86400;
        let millis = now.subsec_millis();
        let line = if clean.is_empty() {
            format!(
                "{:02}:{:02}:{:02}.{:03} +{t:.3}s stage={stage}\n",
                day / 3600,
                day / 60 % 60,
                day % 60,
                millis
            )
        } else {
            format!(
                "{:02}:{:02}:{:02}.{:03} +{t:.3}s stage={stage} {clean}\n",
                day / 3600,
                day / 60 % 60,
                day % 60,
                millis
            )
        };
        let Ok((_, created_new)) = append_private_line(&path, line.as_bytes(), self.max) else {
            return;
        };
        if matches!(stage, "error" | "media_error" | "relay_timeout") {
            let loi_path = self.root.join(format!("{call_id}.loi"));
            if !loi_path.exists() {
                let reason = extract_loi_reason(&clean, stage);
                let _ = storage::write_private_atomic(&loi_path, format!("{reason}\n").as_bytes());
            }
        }
        if created_new || done {
            let active = guard
                .started
                .iter()
                .filter(|(_, (_, done))| !done)
                .map(|(id, _)| *id)
                .collect::<Vec<_>>();
            self.prune(&active);
            if done {
                guard.audio_in_logged.remove(&call_id);
                guard.video_in_logged.remove(&call_id);
            }
            guard
                .started
                .retain(|id, (_, done)| !*done || self.root.join(format!("{id}.log")).exists());
            trim_logged(&mut guard);
        }
    }

    pub fn note_general(&self, stage: &str, detail: &str) {
        if self.keep == 0 {
            return;
        }
        let stage = safe_stage(stage);
        let clean = sanitize_detail(detail);
        if storage::private_dir(&self.root).is_err() {
            return;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mut guard = self.state.lock().unwrap();
        let start = *guard.general_started.get_or_insert_with(Instant::now);
        let t = start.elapsed().as_secs_f64();
        let day = now.as_secs() % 86400;
        let millis = now.subsec_millis();
        let line = if clean.is_empty() {
            format!(
                "{:02}:{:02}:{:02}.{:03} +{t:.3}s stage={stage}\n",
                day / 3600,
                day / 60 % 60,
                day % 60,
                millis
            )
        } else {
            format!(
                "{:02}:{:02}:{:02}.{:03} +{t:.3}s stage={stage} {clean}\n",
                day / 3600,
                day / 60 % 60,
                day % 60,
                millis
            )
        };
        if line.len() > self.max {
            return;
        }
        let path = self.root.join(format!("{GENERAL_ID}.log"));
        let cur_len = fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0);
        if cur_len.saturating_add(line.len()) <= self.max {
            let _ = append_private_line(&path, line.as_bytes(), self.max);
        } else {
            let mut buf = fs::read(&path).unwrap_or_default();
            if buf.len() + line.len() > self.max {
                let keep_tail = (self.max / 2).min(self.max - line.len());
                if keep_tail == 0 {
                    buf.clear();
                } else {
                    let start_idx = buf.len().saturating_sub(keep_tail);
                    if let Some(nl) = buf[start_idx..].iter().position(|&b| b == b'\n') {
                        buf.drain(..start_idx + nl + 1);
                    } else {
                        buf.clear();
                    }
                }
            }
            buf.extend_from_slice(line.as_bytes());
            let _ = storage::write_private_atomic(&path, &buf);
        }
    }

    pub fn list(&self, store: &CallStore) -> Value {
        let active = store.snapshot()["active"]["call_id"].as_str().map(str::to_owned);
        let mut records = Vec::new();
        let Ok(entries) = fs::read_dir(&self.root) else { return json!([]); };
        for item in entries.flatten() {
            let path = item.path();
            let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else { continue; };
            if path.extension().and_then(|ext| ext.to_str()) != Some("log") || !valid_call_stem(stem) {
                continue;
            }
            let Ok(meta) = item.metadata() else { continue; };
            let bad = if stem == GENERAL_ID {
                None
            } else {
                fs::read_to_string(self.root.join(format!("{stem}.loi")))
                    .ok()
                    .map(|s| s.trim().to_owned())
            };
            let live = stem != GENERAL_ID && active.as_deref() == Some(stem);
            records.push(json!({
                "call_id": stem,
                "bytes": meta.len(),
                "modified": meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()),
                "loi": bad,
                "live": live
            }));
        }
        records.sort_by(|a, b| b["modified"].as_u64().cmp(&a["modified"].as_u64()));
        json!(records)
    }

    pub fn read(&self, call_id: &str) -> Option<String> {
        if !valid_call_stem(call_id) {
            return None;
        }
        fs::read_to_string(self.root.join(format!("{call_id}.log"))).ok()
    }

    fn prune(&self, active: &[u32]) {
        self.prune_at(active, SystemTime::now());
    }

    /// Dọn nhật ký cuộc gọi (trừ cuộc đang diễn ra `active`): theo số tệp (KEEP_GOOD/KEEP_BAD), theo tuổi (MAX_AGE), theo tổng byte (`max_total`,
    /// giữ tệp mới nhất trước), xóa `.loi` mồ côi và tệp tạm `.zrs-*.tmp` sót. Chạy khi khởi động, khi mở nhật ký mới và khi cuộc gọi kết thúc.
    fn prune_at(&self, active: &[u32], now: SystemTime) {
        let Ok(entries) = fs::read_dir(&self.root) else { return; };
        let mut logs: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
        let mut loi_files: Vec<PathBuf> = Vec::new();
        let mut stems: HashSet<String> = HashSet::new();
        for item in entries.flatten() {
            let path = item.path();
            let Ok(meta) = item.metadata() else { continue; };
            if !meta.is_file() { continue; }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { continue; };
            if !is_numeric_call_stem(&stem) { continue; }
            let ext = path.extension().and_then(|e| e.to_str()).map(str::to_owned);
            match ext.as_deref() {
                Some("log") => {
                    stems.insert(stem);
                    logs.push((path, meta.modified().unwrap_or(UNIX_EPOCH), meta.len()));
                }
                Some("loi") => loi_files.push(path),
                _ => {}
            }
        }
        for loi in loi_files {
            let orphan = loi.file_stem().and_then(|s| s.to_str()).is_some_and(|s| !stems.contains(s));
            if orphan { let _ = fs::remove_file(&loi); }
        }
        let _ = storage::remove_stale_tmp(&self.root, storage::STALE_TMP);
        logs.sort_by(|a, b| b.1.cmp(&a.1));
        let mut good: usize = 0;
        let mut bad: usize = 0;
        let mut kept_bytes: u64 = 0;
        for (path, modified, len) in logs {
            if path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse().ok())
                .is_some_and(|id| active.contains(&id))
            {
                continue;
            }
            let is_bad = path.with_extension("loi").exists();
            let limit = if is_bad { self.keep_bad } else { self.keep };
            let count = if is_bad { &mut bad } else { &mut good };
            *count += 1;
            let too_old = now.duration_since(modified).unwrap_or_default() > MAX_AGE;
            let over_budget = kept_bytes > 0 && kept_bytes.saturating_add(len) > self.max_total;
            if *count > limit || too_old || over_budget {
                let _ = fs::remove_file(&path);
                let _ = fs::remove_file(path.with_extension("loi"));
            } else {
                kept_bytes = kept_bytes.saturating_add(len);
            }
        }
    }
}

fn append_private_line(path: &Path, line: &[u8], max: usize) -> std::io::Result<(bool, bool)> {
    let cur_len = fs::metadata(path).map(|m| m.len() as usize).unwrap_or(0);
    if cur_len.saturating_add(line.len()) > max {
        return Ok((false, false));
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(line)?;
    Ok((true, cur_len == 0))
}

fn is_numeric_call_stem(stem: &str) -> bool {
    stem.bytes().all(|b| b.is_ascii_digit()) && stem.parse::<u32>().is_ok_and(|id| id > 0)
}

fn valid_call_stem(stem: &str) -> bool {
    stem == GENERAL_ID || is_numeric_call_stem(stem)
}

fn safe_stage(stage: &str) -> &'static str {
    match stage {
        "web_voicecall" => "web_voicecall",
        "web_call_kick" => "web_call_kick",
        "incoming_request" => "incoming_request",
        "signal_rx" => "signal_rx",
        "answer_request" => "answer_request",
        "answer_gate" => "answer_gate",
        "min_ring_wait" => "min_ring_wait",
        "ringring" => "ringring",
        "req11300" => "req11300",
        "relay_info" => "relay_info",
        "answer_payload" => "answer_payload",
        "codec_negotiated" => "codec_negotiated",
        "crypto_mode" => "crypto_mode",
        "srtp_decision" => "srtp_decision",
        "srtp_key_probe" => "srtp_key_probe",
        "offer_shape" => "offer_shape",
        "srtp_auto" => "srtp_auto",
        "srtp_fallback" => "srtp_fallback",
        "relay_registration" => "relay_registration",
        "media_start" => "media_start",
        "media_summary" => "media_summary",
        "relay_forward" => "relay_forward",
        "relay_selected" => "relay_selected",
        "relay_timeout" => "relay_timeout",
        "answer11303" => "answer11303",
        "answer_result" => "answer_result",
        "answer_mode" => "answer_mode",
        "media_hold" => "media_hold",
        "connect_wait" => "connect_wait",
        "first_media" => "first_media",
        "fallback" => "fallback",
        "media_error" => "media_error",
        "media_control" => "media_control",
        "hangup_request" => "hangup_request",
        "reject_request" => "reject_request",
        "cancel_remote" => "cancel_remote",
        "accepted_elsewhere" => "accepted_elsewhere",
        "busy" => "busy",
        "supersede" => "supersede",
        "ring_timeout" => "ring_timeout",
        "dead_media" => "dead_media",
        "peer_answer" => "peer_answer",
        "answer_ack" => "answer_ack",
        "logendcall" => "logendcall",
        "video_signal" => "video_signal",
        "video_upgrade" => "video_upgrade",
        "video_ffmpeg_missing" => "video_ffmpeg_missing",
        "video_source" => "video_source",
        "video_receive" => "video_receive",
        "video_decode" => "video_decode",
        "video_decode_stall" => "video_decode_stall",
        "auto_rule_eval" => "auto_rule_eval",
        "auto_answer_decision" => "auto_answer_decision",
        "outgoing_request" => "outgoing_request",
        "outgoing_11300" => "outgoing_11300",
        "outgoing_11301" => "outgoing_11301",
        "outgoing_result" => "outgoing_result",
        "rest_call" => "rest_call",
        "client_cam" => "client_cam",
        "client_audio" => "client_audio",
        "audio_stats" => "audio_stats",
        "http_status" => "http_status",
        "ws_deaf" => "ws_deaf",
        "error" => "error",
        _ => "update",
    }
}

pub fn safe_reason(reason: &str) -> String {
    match reason {
        "user_end"
        | "user_rejected"
        | "peer_ended"
        | "peer_declined"
        | "missed"
        | "busy_rejected"
        | "ring_timeout"
        | "dead_media"
        | "superseded_by_new_call"
        | "session_ended"
        | "server_rejected"
        | "zalo_answer_-101"
        | "no_incoming_call"
        | "no_live_call"
        | "call_ended"
        | "group_call_unsupported"
        | "thieu_relay_info"
        | "thieu_phien_media"
        | "khong_chon_duoc_relay"
        | "media_start_failed"
        | "media_init_failed"
        | "media_control_failed"
        | "media_send_failed"
        | "media_transport_chua_san_sang"
        | "chua_nghe_may"
        | "chua_co_media"
        | "mic_in_use"
        | "chua_dang_nhap"
        | "chua_dang_nhap_app"
        | "url_zalo_bi_chan"
        | "loi_tin_hieu_zalo"
        | "already_answered"
        | "accepted_elsewhere"
        | "cancel_remote"
        | "relay_timeout"
        | "connect_timeout"
        | "timeout"
        | "network"
        | "duplicate"
        | "stale_event"
        | "privacy_locked"
        | "json_khong_hop_le"
        | "json_qua_lon"
        | "json_phai_la_object"
        | "am_thanh_qua_lon"
        | "am_thanh_rong"
        | "khung_qua_lon"
        | "khung_khong_phai_jpeg"
        | "khung_qua_nhanh"
        | "thieu_file"
        | "call_id_exhausted"
        | "khong_tao_duoc_khoa_media"
        | "kho_nhan_tin_chua_san_sang"
        | "token_khong_hop_le"
        | "chua_co_hinh"
        | "qua_nhieu_nguoi_xem"
        | "khong_ro_tai_khoan"
        | "account_khong_khop"
        | "thieu_callee_id"
        | "call_id_khong_hop_le"
        | "loi_cau_hinh"
        | "codec_khong_hop_le"
        | "unsupported_codec"
        | "action_khong_hop_le"
        | "target_khong_hop_le"
        | "event_relay"
        | "recovered"
        | "chua_co_mic_url"
        | "chua_co_speaker_url"
        | "chua_co_camera"
        | "upgrade_video_unsupported"
        | "home_app"
        | "reject_switch_video"
        | "peer_timeout"
        | "user_timeout"
        | "already_video"
        | "already_pending"
        | "no_pending_upgrade"
        | "video_ffmpeg_missing"
        | "khong_tim_thay_ffmpeg"
        | "nguoi_xem"
        | "chup_mot_lan"
        | "het_nguoi_xem"
        | "account_phai_la_chuoi"
        | "thiet_bi_ha_khong_co_trong_danh_sach"
        | "media_error"
        | "poll_before_ws"
        | "ws_silent_poll_active"
        | "ws_silent_timeout"
        | "cooldown"
        | "resync_pending"
        | "zalo_cancelled"
        | "zalo_cancelled_in_batch"
        | "init"
        | "fallback_transcode"
        | "bwe_down"
        | "bwe_up"
        | "bwe_loss"
        | "bwe_rtt"
        | "bwe_overuse"
        | "bwe_suspend"
        | "bwe_resume"
        | "adapt_down"
        | "adapt_up"
        | "disabled"
        | "not_in_contacts"
        | "not_in_allowlist"
        | "call_ended_before_delay"
        | "invalid_scope"
        | "error" => reason,
        "thieu callee_id" => "thieu_callee_id",
        _ => "loi_tin_hieu",
    }
    .into()
}

pub fn safe_relay_addr(addr: &str) -> String {
    let raw = addr.trim();
    if raw.is_empty() {
        return "-".into();
    }
    if let Ok(sa) = raw.parse::<SocketAddr>() {
        if super::wire::public_address(sa) {
            return sa.to_string();
        }
        return "<local>".into();
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        if super::wire::public_address(SocketAddr::new(ip, 4200)) {
            return ip.to_string();
        }
        return "<local>".into();
    }
    "<local>".into()
}

pub fn mask_middle(text: &str) -> String {
    let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
    let trimmed = filtered.trim().replace(' ', "_");
    if trimmed.is_empty() {
        return "-".into();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    match chars.len() {
        0 => "-".into(),
        1..=4 => "***".into(),
        5..=8 => format!("{}***{}", chars[0], chars[chars.len() - 1]),
        _ => format!(
            "{}{}***{}{}",
            chars[0],
            chars[1],
            chars[chars.len() - 2],
            chars[chars.len() - 1]
        ),
    }
}

fn sanitize_path(raw: &str) -> String {
    let path = raw.split(['?', '#']).next().unwrap_or("");
    for prefix in [
        "/api/call/audio/out/",
        "/api/call/audio/tap/",
        "/api/call/audio/in/",
        "/api/call/video/in/",
    ] {
        if path.starts_with(prefix) {
            return prefix.trim_end_matches('/').to_owned();
        }
    }
    if path == "/api/calls" || path.starts_with("/api/call/") {
        path.chars().take(48).collect()
    } else {
        "<path>".into()
    }
}

fn sanitize_bare_value(tok: &str) -> String {
    if tok.eq_ignore_ascii_case("bearer") {
        return "<an>".into();
    }
    if tok.contains("://") {
        return "<url>".into();
    }
    if let Ok(sa) = tok.parse::<SocketAddr>() {
        return if super::wire::public_address(sa) {
            sa.to_string()
        } else {
            "<local>".into()
        };
    }
    if let Ok(ip) = tok.parse::<IpAddr>() {
        return if super::wire::public_address(SocketAddr::new(ip, 4200)) {
            ip.to_string()
        } else {
            "<local>".into()
        };
    }
    if safe_reason(tok) == tok {
        return tok.to_owned();
    }
    let digits = tok.strip_prefix('+').unwrap_or(tok);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        if digits.len() >= 12 {
            return "<an>".into();
        }
        if (9..=11).contains(&digits.len()) {
            return mask_middle(tok);
        }
    }
    if tok.len() >= 32 {
        return "<an>".into();
    }
    let has_alpha = tok.bytes().any(|b| b.is_ascii_alphabetic());
    let has_digit = tok.bytes().any(|b| b.is_ascii_digit());
    if tok.len() >= 16 && (tok.contains(['=', '+', '/']) || (has_alpha && has_digit)) {
        return "<an>".into();
    }
    tok.to_owned()
}

// Only protocol field names may appear in diagnostic paths. Arbitrary object
// keys can contain phone numbers, caller names or session/key material.
pub(super) fn safe_offer_key(key: &str) -> &str {
    match key {
        "act" | "act_type" | "callId" | "callType" | "callerId" | "callerName"
        | "uidTo" | "uidFrom" | "uidN" | "fromId" | "toId" | "params" | "data" | "ts"
        | "zrtc_config" | "zrtcConfig" | "extendData" | "callSetting" | "content"
        | "session" | "sessId" | "token" | "codec" | "name" | "payload" | "frmPtime"
        | "dynamicFptime" | "srtpMode" | "srtpKey" | "srtp_key" | "masterKey"
        | "encKey" | "enc" | "srtp" | "encryption" | "key" | "serverResult" | "rtt"
        | "rtp" | "rtcp" | "rtpAddress" | "rtcpAddress" | "rtpIP" | "rtcpIP"
        | "servers" | "serverAddr" | "rtpaddr" | "rtcpaddr" | "rtpIPv6" | "rtcpIPv6"
        | "status" | "maxFT" | "platform" | "packetMode" | "gccMode" | "gccAudio" | "gccSVLR" | "spTcp"
        | "tpType" | "negoVidQual" | "supportCallBusy" | "video" | "audio" | "p2p"
        | "extraInfo" | "type" | "id" | "newZrtc" | "numServers" | "recv" => key,
        _ => "_",
    }
}

pub(super) fn safe_offer_path(path: &str) -> String {
    path.split('.').map(|part| {
        let key = part.trim_end_matches("[]");
        format!("{}{}", safe_offer_key(key), &part[key.len()..])
    }).collect::<Vec<_>>().join(".")
}

fn srtp_probe_source(value: &str) -> bool {
    matches!(value, "alloc" | "explicit" | "session_alloc" | "session_relay")
}

fn safe_srtp_key_token(value: &str) -> bool {
    if value == "-" {
        return true;
    }
    if value.is_empty() || value.len() > 48 {
        return false;
    }
    let mut count = 0usize;
    for part in value.split(',') {
        count += 1;
        if count > 4 || part.is_empty() || part.len() > 15 {
            return false;
        }
        if !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return false;
        }
        let has_upper = part.bytes().any(|b| b.is_ascii_uppercase());
        let has_lower = part.bytes().any(|b| b.is_ascii_lowercase());
        let has_digit = part.bytes().any(|b| b.is_ascii_digit());
        if has_upper && (has_lower || has_digit) {
            return false;
        }
        if part.len() >= 9 && part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn is_ascii_digits(value: &str, min_len: usize, max_len: usize) -> bool {
    value.len() >= min_len && value.len() <= max_len && value.bytes().all(|b| b.is_ascii_digit())
}

fn is_lower_hex_bytes(value: &str, min_bytes: usize, max_bytes: usize) -> bool {
    value.len() >= min_bytes * 2
        && value.len() <= max_bytes * 2
        && value.len() % 2 == 0
        && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn safe_fwd_token(value: &str) -> bool {
    if value == "-" {
        return true;
    }
    if value.is_empty() || value.len() > 1536 {
        return false;
    }
    let mut count = 0usize;
    for entry in value.split(',') {
        count += 1;
        if count > 16 || entry.is_empty() {
            return false;
        }
        let mut parts = entry.split(':');
        let (Some(k_part), Some(n_part), Some(b_part), Some(c_part), Some(t_part), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return false;
        };
        let Some(k_rest) = k_part.strip_prefix('k') else {
            return false;
        };
        if !is_ascii_digits(k_rest, 1, 5) || k_rest.parse::<u16>().is_err() {
            return false;
        }
        let Some(n_rest) = n_part.strip_prefix('n') else {
            return false;
        };
        if !is_ascii_digits(n_rest, 1, 5) {
            return false;
        }
        let Some(b_rest) = b_part.strip_prefix('b') else {
            return false;
        };
        if b_rest != "-" && !is_lower_hex_bytes(b_rest, 1, 28) {
            return false;
        }
        let Some(c_rest) = c_part.strip_prefix('c') else {
            return false;
        };
        if !is_ascii_digits(c_rest, 1, 8) {
            return false;
        }
        let Some(t_rest) = t_part.strip_prefix('t') else {
            return false;
        };
        if !is_ascii_digits(t_rest, 1, 8) {
            return false;
        }
    }
    count >= 1
}

fn safe_unk_token(value: &str) -> bool {
    if value == "-" {
        return true;
    }
    if value.is_empty() || value.len() > 512 {
        return false;
    }
    let Some((hist, sigs)) = value.split_once(';') else {
        return false;
    };
    if hist.is_empty() || sigs.is_empty() || sigs.contains(';') {
        return false;
    }
    let mut hist_count = 0usize;
    for part in hist.split(',') {
        hist_count += 1;
        if hist_count > 8 || part.is_empty() {
            return false;
        }
        let Some((b0, cnt)) = part.split_once(':') else {
            return false;
        };
        if !is_ascii_digits(b0, 1, 3) || b0.parse::<u8>().is_err() {
            return false;
        }
        if !is_ascii_digits(cnt, 1, 8) {
            return false;
        }
    }
    let mut sig_count = 0usize;
    for entry in sigs.split(',') {
        sig_count += 1;
        if sig_count > 8 || entry.is_empty() {
            return false;
        }
        let mut parts = entry.split(':');
        let (Some(t_part), Some(n_part), Some(b_part), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let Some(t_rest) = t_part.strip_prefix('t') else {
            return false;
        };
        if !is_ascii_digits(t_rest, 1, 3) || t_rest.parse::<u8>().is_err() {
            return false;
        }
        let Some(n_rest) = n_part.strip_prefix('n') else {
            return false;
        };
        if !is_ascii_digits(n_rest, 1, 5) {
            return false;
        }
        let Some(b_rest) = b_part.strip_prefix('b') else {
            return false;
        };
        if !is_lower_hex_bytes(b_rest, 1, 16) {
            return false;
        }
    }
    hist_count >= 1 && sig_count >= 1
}

pub fn sanitize_detail(detail: &str) -> String {
    let normalized: String = detail
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut out = Vec::new();
    for tok in normalized.split_whitespace() {
        if tok.contains("://") {
            out.push("<url>".to_owned());
            continue;
        }
        if let Some((k, v)) = tok.split_once('=') {
            let low = k.to_ascii_lowercase();
            if low == "web_call_identity" {
                out.push(format!("{k}={}", if matches!(v, "pc" | "web" | "mobile") { v } else { "<an>" }));
            } else if low == "web_call_kick_suspect" {
                out.push(format!("{k}={}", if v == "true" { v } else { "<an>" }));
            } else if matches!(low.as_str(), "sent_at" | "kick_at" | "elapsed_ms" | "client_type" | "client_version" | "upstream_code" | "ws_code") {
                let valid = !v.is_empty() && v.len() <= 24 && v.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-'));
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "path" {
                out.push(format!("{k}={}", sanitize_path(v)));
            } else if low.len() >= 2 && low.len() <= 3 && low.starts_with('r') && low[1..].bytes().all(|b| b.is_ascii_digit()) {
                // Ghi vết từng relay trong dead_media: «rN=<4|6><j|-><init>/<type02>/<nhận>» — chỉ số đếm, không địa chỉ.
                let valid = v.len() <= 24 && {
                    let b = v.as_bytes();
                    b.len() >= 7 && matches!(b[0], b'4' | b'6') && matches!(b[1], b'j' | b'-')
                        && v[2..].split('/').count() == 3 && v[2..].split('/').all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
                };
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if matches!(
                low.as_str(),
                "call_id"
                    | "by_call_id"
                    | "replaced_call_id"
                    | "active_call_id"
                    | "requested_call_id"
                    | "code"
                    | "status"
                    | "http_status"
                    | "step"
                    | "ms"
                    | "cmd"
                    | "sub"
                    | "delay_ms"
                    | "wait_ms"
                    | "timeout_ms"
                    | "min_ring_ms"
                    | "relays"
                    | "backups"
                    | "count"
                    | "session_len"
                    | "call_type"
                    | "type_request"
                    | "answer_mode"
                    | "retry"
                    | "order"
                    | "index"
                    | "duration"
                    | "rx"
                    | "tx"
                    | "delay_s"
                    | "age_s"
                    | "from_id"
                    | "to_id"
                    | "probe_tx"
                    | "setup_init_tx"
                    | "send_errors"
                    | "type02_rx"
                    | "unknown_rx"
                    | "recv_errors"
                    | "rx_total"
                    | "ping_reply_rx"
                    | "ws_cmd"
                    | "server_result_cnt"
                    | "rtp_rx"
                    | "rtp_tx"
                    | "rtp_rx_dropped"
                    | "rtp_rx_ssrc_mismatch"
                    | "rtp_rx_srtp_fail"
                    | "srtp_fail_len"
                    | "srtp_fail_b0"
                    | "srtp_fail_pt"
                    | "pt"
                    | "srtp_fail_hdr"
                    | "rtcp_rx"
                    | "rtcp_tx"
                    | "video_rx"
                    | "video_bad"
                    | "packets"
                    | "alt_join_tx"
                    | "relay_selected_idx"
                    | "selected_idx"
                    | "joined"
                    | "platform"
                    | "packet_mode"
                    | "gcc_mode"
                    | "gcc_audio"
                    | "gcc_svlr"
                    | "sp_tcp"
                    | "tp_type"
                    | "codec_pt"
                    | "codec_rate"
                    | "codec_ch"
                    | "codec_ptime"
                    | "extend_servers"
                    | "codec_len"
                    | "relay_switched"
                    | "uptime_s"
                    | "calls_seen"
                    | "ws_up_s"
                    | "ws_hb"
                    | "ws_reconnects"
                    | "ctrl_polls"
                    | "msg_polls"
                    | "keepalive_ok"
                    | "login_refresh"
                    | "last_event_ago"
                    | "silent_s"
                    | "silent_limit_s"
                    | "cooldown_s"
                    | "cooldown_rem_s"
                    | "video_w"
                    | "video_h"
                    | "ready_state"
                    | "frames_sent"
                    | "w"
                    | "h"
                    | "fps"
                    | "kbps"
                    | "video_tx"
                    | "video_frames_tx"
                    | "video_keyframes_tx"
                    | "rtcp_blocks"
                    | "rtcp_loss"
                    | "rtcp_nack"
                    | "rtcp_pli"
                    | "rtcp_jitter"
                    | "level"
                    | "pli_restarts"
                    | "nguoi_xem"
            ) {
                let valid = v.len() <= 20
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'>'));
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if matches!(low.as_str(), "raw_keys" | "ext_keys" | "extend_keys") {
                let valid = v == "-"
                    || (!v.is_empty()
                        && v.len() <= if low == "extend_keys" { 512 } else { 120 }
                        && v.split(',').all(|part| {
                            !part.is_empty()
                                && part.len() <= 128
                                && part.bytes().all(|b| {
                                    b.is_ascii_alphanumeric()
                                        || matches!(b, b'_' | b'-' | b'.' | b'[' | b']')
                                })
                        }));
                out.push(format!("{k}={}", if valid {
                    if v == "-" { v.to_owned() } else {
                        v.split(',').map(safe_offer_path).collect::<Vec<_>>().join(",")
                    }
                } else { "<an>".into() }));
            } else if low == "mode_src" {
                let valid = v == "-"
                    || (!v.is_empty()
                        && v.len() <= 128
                        && v.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'[' | b']')
                        }));
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "mode" {
                out.push(format!("{k}={}", if matches!(v, "0" | "1" | "none" | "on" | "off" | "passthrough" | "transcode") { v } else { "<an>" }));
            } else if low == "key_src" {
                let valid = matches!(v, "alloc" | "explicit" | "session_alloc" | "session_relay"
                    | "none" | "session" | "forced" | "srtp_off" | "alloc_key" | "event_key");
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "tried" {
                let valid = v.split(',').take(5).count() <= 4 && v.split(',').all(srtp_probe_source);
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "ok" {
                let valid = srtp_probe_source(v) || matches!(v, "none" | "true" | "false" | "0" | "1" | "-");
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "srtp_key_src" {
                let valid = safe_srtp_key_token(v);
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "srtp_key_probe" {
                let valid = safe_srtp_key_token(v)
                    || v.strip_prefix("ok=").is_some_and(|rest| {
                        srtp_probe_source(rest) || matches!(rest, "true" | "false" | "none")
                    });
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "srtp_key_probe_ok" {
                let valid = srtp_probe_source(v)
                    || matches!(v, "none" | "true" | "false" | "0" | "1" | "-");
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "srtp_key_probe_packets" {
                let valid = v == "-"
                    || (!v.is_empty()
                        && v.len() <= 8
                        && v.bytes().all(|b| b.is_ascii_digit()));
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "fwd" {
                let valid = safe_fwd_token(v);
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "unk" {
                let valid = safe_unk_token(v);
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if matches!(low.as_str(), "k" | "n" | "t") {
                let valid = !v.is_empty() && v.len() <= 8 && v.bytes().all(|b| b.is_ascii_digit());
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "b" {
                let valid = v == "-" || is_lower_hex_bytes(v, 1, 28);
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "keys" {
                let valid = v == "-"
                    || (!v.is_empty()
                        && v.len() <= 1400
                        && v.split(',').take(61).count() <= 60
                        && v.split(',').all(|part| {
                            !part.is_empty()
                                && part.len() <= 128
                                && part.bytes().all(|b| {
                                    b.is_ascii_alphanumeric()
                                        || matches!(b, b'_' | b'-' | b'.' | b'[' | b']')
                                })
                        }));
                out.push(format!("{k}={}", if valid {
                    if v == "-" { v.to_owned() } else {
                        v.split(',').map(safe_offer_path).collect::<Vec<_>>().join(",")
                    }
                } else { "<an>".into() }));
            } else if low == "sid8" {
                // Hash rut gon cua session (8 hex) — du de doi chieu, khong phai session that.
                let valid = v.len() == 8 && v.bytes().all(|b| b.is_ascii_hexdigit());
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if low == "codec_name" {
                let valid = !v.is_empty()
                    && v.len() <= 24
                    && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/');
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if matches!(
                low.as_str(),
                "cam_stage" | "audio_stage" | "scope" | "secure_ctx" | "desktop" | "encode_mode" | "platform_type"
            ) {
                let valid = !v.is_empty()
                    && v.len() <= 40
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if matches!(low.as_str(), "err_name" | "cam_detail" | "audio_detail") {
                let clean = sanitize_bare_value(v);
                let valid = !clean.is_empty()
                    && clean.len() <= 40
                    && (clean == "<an>"
                        || clean == "<local>"
                        || clean
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')));
                out.push(format!("{k}={}", if valid { clean } else { "<an>".into() }));
            } else if low == "caller" {
                // NHÃN loại người gọi API (không phải bí mật): chỉ nhận đúng các nhãn đã biết, còn lại che.
                out.push(format!("{k}={}", if matches!(v, "none" | "bearer" | "cookie" | "ingress" | "ha" | "unknown") { v } else { "<an>" }));
            } else if matches!(low.as_str(), "reason" | "err" | "warning" | "start_error") {
                if low == "reason" && v == "-" {
                    out.push(format!("{k}=-"));
                } else {
                    out.push(format!("{k}={}", safe_reason(v)));
                }
            } else if low == "local_bind" {
                let clean_bind = if v == "-" {
                    "-".into()
                } else if let Ok(sa) = v.parse::<SocketAddr>() {
                    if sa.ip().is_unspecified() && sa.port() != 0 {
                        sa.to_string()
                    } else {
                        "<local>".into()
                    }
                } else {
                    "<local>".into()
                };
                out.push(format!("{k}={clean_bind}"));
            } else if low == "relay_addr_family" {
                let valid = v == "-"
                    || (!v.is_empty()
                        && v.len() <= 36
                        && v.split(',').all(|part| matches!(part, "v4" | "v6")));
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if matches!(low.as_str(), "bind_error" | "last_send_error" | "last_recv_error") {
                let os_err = v
                    .strip_prefix("os_error_")
                    .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()));
                let alpha_words = !v.is_empty()
                    && v.len() <= 36
                    && v.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_');
                let known_msg = matches!(v, "type-02_from_unlisted_relay" | "type-02_rejected_by_parser");
                out.push(format!("{k}={}", if os_err || alpha_words || known_msg { v } else { "<an>" }));
            } else if matches!(
                low.as_str(),
                "has_key"
                    | "has_srtp"
                    | "srtp_mode"
                    | "srtp_wired"
                    | "srtp_fail_reason"
                    | "srtp_fail_tag32"
                    | "srtp_fail_plain_opus"
                    | "result"
                    | "has_session"
                    | "has_token"
                    | "has_relay"
                    | "has_event_relay"
                    | "has_alloc_relay"
                    | "has_local_session"
                    | "has_peer_session"
                    | "has_codec"
                    | "has_rtp"
                    | "has_camera"
                    | "has_audio"
                    | "has_json"
                    | "caller"
                    | "source"
                    | "role"
                    | "via"
                    | "already"
                    | "hold"
                    | "early"
                    | "sync"
                    | "async"
                    | "skipped"
                    | "aborted"
                    | "acquired"
                    | "connected"
                    | "available"
                    | "enabled"
                    | "accept"
                    | "rejected"
                    | "request_sent"
                    | "auto_mic"
                    | "peer_video"
                    | "local_camera"
                    | "on"
                    | "direction"
                    | "elapsed"
                    | "action"
                    | "target"
                    | "op"
                    | "from"
                    | "to"
                    | "after"
                    | "event"
                    | "act"
                    | "rule"
                    | "profile"
                    | "kind"
                    | "stream"
                    | "layer"
                    | "next_role"
                    | "signal"
                    | "outcome"
                    | "prev_status"
                    | "call_status"
                    | "current_status"
                    | "has_uid_to"
                    | "has_uid_from"
                    | "has_explicit_key"
                    | "has_p2p"
                    | "local_src"
                    | "peer_src"
                    | "local_match"
                    | "peer_match"
                    | "first_via"
                    | "same_raw"
                    | "same_rtp"
                    | "same_sess"
                    | "same_srtp"
                    | "same_uid"
                    | "same_batch"
                    | "event_kind"
                    | "unsupported"
                    | "ignored"
                    | "parsed"
                    | "step_changed"
                    | "media_ready"
                    | "contacts_ready"
                    | "ws_state"
                    | "cooldown_bypass"
                    | "backfill_done"
            ) {
                out.push(format!("{k}={}", sanitize_bare_value(v)));
            } else if matches!(
                low.as_str(),
                "video_rx"
                    | "video_assembled_rx"
                    | "video_frames_rx"
                    | "video_keyframes_rx"
                    | "video_dropped_rx"
                    | "video_damaged_rx"
                    | "video_bad_rx"
                    | "video_seq_lost"
                    | "video_reordered_rx"
                    | "video_late_rx"
                    | "video_pli_tx"
                    | "video_nack_tx"
                    | "video_nack_rx"
                    | "video_rtx_hit"
                    | "nack_supported"
                    | "audio_plc_frames"
                    | "audio_fec_frames"
                    | "jitter_target_ms"
                    | "jitter_dropped_late"
                    | "jitter_reordered"
                    | "mic_chunks_rx"
                    | "mic_late_60ms"
                    | "mic_gap_samples"
                    | "mic_queue_depth"
                    | "mic_dropped"
                    | "mic_skipped"
                    | "mic_recoveries"
                    | "mic_chunk_ms"
                    | "mic_chunks_sent"
                    | "mic_dropped_local"
                    | "mic_rtt_ms"
                    | "spk_buf_ms"
                    | "spk_target_ms"
                    | "spk_underruns"
                    | "spk_silence_ms"
                    | "spk_plc_ms"
                    | "spk_dropped_late"
                    | "spk_rate_milli"
                    | "video_decoded"
                    | "decode_fps_milli"
                    | "decode_errors"
                    | "stdout_bytes"
                    | "stdin_frames"
                    | "stall_ms"
                    | "restarts"
                    | "video_rtx_tx"
                    | "video_encoder_restarts"
                    | "pli_to_idr_ms"
                    | "bwe_kbps"
                    | "twcc_rx_fb"
                    | "rtt_ms"
                    | "video_suspended"
                    | "aec_erle_db"
            ) {
                out.push(format!("{k}={}", sanitize_bare_value(v)));
            } else if matches!(
                low.as_str(),
                "relay" | "rtp" | "rtcp" | "selected" | "next_rtp" | "addr" | "server" | "ip"
            ) {
                let clean_addr = if v == "-" { "-".into() } else { safe_relay_addr(v) };
                out.push(format!("{k}={clean_addr}"));
            } else if matches!(
                low.as_str(),
                "peer" | "caller_name" | "phone" | "phonenum" | "name" | "callee" | "thread" | "uid" | "caller_id" | "callee_id"
            ) {
                let masked = if v == "-" || v.contains("***") {
                    v.to_owned()
                } else {
                    mask_middle(v)
                };
                out.push(format!("{k}={masked}"));
            } else if low == "ffmpeg_stderr" {
                let valid = v == "-"
                    || (!v.is_empty()
                        && v.len() <= 120
                        && !v.contains("://")
                        && !v.contains('/')
                        && !v.contains('\\')
                        && v.bytes().all(|b| {
                            b.is_ascii_alphanumeric()
                                || matches!(b, b'_' | b'-' | b'.' | b':' | b',' | b'+' | b'(' | b')')
                        }));
                out.push(format!("{k}={}", if valid { v } else { "<an>" }));
            } else if [
                "srtp", "key", "token", "sess", "cookie", "zpw", "imei", "device", "secret",
                "pass", "auth", "bearer", "pin", "hash", "url", "msg", "content", "body", "text",
                "sig",
            ]
            .iter()
            .any(|needle| low.contains(needle))
            {
                out.push(format!("{k}=<an>"));
            } else {
                out.push(format!("{k}={}", sanitize_bare_value(v)));
            }
        } else {
            out.push(sanitize_bare_value(tok));
        }
    }
    out.join(" ").chars().take(MAX_DETAIL_CHARS).collect()
}

fn extract_loi_reason(clean: &str, stage: &str) -> String {
    for tok in clean.split_whitespace() {
        if let Some(val) = tok.strip_prefix("reason=") {
            return safe_reason(val);
        }
    }
    if clean.split_whitespace().any(|t| t == "code=-101" || t == "err=zalo_answer_-101") {
        return "zalo_answer_-101".into();
    }
    for tok in clean.split_whitespace() {
        if let Some(val) = tok.strip_prefix("err=") {
            return safe_reason(val);
        }
    }
    safe_reason(stage)
}

fn is_bad(entry: &CallEntry) -> bool {
    entry.status == "error"
        || entry.detail.contains("timeout")
        || entry.detail.contains("dead_media")
        || entry.detail.contains("fail")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn relay_detail_tokens_survive_sanitize() {
        assert_eq!(sanitize_detail("r0=4j34/21/591 r9=6-2/0/0 r1=4j1.2.3.4/1/1"), "r0=4j34/21/591 r9=6-2/0/0 r1=<an>");
    }

    #[test]
    fn p0_answer_payload_stages_and_tokens_survive_sanitize_without_secrets() {
        let detail = "platform=2 platform_type=number packet_mode=2 srtp_mode=1 gcc_mode=1 gcc_audio=1 gcc_svlr=1 sp_tcp=0 tp_type=0 relays=1 rtp=8.8.8.8:4200 codec_name=opus/16000/1 codec_pt=112 codec_rate=16000 codec_ch=1 codec_ptime=20 sid8=abcdef12 extend_keys=callType,gccMode,serverAddr selected_idx=0 joined=1 extend_servers=1 codec_len=79";
        assert_eq!(sanitize_detail(detail), detail);
        assert_eq!(sanitize_detail("platform=- platform_type=absent"), "platform=- platform_type=absent");
        assert_eq!(
            sanitize_detail("session=synthetic-session-value sid8=abcdef12 rtp=127.0.0.1:4400"),
            "session=<an> sid8=abcdef12 rtp=<local>"
        );
        assert_eq!(sanitize_detail("sid8=not-hex!"), "sid8=<an>");
        assert_eq!(sanitize_detail("codec_name=opus/16000/1;rm"), "codec_name=<an>");
        let root = Fixture::new();
        let trace = CallTrace::new(&root.0);
        for stage in ["answer_payload", "codec_negotiated", "crypto_mode", "relay_registration"] {
            trace.note(2911, stage, "platform=2 sid8=abcdef12");
        }
        let body = trace.read("2911").unwrap();
        for stage in ["answer_payload", "codec_negotiated", "crypto_mode", "relay_registration"] {
            assert!(body.contains(&format!("stage={stage}")), "thieu stage {stage} trong:\n{body}");
        }
        assert!(!body.contains("stage=update"), "stage moi phai duoc nhan dien, khong roi ve update:\n{body}");
    }

    #[test]
    fn note_formats_whitelists_stages_masks_secrets_and_rotates_chung() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 512);
        let store = CallStore::default();

        trace.note(
            501,
            "answer11303",
            "srtpKey=FAKE_SRTP_SECRET_0001 imei=86123456789012345 token=synth-token-1234567890 cookie=zpw_sek=secret \
             peer=Nguyen_Van_Bi_Mat phone=0901234567 rtp=127.0.0.1:4400 rtcp=192.168.1.5:4200 server=8.8.8.8:4200",
        );
        trace.note(501, "stage_la_khong_hop_le", "code=-101");
        trace.note(501, "answer_result", "code=-101 ok=false warning=zalo_answer_-101");
        trace.note(501, "error", "from=answer11303 code=-101 reason=zalo_answer_-101");

        let body = trace.read("501").unwrap();
        assert!(body.contains("stage=answer11303"));
        assert!(body.contains("stage=update code=-101"));
        assert!(body.contains("stage=answer_result code=-101"));
        assert!(body.contains("stage=error"));
        assert!(body.contains("server=8.8.8.8:4200"));
        assert!(body.contains("rtp=<local>"));
        assert!(body.contains("rtcp=<local>"));
        for secret in [
            "FAKE_SRTP_SECRET_0001",
            "86123456789012345",
            "synth-token-1234567890",
            "zpw_sek=secret",
            "Nguyen_Van_Bi_Mat",
            "0901234567",
            "127.0.0.1:4400",
            "192.168.1.5:4200",
        ] {
            assert!(!body.contains(secret), "leaked secret: {secret} in {body}");
        }
        assert_eq!(
            fs::read_to_string(root.0.join("calltrace/501.loi")).unwrap().trim(),
            "zalo_answer_-101"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(root.0.join("calltrace/501.log"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        for idx in 0..12 {
            trace.note_general(
                "rest_call",
                &format!("caller=bearer path=/api/call/answer?token=secret http_status=401 step={idx}"),
            );
        }
        let chung_path = root.0.join("calltrace/_chung.log");
        let chung_bytes = fs::read(&chung_path).unwrap();
        assert!(chung_bytes.len() <= 512);
        let chung_text = String::from_utf8(chung_bytes).unwrap();
        assert!(chung_text.contains("step=11"));
        assert!(!chung_text.contains("step=0"));
        assert!(!chung_text.contains("token=secret"));

        let listed = trace.list(&store);
        let ids: Vec<_> = listed
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["call_id"].as_str())
            .collect();
        assert!(ids.contains(&"501"));
        assert!(ids.contains(&"_chung"));

        assert!(trace.read("0").is_none());
        assert!(trace.read("+501").is_none());
        assert!(trace.read("../501").is_none());
        assert!(trace.read("not-an-id").is_none());
    }

    #[test]
    fn note_only_calls_are_pruned_and_do_not_leak_started_state() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 65536);
        for id in 1..=20u32 {
            trace.note(id, "incoming_request", "ignored=true");
        }
        let log_count = fs::read_dir(root.0.join("calltrace"))
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("log"))
            .count();
        assert!(log_count <= 2, "expected <= 2 .log files, got {log_count}");
        assert!(trace.state.lock().unwrap().started.len() <= 2);
    }

    #[test]
    fn five_good_calls_and_late_note_keep_newest_trace() {
        let root = Fixture::new();
        assert_eq!(KEEP_GOOD, 30);
        let trace = CallTrace::with_limits(&root.0, 3, 5, 65536);
        for id in 1..=5u32 {
            trace.note(id, "incoming_request", "answered=true");
            set_age(&root.0.join(format!("calltrace/{id}.log")), 60 * u64::from(6 - id));
        }
        assert!(trace.read("1").is_none(), "oldest call should have been pruned");
        assert!(trace.read("2").is_none(), "second-oldest call should have been pruned");
        let newest = trace.read("5").unwrap();
        trace.note(1, "update", "via=ctrl_poll command=409");
        assert!(!root.0.join("calltrace/1.log").exists(), "late note must not recreate the pruned trace");
        for id in 3..=5u32 {
            assert!(trace.read(&id.to_string()).is_some(), "missing good call {id}");
        }
        assert!(newest.contains("stage=incoming_request"));
        assert_eq!(trace.read("5").as_deref(), Some(newest.as_str()));
    }

    #[test]
    fn late_note_does_not_recreate_a_pruned_call_trace() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 1, 5, 65536);
        trace.note(1, "incoming_request", "answered=true");
        set_age(&root.0.join("calltrace/1.log"), 60);
        trace.note(2, "incoming_request", "answered=true");
        let old_path = root.0.join("calltrace/1.log");
        assert!(!old_path.exists(), "oldest call should have been pruned");
        trace.note(1, "update", "via=ctrl_poll command=409");
        assert!(!old_path.exists(), "late note must not recreate the pruned trace");
        assert!(trace.read("2").unwrap().contains("stage=incoming_request"));
    }

    fn set_age(path: &Path, secs: u64) {
        fs::File::options().write(true).open(path).unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(secs)).unwrap();
    }

    /// Quá trần TỔNG byte ⇒ prune còn ≤ trần, tệp MỚI NHẤT còn lại, tệp cũ nhất bị xóa (kể cả `.loi` đi kèm).
    #[test]
    fn prune_keeps_total_bytes_under_cap_and_newest_files() {
        let root = Fixture::new();
        let mut trace = CallTrace::with_limits(&root.0, 100, 100, 65536);
        trace.max_total = 3500;
        let dir = root.0.join("calltrace");
        storage::private_dir(&dir).unwrap();
        for id in 1..=10u32 {
            let path = dir.join(format!("{id}.log"));
            fs::write(&path, vec![b'x'; 1000]).unwrap();
            set_age(&path, 1000 - u64::from(id) * 10);
        }
        fs::write(dir.join("1.loi"), b"loi_cu\n").unwrap();
        trace.prune(&[]);
        let mut left: Vec<u32> = fs::read_dir(&dir).unwrap().flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("log"))
            .filter_map(|e| e.path().file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok()))
            .collect();
        left.sort_unstable();
        assert_eq!(left, vec![8, 9, 10], "trần 3500 B ⇒ giữ 3 tệp mới nhất");
        let total: u64 = left.iter().map(|id| fs::metadata(dir.join(format!("{id}.log"))).unwrap().len()).sum();
        assert!(total <= 3500);
        assert!(!dir.join("1.loi").exists(), "1.log bị xóa ⇒ .loi mồ côi cũng đi");
    }

    /// Quá tuổi bị xóa (trừ cuộc đang diễn ra); `.loi` mồ côi và tệp tạm `.zrs-*.tmp` quá hạn bị dọn, tệp tạm mới thì giữ.
    #[test]
    fn prune_removes_old_orphan_loi_and_stale_tmp_but_spares_active() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 100, 100, 65536);
        let dir = root.0.join("calltrace");
        storage::private_dir(&dir).unwrap();
        for name in ["3.log", "4.log", "5.log", "5.loi", "77.loi", ".zrs-old.tmp", ".zrs-new.tmp", "_chung.log"] {
            fs::write(dir.join(name), b"x\n").unwrap();
        }
        set_age(&dir.join(".zrs-old.tmp"), 7200);
        trace.prune(&[]);
        assert!(!dir.join("77.loi").exists(), ".loi không có .log ⇒ mồ côi");
        assert!(dir.join("5.log").exists() && dir.join("5.loi").exists());
        assert!(!dir.join(".zrs-old.tmp").exists() && dir.join(".zrs-new.tmp").exists());
        assert!(dir.join("_chung.log").exists(), "_chung do note_general tự xoay vòng, prune không đụng");
        trace.prune_at(&[4], SystemTime::now() + Duration::from_secs(40 * 86400));
        assert!(dir.join("4.log").exists(), "cuộc đang diễn ra không bị xóa dù quá tuổi");
        assert!(!dir.join("3.log").exists() && !dir.join("5.log").exists() && !dir.join("5.loi").exists());
    }

    /// Tập audio/video «đã ghi» không phình vô hạn: vượt ngưỡng thì chỉ giữ id còn trong `started`.
    #[test]
    fn logged_id_sets_are_trimmed_to_started_calls() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 65536);
        let mut st = trace.state.lock().unwrap();
        for id in 1..=100u32 { st.audio_in_logged.insert(id); st.video_in_logged.insert(id); }
        st.started.insert(5, (Instant::now(), false));
        trim_logged(&mut st);
        assert_eq!((st.audio_in_logged.len(), st.video_in_logged.len()), (1, 1));
        assert!(st.audio_in_logged.contains(&5) && st.video_in_logged.contains(&5));
    }

    #[test]
    fn append_respects_max_bytes_and_preserves_0600_mode() {
        let root = Fixture::new();
        let max = 256;
        let trace = CallTrace::with_limits(&root.0, 2, 5, max);

        for step in 0..20 {
            trace.note(701, "incoming_request", &format!("step={step}"));
        }
        let note_path = root.0.join("calltrace/701.log");
        let note_bytes = fs::read(&note_path).unwrap();
        assert!(!note_bytes.is_empty());
        assert!(note_bytes.len() <= max);
        assert!(String::from_utf8_lossy(&note_bytes).contains("step=0"));

        let mut entry = CallEntry {
            call_id: "702".into(),
            peer: "p".into(),
            thread_id: "t".into(),
            call_type: "audio".into(),
            direction: "in".into(),
            status: "incoming".into(),
            started_at: 0.0,
            ended_at: None,
            detail: String::new(),
            request_sent: None,
            request_detail: String::new(),
            answered_at: None,
            answer_source: String::new(),
            diag: json!({}),
            error_kind: String::new(),
        };
        for i in 0..20 {
            entry.status = if i == 19 { "ended".into() } else { "incoming".into() };
            trace.record(&entry, "incoming");
        }
        let record_path = root.0.join("calltrace/702.log");
        let record_bytes = fs::read(&record_path).unwrap();
        assert!(!record_bytes.is_empty());
        assert!(record_bytes.len() <= max);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in [&note_path, &record_path] {
                assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o600);
            }
        }

        for step in 0..20 {
            trace.note_general("rest_call", &format!("step={step}"));
        }
        let chung_path = root.0.join("calltrace/_chung.log");
        let chung_bytes = fs::read(&chung_path).unwrap();
        assert!(chung_bytes.len() <= max);
        let chung_text = String::from_utf8(chung_bytes).unwrap();
        assert!(chung_text.contains("step=19"));
        assert!(!chung_text.contains("step=0"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&chung_path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn sanitize_keeps_non_secret_call_shape_and_media_counters_while_masking_secrets() {
        let shape = sanitize_detail(
            "ws_cmd=601 has_uid_to=true has_uid_from=true srtp_mode=1 has_explicit_key=false \
             server_result_cnt=4 has_p2p=false raw_keys=act,callId,params ext_keys=callType,srtpMode \
             local_src=event peer_src=alloc local_match=false peer_match=true key_src=session \
             first_via=ws same_raw=false same_rtp=true same_sess=false same_srtp=true same_uid=false",
        );
        for expected in [
            "ws_cmd=601",
            "has_uid_to=true",
            "has_explicit_key=false",
            "raw_keys=act,callId,params",
            "ext_keys=callType,srtpMode",
            "local_src=event",
            "peer_src=alloc",
            "local_match=false",
            "key_src=session",
            "first_via=ws",
            "same_sess=false",
        ] {
            assert!(shape.contains(expected), "missing `{expected}` in `{shape}`");
        }

        let counters_and_secrets = sanitize_detail(
            "rx_total=12 rtp_rx=0 rtp_tx=388 rtp_rx_dropped=3 rtp_rx_ssrc_mismatch=2 rtp_rx_srtp_fail=3 \
             rtcp_rx=1 rtcp_tx=5 video_rx=0 video_bad=4 alt_join_tx=1 relay_selected_idx=0 relay_switched=0 \
             srtpKey=FAKE_SECRET session=super-secret-token-value-12345 token=tok-secret-12345 uid=900000000000001393",
        );
        for expected in [
            "rtp_rx_ssrc_mismatch=2",
            "rtp_rx_srtp_fail=3",
            "video_bad=4",
            "relay_selected_idx=0",
            "srtpKey=<an>",
            "session=<an>",
            "token=<an>",
            "uid=90***93",
        ] {
            assert!(
                counters_and_secrets.contains(expected),
                "missing `{expected}` in `{counters_and_secrets}`"
            );
        }
        for secret in ["FAKE_SECRET", "super-secret-token-value", "tok-secret-12345", "900000000000001393"] {
            assert!(!counters_and_secrets.contains(secret), "leaked `{secret}` in `{counters_and_secrets}`");
        }
    }

    #[test]
    fn sanitize_keeps_startup_readiness_fields_without_truncating_incoming_or_dead_media() {
        let incoming_raw = "via=ws call_type=video peer=Ng***et has_rtp=true rtp=8.8.8.8:4200 has_session=true session_len=154 ws_cmd=601 has_uid_to=true has_uid_from=true srtp_mode=1 has_explicit_key=false server_result_cnt=4 has_p2p=true raw_keys=callId,codec,params,rtcpAddress,rtpAddress,session,status,ts,uidFrom,uidN ext_keys=callType,gccAudio,gccMode,gccSVLR,maxFT,negoVidQual,newZrtc,p2p,packetMode uptime_s=12 calls_seen=1 media_ready=true contacts_ready=false ws_state=connected ws_up_s=- ws_hb=0 ctrl_polls=0 msg_polls=0 keepalive_ok=0 login_refresh=0 backfill_done=false";
        let incoming = sanitize_detail(incoming_raw);
        assert!(incoming.len() > 420, "expected >420 chars, got {}", incoming.len());
        for expected in [
            "via=ws",
            "call_type=video",
            "peer=Ng***et",
            "rtp=8.8.8.8:4200",
            "raw_keys=callId,codec,params,rtcpAddress,rtpAddress,session,status,ts,uidFrom,uidN",
            "ext_keys=callType,gccAudio,gccMode,gccSVLR,maxFT,negoVidQual,newZrtc,p2p,packetMode",
            "uptime_s=12",
            "calls_seen=1",
            "media_ready=true",
            "contacts_ready=false",
            "ws_state=connected",
            "ws_up_s=-",
            "ws_hb=0",
            "ctrl_polls=0",
            "msg_polls=0",
            "keepalive_ok=0",
            "login_refresh=0",
            "backfill_done=false",
        ] {
            assert!(incoming.contains(expected), "missing `{expected}` in `{incoming}`");
        }
        assert!(incoming.ends_with("backfill_done=false"), "truncated incoming: `{incoming}`");

        let dead_media_raw = "direction=in reason=dead_media rx_total=0 rtp_rx=0 rtp_tx=388 rtp_rx_dropped=0 rtp_rx_ssrc_mismatch=0 rtp_rx_srtp_fail=0 rtcp_rx=0 rtcp_tx=16 video_rx=0 video_bad=0 type02_rx=1 ping_reply_rx=20 unknown_rx=0 setup_init_tx=1 alt_join_tx=0 relay_selected_idx=0 relay_switched=0 send_errors=0 recv_errors=0 uptime_s=20 calls_seen=1 media_ready=true contacts_ready=true ws_state=connected ws_up_s=19 ws_hb=0 ctrl_polls=1 msg_polls=1 keepalive_ok=1 login_refresh=0 backfill_done=true";
        let dead_media = sanitize_detail(dead_media_raw);
        assert!(dead_media.len() > 420, "expected >420 chars, got {}", dead_media.len());
        for expected in [
            "direction=in",
            "reason=dead_media",
            "rtp_tx=388",
            "ping_reply_rx=20",
            "setup_init_tx=1",
            "relay_selected_idx=0",
            "uptime_s=20",
            "calls_seen=1",
            "media_ready=true",
            "contacts_ready=true",
            "ws_state=connected",
            "ws_up_s=19",
            "ws_hb=0",
            "ctrl_polls=1",
            "msg_polls=1",
            "keepalive_ok=1",
            "login_refresh=0",
            "backfill_done=true",
        ] {
            assert!(dead_media.contains(expected), "missing `{expected}` in `{dead_media}`");
        }
        assert!(dead_media.ends_with("backfill_done=true"), "truncated dead_media: `{dead_media}`");

        let with_secrets = sanitize_detail(
            "uptime_s=12 calls_seen=1 media_ready=true contacts_ready=false ws_state=connected \
             ws_up_s=- ws_hb=0 ctrl_polls=0 msg_polls=0 keepalive_ok=0 login_refresh=0 backfill_done=false \
             srtpKey=FAKE_SECRET session=secret-session-val cookie=zpw_sek=secret token=secret-tok",
        );
        for expected in [
            "uptime_s=12",
            "calls_seen=1",
            "media_ready=true",
            "contacts_ready=false",
            "ws_state=connected",
            "ws_up_s=-",
            "ws_hb=0",
            "ctrl_polls=0",
            "msg_polls=0",
            "keepalive_ok=0",
            "login_refresh=0",
            "backfill_done=false",
            "srtpKey=<an>",
            "session=<an>",
            "cookie=<an>",
            "token=<an>",
        ] {
            assert!(with_secrets.contains(expected), "missing `{expected}` in `{with_secrets}`");
        }
        for secret in ["FAKE_SECRET", "secret-session-val", "zpw_sek", "secret-tok"] {
            assert!(!with_secrets.contains(secret), "leaked `{secret}` in `{with_secrets}`");
        }
    }

    #[test]
    fn client_cam_stage_fields_and_should_log_video_in_are_tracked_safely() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);

        assert!(!trace.should_log_video_in(0));
        assert!(trace.should_log_video_in(801));
        assert!(!trace.should_log_video_in(801));

        let disabled = CallTrace::with_limits(&root.0, 0, 5, 4096);
        assert!(!disabled.should_log_video_in(801));

        assert_eq!(safe_reason("khung_qua_lon"), "khung_qua_lon");
        assert_eq!(safe_reason("khung_khong_phai_jpeg"), "khung_khong_phai_jpeg");
        assert_eq!(safe_reason("khung_qua_nhanh"), "khung_qua_nhanh");

        trace.note(
            801,
            "client_cam",
            "caller=cookie cam_stage=get_media_err err_name=NotAllowedError video_w=640 video_h=480 \
             ready_state=4 frames_sent=12 http_status=200 desktop=macos_webkit secure_ctx=1 encode_mode=canvas",
        );
        trace.note(
            801,
            "client_cam",
            "cam_stage=bad/stage err_name=secret=leak cam_detail=too_long_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
             desktop=a:b video_w=640/480",
        );
        trace.note(
            801,
            "client_cam",
            "cam_detail=192.168.1.25 err_name=0912345678 cam_detail=abcd1234abcd1234abcd1234abcd1234",
        );

        let body = trace.read("801").unwrap();
        for expected in [
            "stage=client_cam",
            "caller=cookie",
            "cam_stage=get_media_err",
            "err_name=NotAllowedError",
            "video_w=640",
            "video_h=480",
            "ready_state=4",
            "frames_sent=12",
            "http_status=200",
            "desktop=macos_webkit",
            "secure_ctx=1",
            "encode_mode=canvas",
            "cam_stage=<an>",
            "err_name=<an>",
            "cam_detail=<an>",
            "cam_detail=<local>",
            "desktop=<an>",
            "video_w=<an>",
        ] {
            assert!(body.contains(expected), "missing `{expected}` in `{body}`");
        }
        assert!(!body.contains("bad/stage"));
        assert!(!body.contains("secret=leak"));
        assert!(!body.contains("too_long_"));
        assert!(!body.contains("192.168.1.25"));
        assert!(!body.contains("0912345678"));
        assert!(!body.contains("abcd1234abcd1234abcd1234abcd1234"));

        let ended = CallEntry {
            call_id: "801".into(),
            peer: "p".into(),
            thread_id: "t".into(),
            call_type: "video".into(),
            direction: "out".into(),
            status: "ended".into(),
            started_at: 0.0,
            ended_at: None,
            detail: String::new(),
            request_sent: None,
            request_detail: String::new(),
            answered_at: None,
            answer_source: String::new(),
            diag: json!({}),
            error_kind: String::new(),
        };
        trace.record(&ended, "ended");
        assert!(trace.should_log_video_in(801));
    }

    #[test]
    fn video_ffmpeg_missing_stage_and_reason_are_whitelisted() {
        assert_eq!(safe_stage("video_ffmpeg_missing"), "video_ffmpeg_missing");
        assert_eq!(safe_reason("video_ffmpeg_missing"), "video_ffmpeg_missing");
        assert_eq!(safe_reason("khong_tim_thay_ffmpeg"), "khong_tim_thay_ffmpeg");
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);
        trace.note(802, "video_ffmpeg_missing", "reason=khong_tim_thay_ffmpeg");
        let body = trace.read("802").unwrap();
        assert!(
            body.contains("stage=video_ffmpeg_missing reason=khong_tim_thay_ffmpeg"),
            "missing expected calltrace line in:\n{body}"
        );
    }

    #[test]
    fn video_source_stage_and_metrics_are_whitelisted_while_masking_secrets() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);
        trace.note(
            803,
            "video_source",
            "mode=passthrough w=1920 h=1080 fps=25 kbps=3400 video_tx=192 video_frames_tx=1 \
             video_keyframes_tx=1 rtcp_blocks=2 rtcp_loss=5 rtcp_nack=3 rtcp_pli=1 rtcp_jitter=420 \
             level=1 restarts=2 pli_restarts=1 rtsp://user:pass@10.0.0.1/cam",
        );
        let body = trace.read("803").unwrap();
        for expected in [
            "stage=video_source",
            "mode=passthrough",
            "w=1920",
            "h=1080",
            "fps=25",
            "kbps=3400",
            "video_tx=192",
            "video_frames_tx=1",
            "video_keyframes_tx=1",
            "rtcp_blocks=2",
            "rtcp_loss=5",
            "rtcp_nack=3",
            "rtcp_pli=1",
            "rtcp_jitter=420",
            "level=1",
            "restarts=2",
            "pli_restarts=1",
            "<url>",
        ] {
            assert!(body.contains(expected), "missing `{expected}` in:\n{body}");
        }
        trace.note(803, "video_source", "mode=transcode");
        assert!(trace.read("803").unwrap().contains("stage=video_source mode=transcode"));
        for secret in ["rtsp://", "user:pass", "10.0.0.1", "/cam"] {
            assert!(!body.contains(secret), "leaked `{secret}` in:\n{body}");
        }
        for video_reason in [
            "init",
            "fallback_transcode",
            "bwe_down",
            "bwe_up",
            "bwe_loss",
            "bwe_rtt",
            "bwe_overuse",
            "bwe_suspend",
            "bwe_resume",
            "adapt_down",
            "adapt_up",
        ] {
            assert_eq!(safe_reason(video_reason), video_reason);
        }
        assert_eq!(sanitize_detail("reason=-"), "reason=-");
        let target_line = "tier=720p reason=bwe_down target_tier=540p target_kbps=800 target_fps=24 target_level=9";
        assert_eq!(sanitize_detail(target_line), target_line);
    }

    #[test]
    fn video_receive_stage_and_numeric_metrics_are_whitelisted() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);
        trace.note(
            804,
            "video_receive",
            "video_rx=100 video_assembled_rx=20 video_frames_rx=18 video_keyframes_rx=2 \
             video_dropped_rx=3 video_damaged_rx=1 video_bad_rx=1 video_seq_lost=4 \
             video_reordered_rx=5 video_late_rx=6 video_pli_tx=2 video_nack_tx=0 \
             video_decoded=16 decode_fps_milli=15500 decode_errors=1",
        );
        let body = trace.read("804").unwrap();
        assert!(
            body.contains(
                "stage=video_receive video_rx=100 video_assembled_rx=20 video_frames_rx=18 video_keyframes_rx=2 video_dropped_rx=3 video_damaged_rx=1 video_bad_rx=1 video_seq_lost=4 video_reordered_rx=5 video_late_rx=6 video_pli_tx=2 video_nack_tx=0 video_decoded=16 decode_fps_milli=15500 decode_errors=1"
            ),
            "missing video receive metrics in:\n{body}"
        );
    }

    #[test]
    fn video_decode_stage_fields_and_reasons_are_whitelisted() {
        assert_eq!(safe_stage("video_decode"), "video_decode");
        assert_eq!(safe_reason("nguoi_xem"), "nguoi_xem");
        assert_eq!(safe_reason("chup_mot_lan"), "chup_mot_lan");
        assert_eq!(safe_reason("het_nguoi_xem"), "het_nguoi_xem");

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);
        trace.note(803, "video_decode", "mode=on on=true nguoi_xem=2 reason=nguoi_xem");
        trace.note(803, "video_decode", "mode=on on=true nguoi_xem=0 reason=chup_mot_lan");
        trace.note(803, "video_decode", "mode=off on=false nguoi_xem=0 reason=het_nguoi_xem");

        let body = trace.read("803").unwrap();
        for expected in [
            "stage=video_decode mode=on on=true nguoi_xem=2 reason=nguoi_xem",
            "stage=video_decode mode=on on=true nguoi_xem=0 reason=chup_mot_lan",
            "stage=video_decode mode=off on=false nguoi_xem=0 reason=het_nguoi_xem",
        ] {
            assert!(
                body.contains(expected),
                "missing expected calltrace line `{expected}` in:\n{body}"
            );
        }
    }

    #[test]
    fn m10_unsupported_codec_reason_is_whitelisted_in_calltrace() {
        assert_eq!(safe_reason("unsupported_codec"), "unsupported_codec");
        assert_eq!(
            sanitize_detail("ok=false reason=unsupported_codec"),
            "ok=false reason=unsupported_codec"
        );

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);
        trace.note(804, "codec_negotiated", "ok=false reason=unsupported_codec");
        trace.note(804, "error", "from=codec_negotiate reason=unsupported_codec");

        let body = trace.read("804").unwrap();
        assert!(
            body.contains("stage=codec_negotiated ok=false reason=unsupported_codec"),
            "missing codec_negotiated line in:\n{body}"
        );
        assert!(
            body.contains("stage=error from=codec_negotiate reason=unsupported_codec"),
            "missing error line in:\n{body}"
        );
    }

    #[test]
    fn sanitize_keeps_srtp_fail_diagnostics_while_masking_secrets() {
        let diag = "srtp_fail_reason=tag srtp_fail_len=46 srtp_fail_b0=144 srtp_fail_pt=112 srtp_fail_hdr=20 srtp_fail_tag32=true srtp_fail_plain_opus=false";
        let sanitized = sanitize_detail(&format!("{diag} srtpKey=FAKE_SECRET"));
        assert!(sanitized.contains(diag), "missing `{diag}` in `{sanitized}`");
        assert!(sanitized.contains("srtpKey=<an>"), "missing `srtpKey=<an>` in `{sanitized}`");
        assert!(!sanitized.contains("FAKE_SECRET"), "leaked secret in `{sanitized}`");
    }

    #[test]
    fn srtp_decision_offer_shape_and_srtp_auto_stages_and_fields_survive_sanitize() {
        for stage in ["srtp_decision", "offer_shape", "srtp_auto", "srtp_key_probe"] {
            assert_eq!(safe_stage(stage), stage);
        }

        let decision = "mode=none mode_src=params.zrtcConfig.callSetting.srtpMode key_src=session_alloc";
        assert_eq!(sanitize_detail(decision), decision);
        for val in ["0", "1", "none", "on", "off"] {
            assert_eq!(sanitize_detail(&format!("mode={val}")), format!("mode={val}"));
        }
        for val in ["alloc", "explicit", "session_alloc", "session_relay", "none", "session", "forced", "srtp_off", "alloc_key", "event_key"] {
            assert_eq!(sanitize_detail(&format!("key_src={val}")), format!("key_src={val}"));
        }
        assert_eq!(sanitize_detail("mode=alloc key_src=0"), "mode=<an> key_src=<an>");
        assert_eq!(sanitize_detail("keys=params.0901234567,params.session-secret-0123456789.codec"),
            "keys=params._,params._.codec");
        assert_eq!(sanitize_detail("raw_keys=act,0901234567 ext_keys=extendData,params.0901234567"),
            "raw_keys=act,_ ext_keys=extendData,params._");

        let shape = "keys=act,callId,params,params.extendData,params.extendData.serverResult[].rtp";
        assert_eq!(sanitize_detail(shape), shape);

        let auto = "result=plain packets=10";
        assert_eq!(sanitize_detail(auto), auto);
        let probe = "tried=alloc,explicit,session_relay,session_alloc ok=session_relay packets=3";
        assert_eq!(sanitize_detail(probe), probe);
        assert_eq!(sanitize_detail("tried=alloc,secret-session ok=secret-key packets=2"),
            "tried=<an> ok=<an> packets=2");

        let masked = sanitize_detail(
            "mode=none mode_src=params.zrtcConfig.callSetting.srtpMode key_src=session_alloc \
             srtpKey=FAKE_SRTP_SECRET_1234 session=super-secret-session-value-12345 \
             keys=bad/secret mode_src=bad/source result=srtp packets=10",
        );
        for expected in [
            "mode=none",
            "mode_src=params.zrtcConfig.callSetting.srtpMode",
            "key_src=session_alloc",
            "srtpKey=<an>",
            "session=<an>",
            "keys=<an>",
            "mode_src=<an>",
            "result=srtp",
            "packets=10",
        ] {
            assert!(masked.contains(expected), "missing `{expected}` in `{masked}`");
        }
        for secret in ["FAKE_SRTP_SECRET_1234", "super-secret-session-value-12345", "bad/secret", "bad/source"] {
            assert!(!masked.contains(secret), "leaked `{secret}` in `{masked}`");
        }

        let long_paths: Vec<String> = (0..60).map(|i| format!("params.data.codec{}", "[]".repeat(i % 2))).collect();
        let long_keys = format!("keys={}", long_paths.join(","));
        assert!(long_keys.len() > 768 && long_keys.len() <= 1536);
        assert_eq!(sanitize_detail(&long_keys), long_keys);

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 8192);
        trace.note(901, "srtp_decision", decision);
        trace.note(901, "offer_shape", shape);
        trace.note(901, "srtp_auto", auto);
        trace.note(901, "srtp_key_probe", probe);
        let body = trace.read("901").unwrap();
        assert!(body.contains(&format!("stage=srtp_decision {decision}")), "{body}");
        assert!(body.contains(&format!("stage=offer_shape {shape}")), "{body}");
        assert!(body.contains(&format!("stage=srtp_auto {auto}")), "{body}");
        assert!(body.contains(&format!("stage=srtp_key_probe {probe}")), "{body}");
    }

    #[test]
    fn srtp_fallback_stage_and_fields_survive_sanitize() {
        assert_eq!(safe_stage("srtp_fallback"), "srtp_fallback");

        let audio = "stream=audio from=srtp to=plain pt=113 packets=10";
        let video = "stream=video from=srtp to=plain pt=97 packets=10";
        assert_eq!(sanitize_detail(audio), audio);
        assert_eq!(sanitize_detail(video), video);

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);
        trace.note(902, "srtp_fallback", audio);
        trace.note(902, "srtp_fallback", video);
        let body = trace.read("902").unwrap();
        assert!(body.contains(&format!("stage=srtp_fallback {audio}")), "{body}");
        assert!(body.contains(&format!("stage=srtp_fallback {video}")), "{body}");
    }

    #[test]
    fn media_summary_srtp_key_metadata_survives_sanitize_while_masking_key_material() {
        let safe_summary = "srtp_key_src=explicit srtp_key_probe=ok=true packets=3 srtp_key_probe_ok=true srtp_key_probe_packets=3";
        assert_eq!(sanitize_detail(safe_summary), safe_summary);

        let safe_list = "srtp_key_src=- srtp_key_probe=alloc,explicit srtp_key_probe_ok=explicit srtp_key_probe_packets=-";
        assert_eq!(sanitize_detail(safe_list), safe_list);

        let masked = sanitize_detail(
            "srtp_key_src=MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY= \
             srtp_key_probe=ExplicitMasterKey16Salt14Bytes \
             srtp_key_probe=ok=MDEyMzQ1Njc4OWFiY2RlZg== \
             srtp_key_probe_ok=MDEyMzQ1Njc4OWFiY2RlZg== \
             srtp_key_probe_packets=090123456789 \
             srtp_key=explicit srtp_key_raw=explicit",
        );
        for expected in [
            "srtp_key_src=<an>",
            "srtp_key_probe=<an>",
            "srtp_key_probe_ok=<an>",
            "srtp_key_probe_packets=<an>",
            "srtp_key=<an>",
            "srtp_key_raw=<an>",
        ] {
            assert!(masked.contains(expected), "missing `{expected}` in `{masked}`");
        }
        for secret in [
            "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
            "ExplicitMasterKey16Salt14Bytes",
            "MDEyMzQ1Njc4OWFiY2RlZg==",
            "090123456789",
        ] {
            assert!(!masked.contains(secret), "leaked `{secret}` in `{masked}`");
        }
    }

    #[test]
    fn relay_forward_and_media_summary_fwd_unk_survive_sanitize_and_mask_unsafe() {
        for safe in [
            "k=32 n=29 b=090400000000000000 t=5",
            "k=41 n=20 b=- t=0",
            "k=10 n=56 b=00112233445566778899aabbccddeeff00112233445566778899aabb t=1",
            "k=11 n=16 b=0123456789012345 t=2",
            "fwd=- unk=-",
            "fwd=k32:n29:b090400000000000000:c3:t5,k41:n20:b-:c1:t0",
            "unk=9:3,128:1;t32:n29:b09040000,t41:n20:b0123456789abcdef",
        ] {
            assert_eq!(sanitize_detail(safe), safe, "safe detail modified: `{safe}`");
        }

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 8192);
        trace.note(902, "relay_forward", "k=40 n=25 b=0102030405 t=12");
        let body = trace.read("902").unwrap();
        assert!(
            body.contains("stage=relay_forward k=40 n=25 b=0102030405 t=12"),
            "{body}"
        );

        let too_many_fwd = (1..=17)
            .map(|i| format!("k{i}:n10:b0102:c1:t1"))
            .collect::<Vec<_>>()
            .join(",");
        let too_many_unk_hist = format!(
            "{};t1:n10:b0102",
            (1..=9).map(|i| format!("{i}:1")).collect::<Vec<_>>().join(",")
        );
        let too_many_unk_sigs = format!(
            "1:2;{}",
            (1..=9)
                .map(|i| format!("t{i}:n10:b0102"))
                .collect::<Vec<_>>()
                .join(",")
        );
        let hex29 = "00".repeat(29);
        let fwd_too_many = format!("fwd={too_many_fwd}");
        let unk_too_many_hist = format!("unk={too_many_unk_hist}");
        let unk_too_many_sigs = format!("unk={too_many_unk_sigs}");
        let fwd_hex29 = format!("fwd=k32:n29:b{hex29}:c1:t5");

        let unsafe_cases = [
            ("b=AABBCC", "b=<an>", "AABBCC"),
            ("b=abc", "b=<an>", "abc"),
            (
                "b=MDEyMzQ1Njc4OWFiY2RlZg==",
                "b=<an>",
                "MDEyMzQ1Njc4OWFiY2RlZg==",
            ),
            ("k=090123456789", "k=<an>", "090123456789"),
            (fwd_too_many.as_str(), "fwd=<an>", too_many_fwd.as_str()),
            (
                unk_too_many_hist.as_str(),
                "unk=<an>",
                too_many_unk_hist.as_str(),
            ),
            (
                unk_too_many_sigs.as_str(),
                "unk=<an>",
                too_many_unk_sigs.as_str(),
            ),
            ("fwd=foo", "fwd=<an>", "foo"),
            ("unk=bar", "unk=<an>", "bar"),
            (fwd_hex29.as_str(), "fwd=<an>", hex29.as_str()),
        ];
        for (input, expected, leaked) in unsafe_cases {
            let out = sanitize_detail(input);
            assert_eq!(out, expected, "input `{input}` produced `{out}`");
            assert!(!out.contains(leaked), "leaked `{leaked}` in `{out}`");
        }
    }

    #[test]
    fn full_cap_fwd_and_unk_detail_survive_sanitize_without_truncation() {
        let fwd = (0u16..16)
            .map(|i| {
                let hex28 = format!("{i:02x}").repeat(28);
                format!(
                    "k{}:n65535:b{hex28}:c99999999:t99999999",
                    65520u16 + i
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let unk_hist = (0u8..8)
            .map(|i| format!("{}:99999999", 248u8 + i))
            .collect::<Vec<_>>()
            .join(",");
        let unk_sigs = (0u8..8)
            .map(|i| {
                let hex16 = format!("{:02x}", 0x20u8 + i).repeat(16);
                format!("t{}:n65535:b{hex16}", 248u8 + i)
            })
            .collect::<Vec<_>>()
            .join(",");
        let unk = format!("{unk_hist};{unk_sigs}");
        assert_eq!(fwd.len(), 1471);
        assert_eq!(unk.len(), 471);

        let detail = format!(
            "duration_s=120 rtp_rx=100 rtp_tx=90 video_rx=20 relay_selected=1 relay_switched=0 relay_count=2 r0=4j10/5/20 r1=6j8/3/12 srtp_key_src=session_relay srtp_key_probe=ok=session_relay packets=5 srtp_key_probe_ok=session_relay srtp_key_probe_packets=5 fwd={fwd} unk={unk}"
        );
        assert!(detail.len() > 1536 && detail.len() <= MAX_DETAIL_CHARS);

        let sanitized = sanitize_detail(&detail);
        assert_eq!(sanitized, detail);
        assert!(!sanitized.contains("<an>"), "{sanitized}");

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 8192);
        trace.note(903, "media_summary", &detail);
        let body = trace.read("903").unwrap();
        assert!(
            body.contains(&format!("stage=media_summary {detail}")),
            "{body}"
        );
    }

    #[test]
    fn video_decode_stall_stage_metrics_and_ffmpeg_stderr_are_sanitized() {
        assert_eq!(safe_stage("video_decode_stall"), "video_decode_stall");

        let ok_detail = "video_decoded=0 stdout_bytes=65536 stdin_frames=120 stall_ms=3500 restarts=1 video_rtx_tx=4 ffmpeg_stderr=h264_non-existing_PPS_0_referenced_redacted_path";
        assert_eq!(sanitize_detail(ok_detail), ok_detail);

        let dash_detail = "video_decoded=12 stdout_bytes=0 stdin_frames=5 stall_ms=2000 restarts=0 ffmpeg_stderr=-";
        assert_eq!(sanitize_detail(dash_detail), dash_detail);

        assert_eq!(sanitize_detail("ffmpeg_stderr=/tmp/a"), "ffmpeg_stderr=<an>");
        assert_eq!(sanitize_detail("ffmpeg_stderr=bad$stderr"), "ffmpeg_stderr=<an>");
        assert_eq!(sanitize_detail("ffmpeg_stderr=C:\\temp\\a"), "ffmpeg_stderr=<an>");
        let url_out = sanitize_detail("ffmpeg_stderr=https://example.com/secret");
        assert_eq!(url_out, "<url>");
        assert!(!url_out.contains("https://"));
        assert!(!url_out.contains("example.com"));

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);
        trace.note(805, "video_decode_stall", ok_detail);
        trace.note(805, "video_decode_stall", dash_detail);
        let body = trace.read("805").unwrap();
        assert!(
            body.contains(&format!("stage=video_decode_stall {ok_detail}")),
            "missing ok video_decode_stall line in:\n{body}"
        );
        assert!(
            body.contains(&format!("stage=video_decode_stall {dash_detail}")),
            "missing dash video_decode_stall line in:\n{body}"
        );
    }

    #[test]
    fn ws_deaf_and_cancel_remote_fields_and_reasons_are_whitelisted() {
        assert_eq!(safe_stage("ws_deaf"), "ws_deaf");
        for reason in [
            "poll_before_ws",
            "ws_silent_poll_active",
            "ws_silent_timeout",
            "cooldown",
            "resync_pending",
            "zalo_cancelled",
            "zalo_cancelled_in_batch",
        ] {
            assert_eq!(safe_reason(reason), reason);
        }
        assert_eq!(sanitize_detail("ws_reconnects=3"), "ws_reconnects=3");

        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 5, 4096);

        let deaf_reconnect = "source=ctrl_poll event_kind=call delay_ms=21599 last_event_ago=1509 silent_s=1509 silent_limit_s=1200 ws_state=connected action=reconnect reason=poll_before_ws";
        trace.note(123, "ws_deaf", deaf_reconnect);
        let body_123 = trace.read("123").unwrap();
        assert!(
            body_123.contains(&format!("stage=ws_deaf {deaf_reconnect}")),
            "missing expected ws_deaf line in:\n{body_123}"
        );
        assert!(!body_123.contains("<an>"), "unexpected redaction in:\n{body_123}");
        assert!(!body_123.contains("loi_tin_hieu"), "unexpected fallback reason in:\n{body_123}");

        let deaf_cooldown = "source=msg_poll event_kind=message delay_ms=- last_event_ago=- silent_s=12 silent_limit_s=1200 ws_state=connected action=skip reason=cooldown cooldown_s=30 cooldown_rem_s=28";
        trace.note_general("ws_deaf", deaf_cooldown);
        let body_chung = trace.read(GENERAL_ID).unwrap();
        for expected in [
            "stage=ws_deaf",
            "source=msg_poll",
            "event_kind=message",
            "delay_ms=-",
            "last_event_ago=-",
            "silent_s=12",
            "silent_limit_s=1200",
            "ws_state=connected",
            "action=skip",
            "reason=cooldown",
            "cooldown_s=30",
            "cooldown_rem_s=28",
        ] {
            assert!(
                body_chung.contains(expected),
                "missing `{expected}` in:\n{body_chung}"
            );
        }
        assert!(!body_chung.contains("<an>"), "unexpected redaction in:\n{body_chung}");
        assert!(!body_chung.contains("loi_tin_hieu"), "unexpected fallback reason in:\n{body_chung}");

        let cancel_detail = "via=ctrl_poll act=cancel prev_status=incoming same_batch=true reason=zalo_cancelled_in_batch";
        trace.note(124, "cancel_remote", cancel_detail);
        let body_124 = trace.read("124").unwrap();
        assert!(
            body_124.contains(&format!("stage=cancel_remote {cancel_detail}")),
            "missing expected cancel_remote line in:\n{body_124}"
        );
        assert!(body_124.contains("same_batch=true"), "missing same_batch=true in:\n{body_124}");
        assert!(
            body_124.contains("reason=zalo_cancelled_in_batch"),
            "missing reason=zalo_cancelled_in_batch in:\n{body_124}"
        );

        let deaf_silent_timeout = "source=watchdog event_kind=silence delay_ms=- last_event_ago=150 silent_s=150 silent_limit_s=150 ws_state=connected action=reconnect reason=ws_silent_timeout";
        trace.note_general("ws_deaf", deaf_silent_timeout);
        let body_chung_timeout = trace.read(GENERAL_ID).unwrap();
        assert!(
            body_chung_timeout.contains(&format!("stage=ws_deaf {deaf_silent_timeout}")),
            "missing expected ws_silent_timeout line in:\n{body_chung_timeout}"
        );
        assert!(!body_chung_timeout.contains("<an>"), "unexpected redaction in:\n{body_chung_timeout}");
        assert!(!body_chung_timeout.contains("loi_tin_hieu"), "unexpected fallback reason in:\n{body_chung_timeout}");

        let deaf_cooldown_bypass = "source=ctrl_poll event_kind=call delay_ms=500 last_event_ago=15 silent_s=15 silent_limit_s=150 ws_state=connected action=reconnect reason=poll_before_ws cooldown_bypass=true";
        trace.note(125, "ws_deaf", deaf_cooldown_bypass);
        let body_125 = trace.read("125").unwrap();
        assert!(
            body_125.contains(&format!("stage=ws_deaf {deaf_cooldown_bypass}")),
            "missing expected cooldown_bypass ws_deaf line in:\n{body_125}"
        );
        assert!(body_125.contains("cooldown_bypass=true"), "missing cooldown_bypass=true in:\n{body_125}");
        assert!(!body_125.contains("<an>"), "unexpected redaction in:\n{body_125}");
        assert!(!body_125.contains("loi_tin_hieu"), "unexpected fallback reason in:\n{body_125}");
    }

    #[test]
    fn p0_audio_and_video_nack_metrics_are_whitelisted_in_calltrace() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 10, 4096);

        let video_detail = "video_rx=100 video_assembled_rx=20 video_frames_rx=18 video_keyframes_rx=2 \
            video_dropped_rx=3 video_damaged_rx=1 video_bad_rx=1 video_seq_lost=4 \
            video_reordered_rx=5 video_late_rx=6 video_pli_tx=2 video_nack_tx=4 \
            nack_supported=yes video_decoded=16 decode_fps_milli=15500 decode_errors=1 \
            video_nack_rx=2 video_rtx_hit=3";
        trace.note(805, "video_receive", video_detail);

        let summary_detail = "duration_s=12 rtp_rx=120 rtp_tx=110 video_rx=50 relay_selected=1 \
            relay_switched=0 relay_count=1 srtp_key_src=probe srtp_key_probe=ok \
            srtp_key_probe_ok=true srtp_key_probe_packets=5 video_nack_tx=4 video_nack_rx=2 \
            video_rtx_hit=3 audio_plc_frames=7 audio_fec_frames=9 jitter_target_ms=40 \
            jitter_dropped_late=1 jitter_reordered=6";
        trace.note(805, "media_summary", summary_detail);

        let body = trace.read("805").unwrap();
        assert!(!body.contains("<an>"), "unexpected redaction in:\n{body}");
        for expected in [
            "video_nack_tx=4",
            "video_nack_rx=2",
            "video_rtx_hit=3",
            "nack_supported=yes",
            "audio_plc_frames=7",
            "audio_fec_frames=9",
            "jitter_target_ms=40",
            "jitter_dropped_late=1",
            "jitter_reordered=6",
        ] {
            assert!(body.contains(expected), "missing {expected} in:\n{body}");
        }
    }

    #[test]
    fn wave2_bwe_pli_and_aec_metrics_are_whitelisted_in_calltrace() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 10, 4096);
        let detail = "video_encoder_restarts=0 pli_to_idr_ms=142 bwe_kbps=480 twcc_rx_fb=19 rtt_ms=34 video_suspended=false aec_erle_db=18.5";
        assert_eq!(sanitize_detail(detail), detail);
        trace.note(806, "media_summary", detail);
        let body = trace.read("806").unwrap();
        assert!(!body.contains("<an>"), "unexpected redaction in:\n{body}");
        for expected in [
            "video_encoder_restarts=0",
            "pli_to_idr_ms=142",
            "bwe_kbps=480",
            "twcc_rx_fb=19",
            "rtt_ms=34",
            "video_suspended=false",
            "aec_erle_db=18.5",
        ] {
            assert!(body.contains(expected), "missing {expected} in:\n{body}");
        }
    }

    #[test]
    fn bidirectional_audio_stats_client_audio_and_auto_answer_reasons_survive_trace() {
        let root = Fixture::new();
        let trace = CallTrace::with_limits(&root.0, 2, 10, 8192);
        let audio_detail = "mic_chunks_rx=250 mic_late_60ms=3 mic_gap_samples=640 mic_queue_depth=2 mic_dropped=1 mic_skipped=1 mic_recoveries=1 mic_chunk_ms=20 mic_chunks_sent=249 mic_dropped_local=2 mic_rtt_ms=18 spk_buf_ms=80 spk_target_ms=60 spk_underruns=1 spk_silence_ms=40 spk_plc_ms=20 spk_dropped_late=3 spk_rate_milli=1005 rtp_rx=240 rtp_tx=250 audio_plc_frames=4 audio_fec_frames=2 jitter_target_ms=40 jitter_dropped_late=1 jitter_reordered=5";
        trace.note(910, "audio_stats", audio_detail);
        trace.note(
            910,
            "client_audio",
            "caller=cookie audio_stage=periodic spk_buf_ms=80 spk_underruns=1 audio_detail=ok_stream",
        );
        trace.note(
            910,
            "auto_answer_decision",
            "rule=auto_answer action=skip accept=false scope=selected reason=not_in_allowlist",
        );
        let body = trace.read("910").unwrap();
        assert!(!body.contains("stage=update"), "unexpected fallback stage:\n{body}");
        assert!(!body.contains("<an>"), "unexpected redaction:\n{body}");
        assert!(body.contains(&format!("stage=audio_stats {audio_detail}")), "{body}");
        assert!(body.contains("stage=client_audio caller=cookie audio_stage=periodic spk_buf_ms=80 spk_underruns=1 audio_detail=ok_stream"), "{body}");
        assert!(body.contains("scope=selected reason=not_in_allowlist"), "{body}");
        for reason in [
            "disabled",
            "not_in_contacts",
            "not_in_allowlist",
            "call_ended_before_delay",
            "invalid_scope",
        ] {
            assert_eq!(safe_reason(reason), reason);
        }
    }
}
