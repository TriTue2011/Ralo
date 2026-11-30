//! Boundary between call signaling and media; production implementation: udp::UdpMedia.
use tokio::sync::mpsc;

/// Relay and session material stays in memory and is never part of call records.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RelayInfo {
    pub rtp_address: String,
    pub rtcp_address: String,
    pub session_id: String,
    pub srtp_key: Option<Vec<u8>>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaEvent {
    FirstPhonePacket,
    RelayDropped { index: usize },
    PeerEnded,
    MediaLost,
    PeerVideo { enabled:bool },
    LocalCamera { enabled:bool },
    VideoFfmpegMissing,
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
}

#[derive(Clone)]
pub struct VideoPicture {pub jpeg:std::sync::Arc<Vec<u8>>,pub at:std::time::Instant}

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
    fn subscribe_video(&self,_token:&str)->Option<tokio::sync::watch::Receiver<Option<VideoPicture>>>{None}
    fn self_video_snapshot(&self, _call_id: u32) -> Option<Option<Vec<u8>>> { None }
    fn subscribe_self_video(&self, _call_id: u32) -> Option<tokio::sync::watch::Receiver<Option<VideoPicture>>> { None }
    fn peer_video_state(&self,_call_id:u32,_enabled:bool){}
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
            backup_relays: vec![RelayEndpoint { rtp_address: "127.0.0.1:4300".into(), rtcp_address: "127.0.0.1:4301".into() }], ..RelayInfo::default() };
        let options = MediaOptions { enabled: false, hold_media: true, init_all_relays: false };
        transport.start(44, &relay, CallRole::Callee, options, tx).unwrap();
        assert_eq!(rx.recv().await, Some(MediaEvent::FirstPhonePacket));
        assert_eq!(*transport.observed.lock().unwrap(), Some((44, relay, CallRole::Callee, options)));
        transport.send_init(44).unwrap();
        transport.stop(44).unwrap();
    }
}
