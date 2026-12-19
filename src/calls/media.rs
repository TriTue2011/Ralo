//! Boundary between call signaling and media; production implementation: udp::UdpMedia.
use tokio::sync::mpsc;

/// Relay and session material stays in memory and is never part of call records.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RelayInfo {
    pub rtp_address: String,
    pub rtcp_address: String,
    pub session_id: String,
    pub srtp_key: Option<Vec<u8>>,
    /// Deduplicated by key material with static source labels. Populated only for incoming calls.
    pub srtp_key_candidates: Vec<(&'static str, Vec<u8>)>,
    pub srtp_auto_plain: bool,
    pub srtp_fallback_plain: bool,
    pub is_mobile: bool,
    pub backup_relays: Vec<RelayEndpoint>,
    /// Server-issued uint32 media IDs, never derived from account/thread IDs.
    pub local_session: Option<u32>,
    pub peer_session: Option<u32>,
    pub token: String,
    pub codec: String,
}

impl std::fmt::Debug for RelayInfo {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        f.debug_struct("RelayInfo").field("backup_count",&self.backup_relays.len())
            .field("key_present",&self.srtp_key.is_some()).finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RelayEndpoint { pub rtp_address: String, pub rtcp_address: String }
impl std::fmt::Debug for RelayEndpoint {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {f.write_str("RelayEndpoint(<redacted>)")}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallRole { Caller, Callee }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaOptions { pub enabled: bool, pub hold_media: bool, pub init_all_relays: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoSourceInfo {
    pub passthrough: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: Option<u32>,
    pub level: u8,
    pub restarts: u32,
    pub pli_restarts: u32,
    pub reason: Option<&'static str>,
    pub target_level: Option<u8>,
    pub target_kbps: Option<u32>,
    pub target_fps: Option<u32>,
    pub target_tier: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaEvent {
    FirstPhonePacket,
    RelayDropped { index: usize },
    PeerEnded,
    MediaLost,
    PeerVideo { enabled:bool },
    PeerControl { code: u32, json: Option<String> },
    ControlSent { code: u8, attempt: u8, ok: bool },
    LocalCamera { enabled:bool },
    VideoFfmpegMissing,
    VideoSource {
        info: VideoSourceInfo,
        tx_packets: u32,
        tx_frames: u32,
        tx_keyframes: u32,
        rtcp_blocks: u64,
        rtcp_loss: u8,
        rtcp_nack: u64,
        rtcp_pli: u64,
        rtcp_jitter: u32,
    },
    VideoReceive {
        packets: u32, assembled: u64, frames: u64, keys: u64, dropped: u64, damaged: u64,
        bad: u64, lost: u32, reordered: u64, late: u64, pli: u32,
        nack_tx: u32, nack_rx: u64, rtx_hit: u64,
        decoded: u64, decode_fps_milli: u32, decode_errors: u64,
    },
    VideoDecode { on: bool, viewers: usize, reason: &'static str },
    VideoDecodeStall {
        decoded: u64,
        stdout_bytes: u64,
        stdin_frames: u64,
        stall_ms: u64,
        restarts: u64,
        stderr: String,
    },
    SrtpAuto { result: &'static str, packets: u32 },
    SrtpFallback { stream: &'static str, pt: u8, packets: u32 },
    SrtpKeyProbe { tried: Vec<&'static str>, ok: &'static str, packets: u32 },
    AudioStats {
        mic_chunks_rx: u64,
        mic_late_60ms: u64,
        mic_gap_samples: u64,
        mic_queue_depth: u32,
        mic_dropped: u32,
        rtp_rx: u32,
        rtp_tx: u32,
        audio_plc_frames: u64,
        audio_fec_frames: u64,
        jitter_target_ms: u32,
        jitter_dropped_late: u32,
        jitter_reordered: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError { Start, Init, Stop, Control }

/// Validated per-call device settings; URLs stay private and must never be logged.
pub struct MediaCommand {pub action:String,pub target:String,pub settings:serde_json::Value}

#[derive(Clone,Default,serde::Serialize)]
pub struct MediaState {
    pub mic:Option<serde_json::Value>,pub speaker:Option<serde_json::Value>,pub video:Option<serde_json::Value>,
    pub srtp_wired:bool,
    pub audio_token:Option<String>,
    pub counters:serde_json::Value,
    pub peer_video:Option<serde_json::Value>,
    pub video_token:Option<String>,
    pub ffmpeg_missing:bool,
    pub video_viewers: usize,
}

#[derive(Clone)]
pub struct VideoPicture {pub jpeg:std::sync::Arc<Vec<u8>>,pub at:std::time::Instant}

/// Luồng xem đã đóng (cuộc gọi kết thúc / Pictures đóng).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewerClosed;

pub struct VideoViewer {
    rx: tokio::sync::watch::Receiver<Option<VideoPicture>>,
    closed: Option<tokio::sync::watch::Receiver<bool>>,
    on_drop: Option<Box<dyn FnOnce() + Send + Sync>>,
}
impl VideoViewer {
    pub fn new(
        rx: tokio::sync::watch::Receiver<Option<VideoPicture>>,
        on_drop: Option<Box<dyn FnOnce() + Send + Sync>>,
    ) -> Self {
        Self { rx, closed: None, on_drop }
    }
    /// Gắn tín hiệu «nguồn đã đóng» (cuộc gọi kết thúc): người xem thấy ngay, không phụ thuộc việc Sender bị drop.
    pub fn with_closed(mut self, closed: tokio::sync::watch::Receiver<bool>) -> Self {
        self.closed = Some(closed);
        self
    }
    pub fn standalone(rx: tokio::sync::watch::Receiver<Option<VideoPicture>>) -> Self {
        Self { rx, closed: None, on_drop: None }
    }
    pub fn is_closed(&self) -> bool {
        self.closed.as_ref().is_some_and(|c| *c.borrow())
    }
    pub fn borrow(&self) -> tokio::sync::watch::Ref<'_, Option<VideoPicture>> {
        self.rx.borrow()
    }
    pub fn borrow_and_update(&mut self) -> tokio::sync::watch::Ref<'_, Option<VideoPicture>> {
        self.rx.borrow_and_update()
    }
    /// Chờ khung mới; Err khi nguồn đã đóng (kể cả khi Sender còn sống vì còn Arc giữ Pictures).
    pub async fn changed(&mut self) -> Result<(), ViewerClosed> {
        if self.is_closed() {
            return Err(ViewerClosed);
        }
        let res = match self.closed.as_mut() {
            Some(closed) => tokio::select! {
                biased;
                _ = closed.changed() => Err(ViewerClosed),
                r = self.rx.changed() => r.map_err(|_| ViewerClosed),
            },
            None => self.rx.changed().await.map_err(|_| ViewerClosed),
        };
        if self.is_closed() {
            return Err(ViewerClosed);
        }
        res
    }
}
impl Drop for VideoViewer {
    fn drop(&mut self) {
        if let Some(on_drop) = self.on_drop.take() {
            on_drop();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawViewerErr {
    Lagged,
    Closed,
}

pub struct RawVideoViewer {
    initial: std::collections::VecDeque<super::video::RawVideoFrame>,
    rx: tokio::sync::broadcast::Receiver<super::video::RawVideoFrame>,
    closed: tokio::sync::watch::Receiver<bool>,
    on_drop: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl RawVideoViewer {
    pub fn new(
        initial: Vec<super::video::RawVideoFrame>,
        rx: tokio::sync::broadcast::Receiver<super::video::RawVideoFrame>,
        closed: tokio::sync::watch::Receiver<bool>,
    ) -> Self {
        Self::with_on_drop(initial, rx, closed, None)
    }

    pub fn with_on_drop(
        initial: Vec<super::video::RawVideoFrame>,
        rx: tokio::sync::broadcast::Receiver<super::video::RawVideoFrame>,
        closed: tokio::sync::watch::Receiver<bool>,
        on_drop: Option<Box<dyn FnOnce() + Send + Sync>>,
    ) -> Self {
        Self {
            initial: std::collections::VecDeque::from(initial),
            rx,
            closed,
            on_drop,
        }
    }

    pub fn take_initial(&mut self) -> Vec<super::video::RawVideoFrame> {
        self.initial.drain(..).collect()
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    pub async fn recv(&mut self) -> Result<super::video::RawVideoFrame, RawViewerErr> {
        if let Some(frame) = self.initial.pop_front() {
            return Ok(frame);
        }
        if self.is_closed() {
            return Err(RawViewerErr::Closed);
        }
        tokio::select! {
            biased;
            _ = self.closed.changed() => Err(RawViewerErr::Closed),
            res = self.rx.recv() => match res {
                Ok(frame) => Ok(frame),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if self.is_closed() {
                        Err(RawViewerErr::Closed)
                    } else {
                        Err(RawViewerErr::Lagged)
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => Err(RawViewerErr::Closed),
            }
        }
    }
}
impl Drop for RawVideoViewer {
    fn drop(&mut self) {
        if let Some(on_drop) = self.on_drop.take() {
            on_drop();
        }
    }
}

/// M4b contract. Default extension methods preserve the M4a test doubles.
pub trait MediaTransport: Send + Sync {
    fn start(&self, call_id: u32, relay: &RelayInfo, role: CallRole, options: MediaOptions,
        events: mpsc::UnboundedSender<MediaEvent>) -> Result<(), MediaError>;
    fn send_init(&self, call_id: u32) -> Result<(), MediaError>;
    fn initial_init(&self,_call_id:u32)->Option<tokio::sync::watch::Receiver<bool>>{None}
    fn relay_selected(&self, _call_id: u32) -> Option<tokio::sync::watch::Receiver<Option<RelayEndpoint>>> { None }
    fn set_hold_media(&self, call_id: u32, hold: bool) -> Result<(), MediaError>;
    fn send_audio(&self, call_id: u32, audio: &[u8]) -> Result<(), MediaError>;
    fn stop(&self, call_id: u32) -> Result<(), MediaError>;
    fn control(&self,_call_id:u32,_command:&MediaCommand)->Result<MediaState,MediaError>{Err(MediaError::Control)}
    fn mark_answered(&self,_call_id:u32) {}
    fn configure_p2p(&self,_call_id:u32,_offer:&serde_json::Value,_hosts:&[std::net::Ipv4Addr])->Option<u16>{None}
    fn snapshot(&self,_call_id:u32)->Option<MediaState>{None}
    fn diagnostics(&self, _call_id: u32) -> Option<serde_json::Value> { None }
    fn subscribe_audio(&self,_token:&str)->Option<tokio::sync::broadcast::Receiver<Vec<u8>>>{None}
    fn send_pcm(&self,_call_id:u32,_pcm:&[u8])->Result<(),MediaError>{Err(MediaError::Control)}
    fn camera_state(&self,_call_id:u32,_on:bool)->Result<(),MediaError>{Err(MediaError::Control)}
    /// Khung JPEG từ webcam của trình duyệt (cuộc gọi dùng camera_url="browser"); Err(Control) nếu chưa có nguồn.
    fn video_in(&self,_call_id:u32,_jpeg:&[u8])->Result<(),super::browser_cam::FeedError>{Err(super::browser_cam::FeedError::NoSource)}
    fn video_snapshot(&self,_call_id:u32)->Option<Option<Vec<u8>>>{None}
    fn subscribe_video(&self, _token: &str) -> Option<VideoViewer> { None }
    fn subscribe_video_raw(&self, _token: &str) -> Option<RawVideoViewer> { None }
    fn self_video_snapshot(&self, _call_id: u32) -> Option<Option<Vec<u8>>> { None }
    fn subscribe_self_video(&self, _call_id: u32) -> Option<VideoViewer> { None }
    fn peer_video_state(&self,_call_id:u32,_enabled:bool){}
    fn send_control(&self, _call_id: u32, _code: u8, _json: Option<&str>) -> Result<(), MediaError> { Err(MediaError::Control) }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use super::*;

    #[derive(Default)]
    struct FakeMedia { observed: Mutex<Option<(u32, RelayInfo, CallRole, MediaOptions)>> }

    impl MediaTransport for FakeMedia {
        fn start(&self, call_id: u32, relay: &RelayInfo, role: CallRole, options: MediaOptions,
            events: mpsc::UnboundedSender<MediaEvent>) -> Result<(), MediaError> {
            *self.observed.lock().unwrap() = Some((call_id, relay.clone(), role, options));
            events.send(MediaEvent::FirstPhonePacket).map_err(|_| MediaError::Start)
        }
        fn send_init(&self, _: u32) -> Result<(), MediaError> { Ok(()) }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), MediaError> { Ok(()) }
    }

    #[tokio::test]
    async fn fake_transport_receives_signal_inputs_and_returns_media_events() {
        let transport = FakeMedia::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let relay = RelayInfo { rtp_address: "127.0.0.1:4200".into(), rtcp_address: "127.0.0.1:4201".into(),
            session_id: "synthetic-session".into(), srtp_key: Some(vec![4, 5]),
            srtp_auto_plain: false,
            backup_relays: vec![RelayEndpoint { rtp_address: "127.0.0.1:4300".into(), rtcp_address: "127.0.0.1:4301".into() }], ..RelayInfo::default() };
        let options = MediaOptions { enabled: false, hold_media: true, init_all_relays: false };
        transport.start(44, &relay, CallRole::Callee, options, tx).unwrap();
        assert_eq!(rx.recv().await, Some(MediaEvent::FirstPhonePacket));
        assert_eq!(*transport.observed.lock().unwrap(), Some((44, relay, CallRole::Callee, options)));
        transport.send_init(44).unwrap();
        transport.stop(44).unwrap();
    }
}
