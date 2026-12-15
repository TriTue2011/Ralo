use std::sync::{Arc, Mutex};

use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc, watch};

use super::media::{CallRole, MediaCommand, MediaError, MediaEvent, MediaOptions, MediaState, MediaTransport, RawVideoViewer, RelayEndpoint, RelayInfo, VideoViewer};

/// Each receive generation gets its own view of the process-wide UDP transport.
/// An upstream call ID is scoped to its account and may collide with another one.
pub(crate) struct AccountMedia {
    transport: Arc<dyn MediaTransport>,
    slot: Arc<Semaphore>,
    owned: Mutex<Option<(u32, OwnedSemaphorePermit)>>,
    last_diag: Mutex<Option<(u32, serde_json::Value)>>,
}

impl AccountMedia {
    pub(crate) fn new(transport: Arc<dyn MediaTransport>, slot: Arc<Semaphore>) -> Self {
        Self { transport, slot, owned: Mutex::new(None), last_diag: Mutex::new(None) }
    }

    fn with<T>(&self, call: u32, operation: impl FnOnce(&dyn MediaTransport) -> T) -> Option<T> {
        let owned = self.owned.lock().unwrap();
        owned.as_ref().filter(|(id, _)| *id == call)?;
        Some(operation(self.transport.as_ref()))
    }
}

impl MediaTransport for AccountMedia {
    fn start(&self, call: u32, relay: &RelayInfo, role: CallRole, options: MediaOptions,
             events: mpsc::UnboundedSender<MediaEvent>) -> Result<(), MediaError> {
        let mut owned = self.owned.lock().unwrap();
        let permit = self.slot.clone().try_acquire_owned().map_err(|_| MediaError::Start)?;
        if let Err(err) = self.transport.start(call, relay, role, options, events) {
            let diag = self.transport.diagnostics(call);
            *self.last_diag.lock().unwrap() = diag.map(|v| (call, v));
            return Err(err);
        }
        *self.last_diag.lock().unwrap() = None;
        *owned = Some((call, permit));
        Ok(())
    }

    fn stop(&self, call: u32) -> Result<(), MediaError> {
        let mut owned = self.owned.lock().unwrap();
        if owned.as_ref().is_none_or(|(id, _)| *id != call) { return Ok(()); }
        let result = self.transport.stop(call);
        let diag = self.transport.diagnostics(call);
        *self.last_diag.lock().unwrap() = diag.map(|v| (call, v));
        *owned = None;
        result
    }

    fn send_init(&self, call: u32) -> Result<(), MediaError> {
        self.with(call, |media| media.send_init(call)).ok_or(MediaError::Init)?
    }

    fn set_hold_media(&self, call: u32, hold: bool) -> Result<(), MediaError> {
        self.with(call, |media| media.set_hold_media(call, hold)).ok_or(MediaError::Control)?
    }

    fn send_audio(&self, call: u32, audio: &[u8]) -> Result<(), MediaError> {
        self.with(call, |media| media.send_audio(call, audio)).ok_or(MediaError::Control)?
    }

    fn control(&self, call: u32, command: &MediaCommand) -> Result<MediaState, MediaError> {
        self.with(call, |media| media.control(call, command)).ok_or(MediaError::Control)?
    }

    fn mark_answered(&self, call: u32) {
        self.with(call, |media| media.mark_answered(call));
    }

    fn snapshot(&self, call: u32) -> Option<MediaState> {
        self.with(call, |media| media.snapshot(call)).flatten()
    }

    fn diagnostics(&self, call: u32) -> Option<serde_json::Value> {
        if let Some(diag) = self.with(call, |media| media.diagnostics(call)).flatten() {
            return Some(diag);
        }
        self.last_diag.lock().unwrap().as_ref().filter(|(id, _)| *id == call).map(|(_, v)| v.clone())
    }

    fn subscribe_audio(&self, token: &str) -> Option<broadcast::Receiver<Vec<u8>>> {
        let owned = self.owned.lock().unwrap();
        owned.as_ref()?;
        self.transport.subscribe_audio(token)
    }

    fn send_pcm(&self, call: u32, pcm: &[u8]) -> Result<(), MediaError> {
        self.with(call, |media| media.send_pcm(call, pcm)).ok_or(MediaError::Control)?
    }

    fn video_in(&self, call: u32, jpeg: &[u8]) -> Result<(), super::browser_cam::FeedError> {
        self.with(call, |media| media.video_in(call, jpeg)).ok_or(super::browser_cam::FeedError::NoSource)?
    }

    // QUY TẮC: mọi phương thức của `MediaTransport` có cài đặt mặc định (trả None/Err) PHẢI được chuyển tiếp ở đây,
    // nếu không lớp bọc nuốt mất tính năng của transport thật (đã xảy ra với video M5 khi gộp M10).
    fn camera_state(&self, call: u32, on: bool) -> Result<(), MediaError> {
        self.with(call, |media| media.camera_state(call, on)).ok_or(MediaError::Control)?
    }

