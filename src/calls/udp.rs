//! One bounded media worker per call. UDP and codecs never block Tokio workers.
use std::{collections::{HashMap, VecDeque}, net::{SocketAddr,UdpSocket}, sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}}, thread, time::{Duration,Instant}};
use serde_json::json;
use tokio::sync::{broadcast,mpsc};
use super::{media::*,wire,srtp::{Srtp,SrtpFailKind},audio,bwe,echo,h264,p2p,twcc,video};

#[derive(Clone)]
pub struct UdpConfig {
    pub port:u16,
    pub dead_media:Duration,
    pub setup_retries:usize,
    /// Số backup relay tối đa được init sớm cho cuộc gọi đến (P0-1/P0-5, port từ nhánh cứu; mặc định 3, chặn ≤3).
    pub incoming_init_backups:usize,
    pub mic_agc:bool,
    pub mic_agc_max_db:f64,
    pub echo_delay:(u64,u64),
    pub echo_ratio:f64,
    pub source_root:Option<std::path::PathBuf>,
    pub allow_loopback:bool,
    #[cfg(test)] pub allow_loopback_relays:bool,
    #[cfg(test)] pub ping_interval:Duration,
    #[cfg(test)] pub connected_ping_interval:Duration,
    #[cfg(test)] pub probe_delay:Duration,
    #[cfg(test)] pub voice_hold:Duration,
}
impl Default for UdpConfig {
    fn default()->Self {Self {port:0,dead_media:Duration::from_secs(8),setup_retries:3,incoming_init_backups:std::env::var("ZALO_PC_INCOMING_INIT_BACKUPS").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(3).min(3),mic_agc:true,mic_agc_max_db:18.0,echo_delay:(300,750),echo_ratio:2.0,source_root:None,
        allow_loopback:false,#[cfg(test)] allow_loopback_relays:false,#[cfg(test)] ping_interval:Duration::from_millis(100),#[cfg(test)] connected_ping_interval:Duration::from_secs(1),#[cfg(test)] probe_delay:Duration::from_millis(200),#[cfg(test)] voice_hold:Duration::from_millis(250)}}
}
/// Số relay được init sớm cho cuộc gọi đến: chính + tối đa `incoming_init_backups` backup (P0-1/P0-5, port từ nhánh cứu).
/// Caller hoặc `init_all_relays` thì init hết. Chặn trên theo số relay thực có.
fn incoming_init_count(relays:usize,init_all_relays:bool,caller:bool,incoming_init_backups:usize)->usize {
    if init_all_relays || caller { relays } else { (1+incoming_init_backups).min(relays) }
}

#[derive(Default)]
struct RelayPlainStreak { ssrc: Option<u32>, packets: u8, video_ssrc: Option<u32>, video_packets: u8 }

#[derive(Default)]
struct SrtpAutoProbe { enabled: bool, authenticated: bool, committed_plain: bool, #[cfg(test)] packets: u8, per_relay: HashMap<usize, RelayPlainStreak> }
impl SrtpAutoProbe {
    fn new(enabled: bool) -> Self { Self { enabled, ..Self::default() } }
    fn pending(&self) -> bool { self.enabled && !self.authenticated && !self.committed_plain }
    fn authenticated(&mut self) {
        if !self.committed_plain { self.authenticated = true; }
        #[cfg(test)] { self.packets = 0; }
        self.per_relay.clear();
    }
    #[cfg(test)]
    fn observe_plain(&mut self, eligible: bool, ssrc: u32) -> bool {
        self.observe_plain_relay(0, eligible, ssrc)
    }
    fn observe_plain_relay(&mut self, relay: usize, eligible: bool, ssrc: u32) -> bool {
        if !self.enabled || self.authenticated || self.committed_plain { return false; }
        let entry = self.per_relay.entry(relay).or_default();
        if !eligible {
            entry.ssrc = None;
            entry.packets = 0;
            #[cfg(test)] { self.packets = 0; }
            return false;
        }
        if entry.ssrc == Some(ssrc) { entry.packets = entry.packets.saturating_add(1); }
        else { entry.ssrc = Some(ssrc); entry.packets = 1; }
        #[cfg(test)] { self.packets = entry.packets; }
        if entry.packets >= 10 {
            self.committed_plain = true;
            self.per_relay.clear();
            return true;
        }
        false
    }
    fn observe_plain_video_relay(&mut self, relay: usize, eligible: bool, ssrc: u32) -> bool {
        if !self.enabled || self.authenticated || self.committed_plain { return false; }
        let entry = self.per_relay.entry(relay).or_default();
        if !eligible { entry.video_ssrc = None; entry.video_packets = 0; return false; }
        if entry.video_ssrc == Some(ssrc) { entry.video_packets = entry.video_packets.saturating_add(1); }
        else { entry.video_ssrc = Some(ssrc); entry.video_packets = 1; }
        if entry.video_packets >= 10 {
            self.committed_plain = true;
            self.per_relay.clear();
            return true;
        }
        false
    }
}

#[derive(Clone, Copy)]
enum SrtpStream { Audio, Video }

struct SrtpKeyCandidate {
    source: &'static str,
    rx: [Srtp; 2],
    ssrc: [Option<u32>; 2],
    streak: u8,
}

#[derive(Default)]
struct SrtpKeyProbe {
    current_source: Option<&'static str>,
    candidates: Vec<SrtpKeyCandidate>,
    packets: u32,
}

impl SrtpKeyProbe {
    fn new(relay: &RelayInfo) -> Self {
        let mut current_source = None;
        let candidates = relay.srtp_key_candidates.iter().filter_map(|(source, key)| {
            if relay.srtp_key.as_ref() == Some(key) {
                current_source = Some(*source);
                return None;
            }
            let crypto = Srtp::new(key)?;
            Some(SrtpKeyCandidate { source: *source, rx: [crypto.clone(), crypto], ssrc: [None; 2], streak: 0 })
        }).collect();
        Self { current_source, candidates, packets: 0 }
    }

    fn reset_streaks(&mut self) {
        for candidate in &mut self.candidates { candidate.streak = 0; }
    }

    fn matches_any_tag(&self, stream: SrtpStream, rtp: &[u8]) -> bool {
        let slot = stream as usize;
        self.candidates.iter().any(|candidate| {
            let rx = &candidate.rx[slot];
            rx.matches_tag_len(rtp, 10) || rx.matches_tag_len(rtp, 4)
        })
    }

    fn observe(&mut self, stream: SrtpStream, rtp: &[u8]) -> Option<(usize, Vec<u8>)> {
        let slot = stream as usize;
        let ssrc = u32::from_be_bytes(rtp.get(8..12)?.try_into().ok()?);
        let mut matched = None;
        self.packets = self.packets.saturating_add(1);
        for (index, candidate) in self.candidates.iter_mut().enumerate() {
            if candidate.ssrc[slot].is_none_or(|peer| peer == ssrc) {
                if let Some(plain) = candidate.rx[slot].unprotect(rtp) {
                    candidate.ssrc[slot] = Some(ssrc);
                    candidate.streak += 1;
                    if candidate.streak == 3 { return Some((index, plain)); }
                    matched = Some((index, plain));
                    continue;
                }
            }
            // Keep the trial ROC and replay history when a packet breaks the streak.
            candidate.streak = 0;
        }
        matched
    }

    fn finish(&mut self, winner: Option<usize>, events: &mpsc::UnboundedSender<MediaEvent>) -> Option<SrtpKeyCandidate> {
        let candidates = std::mem::take(&mut self.candidates);
        if self.packets == 0 || candidates.is_empty() { return None; }
        let tried = self.current_source.into_iter().chain(candidates.iter().map(|candidate| candidate.source)).collect();
        let candidate = winner.and_then(|index| candidates.into_iter().nth(index));
        let ok = candidate.as_ref().map_or("none", |candidate| candidate.source);
        let _ = events.send(MediaEvent::SrtpKeyProbe { tried, ok, packets: self.packets });
        candidate
    }
}

fn opus_payload_type(codec: &str) -> Option<u8> {
    let value: serde_json::Value = serde_json::from_str(codec).ok()?;
    let entries = value.as_array()?;
    let entry = entries.iter().find(|entry| entry["name"].as_str().is_some_and(|name| name.starts_with("opus/")))?;
    entry.get("payload")?.as_u64().and_then(|pt| u8::try_from(pt).ok()).filter(|pt| *pt < 128)
}

fn accepts_audio_pt(role: CallRole, pt: u8, is_mobile: bool) -> bool {
    pt == 112 || (pt == 113 && (role == CallRole::Callee || is_mobile))
}

fn audio_pt_clock_hz(pt: u8, is_mobile: bool) -> u32 {
    if is_mobile && pt == 113 {
        48_000
    } else {
        16_000
    }
}

/// Bằng chứng `libzrtc.so`: `CallController::_getVideoCodecSupport` (`0x4b378c`),
/// `ConstParams::VIDEO_H265_* = 121/122/123` (`0x358220..0x35823c`), `VCMCodecDataBase` (`H264=100`, `0x6a6980`).
fn video_pt_codec(pt: u8) -> Option<h264::Codec> {
    match pt {
        97 | 98 | 100 => Some(h264::Codec::H264),
        121 | 122 | 123 => Some(h264::Codec::Hevc),
        _ => None,
    }
}

/// Tách gói RFC 2198 RED (`PT=118`, `VIDEO_RED_PAYLOAD_TYPE` tại `0x358234`) để lấy payload chính.
fn unwrap_video_red(payload: &[u8]) -> Option<(u8, &[u8])> {
    let mut pos = 0usize;
    let mut redundant_len = 0usize;
    loop {
        let hdr = *payload.get(pos)?;
        pos += 1;
        if (hdr & 0x80) == 0 {
            let primary_pt = hdr & 0x7f;
            let start = pos.checked_add(redundant_len)?;
            let primary = payload.get(start..)?;
            return (!primary.is_empty()).then_some((primary_pt, primary));
        }
        let len_hi = usize::from(*payload.get(pos + 1)? & 0x03);
        let len_lo = usize::from(*payload.get(pos + 2)?);
        redundant_len = redundant_len.checked_add((len_hi << 8) | len_lo)?;
        pos += 3;
    }
}

impl UdpConfig {
    fn allow_source_loopback(&self)->bool {self.allow_loopback}
    fn allow_relay_loopback(&self)->bool {#[cfg(test)] {self.allow_loopback || self.allow_loopback_relays} #[cfg(not(test))] {false}}
    fn allowed(&self,a:SocketAddr)->bool {
        #[cfg(test)] if self.allow_relay_loopback() && a.ip().is_loopback(){return true;}
        wire::public_address(a)
    }
    fn ping_interval(&self)->Duration {#[cfg(test)] {self.ping_interval} #[cfg(not(test))] {Duration::from_millis(100)}}
    fn connected_ping_interval(&self)->Duration {#[cfg(test)] {self.connected_ping_interval} #[cfg(not(test))] {Duration::from_secs(1)}}
    fn probe_delay(&self)->Duration {#[cfg(test)] {self.probe_delay} #[cfg(not(test))] {Duration::from_millis(200)}}
    fn voice_hold(&self)->Duration {#[cfg(test)] {self.voice_hold} #[cfg(not(test))] {Duration::from_millis(250)}}
}

#[derive(Clone, Default)]
struct RelayStats {
    family: &'static str,
    probe_tx: u32,
    send_errors: u32,
    type02_rx: u32,
    unknown_rx: u32,
    rx_total: u32,
    joined: bool,
}

#[derive(Default)]
struct Stats {
    tx:u32,rx:u32,dropped:u32,ssrc_mismatch:u32,srtp_fail:u32,rtcp:u32,rtcp_tx:u32,octets:u32,selected:usize,switched:bool,
    video_tx:u32,video_frames:u32,video_keyframes:u32,video_rtx_tx:u32,video_nack_tx:u32,video_rtx_hit:u64,video_rx:u32,video_bad:u32,video_bad_srtp:u32,video_bad_pt:u32,video_bad_nal:u32,video_rtcp:u32,video_pli:u32,
    video_rtcp_blocks:u64,video_rtcp_loss:u8,video_rtcp_nack:u64,video_rtcp_pli:u64,video_rtcp_jitter:u32,video_source:Option<VideoSourceInfo>,
    p2p_rx:u32,p2p_tx:u32,join_tx:u32,
    audio_plc_frames:u64,audio_fec_frames:u64,jitter_target_ms:u32,jitter_dropped_late:u32,jitter_reordered:u32,
    probe_tx:u32,setup_init_tx:u32,send_errors:u32,last_send_error:Option<String>,
    type02_rx:u32,unknown_rx:u32,ping_reply_rx:u32,recv_errors:u32,last_recv_error:Option<String>,
    rx_total:u32,mic_skipped:u32,mic_chunks_rx:u64,mic_late_60ms:u64,mic_gap_samples:u64,mic_queue_depth:u32,last_mic_rx_at:Option<Instant>,mic_level_db:f64,echo_blocked:u32,relay_addr_family:Vec<&'static str>,local_bind:Option<String>,bind_error:Option<String>,
    per_relay:Vec<RelayStats>,
    srtp_fail_reason: Option<&'static str>,
    srtp_fail_len: u16,
    srtp_fail_b0: u8,
    srtp_fail_pt: u8,
    srtp_fail_hdr: u16,
    srtp_fail_tag32: bool,
    srtp_fail_plain_opus: bool,
    video_encoder_restarts: u32,
    pli_to_idr_ms: Option<u32>,
    bwe_kbps: u32,
    twcc_rx_fb: u64,
    rtt_ms: Option<u32>,
    video_suspended: bool,
    aec_erle_db: f64,
}

fn clean_io_error(err: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match err.kind() {
        AddrInUse => "Address in use".into(),
        AddrNotAvailable => "Address not available".into(),
        PermissionDenied => "Operation not permitted".into(),
        ConnectionRefused => "Connection refused".into(),
        ConnectionReset => "Connection reset".into(),
        NetworkUnreachable => "Network is unreachable".into(),
        HostUnreachable => "Host is unreachable".into(),
        NetworkDown => "Network is down".into(),
        TimedOut => "Timed out".into(),
        WouldBlock => "Would block".into(),
        InvalidInput => "Invalid argument".into(),
        Unsupported => "Operation not supported".into(),
        BrokenPipe => "Broken pipe".into(),
        Interrupted => "Interrupted".into(),
        _ => match err.raw_os_error() {
            Some(code) => format!("os_error_{code}"),
            None => "io_error".into(),
        },
    }
}

fn stats_to_counters(stats: &Stats) -> serde_json::Value {
    let relays: Vec<_> = stats.per_relay.iter().enumerate().map(|(index, r)| {
        json!({
            "index": index,
            "family": r.family,
            "probe_tx": r.probe_tx,
            "send_errors": r.send_errors,
            "type02_rx": r.type02_rx,
            "unknown_rx": r.unknown_rx,
            "rx_total": r.rx_total,
            "joined": r.joined,
        })
    }).collect();
    let mut counters = json!({
        "rtp_tx": stats.tx,
        "rtp_rx": stats.rx,
        "rtp_rx_dropped": stats.dropped,
        "rtp_rx_ssrc_mismatch": stats.ssrc_mismatch,
        "rtp_rx_srtp_fail": stats.srtp_fail,
        "mic_skipped": stats.mic_skipped,
        "mic_chunks_rx": stats.mic_chunks_rx,
        "mic_late_60ms": stats.mic_late_60ms,
        "mic_gap_samples": stats.mic_gap_samples,
        "mic_queue_depth": stats.mic_queue_depth,
        "mic_dropped": stats.mic_skipped,
        "mic_level_db": (stats.mic_level_db * 10.0).round() / 10.0,
        "echo_blocked": stats.echo_blocked,
        "rtcp_rx": stats.rtcp,
        "rtcp_tx": stats.rtcp_tx,
        "relay_selected": stats.selected,
        "relay_switched": u8::from(stats.switched),
        "video_tx": stats.video_tx,
        "video_frames_tx": stats.video_frames,
        "video_keyframes_tx": stats.video_keyframes,
        "video_rtx_tx": stats.video_rtx_tx,
        "video_nack_tx": stats.video_nack_tx,
        "video_nack_rx": stats.video_rtcp_nack,
        "video_rtx_hit": stats.video_rtx_hit,
        "video_rx": stats.video_rx,
        "video_bad": stats.video_bad,
        "video_bad_srtp": stats.video_bad_srtp,
        "video_bad_pt": stats.video_bad_pt,
        "video_bad_nal": stats.video_bad_nal,
        "video_rtcp_rx": stats.video_rtcp,
        "video_pli_tx": stats.video_pli,
        "video_rtcp_blocks": stats.video_rtcp_blocks,
        "video_rtcp_loss": stats.video_rtcp_loss,
        "video_rtcp_nack": stats.video_rtcp_nack,
        "video_rtcp_pli": stats.video_rtcp_pli,
        "video_rtcp_jitter": stats.video_rtcp_jitter,
        "p2p_media_rx": stats.p2p_rx,
        "p2p_media_tx": stats.p2p_tx,
        "alt_join_tx": stats.join_tx,
        "audio_plc_frames": stats.audio_plc_frames,
        "audio_fec_frames": stats.audio_fec_frames,
        "jitter_target_ms": stats.jitter_target_ms,
        "jitter_dropped_late": stats.jitter_dropped_late,
        "jitter_reordered": stats.jitter_reordered,
        "probe_tx": stats.probe_tx,
        "setup_init_tx": stats.setup_init_tx,
        "send_errors": stats.send_errors,
        "last_send_error": stats.last_send_error,
        "type02_rx": stats.type02_rx,
        "unknown_rx": stats.unknown_rx,
        "ping_reply_rx": stats.ping_reply_rx,
        "recv_errors": stats.recv_errors,
        "last_recv_error": stats.last_recv_error,
        "rx_total": stats.rx_total,
        "relay_addr_family": stats.relay_addr_family,
        "local_bind": stats.local_bind,
        "bind_error": stats.bind_error,
        "relays": relays,
        "video_encoder_restarts": stats.video_encoder_restarts,
        "pli_to_idr_ms": stats.pli_to_idr_ms,
        "bwe_kbps": stats.bwe_kbps,
        "twcc_rx_fb": stats.twcc_rx_fb,
        "rtt_ms": stats.rtt_ms,
        "video_suspended": stats.video_suspended,
        "aec_erle_db": (stats.aec_erle_db * 10.0).round() / 10.0,
    });
    if let Some(src) = stats.video_source {
        counters["video_mode"] = json!(if src.passthrough { "passthrough" } else { "transcode" });
        counters["video_w"] = json!(src.width);
        counters["video_h"] = json!(src.height);
        counters["video_fps"] = json!(src.fps);
        if let Some(kbps) = src.kbps {
            counters["video_kbps"] = json!(kbps);
        }
        counters["video_level"] = json!(src.level);
        counters["video_restarts"] = json!(src.restarts);
        counters["video_pli_restarts"] = json!(src.pli_restarts);
        if let Some(reason) = src.reason {
            counters["video_reason"] = json!(reason);
        }
        if let Some(target_level) = src.target_level {
            counters["video_target_level"] = json!(target_level);
        }
        if let Some(target_kbps) = src.target_kbps {
            counters["video_target_kbps"] = json!(target_kbps);
        }
        if let Some(target_fps) = src.target_fps {
            counters["video_target_fps"] = json!(target_fps);
        }
        if let Some(target_tier) = src.target_tier {
            counters["video_target_tier"] = json!(target_tier);
        }
    }
    if let Some(reason) = stats.srtp_fail_reason {
        counters["srtp_fail_reason"] = json!(reason);
        counters["srtp_fail_len"] = json!(stats.srtp_fail_len);
        counters["srtp_fail_b0"] = json!(stats.srtp_fail_b0);
        counters["srtp_fail_pt"] = json!(stats.srtp_fail_pt);
        counters["srtp_fail_hdr"] = json!(stats.srtp_fail_hdr);
        counters["srtp_fail_tag32"] = json!(stats.srtp_fail_tag32);
        counters["srtp_fail_plain_opus"] = json!(stats.srtp_fail_plain_opus);
    }
    counters
}

struct Shared {
    stop:AtomicBool, init:AtomicBool, hold:AtomicBool, answered:AtomicBool,flush:AtomicBool,video_active:AtomicBool,
    state:Mutex<MediaState>, stats:Mutex<Stats>, source:Mutex<Option<tokio::task::JoinHandle<()>>>,sink:Mutex<Option<tokio::task::JoinHandle<()>>>,video_source:Mutex<Option<tokio::task::JoinHandle<()>>>,
    pcm_tx:mpsc::Sender<audio::PcmFrame>, video_tx:mpsc::Sender<video::VideoFrame>, video_generation:std::sync::atomic::AtomicU64, output:broadcast::Sender<Vec<u8>>, token:String,
    speaker_output:broadcast::Sender<Vec<u8>>, echo:Mutex<Option<echo::EchoProcessor>>, duplex_started:Mutex<Option<Instant>>,
    speaker_url:Mutex<Option<String>>,
    cam_feed:Mutex<Option<Arc<super::browser_cam::BrowserFeed>>>,
    p2p_candidates:Mutex<Vec<p2p::Candidate>>, local_socket:SocketAddr,
    initial_init:tokio::sync::watch::Sender<bool>,
    relay_selected:tokio::sync::watch::Sender<Option<RelayEndpoint>>,
    video_feedback:Arc<Mutex<video::Feedback>>,
    video_source_info:Arc<Mutex<Option<(u64, VideoSourceInfo)>>>,
    video_key_req: Arc<video::KeyRequest>,
    mic_gain:Mutex<f64>, speaker_gain:Mutex<f64>,
    mic_gain_set:Mutex<bool>, speaker_gain_set:Mutex<bool>,
    camera:Mutex<Option<bool>>,peer_camera:Mutex<VecDeque<bool>>,control_tx:Mutex<VecDeque<(u8,Option<String>)>>,
    pictures:Arc<video::Pictures>,self_pictures:Arc<video::Pictures>,video_token:String,keyframe:AtomicBool,ffmpeg_missing:AtomicBool,
    bwe_target:tokio::sync::watch::Sender<video::BandwidthTarget>,
    encoder_metrics:Arc<Mutex<video::EncoderMetrics>>,
}
struct Session {id:u32,shared:Arc<Shared>, worker:thread::JoinHandle<()>}
pub struct UdpMedia {config:UdpConfig, session:Mutex<Option<Session>>, last_diag:Mutex<Option<(u32, serde_json::Value)>>}
impl UdpMedia {
    pub fn new(config:UdpConfig)->Self {Self {config,session:Mutex::new(None),last_diag:Mutex::new(None)}}
    fn record_failed_start(&self, id: u32, families: &[&'static str], local_bind: Option<String>, bind_error: Option<String>) {
        let stats = Stats {
            relay_addr_family: families.to_vec(),
            local_bind,
            bind_error,
            per_relay: families.iter().map(|&family| RelayStats { family, ..Default::default() }).collect(),
            ..Default::default()
        };
        *self.last_diag.lock().unwrap() = Some((id, stats_to_counters(&stats)));
    }
    /// Dọn một phiên có worker đã thoát: huỷ task nguồn/loa/camera, nhả socket (Worker rơi khi luồng kết thúc), ghi chẩn đoán cuối.
    fn reap(&self,old:Session)->Result<(),MediaError> {
        old.shared.stop.store(true,Ordering::Release);
        old.shared.self_pictures.close();
        if let Some(feed)=old.shared.cam_feed.lock().unwrap().as_ref(){feed.clear_preview();}
        if let Some(job)=old.shared.source.lock().unwrap().take(){job.abort();}
        if let Some(job)=old.shared.sink.lock().unwrap().take(){job.abort();}
        if let Some(job)=old.shared.video_source.lock().unwrap().take(){job.abort();}
        let joined=old.worker.join();
        let counters=Self::snapshot_shared(&old.shared).counters;
        *self.last_diag.lock().unwrap()=Some((old.id,counters));
        joined.map_err(|_|MediaError::Stop)
    }
    fn with<T>(&self,id:u32,f:impl FnOnce(&Arc<Shared>)->Result<T,MediaError>)->Result<T,MediaError> {
        let session=self.session.lock().unwrap();let s=session.as_ref().filter(|s|s.id==id && !s.shared.stop.load(Ordering::Acquire)).ok_or(MediaError::Control)?;f(&s.shared)
    }
    fn snapshot_shared(s:&Shared)->MediaState {
        let mut state=s.state.lock().unwrap().clone();
        if let Some(speaker)=state.speaker.as_mut(){if let Some(proc)=&*s.echo.lock().unwrap() {
            let (suppressed, delayed, passed_double, erle_db) = proc.stats();
            speaker["echo_guard"]=json!(true);
            speaker["mic_suppressed"]=json!(suppressed);
            speaker["mic_suppressed_delayed"]=json!(delayed);
            speaker["mic_passed_double"]=json!(passed_double);
            speaker["aec_erle_db"]=json!((erle_db * 10.0).round() / 10.0);
        }}
        let enc_m=*s.encoder_metrics.lock().unwrap();
        let stats=s.stats.lock().unwrap();
        if let Some(mic)=state.mic.as_mut(){if s.pcm_tx.capacity()<s.pcm_tx.max_capacity(){mic["alive"]=json!(true);}}
        state.audio_token=Some(s.token.clone());
        state.counters=stats_to_counters(&stats);
        state.counters["video_encoder_restarts"]=json!(enc_m.encoder_restarts);
        if let Some(ms)=enc_m.last_pli_to_idr_ms {
            state.counters["pli_to_idr_ms"]=json!(ms);
        }
        state.video_token=Some(s.video_token.clone());
        state.ffmpeg_missing=s.ffmpeg_missing.load(Ordering::Acquire)||s.pictures.ffmpeg_missing.load(Ordering::Acquire);
        state.video_viewers=s.pictures.viewer_count();
        state
    }
    #[cfg(test)]
    pub(crate) fn video_decoder_stats(&self, id: u32) -> Option<(usize, usize)> {
        self.with(id, |s| {
            Ok((
                s.pictures.active_runners.load(Ordering::Acquire),
                s.pictures.total_spawns.load(Ordering::Acquire),
            ))
        })
        .ok()
    }
}
impl Drop for UdpMedia {fn drop(&mut self){if let Some(s)=self.session.get_mut().unwrap().take(){s.shared.stop.store(true,Ordering::Release);if let Some(job)=s.shared.source.lock().unwrap().take(){job.abort();}if let Some(job)=s.shared.sink.lock().unwrap().take(){job.abort();}if let Some(job)=s.shared.video_source.lock().unwrap().take(){job.abort();}let _=s.worker.join();}}}

impl MediaTransport for UdpMedia {
    fn start(&self,id:u32,relay:&RelayInfo,role:CallRole,options:MediaOptions,events:mpsc::UnboundedSender<MediaEvent>)->Result<(),MediaError> {
        // Mỗi điều kiện đầu vào có MỘT lý do riêng ghi vào chẩn đoán (chỉ tên điều kiện, không giá trị): trước đây mọi nhánh đều là «media_start_failed» trơn.
        let reject=|why:&'static str|{self.record_failed_start(id,&[],None,Some(format!("khoi_dong_media:{why}")));MediaError::Start};
        if id==0 {return Err(reject("call_id_0"));}
        if relay.local_session.is_none_or(|n|n==0) {return Err(reject("thieu_local_session"));}
        if !wire::token(&relay.token) {return Err(reject("token_khong_hop_le"));}
        if !wire::token(&relay.session_id) {return Err(reject("session_id_khong_hop_le"));}
        if relay.srtp_key.as_ref().is_some_and(|k|k.len()!=30) {return Err(reject("khoa_srtp_sai_do_dai"));}
        if !relay.codec.is_empty() && !relay.codec.to_ascii_lowercase().contains("opus") {return Err(reject("codec_khong_phai_opus"));}
        let mut active=self.session.lock().unwrap();
        // Worker đã tự thoát (PeerEnded/MediaLost/hỏng) mà không ai gọi `stop` ⇒ dọn phiên mồ côi (task, luồng, nguồn tin) thay vì chặn mọi cuộc gọi sau.
        if active.as_ref().is_some_and(|s|s.worker.is_finished()) {if let Some(old)=active.take(){let _=Self::reap(self,old);}}
        if active.is_some(){return Err(reject("dang_co_phien_media"));}
        let primary_rtp=wire::address(&relay.rtp_address).ok_or_else(||reject("rtp_address_sai"))?;
        let primary_rtcp=wire::address(&relay.rtcp_address).ok_or_else(||reject("rtcp_address_sai"))?;
        if !self.config.allowed(primary_rtp)||!self.config.allowed(primary_rtcp) {return Err(reject("relay_khong_phai_dia_chi_cong_khai"));}
        if primary_rtp.is_ipv4()!=primary_rtcp.is_ipv4() {return Err(reject("rtp_rtcp_khac_ho_ip"));}
        let ipv4=primary_rtp.is_ipv4();
        let mut relays=vec![Relay {rtp:primary_rtp,rtcp:primary_rtcp,session:None,dropped:false,sent:false,join_sent:false}];
        for ep in &relay.backup_relays {
            let Some(rtp)=wire::address(&ep.rtp_address)else{continue;};
            let Some(rtcp)=wire::address(&ep.rtcp_address)else{continue;};
            if !self.config.allowed(rtp)||!self.config.allowed(rtcp)||rtp.is_ipv4()!=ipv4||rtcp.is_ipv4()!=ipv4{continue;}
            if relays.iter().any(|r|r.rtp==rtp){continue;}
            relays.push(Relay {rtp,rtcp,session:None,dropped:false,sent:false,join_sent:false});
            if relays.len()>=16{break;}
        }
        let bind=if ipv4{SocketAddr::from(([0,0,0,0],self.config.port))}else{SocketAddr::from(([0u16;8],self.config.port))};
        let families:Vec<&'static str>=relays.iter().map(|r|if r.rtp.is_ipv4(){"v4"}else{"v6"}).collect();
        let socket=UdpSocket::bind(bind).map_err(|err|{
            self.record_failed_start(id,&families,None,Some(clean_io_error(&err)));
            MediaError::Start
        })?;
        socket.set_nonblocking(true).map_err(|err|{
            let local=socket.local_addr().ok().map(|a|a.to_string());
            self.record_failed_start(id,&families,local,Some(clean_io_error(&err)));
            MediaError::Start
        })?;
        let local_socket=socket.local_addr().map_err(|err|{
            self.record_failed_start(id,&families,None,Some(clean_io_error(&err)));
            MediaError::Start
        })?;
        let mut encoder=opus::Encoder::new(16000,opus::Channels::Mono,opus::Application::Voip).map_err(|_|MediaError::Start)?;
        // Bằng chứng libzrtc.so: `inbandFEC` (`0x530ef4` -> `Channel::SetCodecFECStatus` `0x57d280`),
        // mặc định VBR (`cbr_enabled = 0` tại `0x74f114`), khởi tạo 5% mất gói và cập nhật động 0..40% theo RTCP RR.
        let _=encoder.set_vbr(true);
        let _=encoder.set_inband_fec(true);
        let _=encoder.set_packet_loss_perc(5);
        let decoder=opus::Decoder::new(16000,opus::Channels::Mono).map_err(|_|MediaError::Start)?;
        let mut random=[0;30];getrandom::fill(&mut random).map_err(|_|MediaError::Start)?;
        use base64::Engine;
        let token=base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&random[..24]);
        let mut video_random=[0;30];getrandom::fill(&mut video_random).map_err(|_|MediaError::Start)?;
        let video_token=base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&video_random[..24]);
        let pictures=video::Pictures::new();let video_decoder=video::Decoder::with_events(pictures.clone(),Some(events.clone())).map_err(|_|MediaError::Start)?;
        let self_pictures=video::Pictures::new();let self_video_decoder=video::Decoder::new(self_pictures.clone()).map_err(|_|MediaError::Start)?;
        let (pcm_tx,pcm_rx)=mpsc::channel(100);let (video_tx,video_rx)=mpsc::channel(2);let (output,_)=broadcast::channel(16);
        let (speaker_output,_)=broadcast::channel(16);
        let initial_stats=Stats {
            relay_addr_family:families.clone(),
            local_bind:Some(local_socket.to_string()),
            bind_error:None,
            per_relay:families.iter().map(|&family|RelayStats {family,..Default::default()}).collect(),
            jitter_target_ms:20,
            bwe_kbps:bwe::DEFAULT_INITIAL_BWE_KBPS,
            ..Default::default()
        };
        let shared=Arc::new(Shared {stop:AtomicBool::new(false),init:AtomicBool::new(false),hold:AtomicBool::new(options.hold_media),answered:AtomicBool::new(false),flush:AtomicBool::new(false),video_active:AtomicBool::new(false),
            state:Mutex::new(MediaState {srtp_wired:relay.srtp_key.is_some(),..Default::default()}),stats:Mutex::new(initial_stats),source:Mutex::new(None),sink:Mutex::new(None),video_source:Mutex::new(None),pcm_tx,video_tx,video_generation:Default::default(),output,token,
            speaker_output,echo:Mutex::new(None),duplex_started:Mutex::new(None),
            speaker_url:Mutex::new(None),
            cam_feed:Mutex::new(None),
            p2p_candidates:Mutex::new(Vec::new()),local_socket,
            initial_init:tokio::sync::watch::channel(false).0,
            relay_selected:tokio::sync::watch::channel(None).0,
            video_feedback:Default::default(),
            video_source_info:Arc::new(Mutex::new(None)),
            video_key_req: Arc::new(video::KeyRequest::new()),
            mic_gain:Mutex::new(100.0),speaker_gain:Mutex::new(100.0),mic_gain_set:Mutex::new(false),speaker_gain_set:Mutex::new(false),camera:Mutex::new(None),peer_camera:Mutex::new(VecDeque::new()),control_tx:Mutex::new(VecDeque::new()),pictures,self_pictures,video_token,keyframe:AtomicBool::new(false),ffmpeg_missing:AtomicBool::new(false),
            bwe_target:tokio::sync::watch::channel(video::BandwidthTarget {target_kbps:0,suspended:false}).0,
            encoder_metrics:Arc::new(Mutex::new(video::EncoderMetrics::default())),
        });
        let crypto_rx = relay.srtp_key.as_deref().and_then(Srtp::new);
        let probe_srtp = (relay.srtp_auto_plain || relay.srtp_fallback_plain) && crypto_rx.is_some();
        let srtp_key_probe = if crypto_rx.is_some() { SrtpKeyProbe::new(relay) } else { SrtpKeyProbe::default() };
        let worker=Worker {socket,relays,call:id,own:relay.local_session.unwrap(),peer:relay.peer_session,audio_peer_ssrc:None,role,options,config:self.config.clone(),
            token:relay.token.clone(),crypto_tx:relay.srtp_key.as_deref().and_then(Srtp::new),crypto_rx,
            shared:shared.clone(),events,pcm:pcm_rx,encoder,decoder,seq:u16::from_be_bytes([random[24],random[25]]),timestamp:u32::from_be_bytes(random[26..30].try_into().unwrap()),
            selected:0,first:false,media_seen:false,valid_audio:false,plain:false,tw:0,alt_probed:false,first_packet:false,agc:audio::MicAgc::new(self.config.mic_agc_max_db),p2p:p2p::Bind::default(),twcc:twcc::Recorder::default(),rtp_clock:Instant::now(),
            rx_audio:wire::RxStats::new(16000),jitter:wire::AdaptiveJitterBuffer::new(16000,20,200),audio_frame_samples:audio::SAMPLES,audio_tx_loss_perc:5,last_audio_rx_at:None,audio_rx_count:0,audio_plc_stall_streak:0,last_sr_mid:0,last_sr_at:None,highest_rx_seq:0,
            srtp_key_probe,srtp_auto:SrtpAutoProbe::new(probe_srtp),auto_audio_pt:if probe_srtp {opus_payload_type(&relay.codec)} else {None},is_mobile:relay.is_mobile,srtp_fallback_plain:relay.srtp_fallback_plain,
            video_tx_crypto:relay.srtp_key.as_deref().and_then(Srtp::new),video_crypto:relay.srtp_key.as_deref().and_then(Srtp::new),video:h264::Receiver::default(),video_decoder,self_video_decoder,video_peer:None,video_relay:None,video_on:false,last_pli:None,last_video_nack:None,last_video_report:Instant::now(),video_frames:video_rx,video_seq:u16::from_be_bytes([video_random[24],video_random[25]]),video_timestamp:u32::from_be_bytes(video_random[26..30].try_into().unwrap()),video_tx_started:None,video_generation:0,video_key_sent:false,ffmpeg_missing_sent:false,video_pacer:None,video_rtx:VideoRtxCache::new(),last_video_key_tx:None,last_video_pli_rx:None,last_video_source_reported:None,last_video_stats_at:None,last_audio_stats_at:Some(Instant::now()),video_rx_report:None,
            last_video_rx_ts:None,bwe:bwe::GccEstimator::new(),pacer:bwe::PriorityPacer::new(),twcc_sent:bwe::SentPacketHistory::new(),
        };
        let handle=thread::Builder::new().name("zrs-media".into()).spawn(move||worker.run()).map_err(|err|{
            self.record_failed_start(id,&families,Some(local_socket.to_string()),Some(clean_io_error(&err)));
            MediaError::Start
        })?;
        *self.last_diag.lock().unwrap()=None;
        *active=Some(Session {id,shared,worker:handle});Ok(())
    }
    fn send_init(&self,id:u32)->Result<(),MediaError> {self.with(id,|s|{s.init.store(true,Ordering::Release);Ok(())}).map_err(|_|MediaError::Init)}
    fn initial_init(&self,id:u32)->Option<tokio::sync::watch::Receiver<bool>> {
        self.with(id,|s|Ok(s.initial_init.subscribe())).ok()
    }
    fn relay_selected(&self,id:u32)->Option<tokio::sync::watch::Receiver<Option<RelayEndpoint>>> {
        self.with(id,|s|Ok(s.relay_selected.subscribe())).ok()
    }
    fn set_hold_media(&self,id:u32,hold:bool)->Result<(),MediaError>{self.with(id,|s|{s.hold.store(hold,Ordering::Release);Ok(())})}
    fn mark_answered(&self,id:u32){let _=self.with(id,|s|{s.answered.store(true,Ordering::Release);Ok(())});}
    fn configure_p2p(&self,id:u32,offer:&serde_json::Value,hosts:&[std::net::Ipv4Addr])->Option<u16>{
        self.with(id,|s|{
            if !s.local_socket.is_ipv4()||!s.state.lock().unwrap().srtp_wired{return Err(MediaError::Control);}
            let candidates=p2p::candidates(offer,hosts,self.config.allow_relay_loopback());
            if candidates.is_empty(){return Err(MediaError::Control);}
            *s.p2p_candidates.lock().unwrap()=candidates;
            Ok(s.local_socket.port())
        }).ok()
    }
    fn send_audio(&self,id:u32,bytes:&[u8])->Result<(),MediaError> {
        if bytes.is_empty()||bytes.len()>audio::MAX_FILE{return Err(MediaError::Control);}
        let handle=tokio::runtime::Handle::try_current().map_err(|_|MediaError::Control)?;let bytes=bytes.to_vec();
        self.with(id,|s|{
            let mut source=s.source.lock().unwrap();if let Some(job)=source.take(){job.abort();}s.flush.store(true,Ordering::Release);
            let shared=s.clone();*source=Some(handle.spawn(async move {
                shared.state.lock().unwrap().mic=Some(json!({"alive":true,"idle":false}));
                if let Ok(samples)=audio::file_pcm(bytes).await {for part in samples.chunks(audio::SAMPLES){
                    let mut frame=part.to_vec();frame.resize(audio::SAMPLES,0);
                    if shared.pcm_tx.send(audio::PcmFrame {samples:frame,microphone:false}).await.is_err(){break;}
                }}shared.state.lock().unwrap().mic=Some(json!({"alive":false,"idle":false}));
            }));Ok(())
        })
    }
    fn stop(&self,id:u32)->Result<(),MediaError> {
        let session={let mut slot=self.session.lock().unwrap();if slot.as_ref().is_none_or(|s|s.id!=id){return Ok(());}slot.take().unwrap()};
        session.shared.stop.store(true,Ordering::Release);
        session.shared.self_pictures.close();
        if let Some(feed)=session.shared.cam_feed.lock().unwrap().as_ref(){feed.clear_preview();}
        if let Some(job)=session.shared.source.lock().unwrap().take(){job.abort();}
        if let Some(job)=session.shared.sink.lock().unwrap().take(){job.abort();}
        if let Some(job)=session.shared.video_source.lock().unwrap().take(){job.abort();}
        let joined=session.worker.join();
        let final_counters=Self::snapshot_shared(&session.shared).counters;
        *self.last_diag.lock().unwrap()=Some((id,final_counters));
        joined.map_err(|_|MediaError::Stop)
    }
    fn control(&self,id:u32,command:&MediaCommand)->Result<MediaState,MediaError> {
        self.with(id,|s|{
            let settings=&command.settings;
            let video_target=matches!(command.target.as_str(),"video"|"upgrade"|"accept_video"|"both");
            let camera=super::devices::select_camera_url(settings);
            let camera=if video_target&&command.action=="start" {camera.map(|url|{
                let source=if url=="browser" {
                    // Webcam của trình duyệt: giữ MỘT nguồn khung suốt cuộc gọi (bật/tắt camera nhiều lần vẫn dùng lại).
                    let mut feed=s.cam_feed.lock().unwrap();
                    super::source::Source::Browser(feed.get_or_insert_with(super::browser_cam::BrowserFeed::new).clone())
                } else {
                    let parsed=super::source::Source::parse(url,self.config.source_root.as_deref(),self.config.allow_source_loopback()).map_err(|_|MediaError::Control)?;
                    if let Some(prev)=s.cam_feed.lock().unwrap().take(){prev.clear_preview();}
                    parsed
                };
                let profile=video::Profile::from_settings(settings).map_err(|_|MediaError::Control)?;
                Ok::<_,MediaError>((source,profile))
            }).transpose()?}else{None};
            for (key,gain,explicit_set) in [("mic_gain",&s.mic_gain,&s.mic_gain_set),("speaker_gain",&s.speaker_gain,&s.speaker_gain_set)] {
                if command.action=="gain" && key!=format!("{}_gain",command.target){continue;}
                if let Some(n)=settings[key].as_f64(){
                    if !n.is_finite()||!(0.0..=300.0).contains(&n){return Err(MediaError::Control);}
                    let mut was_set=explicit_set.lock().unwrap();
                    if command.action=="gain" {
                        *was_set=true;
                        *gain.lock().unwrap()=n;
                    } else if !*was_set {
                        *gain.lock().unwrap()=if n==0.0{100.0}else{n};
                    }
                }
            }
            if command.action=="start"&&matches!(command.target.as_str(),"upgrade"|"accept_video") {
                s.keyframe.store(true,Ordering::Release);
            }
            let mic_target=matches!(command.target.as_str(),"mic"|"both");
            let speaker_target=matches!(command.target.as_str(),"speaker"|"both");
            let mic_url=settings["mic_url"].as_str().unwrap_or("");
            let speaker_url=settings["speaker_url"].as_str().unwrap_or("");
            let duplex=audio::is_duplex(speaker_url);
            let start_mic=command.action=="start"&&mic_target&&(command.target=="mic"||!matches!(mic_url,""|"off"));
            let allow_loopback=self.config.allow_source_loopback();
            let mic=start_mic.then(||super::source::Source::parse(mic_url,self.config.source_root.as_deref(),allow_loopback))
                .transpose().map_err(|_|MediaError::Control)?;
            let needs_duplex=start_mic&&duplex&&s.sink.lock().unwrap().as_ref().is_none_or(|job|job.is_finished());
            let same_speaker=s.speaker_url.lock().unwrap().as_deref()==Some(speaker_url)
                &&s.sink.lock().unwrap().as_ref().is_some_and(|job|!job.is_finished());
            let start_speaker=command.action=="start"&&!same_speaker&&(needs_duplex||speaker_target&&(command.target=="speaker"||!matches!(speaker_url,""|"off")));
            let speaker_parsed=start_speaker.then(||super::source::Source::parse_http(speaker_url,allow_loopback))
                .transpose().map_err(|_|MediaError::Control)?;
            if command.action=="start"&&(mic_target||speaker_target) {
                let configured=echo::Settings::for_devices(settings,duplex,self.config.echo_delay,self.config.echo_ratio);
                let mut echo=s.echo.lock().unwrap();
                if echo.as_ref().map(|e|e.settings())!=configured {*echo=configured.map(|cfg|echo::EchoProcessor::new(cfg,echo::mode_from_env()));}
            }
            if speaker_target&&command.action=="stop" {
                if let Some(job)=s.sink.lock().unwrap().take(){job.abort();}
                *s.duplex_started.lock().unwrap()=None;
                *s.speaker_url.lock().unwrap()=None;
                *s.echo.lock().unwrap()=None;
                s.state.lock().unwrap().speaker=None;
            }
            if let Some(parsed_url)=speaker_parsed {
                let handle=tokio::runtime::Handle::try_current().map_err(|_|MediaError::Control)?;
                if let Some(job)=s.sink.lock().unwrap().take(){job.abort();}
                let shared=s.clone();let url=parsed_url.as_str().to_owned();let rx=s.speaker_output.subscribe();s.state.lock().unwrap().speaker=Some(json!({"alive":true}));
                *s.duplex_started.lock().unwrap()=duplex.then(Instant::now);
                *s.speaker_url.lock().unwrap()=Some(speaker_url.to_owned());
                *s.sink.lock().unwrap()=Some(handle.spawn(async move {
                    let playback=shared.clone();
                    let _=audio::speaker(url,allow_loopback,rx,move |pcm|{
                        if let Some(proc)=playback.echo.lock().unwrap().as_mut(){proc.note_far(pcm,Instant::now());}
                        let gain=*playback.speaker_gain.lock().unwrap();
                        if gain!=100.0 {
                            for p in pcm.chunks_exact_mut(2){let mut sample=[i16::from_le_bytes([p[0],p[1]])];audio::gain(&mut sample,gain);p.copy_from_slice(&sample[0].to_le_bytes());}
                        }
                    }).await;
                    shared.state.lock().unwrap().speaker=Some(json!({"alive":false}));
                }));
            }
            if mic_target&&command.action=="stop" {
                if let Some(job)=s.source.lock().unwrap().take(){job.abort();}
                s.flush.store(true,Ordering::Release);
                s.state.lock().unwrap().mic=None;
            }
            if let Some(source)=mic {
                let format=settings["mic_format"].as_str().unwrap_or("auto").to_owned();
                let settle=s.duplex_started.lock().unwrap().map(|at|(at+echo::DUPLEX_SETTLE).saturating_duration_since(Instant::now()));
                let handle=tokio::runtime::Handle::try_current().map_err(|_|MediaError::Control)?;
                if let Some(job)=s.source.lock().unwrap().take(){job.abort();}
                s.flush.store(true,Ordering::Release);
                let shared=s.clone();
                s.state.lock().unwrap().mic=Some(json!({"alive":true,"idle":false}));
                *s.source.lock().unwrap()=Some(handle.spawn(async move {
                    if let Some(wait)=settle {tokio::time::sleep(wait).await;}
                    let _=audio::mic(source,format,allow_loopback,shared.pcm_tx.clone()).await;
                    shared.state.lock().unwrap().mic=Some(json!({"alive":false,"idle":false}));
                }));
            }
            if video_target&&command.action=="stop" {
                let mut job=s.video_source.lock().unwrap();
                if let Some(job)=job.take(){job.abort();}
                s.video_active.store(false,Ordering::Release);
                if let Some(feed)=s.cam_feed.lock().unwrap().as_ref(){feed.clear_preview();}
                s.self_pictures.clear();
                s.state.lock().unwrap().video=None;
                *s.camera.lock().unwrap()=Some(false);
            }
            if let Some((source,profile))=camera {
                let handle=tokio::runtime::Handle::try_current().map_err(|_|MediaError::Control)?;
                let mut job=s.video_source.lock().unwrap();
                if let Some(job)=job.take(){job.abort();}
                s.self_pictures.clear();
                let generation=s.video_generation.fetch_add(1,Ordering::AcqRel)+1;
                s.video_active.store(true,Ordering::Release);
                s.state.lock().unwrap().video=Some(json!({"alive":false}));
                let shared=s.clone();let allow_loopback=self.config.allow_source_loopback();
                *job=Some(handle.spawn(async move {
                    let res=video::source_with_bwe(source,profile,generation,allow_loopback,shared.video_tx.clone(),shared.video_feedback.clone(),shared.video_source_info.clone(),shared.video_key_req.clone(),Some(shared.bwe_target.subscribe()),shared.encoder_metrics.clone()).await;
                    let missing=matches!(res,Err(video::VideoError::FfmpegMissing));
                    if missing {
                        shared.ffmpeg_missing.store(true,Ordering::Release);
                    }
                    let _source=shared.video_source.lock().unwrap();
                    if shared.video_generation.load(Ordering::Acquire)==generation&&shared.video_active.swap(false,Ordering::AcqRel) {
                        shared.state.lock().unwrap().video=Some(if missing {
                            json!({"alive":false,"error":"video_ffmpeg_missing"})
                        } else {
                            json!({"alive":false})
                        });
                        *shared.camera.lock().unwrap()=Some(false);
                    }
                }));
            }
            Ok(Self::snapshot_shared(s))
        })
    }
    fn snapshot(&self,id:u32)->Option<MediaState>{let slot=self.session.lock().unwrap();let s=slot.as_ref().filter(|s|s.id==id)?;Some(Self::snapshot_shared(&s.shared))}
    fn diagnostics(&self,id:u32)->Option<serde_json::Value>{
        if let Some(counters)={let slot=self.session.lock().unwrap();slot.as_ref().filter(|s|s.id==id).map(|s|Self::snapshot_shared(&s.shared).counters)} {
            return Some(counters);
        }
        self.last_diag.lock().unwrap().as_ref().filter(|(cid,_)|*cid==id).map(|(_,v)|v.clone())
    }
    fn subscribe_audio(&self,token:&str)->Option<broadcast::Receiver<Vec<u8>>> {
        use subtle::ConstantTimeEq;
        let slot=self.session.lock().unwrap();let s=&slot.as_ref()?.shared;
        if s.stop.load(Ordering::Acquire)||s.output.receiver_count()>=16||!bool::from(s.token.as_bytes().ct_eq(token.as_bytes())){return None;}Some(s.output.subscribe())
    }
    fn send_pcm(&self,id:u32,bytes:&[u8])->Result<(),MediaError> {
        if bytes.is_empty()||bytes.len()>64000||bytes.len()%640!=0{return Err(MediaError::Control);}
        self.with(id,|s|{
            // Mic từ trình duyệt: độ trễ hàng đợi bị CHẶN ở ~160 ms. Trước đây hàng đợi chứa tới 100 khung (2 giây) mà chỉ rút 1 khung/20 ms, nên chỉ cần
            // trình duyệt gửi dư một chút (lệch đồng hồ 48k↔16k, mạng giật rồi dồn cục) là phần dư KHÔNG BAO GIỜ tiêu hết ⇒ tiếng sang máy bên kia
            // chậm vài trăm ms đến 2 s mãi mãi. Dư thì bỏ phần mới đến (không báo lỗi, để trình duyệt không ngắt mic).
            let now=Instant::now();
            let queued=s.pcm_tx.max_capacity().saturating_sub(s.pcm_tx.capacity());
            let incoming=bytes.len()/640;
            let take=browser_pcm_room(queued,incoming);
            if take>0 {
                let permits=s.pcm_tx.try_reserve_many(take).map_err(|_|MediaError::Control)?;
                for (permit,chunk) in permits.zip(bytes.chunks_exact(640).take(take)){
                    let samples=chunk.chunks_exact(2).map(|v|i16::from_le_bytes([v[0],v[1]])).collect();
                    permit.send(audio::PcmFrame {samples,microphone:false});
                }
            }
            let depth=s.pcm_tx.max_capacity().saturating_sub(s.pcm_tx.capacity()) as u32;
            let mut stats=s.stats.lock().unwrap();
            stats.mic_chunks_rx=stats.mic_chunks_rx.saturating_add(incoming as u64);
            if stats.last_mic_rx_at.is_some_and(|prev|now.saturating_duration_since(prev)>Duration::from_millis(60)) {
                stats.mic_late_60ms=stats.mic_late_60ms.saturating_add(1);
            }
            stats.last_mic_rx_at=Some(now);
            stats.mic_queue_depth=depth;
            if take<incoming{
                stats.mic_skipped=stats.mic_skipped.saturating_add((incoming-take) as u32);
            }
            Ok(())
        })
    }
    fn video_in(&self,id:u32,jpeg:&[u8])->Result<(),super::browser_cam::FeedError>{
        use super::browser_cam::FeedError;
        let feed=self.with(id,|s|Ok(s.cam_feed.lock().unwrap().clone())).map_err(|_|FeedError::NoSource)?.ok_or(FeedError::NoSource)?;
        feed.push(jpeg)
    }
    fn camera_state(&self,id:u32,on:bool)->Result<(),MediaError>{self.with(id,|s|{*s.camera.lock().unwrap()=Some(on);Ok(())})}
    fn video_snapshot(&self,id:u32)->Option<Option<Vec<u8>>>{self.with(id,|s|Ok(s.pictures.latest())).ok()}
    fn subscribe_video(&self,token:&str)->Option<VideoViewer>{
        use subtle::ConstantTimeEq;let slot=self.session.lock().unwrap();let s=&slot.as_ref()?.shared;
        if s.stop.load(Ordering::Acquire)||!bool::from(s.video_token.as_bytes().ct_eq(token.as_bytes())){return None;}
        let viewer=s.pictures.subscribe()?;s.keyframe.store(true,Ordering::Release);Some(viewer)
    }
    fn subscribe_video_raw(&self,token:&str)->Option<RawVideoViewer>{
        use subtle::ConstantTimeEq;let slot=self.session.lock().unwrap();let s=&slot.as_ref()?.shared;
        if s.stop.load(Ordering::Acquire)||!bool::from(s.video_token.as_bytes().ct_eq(token.as_bytes())){return None;}
        let viewer=s.pictures.subscribe_raw_viewer()?;s.keyframe.store(true,Ordering::Release);Some(viewer)
    }
    fn self_video_snapshot(&self,id:u32)->Option<Option<Vec<u8>>>{
        self.with(id,|s|{
            if !s.video_active.load(Ordering::Acquire){return Ok(None);}
            if let Some(feed)=s.cam_feed.lock().unwrap().as_ref(){return Ok(feed.latest_preview());}
            Ok(s.self_pictures.latest())
        }).ok()
    }
    fn subscribe_self_video(&self,id:u32)->Option<VideoViewer>{
        self.with(id,|s|{
            if !s.video_active.load(Ordering::Acquire)||s.stop.load(Ordering::Acquire){return Ok(None);}
            if let Some(feed)=s.cam_feed.lock().unwrap().as_ref(){return Ok(feed.subscribe_preview());}
            Ok(s.self_pictures.subscribe())
        }).ok().flatten()
    }
    fn peer_video_state(&self, id: u32, enabled: bool) {
        let _ = self.with(id, |s| {
            let mut q = s.peer_camera.lock().unwrap();
            if q.len() >= 16 { q.pop_front(); }
            q.push_back(enabled);
            Ok(())
        });
    }
    fn send_control(&self,id:u32,code:u8,json:Option<&str>)->Result<(),MediaError>{
        self.with(id,|s|{
            let mut queue=s.control_tx.lock().unwrap();
            if queue.len()>=8{queue.pop_front();}
            queue.push_back((code,json.map(str::to_owned)));
            Ok(())
        })
    }
}

/// Số khung 20 ms tối đa được phép nằm chờ gửi từ mic trình duyệt (8 khung = 160 ms).
const BROWSER_BACKLOG_FRAMES:usize=8;
/// Còn bao nhiêu khung nhận thêm được khi hàng đợi đang có `queued` khung.
fn browser_pcm_room(queued:usize,incoming:usize)->usize{incoming.min(BROWSER_BACKLOG_FRAMES.saturating_sub(queued))}

struct PendingVideoFrame {
    chunks: Vec<Vec<u8>>,
    next_index: usize,
    generation: u64,
    key: bool,
    timestamp: u32,
    started_at: Instant,
    budget: Duration,
}

fn pacing_budget(packet_count: usize, fps: f64) -> Duration {
    if packet_count <= 1 {
        return Duration::ZERO;
    }
    let clamped_fps = if fps.is_finite() { fps.clamp(5.0, 60.0) } else { 15.0 };
    let frame_cap = Duration::from_secs_f64((0.9 / clamped_fps).min(0.1));
    let per_packet_cap = Duration::from_millis(2)
        .saturating_mul(u32::try_from(packet_count - 1).unwrap_or(u32::MAX));
    frame_cap.min(per_packet_cap)
}

fn paced_target_sent(total: usize, elapsed: Duration, budget: Duration) -> usize {
    if total == 0 {
        return 0;
    }
    if budget.is_zero() || elapsed >= budget {
        return total;
    }
    let extra = ((total - 1) as u128).saturating_mul(elapsed.as_nanos()) / budget.as_nanos();
    (1usize.saturating_add(usize::try_from(extra).unwrap_or(total))).min(total)
}

// Bằng chứng libzrtc.so: `RtpPacketHistory::SetStorePacketsStatus(true, 600)` (`0x5c8260`),
// `VCMJitterBuffer::SetNackSettings(50, ...)` (`0x6ed0c8`).
const VIDEO_RTX_SLOTS: usize = 600;
const VIDEO_RTX_MAX_AGE: Duration = Duration::from_secs(3);
const VIDEO_RTX_MIN_GAP: Duration = Duration::from_millis(40);
const VIDEO_RTX_MAX_RETRIES: u8 = 3;
const VIDEO_RTX_BURST_CAP: usize = 50;

struct VideoRtxEntry {
    seq: u16,
    session: [u8; 4],
    generation: u64,
    sent_at: Instant,
    last_rtx: Option<Instant>,
    rtx_count: u8,
    packet: Vec<u8>,
}

struct VideoRtxCache {
    slots: Vec<Option<VideoRtxEntry>>,
}

impl VideoRtxCache {
    fn new() -> Self {
        Self {
            slots: (0..VIDEO_RTX_SLOTS).map(|_| None).collect(),
        }
    }

    fn clear(&mut self) {
        for slot in &mut self.slots {
            *slot = None;
        }
    }

    fn insert(
        &mut self,
        seq: u16,
        session: [u8; 4],
        generation: u64,
        packet: Vec<u8>,
        now: Instant,
    ) {
        self.slots[usize::from(seq) % VIDEO_RTX_SLOTS] = Some(VideoRtxEntry {
            seq,
            session,
            generation,
            sent_at: now,
            last_rtx: None,
            rtx_count: 0,
            packet,
        });
    }

    fn retransmit(
        &mut self,
        seq: u16,
        session: [u8; 4],
        generation: u64,
        now: Instant,
    ) -> Option<&[u8]> {
        let entry = self.slots[usize::from(seq) % VIDEO_RTX_SLOTS].as_mut()?;
        if entry.seq != seq
            || entry.session != session
            || entry.generation != generation
            || entry.rtx_count >= VIDEO_RTX_MAX_RETRIES
            || now.saturating_duration_since(entry.sent_at) > VIDEO_RTX_MAX_AGE
            || !entry
                .last_rtx
                .is_none_or(|at| now.saturating_duration_since(at) >= VIDEO_RTX_MIN_GAP)
        {
            return None;
        }
        entry.last_rtx = Some(now);
        entry.rtx_count += 1;
        Some(entry.packet.as_slice())
    }
}

fn should_drop_until_keyframe(
    _last_key_tx: Option<Instant>,
    last_pli_drop: Option<Instant>,
    now: Instant,
) -> bool {
    // A just-sent IDR may have been lost. Forward the first PLI immediately;
    // the encoder retains requests received during its restart cooldown.
    last_pli_drop.is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_millis(1000))
}

struct Relay {rtp:SocketAddr,rtcp:SocketAddr,session:Option<[u8;4]>,dropped:bool,sent:bool,join_sent:bool}
struct Worker {
    socket:UdpSocket,relays:Vec<Relay>,call:u32,own:u32,peer:Option<u32>,audio_peer_ssrc:Option<u32>,role:CallRole,options:MediaOptions,config:UdpConfig,token:String,
    crypto_tx:Option<Srtp>,crypto_rx:Option<Srtp>,shared:Arc<Shared>,events:mpsc::UnboundedSender<MediaEvent>,pcm:mpsc::Receiver<audio::PcmFrame>,
    encoder:opus::Encoder,decoder:opus::Decoder,seq:u16,timestamp:u32,selected:usize,first:bool,media_seen:bool,valid_audio:bool,plain:bool,tw:u16,alt_probed:bool,first_packet:bool,agc:audio::MicAgc,
    video_tx_crypto:Option<Srtp>,video_crypto:Option<Srtp>,video:h264::Receiver,video_decoder:video::Decoder,self_video_decoder:video::Decoder,video_peer:Option<u32>,video_relay:Option<usize>,video_on:bool,last_pli:Option<Instant>,last_video_nack:Option<Instant>,last_video_report:Instant,
    video_frames:mpsc::Receiver<video::VideoFrame>,video_seq:u16,video_timestamp:u32,video_tx_started:Option<Instant>,video_generation:u64,video_key_sent:bool,ffmpeg_missing_sent:bool,
    video_pacer:Option<PendingVideoFrame>,video_rtx:VideoRtxCache,last_video_key_tx:Option<Instant>,last_video_pli_rx:Option<Instant>,last_video_source_reported:Option<(u64, VideoSourceInfo)>,last_video_stats_at:Option<Instant>,last_audio_stats_at:Option<Instant>,video_rx_report:Option<(Instant,u64)>,
    p2p:p2p::Bind,twcc:twcc::Recorder,rtp_clock:Instant,
    rx_audio:wire::RxStats,jitter:wire::AdaptiveJitterBuffer,audio_frame_samples:usize,audio_tx_loss_perc:i32,last_audio_rx_at:Option<Instant>,audio_rx_count:u64,audio_plc_stall_streak:u8,last_sr_mid:u32,last_sr_at:Option<Instant>,highest_rx_seq:u16,
    srtp_key_probe:SrtpKeyProbe,srtp_auto:SrtpAutoProbe,auto_audio_pt:Option<u8>,is_mobile:bool,srtp_fallback_plain:bool,
    last_video_rx_ts:Option<u32>,
    bwe:bwe::GccEstimator,pacer:bwe::PriorityPacer,twcc_sent:bwe::SentPacketHistory,
}
impl Worker {
    fn send(&self,p:&[u8],addr:SocketAddr)->bool {
        match self.socket.send_to(p,addr) {
            Ok(_)=>true,
            Err(err)=>{
                let mut stats=self.shared.stats.lock().unwrap();
                stats.send_errors=stats.send_errors.saturating_add(1);
                stats.last_send_error=Some(clean_io_error(&err));
                if let Some(i)=self.relays.iter().position(|r|r.rtp==addr||r.rtcp==addr) {
                    if let Some(rs)=stats.per_relay.get_mut(i) {
                        rs.send_errors=rs.send_errors.saturating_add(1);
                    }
                }
                false
            }
        }
    }
    fn init_relay(&mut self,i:usize,command:u16) {
        if self.relays[i].dropped{return;}
        let p=wire::init(self.own,command,self.call,self.peer.unwrap_or(0),&self.token);
        if self.send(&p,self.relays[i].rtp) {
            let mut stats=self.shared.stats.lock().unwrap();
            stats.probe_tx=stats.probe_tx.saturating_add(1);
            stats.setup_init_tx=stats.setup_init_tx.saturating_add(1);
            if let Some(rs)=stats.per_relay.get_mut(i) {
                rs.probe_tx=rs.probe_tx.saturating_add(1);
            }
            if command==13 {self.relays[i].join_sent=true;stats.join_tx+=1;}
            else {self.relays[i].sent=true;}
        } else if command==13 {
            self.relays[i].join_sent=true;
        } else {
            self.relays[i].sent=true;
        }
    }
    fn alternates(&mut self) {
        if self.alt_probed || self.config.setup_retries==0{return;}self.alt_probed=true;
        for i in 0..self.relays.len(){if i!=self.selected && self.relays[i].session.is_none(){self.init_relay(i,wire::role_command(self.role));}}
    }
    fn follow(&mut self,i:usize) {
        // Như Python `_maybe_follow_phone`: chỉ MỘT lần mỗi cuộc, chỉ khi relay chính CHƯA có media của điện thoại và relay phụ đã Join (có phiên riêng).
        // P0-1: chi follow relay co media peer hop le (follow chi duoc goi sau khi giai ma/RTCP hop le); dong bo lua chon ve service qua relay_selected
        // de answer dong bang cung tuple (session, role, selected RTP/RTCP).
        if i==self.selected || self.first || self.media_seen || self.role==CallRole::Caller || self.relays[i].session.is_none() || self.shared.stats.lock().unwrap().switched{return;}
        let old=self.selected;self.selected=i;self.srtp_key_probe.reset_streaks();let mut stats=self.shared.stats.lock().unwrap();stats.selected=i;stats.switched=true;drop(stats);
        self.shared.relay_selected.send_replace(Some(RelayEndpoint {rtp_address:self.relays[i].rtp.to_string(),rtcp_address:self.relays[i].rtcp.to_string()}));
        if !self.relays[old].dropped {let _=self.events.send(MediaEvent::RelayDropped {index:old});}
    }
    fn peer(&self,id:u32)->bool {id!=0 && id!=self.own && self.peer.is_none_or(|peer|peer==id)}
    fn receive(&mut self,p:&[u8],addr:SocketAddr) {
        if self.shared.stop.load(Ordering::Acquire){return;}
        {
            let mut stats=self.shared.stats.lock().unwrap();
            stats.rx_total=stats.rx_total.saturating_add(1);
        }
        if p.first()==Some(&0x7f) {
            if let Some(rtp)=self.p2p.receive(self.call,addr,p,&self.socket) {
                self.receive_audio(rtp,None,Some(addr));
            }
            return;
        }
        let Some(i)=self.relays.iter().position(|r|r.rtp==addr||r.rtcp==addr)else{
            let mut stats=self.shared.stats.lock().unwrap();
            if p.len()>=36 && p[0]==2 && p[1]==0x7e {
                stats.type02_rx=stats.type02_rx.saturating_add(1);
                stats.last_recv_error=Some("type-02 from unlisted relay".into());
            } else {
                stats.unknown_rx=stats.unknown_rx.saturating_add(1);
            }
            return;
        };
        {
            let mut stats=self.shared.stats.lock().unwrap();
            if let Some(rs)=stats.per_relay.get_mut(i) {
                rs.rx_total=rs.rx_total.saturating_add(1);
            }
        }
        if p.is_empty() {
            let mut stats=self.shared.stats.lock().unwrap();
            stats.unknown_rx=stats.unknown_rx.saturating_add(1);
            if let Some(rs)=stats.per_relay.get_mut(i) {
                rs.unknown_rx=rs.unknown_rx.saturating_add(1);
            }
            return;
        }
        if self.relays[i].dropped{return;}
        if p[0]==2 {
            if i==self.selected&&self.relays[i].session.is_some(){
                if let Some(enabled)=wire::peer_camera(p,self.own,self.peer){
                    self.peer_video_changed(enabled);return;
                }
                if let Some(ctrl)=wire::parse_relay_control(p,self.own,self.peer){
                    let _=self.events.send(MediaEvent::PeerControl {code:ctrl.code,json:ctrl.json});
                    return;
                }
            }
            if wire::peer_end(p,self.own,self.call) && self.peer(u32::from_le_bytes(p[10..14].try_into().unwrap())) {
                self.relays[i].dropped=true;
                let _=self.events.send(MediaEvent::RelayDropped {index:i});
                if i==self.selected {
                    if self.first || self.role==CallRole::Caller || self.relays.iter().all(|r|r.dropped) {
                        self.srtp_key_probe.finish(None, &self.events);
                        let _=self.events.send(MediaEvent::PeerEnded);
                        self.shared.stop.store(true,Ordering::Release);
                    } else {
                        if let Some(j)=self.relays.iter().position(|r|!r.dropped&&r.session.is_some()) {
                            self.selected=j;
                            self.srtp_key_probe.reset_streaks();
                            let chosen=RelayEndpoint {rtp_address:self.relays[j].rtp.to_string(),rtcp_address:self.relays[j].rtcp.to_string()};
                            self.shared.relay_selected.send_if_modified(|current| {
                                if current.as_ref()==Some(&chosen){false}else{*current=Some(chosen);true}
                            });
                            self.shared.stats.lock().unwrap().selected=j;
                        }
                        self.alternates();
                    }
                }
                return;
            }
            if p.len()==25 && matches!(p[1],1|0x7e) {
                self.shared.stats.lock().unwrap().ping_reply_rx+=1;
                return;
            }
            if p.len()>=36 && p[1]==0x7e {
                {
                    let mut stats=self.shared.stats.lock().unwrap();
                    stats.type02_rx=stats.type02_rx.saturating_add(1);
                    if let Some(rs)=stats.per_relay.get_mut(i) {
                        rs.type02_rx=rs.type02_rx.saturating_add(1);
                    }
                }
                let session=if self.relays[i].sent {wire::reply(p,self.own,self.call,wire::role_command(self.role))}else{None}
                    .or_else(||self.relays[i].join_sent.then(||wire::reply(p,self.own,self.call,13)).flatten());
                if let Some(session)=session {
                    // Save at Init, not only Join. The patched Python regression.
                    // P0-1 (port tu nhanh cuu): ACK cua backup KHONG tu thay relay chinh — chi chon khi
                    // chinh no la relay nay, hoac role Caller, hoac relay chinh da dropped.
                    let select=!self.first
                        &&(i==self.selected||self.role==CallRole::Caller||self.relays[self.selected].dropped)
                        &&(self.relays[self.selected].session.is_none()
                            ||self.relays[self.selected].dropped
                            ||(self.role==CallRole::Caller&&i==0));
                    self.relays[i].session=Some(session);
                    if let Some(rs)=self.shared.stats.lock().unwrap().per_relay.get_mut(i) {rs.joined=true;}
                    if select {
                        if self.selected != i { self.srtp_key_probe.reset_streaks(); }
                        self.selected=i;self.shared.stats.lock().unwrap().selected=i;
                        let chosen=RelayEndpoint {rtp_address:self.relays[i].rtp.to_string(),rtcp_address:self.relays[i].rtcp.to_string()};
                        self.shared.relay_selected.send_if_modified(|current| {
                            if current.as_ref()==Some(&chosen){false}else{*current=Some(chosen);true}
                        });
                    }
                } else {
                    self.shared.stats.lock().unwrap().last_recv_error=Some("type-02 rejected by parser".into());
                }
                return;
            }
            let mut stats=self.shared.stats.lock().unwrap();
            stats.unknown_rx=stats.unknown_rx.saturating_add(1);
            if let Some(rs)=stats.per_relay.get_mut(i) {
                rs.unknown_rx=rs.unknown_rx.saturating_add(1);
            }
            return;
        }
        if p[0]==1 {
            self.shared.stats.lock().unwrap().ping_reply_rx+=1;
            return;
        }
        if self.relays[i].session.is_none(){
            let mut stats=self.shared.stats.lock().unwrap();
            stats.unknown_rx=stats.unknown_rx.saturating_add(1);
            if let Some(rs)=stats.per_relay.get_mut(i) {
                rs.unknown_rx=rs.unknown_rx.saturating_add(1);
            }
            return;
        }
        if p[0]==5||p[0]==15 {
            if p.len()<13{return;}
            if let Some((peer,bye))=wire::parse_rtcp(&p[5..],self.own) {
                let valid_sender=if p[0]==15 {peer!=0&&peer!=self.own&&self.video_peer.is_none_or(|vp|vp==peer)}else{self.peer(peer)};
                if valid_sender {
                    self.follow(i);if i!=self.selected{return;}
                    let now = Instant::now();
                    let mut bwe_updated = false;
                    let mut twcc_rx = false;
                    if let Some(rr) = bwe::parse_rr_feedback(&p[5..], self.own, bwe::current_ntp_mid()) {
                        self.bwe.on_rr(&rr, now);
                        bwe_updated = true;
                    }
                    if let Some(fb) = bwe::parse_twcc_feedback(&p[5..]) {
                        self.bwe.on_twcc(&fb, &self.twcc_sent, now);
                        bwe_updated = true;
                        twcc_rx = true;
                    }
                    if bwe_updated {
                        {
                            let mut stats = self.shared.stats.lock().unwrap();
                            if twcc_rx {
                                stats.twcc_rx_fb = stats.twcc_rx_fb.saturating_add(1);
                            }
                            stats.bwe_kbps = self.bwe.estimate_kbps();
                            stats.rtt_ms = self.bwe.rtt_ms();
                            stats.video_suspended = self.bwe.is_video_suspended();
                        }
                        let next = video::BandwidthTarget {
                            target_kbps: self.bwe.video_target_kbps(),
                            suspended: self.bwe.is_video_suspended(),
                        };
                        let _ = self.shared.bwe_target.send_if_modified(|cur| {
                            if *cur != next {
                                *cur = next;
                                true
                            } else {
                                false
                            }
                        });
                    }
                    if p[0]==15{
                        let fb = {
                            let mut guard = self.shared.video_feedback.lock().unwrap();
                            wire::note_video_feedback(&p[5..], peer, self.own, &mut guard);
                            *guard
                        };
                        {
                            let mut stats = self.shared.stats.lock().unwrap();
                            stats.video_rtcp += 1;
                            stats.video_rtcp_blocks = fb.blocks;
                            stats.video_rtcp_loss = fb.loss;
                            stats.video_rtcp_nack = fb.nack;
                            stats.video_rtcp_pli = fb.pli;
                            stats.video_rtcp_jitter = fb.jitter;
                        }
                        let nack_seqs = wire::video_nack_seqs(&p[5..], peer, self.own);
                        if !nack_seqs.is_empty()
                            && self.shared.video_active.load(Ordering::Acquire)
                            && !self.shared.hold.load(Ordering::Acquire)
                            && self.options.enabled
                        {
                            let relay = &self.relays[self.selected];
                            if let Some(session) = relay.session.filter(|_| !relay.dropped) {
                                let rtp_addr = relay.rtp;
                                let generation = self.video_generation;
                                let mut resent = 0u32;
                                for seq in nack_seqs.into_iter().take(VIDEO_RTX_BURST_CAP) {
                                    if let Some(pkt) = self.video_rtx.retransmit(seq, session, generation, now) {
                                        if self.socket.send_to(pkt, rtp_addr).is_ok() {
                                            resent = resent.saturating_add(1);
                                        }
                                    }
                                }
                                if resent > 0 {
                                    let mut stats = self.shared.stats.lock().unwrap();
                                    stats.video_rtx_tx = stats.video_rtx_tx.wrapping_add(resent);
                                }
                            }
                        }
                        if wire::video_key_requested(&p[5..], peer, self.own) {
                            let passthrough_active = self.video_key_sent
                                && (*self
                                    .shared
                                    .video_source_info
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner()))
                                .as_ref()
                                .is_some_and(|(g, info)| {
                                    *g == self.video_generation && info.passthrough
                                });
                            if !passthrough_active
                                && should_drop_until_keyframe(
                                    self.last_video_key_tx,
                                    self.last_video_pli_rx,
                                    now,
                                )
                            {
                                self.video_key_sent = false;
                                self.last_video_pli_rx = Some(now);
                            }
                            // Do not lose feedback during cooldown: the encoder coalesces it.
                            self.shared.video_key_req.request();
                        }
                    }else{
                        self.shared.stats.lock().unwrap().rtcp+=1;
                        if let Some(mid)=wire::parse_sr_middle_ntp(&p[5..]) {
                            let now_ms=self.rtp_clock.elapsed().as_secs_f64()*1000.0;
                            self.last_sr_mid=mid;
                            self.last_sr_at=Some(Instant::now());
                            self.rx_audio.on_sr_middle_ntp(mid,now_ms);
                        }
                        if let Some(frac)=wire::parse_rtcp_fraction_lost(&p[5..],self.own) {
                            // Bằng chứng libzrtc.so: `Peer::onReceiveAudioRtcp` (`0x50fdc8`) -> `setAudioLossRate` (`0x57d9e0`, kẹp 0..40%).
                            let perc=wire::loss_fraction_to_opus_perc(frac);
                            if perc!=self.audio_tx_loss_perc {
                                self.audio_tx_loss_perc=perc;
                                let _=self.encoder.set_packet_loss_perc(perc);
                            }
                        }
                        if bye {
                            self.srtp_key_probe.finish(None, &self.events);
                            let _=self.events.send(MediaEvent::PeerEnded);self.shared.stop.store(true,Ordering::Release);
                        }
                    }
                }
            }return;
        }
        if p[0]==14 {self.receive_video(p,i);return;}
        // Như Python `_on_media`: gói RTP âm thanh THÔ đầu tiên từ relay CHÍNH đã tính là «điện thoại ở relay này», TRƯỚC khi kiểm SRTP/giải mã.
        // Trước đây Rust chỉ đặt `first` sau khi giải mã được tiếng, nên gói đầu bị loại (SRTP/pt/replay) khiến relay phụ có cơ hội «kéo» cuộc gọi sang.
        if p[0]==4 {if i==self.selected{self.media_seen=true;}self.receive_audio(&p[1..],Some(i),None);return;}
        let mut stats=self.shared.stats.lock().unwrap();
        stats.unknown_rx=stats.unknown_rx.saturating_add(1);
        if let Some(rs)=stats.per_relay.get_mut(i) {
            rs.unknown_rx=rs.unknown_rx.saturating_add(1);
        }
    }
    fn unprotect_media(&mut self, rtp: &[u8], stream: SrtpStream, selected: bool) -> Option<Vec<u8>> {
        let crypto = match stream {
            SrtpStream::Audio => &mut self.crypto_rx,
            SrtpStream::Video => &mut self.video_crypto,
        };
        let Some(crypto) = crypto else { return Some(rtp.to_vec()); };
        if let Some(plain) = crypto.unprotect(rtp) {
            self.srtp_auto.authenticated();
            // A secondary relay's allocation key does not establish the selected relay's key.
            if selected { self.srtp_key_probe.finish(None, &self.events); }
            return Some(plain);
        }
        if !selected || self.relays[self.selected].session.is_none() || self.srtp_key_probe.candidates.is_empty() {
            return None;
        }
        if crypto.diagnose_fail(rtp) != SrtpFailKind::AuthTag {
            self.srtp_key_probe.reset_streaks();
            return None;
        }
        let (winner, plain) = self.srtp_key_probe.observe(stream, rtp)?;
        // One authenticated tag proves SRTP is in use even before the key can be selected.
        self.srtp_auto.authenticated();
        if self.srtp_key_probe.candidates[winner].streak < 3 { return None; }
        let candidate = self.srtp_key_probe.finish(Some(winner), &self.events)?;
        let [audio_rx, video_rx] = candidate.rx;
        // Keep each sender's sequence/ROC and adopt the receivers' authenticated trial state.
        if let Some(tx) = &mut self.crypto_tx { tx.rekey_sender(&audio_rx); }
        if let Some(tx) = &mut self.video_tx_crypto { tx.rekey_sender(&video_rx); }
        self.crypto_rx = Some(audio_rx);
        self.video_crypto = Some(video_rx);
        Some(plain)
    }

    fn commit_plain_rtp(&mut self, stream: &'static str, pt: u8) {
        self.srtp_key_probe.finish(None, &self.events);
        self.crypto_rx = None;
        self.crypto_tx = None;
        self.video_crypto = None;
        self.video_tx_crypto = None;
        self.shared.state.lock().unwrap().srtp_wired = false;
        if self.srtp_fallback_plain {
            let _ = self.events.send(MediaEvent::SrtpFallback { stream, pt, packets: 10 });
        } else {
            let _ = self.events.send(MediaEvent::SrtpAuto { result: "plain", packets: 10 });
        }
    }

    fn receive_audio(&mut self,rtp:&[u8],relay:Option<usize>,direct:Option<SocketAddr>) {
        // Reject our reflected SSRC before touching replay/ROC state.
        let selected = relay == Some(self.selected);
        let fallback_armed = !self.srtp_fallback_plain || self.shared.answered.load(Ordering::Acquire);
        let fallback_relay = relay.filter(|&i| {
            i == self.selected || (self.srtp_fallback_plain && self.relay_media_allowed(i))
        });
        if rtp.len()<12 {
            if selected { self.srtp_key_probe.reset_streaks(); }
            if fallback_armed {
                if let Some(idx) = fallback_relay {
                    self.srtp_auto.observe_plain_relay(idx, false, 0);
                }
            }
            return;
        }
        if relay.is_some_and(|i|!self.relay_media_allowed(i))
            || direct.is_some_and(|addr|self.crypto_rx.is_none()||self.p2p.selected.is_some_and(|(selected,_)|selected!=addr)){return;}
        let raw_ssrc=u32::from_be_bytes(rtp[8..12].try_into().unwrap());
        if !self.peer(raw_ssrc) || self.audio_peer_ssrc.is_some_and(|s|s!=raw_ssrc) {
            if selected { self.srtp_key_probe.reset_streaks(); }
            if fallback_armed {
                if let Some(idx) = fallback_relay {
                    self.srtp_auto.observe_plain_relay(idx, false, raw_ssrc);
                }
            }
            if raw_ssrc!=self.own {
                let mut stats=self.shared.stats.lock().unwrap();
                stats.ssrc_mismatch=stats.ssrc_mismatch.saturating_add(1);
            }
            return;
        }
        let expected_pt = accepts_audio_pt(self.role, rtp[1] & 127, self.is_mobile);
        let mut plain = self.unprotect_media(rtp, SrtpStream::Audio, selected);
        if plain.is_none() && self.crypto_rx.is_some() {
            let need_diag = self.shared.stats.lock().unwrap().srtp_fail_reason.is_none();
            let pending_auto = self.srtp_auto.pending();
            let fail_reason = if need_diag || pending_auto {
                self.crypto_rx.as_ref().map(|crypto| crypto.diagnose_fail(rtp).as_str()).unwrap_or("unknown")
            } else { "unknown" };
            let tag32 = (need_diag || pending_auto)
                && self.crypto_rx.as_ref().is_some_and(|crypto| crypto.matches_tag_len(rtp, 4));
            let candidate_auth = pending_auto
                && !tag32
                && self.srtp_key_probe.matches_any_tag(SrtpStream::Audio, rtp);
            if tag32 || candidate_auth {
                self.srtp_auto.authenticated();
            }
            let pending_auto = self.srtp_auto.pending();
            let payload = wire::rtp_payload(rtp);
            let plain_opus = (need_diag || (pending_auto && fallback_armed && fallback_relay.is_some()))
                && payload.is_some_and(|pl| {
                    let mut probe = [0i16; 1920];
                    opus::Decoder::new(16000, opus::Channels::Mono)
                        .ok()
                        .and_then(|mut dec| dec.decode(pl, &mut probe, false).ok())
                        .is_some_and(|n| n > 0)
                });
            if need_diag {
                if self.crypto_rx.is_some() {
                    let hdr = wire::rtp_header(rtp).unwrap_or(0);
                    let mut stats = self.shared.stats.lock().unwrap();
                    if stats.srtp_fail_reason.is_none() {
                        stats.srtp_fail_reason = Some(fail_reason);
                        stats.srtp_fail_len = u16::try_from(rtp.len()).unwrap_or(u16::MAX);
                        stats.srtp_fail_b0 = rtp[0];
                        stats.srtp_fail_pt = rtp[1] & 127;
                        stats.srtp_fail_hdr = u16::try_from(hdr).unwrap_or(u16::MAX);
                        stats.srtp_fail_tag32 = tag32;
                        stats.srtp_fail_plain_opus = plain_opus;
                    }
                }
            }
            if fallback_armed {
                if let Some(idx) = fallback_relay {
                    let fail_ok = if self.srtp_fallback_plain {
                        matches!(fail_reason, "tag" | "short" | "hdr")
                    } else {
                        fail_reason == "tag"
                    };
                    let pt_ready = self.srtp_fallback_plain || self.auto_audio_pt.is_some();
                    let candidate = pending_auto
                        && pt_ready
                        && expected_pt
                        && fail_ok
                        && plain_opus;
                    if self.srtp_auto.observe_plain_relay(idx, candidate, raw_ssrc) {
                        self.commit_plain_rtp("audio", rtp[1] & 127);
                        plain = Some(rtp.to_vec());
                    }
                }
            }
        }
        let Some(plain)=plain else {
            let mut stats=self.shared.stats.lock().unwrap();
            stats.dropped=stats.dropped.saturating_add(1);
            stats.srtp_fail=stats.srtp_fail.saturating_add(1);
            return;
        };
        let Some(payload)=wire::rtp_payload(&plain)else{self.shared.stats.lock().unwrap().dropped+=1;return;};
        let pt=plain[1]&127;let peer=u32::from_be_bytes(plain[8..12].try_into().unwrap());
        if !self.peer(peer) || self.audio_peer_ssrc.is_some_and(|s|s!=peer) || !accepts_audio_pt(self.role, pt, self.is_mobile) {self.shared.stats.lock().unwrap().dropped+=1;return;}
        let seq=u16::from_be_bytes([plain[2],plain[3]]);
        let ts=u32::from_be_bytes(plain[4..8].try_into().unwrap());
        let now=Instant::now();
        let now_ms=self.rtp_clock.elapsed().as_secs_f64()*1000.0;
        if self.audio_rx_count==0 {
            let mut decoded=[0i16;1920];
            let n=match self.decoder.decode(payload,&mut decoded,false){Ok(n) if n>0=>n,_=>{self.shared.stats.lock().unwrap().dropped+=1;return;}};
            if let Some(i)=relay {self.follow(i);if i!=self.selected{return;}}
            if let Some(addr)=direct {self.p2p.selected=Some((addr,now));self.shared.stats.lock().unwrap().p2p_rx+=1;}
            if let Some(tw)=twcc::sequence(&plain){self.twcc.add(tw,(self.rtp_clock.elapsed().as_micros()/250) as i64);}
            let rx_clock_hz = audio_pt_clock_hz(pt, self.is_mobile);
            self.rx_audio.set_clock_hz(rx_clock_hz);
            self.jitter.set_clock_hz(rx_clock_hz);
            self.rx_audio.on_packet(seq,ts,peer,now_ms);
            self.highest_rx_seq=seq;
            self.audio_peer_ssrc=Some(peer);
            self.peer=Some(peer);self.plain=plain[0]&16==0;self.first=true;self.valid_audio=true;
            if !self.first_packet {self.first_packet=true;let _=self.events.send(MediaEvent::FirstPhonePacket);}
            self.jitter.seed_first(seq,ts,now);
            self.audio_frame_samples=n.clamp(160,960);
            self.last_audio_rx_at=Some(now);
            self.audio_rx_count=1;
            self.audio_plc_stall_streak=0;
            let gain=*self.shared.speaker_gain.lock().unwrap();
            {
                let mut stats=self.shared.stats.lock().unwrap();
                stats.rx+=1;
                stats.jitter_target_ms=self.jitter.target_delay_ms;
                stats.jitter_dropped_late=self.jitter.dropped_late;
                stats.jitter_reordered=self.jitter.reordered;
            }
            self.emit_pcm(decoded[..n].to_vec(),gain);
            return;
        }
        if let Some(i)=relay {self.follow(i);if i!=self.selected{return;}}
        if let Some(addr)=direct {self.p2p.selected=Some((addr,now));self.shared.stats.lock().unwrap().p2p_rx+=1;}
        if let Some(tw)=twcc::sequence(&plain){self.twcc.add(tw,(self.rtp_clock.elapsed().as_micros()/250) as i64);}
        let rx_clock_hz = audio_pt_clock_hz(pt, self.is_mobile);
        self.rx_audio.set_clock_hz(rx_clock_hz);
        self.jitter.set_clock_hz(rx_clock_hz);
        self.rx_audio.on_packet(seq,ts,peer,now_ms);
        self.highest_rx_seq=seq;
        self.audio_peer_ssrc=Some(peer);
        self.peer=Some(peer);self.plain=plain[0]&16==0;self.first=true;self.valid_audio=true;
        if !self.first_packet {self.first_packet=true;let _=self.events.send(MediaEvent::FirstPhonePacket);}
        self.last_audio_rx_at=Some(now);
        self.audio_rx_count=self.audio_rx_count.saturating_add(1);
        self.audio_plc_stall_streak=0;
        let actions=self.jitter.push(seq,ts,payload.to_vec(),now);
        self.emit_audio_actions(actions);
        {
            let mut stats=self.shared.stats.lock().unwrap();
            stats.rx+=1;
            stats.jitter_target_ms=self.jitter.target_delay_ms;
            stats.jitter_dropped_late=self.jitter.dropped_late;
            stats.jitter_reordered=self.jitter.reordered;
        }
    }
    fn emit_pcm(&self,mut pcm:Vec<i16>,gain:f64) {
        for chunk in pcm.chunks(audio::SAMPLES) {
            let mut frame=Vec::with_capacity(audio::FRAME_BYTES);
            for sample in chunk{frame.extend(sample.to_le_bytes());}
            frame.resize(audio::FRAME_BYTES,0);
            let _=self.shared.speaker_output.send(frame);
        }
        audio::gain(&mut pcm,gain);
        for chunk in pcm.chunks(audio::SAMPLES) {let mut frame=Vec::with_capacity(audio::FRAME_BYTES);for x in chunk{frame.extend(x.to_le_bytes());}frame.resize(audio::FRAME_BYTES,0);let _=self.shared.output.send(frame);}
    }
    fn emit_audio_actions(&mut self, actions: Vec<wire::JitterAction>) {
        if actions.is_empty() {
            return;
        }
        let gain = *self.shared.speaker_gain.lock().unwrap();
        let mut decoded = [0i16; 1920];
        let mut dropped_delta: u32 = 0;
        let mut fec_delta: u64 = 0;
        let mut plc_delta: u64 = 0;
        for action in actions {
            match action {
                wire::JitterAction::Decode(pl) => match self.decoder.decode(&pl, &mut decoded, false) {
                    Ok(n) if n > 0 => {
                        self.audio_frame_samples = n.clamp(160, 960);
                        self.emit_pcm(decoded[..n].to_vec(), gain);
                    }
                    _ => {
                        dropped_delta = dropped_delta.saturating_add(1);
                    }
                },
                wire::JitterAction::DecodeFec(next_pl) => {
                    // Bằng chứng libzrtc.so: `AudioDecoderOpusImpl::DecodeRedundantInternal` (`0x755464` -> `decode_fec=1`),
                    // không thành công thì lùi sang Opus PLC (`GeneratePlc` `0x755558` -> `opus_decode(NULL, 0)`).
                    let frame_samples = self.audio_frame_samples.clamp(160, 960);
                    match self.decoder.decode(&next_pl, &mut decoded[..frame_samples], true) {
                        Ok(n) if n > 0 => {
                            self.emit_pcm(decoded[..n].to_vec(), gain);
                            fec_delta = fec_delta.saturating_add(1);
                        }
                        _ => {
                            if let Ok(n) = self.decoder.decode(&[], &mut decoded[..frame_samples], false) {
                                if n > 0 {
                                    self.emit_pcm(decoded[..n].to_vec(), gain);
                                    plc_delta = plc_delta.saturating_add(1);
                                }
                            }
                        }
                    }
                }
                wire::JitterAction::Plc => {
                    let frame_samples = self.audio_frame_samples.clamp(160, 960);
                    if let Ok(n) = self.decoder.decode(&[], &mut decoded[..frame_samples], false) {
                        if n > 0 {
                            self.emit_pcm(decoded[..n].to_vec(), gain);
                            plc_delta = plc_delta.saturating_add(1);
                        }
                    }
                }
            }
        }
        if dropped_delta > 0 || fec_delta > 0 || plc_delta > 0 {
            let mut stats = self.shared.stats.lock().unwrap();
            stats.dropped = stats.dropped.saturating_add(dropped_delta);
            stats.audio_fec_frames = stats.audio_fec_frames.saturating_add(fec_delta);
            stats.audio_plc_frames = stats.audio_plc_frames.saturating_add(plc_delta);
        }
    }
    fn relay_media_allowed(&self,i:usize)->bool {
        i==self.selected
            || (!self.first
                && !self.media_seen
                && self.role==CallRole::Callee
                && self.relays.get(i).is_some_and(|r|!r.dropped&&r.session.is_some())
                && !self.shared.stats.lock().unwrap().switched)
    }
    fn video_relay_allowed(&self,i:usize)->bool {
        self.relay_media_allowed(i)
    }
    fn note_video_bad(&mut self) {
        self.video.bad+=1;
        let mut stats=self.shared.stats.lock().unwrap();
        stats.video_bad=stats.video_bad.saturating_add(1);
    }
    fn note_video_bad_srtp(&mut self) {
        self.note_video_bad();
        let mut stats=self.shared.stats.lock().unwrap();
        stats.video_bad_srtp=stats.video_bad_srtp.saturating_add(1);
    }
    fn note_video_bad_pt(&mut self) {
        self.note_video_bad();
        let mut stats=self.shared.stats.lock().unwrap();
        stats.video_bad_pt=stats.video_bad_pt.saturating_add(1);
    }
    fn sync_video_deltas(&mut self, prev_bad: u64, prev_rtx_hit: u64) {
        let bad_delta = u32::try_from(self.video.bad.saturating_sub(prev_bad)).unwrap_or(u32::MAX);
        let rtx_delta = self.video.rtx_hit.saturating_sub(prev_rtx_hit);
        if bad_delta > 0 || rtx_delta > 0 {
            let mut stats = self.shared.stats.lock().unwrap();
            stats.video_bad = stats.video_bad.saturating_add(bad_delta);
            stats.video_bad_nal = stats.video_bad_nal.saturating_add(bad_delta);
            stats.video_rtx_hit = stats.video_rtx_hit.saturating_add(rtx_delta);
        }
    }
    fn skip_video_seq(&mut self, i: usize, peer: u32, plain: &[u8]) {
        if self.video_relay == Some(i) && self.video_peer == Some(peer) {
            let prev_bad = self.video.bad;
            let prev_rtx_hit = self.video.rtx_hit;
            let seq = u16::from_be_bytes([plain[2], plain[3]]);
            let frames = self.video.skip_seq(seq, Instant::now());
            self.sync_video_deltas(prev_bad, prev_rtx_hit);
            self.video_frames(frames);
        }
    }
    fn receive_video(&mut self,p:&[u8],i:usize) {
        let selected = i == self.selected;
        let fallback_armed = !self.srtp_fallback_plain || self.shared.answered.load(Ordering::Acquire);
        let fallback_allowed = selected || (self.srtp_fallback_plain && self.video_relay_allowed(i));
        if p.len()<14 {
            if selected { self.srtp_key_probe.reset_streaks(); }
            if fallback_armed && fallback_allowed {
                self.srtp_auto.observe_plain_video_relay(i, false, 0);
            }
            return;
        }
        let raw_ssrc=u32::from_be_bytes(p[9..13].try_into().unwrap());
        if raw_ssrc==0||raw_ssrc==self.own||!self.video_relay_allowed(i) {
            if selected { self.srtp_key_probe.reset_streaks(); }
            if fallback_armed && fallback_allowed {
                self.srtp_auto.observe_plain_video_relay(i, false, raw_ssrc);
            }
            return;
        }
        let rtp = &p[1..];
        let mut plain = self.unprotect_media(rtp, SrtpStream::Video, selected);
        if plain.is_none() && self.video_peer.is_some_and(|prev| prev != raw_ssrc) {
            if let Some(crypto) = self.video_crypto.as_ref() {
                if matches!(
                    crypto.diagnose_fail(rtp),
                    SrtpFailKind::Replay | SrtpFailKind::RocUnderflow | SrtpFailKind::AuthTag
                ) {
                    let mut trial = crypto.clone();
                    trial.reset_rx();
                    if let Some(ok) = trial.unprotect(rtp) {
                        self.video_crypto = Some(trial);
                        self.srtp_auto.authenticated();
                        plain = Some(ok);
                    }
                }
            }
        }
        if plain.is_none() && self.video_crypto.is_some() && self.srtp_auto.pending() {
            let authenticated_tag = self.video_crypto.as_ref().is_some_and(|crypto| crypto.matches_tag_len(rtp, 4))
                || self.srtp_key_probe.matches_any_tag(SrtpStream::Video, rtp);
            if authenticated_tag {
                self.srtp_auto.authenticated();
            } else if fallback_armed && fallback_allowed {
                let fail_ok = self.video_crypto.as_ref().is_some_and(|crypto| {
                    let kind = crypto.diagnose_fail(rtp);
                    if self.srtp_fallback_plain {
                        matches!(kind, SrtpFailKind::AuthTag | SrtpFailKind::Short | SrtpFailKind::Header)
                    } else {
                        kind == SrtpFailKind::AuthTag
                    }
                });
                let raw_pt = rtp[1] & 127;
                let candidate = fail_ok
                    && wire::rtp_payload(rtp).is_some_and(|pl| {
                        let (probe_pt, probe_pl) = if raw_pt == 118 {
                            let Some((inner_pt, inner_pl)) = unwrap_video_red(pl) else {
                                return false;
                            };
                            (inner_pt, inner_pl)
                        } else {
                            (raw_pt, pl)
                        };
                        video_pt_codec(probe_pt)
                            .is_some_and(|hint| h264::looks_like_plain_video_payload(probe_pl, Some(hint)))
                    });
                if self.srtp_auto.observe_plain_video_relay(i, candidate, raw_ssrc) {
                    self.commit_plain_rtp("video", raw_pt);
                    plain = Some(rtp.to_vec());
                }
            }
        }
        let Some(plain)=plain else{self.note_video_bad_srtp();return;};
        let peer=u32::from_be_bytes(plain[8..12].try_into().unwrap());
        if peer==0||peer==self.own{self.note_video_bad_pt();return;}
        let raw_pt=plain[1]&127;
        if raw_pt==119||raw_pt==101 {
            self.skip_video_seq(i, peer, &plain);
            return;
        }
        let Some(raw_payload)=wire::rtp_payload(&plain)else{
            self.video.invalidate();
            let mut stats=self.shared.stats.lock().unwrap();
            stats.video_bad=stats.video_bad.saturating_add(1);
            stats.video_bad_nal=stats.video_bad_nal.saturating_add(1);
            return;
        };
        let (eff_pt, payload) = if raw_pt == 118 {
            let Some((inner_pt, inner_pl)) = unwrap_video_red(raw_payload) else {
                self.note_video_bad_pt();
                return;
            };
            if inner_pt == 119 || inner_pt == 101 {
                self.skip_video_seq(i, peer, &plain);
                return;
            }
            (inner_pt, inner_pl)
        } else {
            (raw_pt, raw_payload)
        };
        let Some(codec_hint)=video_pt_codec(eff_pt) else {self.note_video_bad_pt();return;};
        if self.video_relay!=Some(i)||self.video_peer!=Some(peer){self.video.restart();self.video_relay=Some(i);}
        if codec_hint == h264::Codec::Hevc {
            self.video.hint_codec(h264::Codec::Hevc);
        }
        self.video_peer=Some(peer);
        if let Some(seq)=twcc::sequence(&plain){self.twcc.add(seq,(self.rtp_clock.elapsed().as_micros()/250) as i64);}
        self.shared.stats.lock().unwrap().video_rx+=1;
        let prev_bad = self.video.bad;
        let prev_rtx_hit = self.video.rtx_hit;
        let ts = u32::from_be_bytes(plain[4..8].try_into().unwrap());
        self.last_video_rx_ts = Some(ts);
        let frames = self.video.push(
            u16::from_be_bytes([plain[2], plain[3]]),
            ts,
            plain[1] & 128 != 0,
            payload,
            Instant::now(),
        );
        self.sync_video_deltas(prev_bad, prev_rtx_hit);
        self.video_frames(frames);
    }
    fn peer_video_changed(&mut self,enabled:bool) {
        if !enabled {
            if let Some(crypto) = &mut self.video_crypto {
                crypto.reset_rx();
            }
            self.video.restart();
            self.video_decoder.reset();
            self.video_relay=None;
            self.video_peer=None;
            self.last_video_rx_ts=None;
        } else {
            self.video.need_key = true;
            self.shared.keyframe.store(true, Ordering::Release);
        }
        if self.video_on!=enabled {self.video_on=enabled;let _=self.events.send(MediaEvent::PeerVideo {enabled});}
    }
    fn video_frames(&mut self,frames:Vec<h264::Frame>) {
        if frames.is_empty(){return;}
        let Some(relay)=self.video_relay else{return;};self.follow(relay);if relay!=self.selected{return;}
        for frame in frames {
            self.first=true;self.valid_audio=true;
            if !self.first_packet{self.first_packet=true;let _=self.events.send(MediaEvent::FirstPhonePacket);}
            if !self.video_on{self.video_on=true;let _=self.events.send(MediaEvent::PeerVideo {enabled:true});}
            let codec_id=if matches!(frame.codec,h264::Codec::Hevc){2u8}else{1u8};
            let ts_90k=self.last_video_rx_ts.unwrap_or_else(||(self.rtp_clock.elapsed().as_micros()*9/100) as u32);
            self.shared.pictures.push_raw(video::RawVideoFrame {
                codec:codec_id,
                key:frame.key,
                timestamp_90k:ts_90k,
                annexb:Arc::new(frame.bytes.clone()),
            });
            if !self.video_decoder.frame(frame){self.video.need_key=true;}
        }
    }
    fn audio_tick(&mut self, now: Instant) {
        if self.last_audio_stats_at.is_some_and(|at| now.duration_since(at) < Duration::from_secs(5)) {
            return;
        }
        let event = {
            let stats = self.shared.stats.lock().unwrap();
            if stats.rx == 0 && stats.tx == 0 && stats.mic_chunks_rx == 0 {
                None
            } else {
                Some(MediaEvent::AudioStats {
                    mic_chunks_rx: stats.mic_chunks_rx,
                    mic_late_60ms: stats.mic_late_60ms,
                    mic_gap_samples: stats.mic_gap_samples,
                    mic_queue_depth: stats.mic_queue_depth,
                    mic_dropped: stats.mic_skipped,
                    rtp_rx: stats.rx,
                    rtp_tx: stats.tx,
                    audio_plc_frames: stats.audio_plc_frames,
                    audio_fec_frames: stats.audio_fec_frames,
                    jitter_target_ms: stats.jitter_target_ms,
                    jitter_dropped_late: stats.jitter_dropped_late,
                    jitter_reordered: stats.jitter_reordered,
                })
            }
        };
        if let Some(ev) = event {
            let _ = self.events.send(ev);
            self.last_audio_stats_at = Some(now);
        }
    }
    fn video_tick(&mut self,now:Instant) {
        let prev_bad=self.video.bad;
        let prev_rtx_hit=self.video.rtx_hit;
        let frames=self.video.drain(now);
        self.sync_video_deltas(prev_bad, prev_rtx_hit);
        self.video_frames(frames);
        if !self.ffmpeg_missing_sent
            && (self.shared.ffmpeg_missing.load(Ordering::Acquire)
                || self.shared.pictures.ffmpeg_missing.load(Ordering::Acquire))
        {
            self.ffmpeg_missing_sent=true;
            let _=self.events.send(MediaEvent::VideoFfmpegMissing);
        }
        if self.shared.pictures.need_key.swap(false,Ordering::AcqRel){self.video.need_key=true;}
        let target = if let Some((peer, i)) = self
            .video_peer
            .zip(self.video_relay)
            .filter(|&(_, i)| {
                self.relays
                    .get(i)
                    .is_some_and(|r| !r.dropped && r.session.is_some() && self.video_relay_allowed(i))
            })
        {
            Some((peer, i, true))
        } else if let Some(peer) = self.peer {
            let wants_video = self.video_on
                || self.shared.keyframe.load(Ordering::Acquire)
                || self.shared.pictures.want_pli.load(Ordering::Acquire);
            let media_ready = !self.shared.hold.load(Ordering::Acquire)
                && (self.first_packet || self.shared.answered.load(Ordering::Acquire));
            (wants_video && media_ready).then_some((peer, self.selected, false))
        } else {
            None
        };
        if let Some((peer, i, confirmed_video)) = target {
            let (session, rtcp_addr) = {
                let relay = &self.relays[i];
                (
                    relay.session.filter(|_| !relay.dropped && self.video_relay_allowed(i)),
                    relay.rtcp,
                )
            };
            // Recovery feedback goes to the confirmed relay that delivered the video, even before selection.
            if let Some(session) = session {
                // Bằng chứng libzrtc.so: chu kỳ PLI `500 ms` (`0x6e1c18`).
                if self.last_pli.is_none_or(|at| now.duration_since(at) >= Duration::from_millis(500)) {
                    let requested = self.shared.keyframe.swap(false, Ordering::AcqRel)
                        | self.shared.pictures.want_pli.swap(false, Ordering::AcqRel);
                    if requested || self.video.need_key {
                        self.last_pli = Some(now); // Rate-limit attempts too, including socket errors.
                        if self.send(&wire::video_pli(self.own, peer, session), rtcp_addr) {
                            self.shared.stats.lock().unwrap().video_pli += 1;
                        } else {
                            self.shared.pictures.want_pli.store(true, Ordering::Release);
                        }
                    }
                }
                // Bằng chứng libzrtc.so: `VCMJitterBuffer` kiểm NACK mỗi `10 ms` (`0x6e1bf4`).
                if confirmed_video
                    && self
                        .last_video_nack
                        .is_none_or(|at| now.duration_since(at) >= Duration::from_millis(10))
                {
                    let missing = self.video.collect_nacks(now);
                    if !missing.is_empty() {
                        self.last_video_nack = Some(now);
                        if let Some(nack_pkt) = wire::video_nack(self.own, peer, session, &missing) {
                            if self.send(&nack_pkt, rtcp_addr) {
                                let mut stats = self.shared.stats.lock().unwrap();
                                stats.video_nack_tx = stats.video_nack_tx.saturating_add(1);
                            }
                        }
                    }
                }
                if confirmed_video && now.duration_since(self.last_video_report) >= Duration::from_secs(1) {
                    self.last_video_report = now;
                    self.send(
                        &wire::video_rr(self.own, peer, session, self.video.highest, self.video.lost),
                        rtcp_addr,
                    );
                }
            }
        }
        let (at, previous)=*self.video_rx_report.get_or_insert((now,0));
        if now.duration_since(at)>=Duration::from_secs(1) {
            let decoded=self.shared.pictures.decoded.load(Ordering::Relaxed);
            let fps=(decoded.saturating_sub(previous) as f64/now.duration_since(at).as_secs_f64()*1000.0) as u32;
            let stats=self.shared.stats.lock().unwrap();
            if stats.video_rx>0 || stats.video_bad>0 || self.video_on || self.shared.video_active.load(Ordering::Acquire) || stats.video_pli>0 || stats.video_nack_tx>0 {
                let _=self.events.send(MediaEvent::VideoReceive {
                    packets:stats.video_rx,assembled:self.video.assembled,frames:self.video.frames,keys:self.video.keys,
                    dropped:self.video.dropped,damaged:self.video.damaged,bad:self.video.bad,lost:self.video.lost,reordered:self.video.reordered,
                    late:self.video.late,pli:stats.video_pli,
                    nack_tx:stats.video_nack_tx,nack_rx:stats.video_rtcp_nack,rtx_hit:stats.video_rtx_hit,
                    decoded,decode_fps_milli:fps,
                    decode_errors:self.shared.pictures.errors.load(Ordering::Relaxed),
                });
            }
            self.video_rx_report=Some((now,decoded));
        }
        {
            let enc_m = *self.shared.encoder_metrics.lock().unwrap();
            let mut stats = self.shared.stats.lock().unwrap();
            stats.video_encoder_restarts = enc_m.encoder_restarts;
            if let Some(ms) = enc_m.last_pli_to_idr_ms {
                stats.pli_to_idr_ms = Some(ms);
            }
        }
        if self.shared.video_active.load(Ordering::Acquire) {
            let active_gen = self.shared.video_generation.load(Ordering::Acquire);
            let current_info = (*self
                .shared
                .video_source_info
                .lock()
                .unwrap_or_else(|e| e.into_inner()))
            .and_then(|(g, info)| (g == active_gen).then_some(info));
            if let Some(raw_info) = current_info.filter(|info| info.width > 0 && info.height > 0) {
                let changed = self.last_video_source_reported != Some((active_gen, raw_info));
                let periodic = self
                    .last_video_stats_at
                    .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(5));
                if changed || periodic {
                    let mut info = raw_info;
                    if info.reason == Some("bwe_down") {
                        if let Some(drop_reason) = self.bwe.last_drop_reason() {
                            info.reason = Some(drop_reason);
                        }
                    }
                    let (
                        tx_packets,
                        tx_frames,
                        tx_keyframes,
                        rtcp_blocks,
                        rtcp_loss,
                        rtcp_nack,
                        rtcp_pli,
                        rtcp_jitter,
                    ) = {
                        let mut stats = self.shared.stats.lock().unwrap();
                        stats.video_source = Some(info);
                        (
                            stats.video_tx,
                            stats.video_frames,
                            stats.video_keyframes,
                            stats.video_rtcp_blocks,
                            stats.video_rtcp_loss,
                            stats.video_rtcp_nack,
                            stats.video_rtcp_pli,
                            stats.video_rtcp_jitter,
                        )
                    };
                    let _ = self.events.send(MediaEvent::VideoSource {
                        info,
                        tx_packets,
                        tx_frames,
                        tx_keyframes,
                        rtcp_blocks,
                        rtcp_loss,
                        rtcp_nack,
                        rtcp_pli,
                        rtcp_jitter,
                    });
                    self.last_video_source_reported = Some((active_gen, raw_info));
                    self.last_video_stats_at = Some(now);
                }
            }
        }
        self.shared.state.lock().unwrap().peer_video=Some(json!({"on":self.video_on,"frames":self.video.frames,"key":self.video.keys,"size":self.video.size,"dropped":self.video.dropped,"bad":self.video.bad+self.shared.pictures.errors.load(Ordering::Relaxed)}));
    }
    fn send_video(&mut self,now:Instant) {
        let _source=self.shared.video_source.lock().unwrap();
        if self.bwe.has_feedback() && self.bwe.is_video_suspended() {
            while self.video_frames.try_recv().is_ok() {}
            self.video_key_sent = false;
            self.video_pacer = None;
            return;
        }
        if self.video_pacer.is_none() {
            let Ok(mut frame) = self.video_frames.try_recv() else { return; };
            if !self.video_key_sent && !frame.key {
                while let Ok(next) = self.video_frames.try_recv() {
                    frame = next;
                    if frame.key {
                        break;
                    }
                }
            }
            if !self.shared.video_active.load(Ordering::Acquire)
                || frame.generation != self.shared.video_generation.load(Ordering::Acquire)
                || self.shared.hold.load(Ordering::Acquire)
                || !self.options.enabled
            {
                return;
            }
            if self.relays[self.selected].session.filter(|_| !self.relays[self.selected].dropped).is_none() {
                return;
            }
            if self.video_generation != frame.generation {
                self.video_generation = frame.generation;
                self.video_key_sent = false;
                self.video_rtx.clear();
                self.last_video_key_tx = None;
                self.last_video_pli_rx = None;
                self.self_video_decoder.reset();
            }
            // GOP 3s; sau PLI/FIR khởi động lại bộ mã hoá (giới hạn >= 1 s) để phát IDR mới.
            if !self.video_key_sent && !frame.key {
                return;
            }
            let started = self.video_tx_started.get_or_insert(now);
            let timestamp = self
                .video_timestamp
                .wrapping_add((now.duration_since(*started).as_micros() * 9 / 100) as u32);
            let chunks = wire::packetize_video_frame(&frame.bytes);
            if chunks.is_empty() {
                return;
            }
            if self.shared.cam_feed.lock().unwrap().is_none() {
                let _ = self.self_video_decoder.frame(h264::Frame {
                    bytes: frame.bytes.clone(),
                    key: frame.key,
                    codec: h264::Codec::H264,
                });
            }
            let fps = (*self
                .shared
                .video_source_info
                .lock()
                .unwrap_or_else(|e| e.into_inner()))
            .and_then(|(g, info)| (g == frame.generation).then_some(f64::from(info.fps)))
            .unwrap_or(24.0);
            let budget = pacing_budget(chunks.len(), fps);
            self.video_pacer = Some(PendingVideoFrame {
                chunks,
                next_index: 0,
                generation: frame.generation,
                key: frame.key,
                timestamp,
                started_at: now,
                budget,
            });
        }
        let Some(mut pacer) = self.video_pacer.take() else { return; };
        if !self.shared.video_active.load(Ordering::Acquire)
            || pacer.generation != self.shared.video_generation.load(Ordering::Acquire)
            || self.shared.hold.load(Ordering::Acquire)
            || !self.options.enabled
        {
            return;
        }
        let relay = &self.relays[self.selected];
        let Some(session) = relay.session.filter(|_| !relay.dropped) else { return; };
        if self.video_generation != pacer.generation {
            self.video_generation = pacer.generation;
            self.video_key_sent = false;
            self.video_rtx.clear();
            self.last_video_key_tx = None;
            self.last_video_pli_rx = None;
        }
        let total = pacer.chunks.len();
        let target_sent = paced_target_sent(
            total,
            now.saturating_duration_since(pacer.started_at),
            pacer.budget,
        );
        let mut sent = 0u32;
        let mut aborted = false;
        while pacer.next_index < target_sent {
            if self.shared.stop.load(Ordering::Acquire) {
                aborted = true;
                break;
            }
            let idx = pacer.next_index;
            let chunk = &pacer.chunks[idx];
            if self.bwe.has_feedback()
                && !self.pacer.allow_video_send(
                    now,
                    chunk.len() + 35,
                    self.bwe.estimate_kbps().max(250u32),
                )
            {
                break;
            }
            self.tw = self.tw.wrapping_add(1);
            let sent_seq = self.video_seq;
            let rtp = wire::video_rtp(
                sent_seq,
                pacer.timestamp,
                self.own,
                chunk,
                idx + 1 == total,
                pacer.key,
                self.tw,
            );
            self.video_seq = self.video_seq.wrapping_add(1);
            let Some(rtp) = (if let Some(crypto) = &mut self.video_tx_crypto {
                crypto.protect(&rtp)
            } else {
                Some(rtp)
            }) else {
                aborted = true;
                break;
            };
            let mut packet = vec![0x0d];
            packet.extend(session);
            packet.extend(rtp);
            if !self.send(&packet, relay.rtp) {
                aborted = true;
                break;
            }
            let pkt_len = packet.len();
            self.video_rtx.insert(sent_seq, session, pacer.generation, packet, now);
            self.twcc_sent.record(self.tw, now, pkt_len, true);
            pacer.next_index += 1;
            sent += 1;
        }
        if sent > 0 || pacer.next_index == total {
            let mut stats = self.shared.stats.lock().unwrap();
            stats.video_tx = stats.video_tx.wrapping_add(sent);
            if pacer.next_index == total {
                stats.video_frames = stats.video_frames.wrapping_add(1);
                if pacer.key {
                    stats.video_keyframes = stats.video_keyframes.wrapping_add(1);
                    self.video_key_sent = true;
                    self.last_video_key_tx = Some(now);
                    if stats.pli_to_idr_ms.is_none() {
                        if let Some(pli_at) = self.last_video_pli_rx {
                            stats.pli_to_idr_ms = Some(
                                now.saturating_duration_since(pli_at)
                                    .as_millis()
                                    .min(u128::from(u32::MAX)) as u32,
                            );
                        }
                    }
                }
                drop(stats);
                let mut state = self.shared.state.lock().unwrap();
                if state.video.as_ref().is_some_and(|video| video["alive"] == false) {
                    state.video = Some(json!({"alive": true}));
                    *self.shared.camera.lock().unwrap() = Some(true);
                }
            }
        }
        if !aborted && pacer.next_index < total {
            self.video_pacer = Some(pacer);
        }
    }
    fn audio(&mut self,frame:Option<audio::PcmFrame>) {
        if self.shared.hold.load(Ordering::Acquire)||!self.options.enabled||self.relays[self.selected].dropped{return;}
        let Some(session)=self.relays[self.selected].session else{return;};
        let is_silence = frame.is_none();
        let payload=if let Some(audio::PcmFrame {mut samples,microphone})=frame {
            let (blocked, erle_db) = if microphone {
                let mut guard = self.shared.echo.lock().unwrap();
                if let Some(proc) = guard.as_mut() {
                    let b = proc.process_mic(&mut samples, Instant::now());
                    let erle = proc.stats().3;
                    (b, Some(erle))
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            };
            if blocked {samples.fill(0);} else {
                audio::gain(&mut samples,*self.shared.mic_gain.lock().unwrap());
                if self.config.mic_agc&&microphone{self.agc.process(&mut samples);}
            }
            // Chẩn đoán mic nhỏ/bị cắt: mức tiếng thật sự ĐƯỢC GỬI (sau độ lợi + AGC + cổng chống vọng), trung bình trượt, và số khung bị cổng chống vọng nuốt.
            {
                let energy=samples.iter().map(|s|f64::from(*s)*f64::from(*s)).sum::<f64>()/samples.len().max(1) as f64;
                let db=if energy>0.0{10.0*(energy/(32768.0*32768.0)).log10()}else{-96.0};
                let mut st=self.shared.stats.lock().unwrap();
                st.mic_level_db=st.mic_level_db*0.95+db*0.05;
                if blocked{st.echo_blocked+=1;}
                if let Some(erle) = erle_db {
                    st.aec_erle_db = erle;
                }
            }
            let mut encoded=[0;1275];
            match self.encoder.encode(&samples,&mut encoded){Ok(n)=>encoded[..n].to_vec(),Err(_)=>return}
        }else{vec![0xf8,0xff,0xfe]};
        self.seq=self.seq.wrapping_add(1);self.timestamp=self.timestamp.wrapping_add(320);
        if !self.plain {
            self.tw=self.tw.wrapping_add(1);
        }
        let rtp=wire::rtp(self.seq,self.timestamp,self.own,&payload,self.plain,self.tw);
        let Some(protected)=(if let Some(c)=&mut self.crypto_tx{c.protect(&rtp)}else{Some(rtp)})else{return;};
        let pkt_len=protected.len();
        if let Some((target,_))=self.p2p.selected {
            self.send(&p2p::media(self.call,&protected),target);
            self.shared.stats.lock().unwrap().p2p_tx+=1;
        }else{
            let mut p=vec![3];p.extend(session);p.extend(protected);self.send(&p,self.relays[self.selected].rtp);
        }
        let now=Instant::now();
        if !self.plain {
            self.twcc_sent.record(self.tw,now,pkt_len,false);
        }
        self.pacer.note_audio_sent(now,pkt_len,self.bwe.estimate_kbps());
        let mut stats=self.shared.stats.lock().unwrap();
        stats.tx=stats.tx.wrapping_add(1);
        stats.octets=stats.octets.wrapping_add(payload.len() as u32);
        if is_silence && stats.mic_chunks_rx > 0 {
            stats.mic_gap_samples = stats.mic_gap_samples.saturating_add(audio::SAMPLES as u64);
        }
    }
    fn report(&mut self, bye: bool) {
        let now_ms = self.rtp_clock.elapsed().as_secs_f64() * 1000.0;
        let (tx, octets) = {
            let stats = self.shared.stats.lock().unwrap();
            (stats.tx, stats.octets)
        };
        if bye {
            for r in &self.relays {
                if !r.dropped {
                    if let Some(session) = r.session {
                        self.send(&wire::rtcp(self.own, self.timestamp, tx, octets, session, crate::auth::now(), true), r.rtcp);
                    }
                }
            }
            return;
        }
        let block = self.rx_audio.block(now_ms);
        let peer_ssrc = self.audio_peer_ssrc.or(self.peer);
        let dlsr = self.last_sr_at.map_or(0, |at| (at.elapsed().as_secs_f64() * 65536.0) as u32);
        let mut sent_any = false;
        for (i, r) in self.relays.iter().enumerate() {
            if i == self.selected && !r.dropped {
                if let Some(session) = r.session {
                    let pkt = wire::rtcp_with_report(
                        self.own, self.timestamp, tx, octets, session, crate::auth::now(), false,
                        block, peer_ssrc, self.highest_rx_seq, self.last_sr_mid, dlsr,
                    );
                    self.send(&pkt, r.rtcp);
                    sent_any = true;
                }
            }
        }
        if sent_any {
            let mut stats = self.shared.stats.lock().unwrap();
            stats.rtcp_tx = stats.rtcp_tx.wrapping_add(1);
        }
    }
    fn run(mut self) {
        let start=Instant::now();let mut init_at=None;let mut setup=false;let mut last_ping=Instant::now();let mut last_refresh=Instant::now();let mut last_report=Instant::now();let mut due=Instant::now();let mut armed=None;let mut retries=0;
        let mut buf=[0;4096];let mut rx_mark=(Instant::now(),0u32);let mut rx_rate=0u32;let mut ping_seq=0u16;
        let mut camera=None::<(bool,Instant,usize)>;let mut ctrl_burst=None::<(u8,Option<String>,Instant,u8)>;let mut announced=false;
        let mut selected_at=None;
        let mut requery=None;
        let mut last_twcc=Instant::now();
        let mut announcement=None::<(Instant,usize)>;
        let mut voice_until=None::<Instant>;
        while !self.shared.stop.load(Ordering::Acquire) {
            let now=Instant::now();
            if self.shared.flush.swap(false,Ordering::AcqRel){while self.pcm.try_recv().is_ok(){}voice_until=None;}
            if init_at.is_none() && self.shared.init.load(Ordering::Acquire) {
                init_at=Some(now);
                let count=incoming_init_count(self.relays.len(),self.options.init_all_relays,self.role==CallRole::Caller,self.config.incoming_init_backups);
                for i in 0..count {
                    for seq in 0..20 {
                        if self.send(&wire::probe(seq,start.elapsed().as_millis() as u32),self.relays[i].rtp) {
                            let mut stats=self.shared.stats.lock().unwrap();
                            stats.probe_tx=stats.probe_tx.saturating_add(1);
                            if let Some(rs)=stats.per_relay.get_mut(i) {
                                rs.probe_tx=rs.probe_tx.saturating_add(1);
                            }
                        }
                    }
                }
            }
            if !setup && init_at.is_some_and(|at|at.elapsed()>=self.config.probe_delay()) {
                setup=true;let count=incoming_init_count(self.relays.len(),self.options.init_all_relays,self.role==CallRole::Caller,self.config.incoming_init_backups);
                for i in 0..count {self.init_relay(i,wire::role_command(self.role));}
                self.shared.initial_init.send_replace(true);
            }
            // Bound work even if the socket is flooded.
            for _ in 0..64 {
                match self.socket.recv_from(&mut buf) {
                    Ok((n,addr))=>self.receive(&buf[..n],addr),
                    Err(err)=>{
                        if !matches!(err.kind(),std::io::ErrorKind::WouldBlock|std::io::ErrorKind::Interrupted) {
                            let mut stats=self.shared.stats.lock().unwrap();
                            stats.recv_errors=stats.recv_errors.saturating_add(1);
                            stats.last_recv_error=Some(clean_io_error(&err));
                        }
                        break;
                    }
                }
            }
            if self.shared.stop.load(Ordering::Acquire){break;}
            if self.shared.answered.load(Ordering::Acquire) {
                if self.p2p.candidates.is_empty(){self.p2p.candidates=std::mem::take(&mut *self.shared.p2p_candidates.lock().unwrap());}
                self.p2p.tick(self.call,now,&self.socket);
            }
            let peer_camera: Vec<bool> = self.shared.peer_camera.lock().unwrap().drain(..).collect();
            for enabled in peer_camera {
                self.peer_video_changed(enabled);
            }
            self.video_tick(now);
            self.audio_tick(now);
            let audio_actions=self.jitter.poll(now);
            if !audio_actions.is_empty() {
                self.emit_audio_actions(audio_actions);
                let mut stats=self.shared.stats.lock().unwrap();
                stats.jitter_target_ms=self.jitter.target_delay_ms;
                stats.jitter_dropped_late=self.jitter.dropped_late;
                stats.jitter_reordered=self.jitter.reordered;
            }
            if self.audio_rx_count>=10
                && self.jitter.is_empty()
                && self.audio_plc_stall_streak<5
                && self.last_audio_rx_at.is_some_and(|at| {
                    now.saturating_duration_since(at)
                        >= Duration::from_millis(
                            u64::from(self.jitter.target_delay_ms)
                                + 60u64
                                + 20u64 * u64::from(self.audio_plc_stall_streak),
                        )
                })
            {
                self.emit_audio_actions(vec![wire::JitterAction::Plc]);
                self.audio_plc_stall_streak=self.audio_plc_stall_streak.saturating_add(1);
            }
            let local_camera=self.shared.state.lock().unwrap().video.as_ref().is_some_and(|state|state["alive"]==true);
            match (local_camera,announcement) {
                (true,None)=>{
                    let _=self.events.send(MediaEvent::LocalCamera {enabled:true});
                    announcement=Some((now+Duration::from_secs(2),0));
                },
                (true,Some((at,index))) if now>=at=>{
                    let _=self.events.send(MediaEvent::LocalCamera {enabled:true});
                    camera=Some((true,now,0));
                    announcement=Some((now+Duration::from_secs([4,8,15].get(index).copied().unwrap_or(20)),index.saturating_add(1)));
                },
                (false,Some(_))=>{
                    let _=self.events.send(MediaEvent::LocalCamera {enabled:false});
                    announcement=None;
                },
                _=>(),
            }
            if self.first_packet&&!announced {
                announced=true;
                if self.video_tx_started.is_none(){camera=Some((false,now+Duration::from_millis(200),0));}
            }
            let requested=self.shared.camera.lock().unwrap().take();
            if let Some(on)=requested {camera=Some((on,now,0));}
            if let Some((on,at,n))=camera {if now>=at&&(self.first_packet||self.video_tx_started.is_some())&&!self.shared.hold.load(Ordering::Acquire) {
                let relay=&self.relays[self.selected];
                if let Some(session)=relay.session.filter(|_|!relay.dropped){self.send(&wire::camera(self.own,session,on),relay.rtp);
                    camera=if n==2{None}else{Some((on,now+Duration::from_millis(if n==0{60}else{90}),n+1))};}
            }}
            if ctrl_burst.is_none() {
                if let Some((code,json))=self.shared.control_tx.lock().unwrap().pop_front() {
                    ctrl_burst=Some((code,json,now,0));
                }
            }
            if let Some((code,json,at,n))=ctrl_burst.take() {
                let relay=&self.relays[self.selected];
                if now>=at && !self.shared.hold.load(Ordering::Acquire) {
                    if let Some(session)=relay.session.filter(|_|!relay.dropped) {
                        let ok = self.peer.is_some_and(|peer| {
                            self.send(&wire::relay_control_421(self.own,peer,self.call,session,code,json.as_deref()),relay.rtp)
                        });
                        let _ = self.events.send(MediaEvent::ControlSent { code, attempt: n + 1, ok });
                        if n<2 {
                            ctrl_burst=Some((code,json,now+Duration::from_millis(if n==0{60}else{90}),n+1));
                        }
                    } else {
                        ctrl_burst=Some((code,json,at,n));
                    }
                } else {
                    ctrl_burst=Some((code,json,at,n));
                }
            }
            let ping_gap=if self.first_packet {self.config.ping_interval().max(self.config.connected_ping_interval())}else{self.config.ping_interval()};
            if setup && now.duration_since(last_ping)>=ping_gap {
                if now.duration_since(rx_mark.0)>=Duration::from_secs(1){let received=self.shared.stats.lock().unwrap().rx;rx_rate=received.wrapping_sub(rx_mark.1);rx_mark=(now,received);}
                ping_seq=ping_seq.wrapping_add(1);
                for r in &self.relays {if let Some(session)=r.session {if !r.dropped{self.send(&wire::ping(self.own,session,ping_seq,rx_rate),r.rtp);}}}last_ping=now;
            }
            if self.relays[self.selected].session.is_some(){selected_at.get_or_insert(now);}
            let retry_due=if let Some(at)=selected_at {now.duration_since(at)>=Duration::from_millis(800*(retries as u64+1))}
                else {init_at.is_some_and(|at|now.duration_since(at)>=Duration::from_millis(1600*(retries as u64+1)))};
            if setup && !self.first && retry_due && retries<self.config.setup_retries {
                retries+=1;
                self.init_relay(self.selected,wire::role_command(self.role));
                if retries==2 {self.alternates();}
                if retries==3&&self.role==CallRole::Callee {
                    for i in 0..self.relays.len() {
                        let relay=&self.relays[i];
                        if i!=self.selected&&relay.sent&&relay.session.is_none()&&relay.rtp.is_ipv4(){self.init_relay(i,13);}
                    }
                    requery=Some(now+Duration::from_millis(1500));
                }
            }
            if !self.first&&requery.is_some_and(|at|now>=at) {
                requery=None;
                for i in 0..self.relays.len(){if self.relays[i].join_sent {self.init_relay(i,wire::role_command(self.role));}}
            }
            if now.duration_since(last_refresh)>=Duration::from_secs(6) {
                for r in &self.relays {if let Some(session)=r.session {if !r.dropped{self.send(&wire::refresh(self.own,session,&self.token),r.rtp);}}}last_refresh=now;
            }
            if now.duration_since(last_report)>=Duration::from_millis(500){self.report(false);last_report=now;}
            if now.duration_since(last_twcc)>=Duration::from_millis(50) {
                last_twcc=now;
                let relay=&self.relays[self.selected];
                if let Some((session,peer))=relay.session.filter(|_|!relay.dropped).zip(self.peer.or(self.video_peer)) {
                    for feedback in self.twcc.build(self.own,peer) {
                        let mut packet=vec![5];
                        packet.extend(session);
                        packet.extend(feedback);
                        self.send(&packet,relay.rtcp);
                    }
                }
            }
            if now>=due {
                if self.shared.hold.load(Ordering::Acquire) || self.relays[self.selected].session.is_none() || self.relays[self.selected].dropped {
                    while self.pcm.try_recv().is_ok(){}
                    voice_until=None;
                } else if let Ok(frame)=self.pcm.try_recv() {
                    let depth = (self.shared.pcm_tx.max_capacity().saturating_sub(self.shared.pcm_tx.capacity())) as u32;
                    self.shared.stats.lock().unwrap().mic_queue_depth = depth;
                    self.audio(Some(frame));
                    voice_until=Some(now+self.config.voice_hold());
                } else {
                    self.shared.stats.lock().unwrap().mic_queue_depth = 0;
                    if voice_until.is_none_or(|until|now>=until) {
                        self.audio(None);
                    }
                }
                due+=Duration::from_millis(20);
                if now.saturating_duration_since(due)>Duration::from_millis(60){due=now+Duration::from_millis(20);}
            }
            self.send_video(now);
            if self.role==CallRole::Callee {
                if armed.is_none() && self.shared.answered.load(Ordering::Acquire){armed=Some(now);}
                if !self.config.dead_media.is_zero() && !self.valid_audio && armed.is_some_and(|at|now.duration_since(at)>=self.config.dead_media) {
                    self.srtp_key_probe.finish(None, &self.events);
                    let _=self.events.send(MediaEvent::MediaLost);break;
                }
            }
            thread::sleep(Duration::from_millis(if self.video_pacer.is_some() { 1 } else { 2 }));
        }
        self.srtp_key_probe.finish(None, &self.events);
        self.shared.stop.store(true,Ordering::Release);if let Some(job)=self.shared.source.lock().unwrap().take(){job.abort();}
        if let Some(job)=self.shared.sink.lock().unwrap().take(){job.abort();}
        if let Some(job)=self.shared.video_source.lock().unwrap().take(){job.abort();}
        self.report(true);
        for r in &self.relays {if let Some(session)=r.session {if !r.dropped {let p=wire::end(self.own,session,self.call);self.send(&p,r.rtp);self.send(&p,r.rtp);}}}
    }
}

#[cfg(test)]
#[path="udp_tests.rs"]
mod tests;