    fn send_control(&self, call: u32, code: u8, json: Option<&str>) -> Result<(), MediaError> {
        self.with(call, |media| media.send_control(call, code, json)).ok_or(MediaError::Control)?
    }

    fn video_snapshot(&self, call: u32) -> Option<Option<Vec<u8>>> {
        self.with(call, |media| media.video_snapshot(call)).flatten()
    }

    fn subscribe_video(&self, token: &str) -> Option<VideoViewer> {
        let owned = self.owned.lock().unwrap();
        owned.as_ref()?;
        self.transport.subscribe_video(token)
    }

    fn subscribe_video_raw(&self, token: &str) -> Option<RawVideoViewer> {
        let owned = self.owned.lock().unwrap();
        owned.as_ref()?;
        self.transport.subscribe_video_raw(token)
    }

    fn self_video_snapshot(&self, call: u32) -> Option<Option<Vec<u8>>> {
        self.with(call, |media| media.self_video_snapshot(call)).flatten()
    }

    fn subscribe_self_video(&self, call: u32) -> Option<VideoViewer> {
        self.with(call, |media| media.subscribe_self_video(call)).flatten()
    }

    fn peer_video_state(&self, call: u32, enabled: bool) {
        self.with(call, |media| media.peer_video_state(call, enabled));
    }

    fn initial_init(&self, call: u32) -> Option<watch::Receiver<bool>> {
        self.with(call, |media| media.initial_init(call)).flatten()
    }

    fn relay_selected(&self, call: u32) -> Option<watch::Receiver<Option<RelayEndpoint>>> {
        self.with(call, |media| media.relay_selected(call)).flatten()
    }

    fn configure_p2p(&self, call: u32, offer: &serde_json::Value, hosts: &[std::net::Ipv4Addr]) -> Option<u16> {
        self.with(call, |media| media.configure_p2p(call, offer, hosts)).flatten()
    }
}

impl Drop for AccountMedia {
    fn drop(&mut self) {
        if let Some((call, _permit)) = self.owned.get_mut().unwrap().take() {
            let _ = self.transport.stop(call);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake(Mutex<Option<u32>>);
    impl MediaTransport for Fake {
        fn start(&self, id: u32, _: &RelayInfo, _: CallRole, _: MediaOptions, _: mpsc::UnboundedSender<MediaEvent>) -> Result<(), MediaError> {
            let mut active = self.0.lock().unwrap();
            assert!(active.is_none());
            *active = Some(id);
            Ok(())
        }
        fn send_init(&self, _: u32) -> Result<(), MediaError> { Ok(()) }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), MediaError> { Ok(()) }
        fn stop(&self, id: u32) -> Result<(), MediaError> {
            assert_eq!(*self.0.lock().unwrap(), Some(id));
            *self.0.lock().unwrap() = None;
            Ok(())
        }
        fn snapshot(&self, _: u32) -> Option<MediaState> { Some(MediaState::default()) }
        fn diagnostics(&self, _: u32) -> Option<serde_json::Value> { Some(serde_json::json!({"probe_tx": 1})) }
        fn initial_init(&self, _: u32) -> Option<watch::Receiver<bool>> { Some(watch::channel(false).1) }
        fn relay_selected(&self, _: u32) -> Option<watch::Receiver<Option<RelayEndpoint>>> {
            Some(watch::channel(Some(RelayEndpoint { rtp_address: "127.0.0.1:4200".into(), rtcp_address: "127.0.0.1:4201".into() })).1)
        }
        fn configure_p2p(&self, _: u32, _: &serde_json::Value, _: &[std::net::Ipv4Addr]) -> Option<u16> { Some(4242) }
        fn video_snapshot(&self, _: u32) -> Option<Option<Vec<u8>>> { Some(Some(vec![1])) }
        fn self_video_snapshot(&self, _: u32) -> Option<Option<Vec<u8>>> { Some(Some(vec![2])) }
        fn subscribe_self_video(&self, _: u32) -> Option<VideoViewer> { Some(VideoViewer::standalone(watch::channel(None).1)) }
        fn subscribe_video_raw(&self, token: &str) -> Option<RawVideoViewer> {
            (token == "tok-ok").then(|| {
                let (_tx, rx) = tokio::sync::broadcast::channel(4);
                let (_ctx, crx) = watch::channel(false);
                RawVideoViewer::new(Vec::new(), rx, crx)
            })
        }
    }

    #[test]
    fn wrapper_forwards_default_method_features_only_to_the_owner() {
        let fake = Arc::new(Fake::default());
        let slot = Arc::new(Semaphore::new(1));
        let (owner, other) = (AccountMedia::new(fake.clone(), slot.clone()), AccountMedia::new(fake, slot));
        owner.start(5, &RelayInfo::default(), CallRole::Callee,
            MediaOptions { enabled: true, hold_media: false, init_all_relays: false }, mpsc::unbounded_channel().0).unwrap();
        let offer = serde_json::json!({});
        let hosts = ["127.0.0.1".parse().unwrap()];
        assert!(owner.initial_init(5).is_some() && owner.configure_p2p(5, &offer, &hosts) == Some(4242));
        assert!(owner.relay_selected(5).is_some());
        assert_eq!(owner.video_snapshot(5), Some(Some(vec![1])));
        assert_eq!(owner.self_video_snapshot(5), Some(Some(vec![2])));
        assert!(owner.subscribe_self_video(5).is_some());
        assert!(owner.subscribe_video_raw("tok-ok").is_some());
        assert!(other.subscribe_video_raw("tok-ok").is_none());
        assert_eq!(owner.diagnostics(5), Some(serde_json::json!({"probe_tx": 1})));
        assert!(owner.initial_init(6).is_none() && owner.configure_p2p(6, &offer, &hosts).is_none());
        assert!(owner.relay_selected(6).is_none());
        assert!(owner.self_video_snapshot(6).is_none());
        assert!(owner.subscribe_self_video(6).is_none());
        assert!(owner.diagnostics(6).is_none());
        assert!(other.initial_init(5).is_none() && other.configure_p2p(5, &offer, &hosts).is_none());
        assert!(other.relay_selected(5).is_none());
        assert!(other.video_snapshot(5).is_none());
        assert!(other.self_video_snapshot(5).is_none());
        assert!(other.subscribe_self_video(5).is_none());
        assert!(other.diagnostics(5).is_none());
    }

    #[test]
    fn colliding_call_ids_and_failed_start_cannot_stop_or_read_another_account() {
        let fake = Arc::new(Fake::default());
        let slot = Arc::new(Semaphore::new(1));
        let one = AccountMedia::new(fake.clone(), slot.clone());
        let two = AccountMedia::new(fake.clone(), slot.clone());
        let start = |media: &AccountMedia| media.start(777, &RelayInfo::default(), CallRole::Callee,
            MediaOptions { enabled: true, hold_media: false, init_all_relays: false }, mpsc::unbounded_channel().0);
        start(&one).unwrap();
        assert_eq!(start(&two), Err(MediaError::Start));
        assert!(two.snapshot(777).is_none());
        assert!(two.diagnostics(777).is_none());
        assert_eq!(two.send_audio(777, &[0]), Err(MediaError::Control));
        two.stop(777).unwrap();
        assert_eq!(*fake.0.lock().unwrap(), Some(777));
        drop(two);
        assert_eq!(*fake.0.lock().unwrap(), Some(777));
        one.stop(777).unwrap();
        let three = AccountMedia::new(fake.clone(), slot);
        start(&three).unwrap();
        one.stop(777).unwrap();
        assert_eq!(*fake.0.lock().unwrap(), Some(777));
        drop(three);
        assert!(fake.0.lock().unwrap().is_none());
    }

    #[derive(Default)]
    struct FakeFailBind(Mutex<Option<(u32, serde_json::Value)>>);
    impl MediaTransport for FakeFailBind {
        fn start(&self, id: u32, _: &RelayInfo, _: CallRole, _: MediaOptions, _: mpsc::UnboundedSender<MediaEvent>) -> Result<(), MediaError> {
            *self.0.lock().unwrap() = Some((id, serde_json::json!({
                "probe_tx": 0, "bind_error": "Address in use", "relay_addr_family": ["v4"]
            })));
            Err(MediaError::Start)
        }
        fn send_init(&self, _: u32) -> Result<(), MediaError> { Ok(()) }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), MediaError> { Ok(()) }
        fn diagnostics(&self, id: u32) -> Option<serde_json::Value> {
            self.0.lock().unwrap().as_ref().filter(|(cid, _)| *cid == id).map(|(_, v)| v.clone())
        }
    }

    #[test]
    fn failed_bind_diagnostics_are_exposed_only_to_calling_account() {
        let fake = Arc::new(FakeFailBind::default());
        let slot = Arc::new(Semaphore::new(1));
        let owner = AccountMedia::new(fake.clone(), slot.clone());
        let other = AccountMedia::new(fake, slot);
        assert_eq!(owner.start(888, &RelayInfo::default(), CallRole::Callee,
            MediaOptions { enabled: true, hold_media: false, init_all_relays: false }, mpsc::unbounded_channel().0), Err(MediaError::Start));
        let diag = owner.diagnostics(888).unwrap();
        assert_eq!(diag["bind_error"], "Address in use");
        assert!(other.diagnostics(888).is_none());
    }
}
