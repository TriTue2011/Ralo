//! Webcam của trình duyệt (USB hoặc có sẵn) → cuộc gọi video. Trình duyệt đẩy từng khung JPEG (`POST /api/call/video/in/<call_id>`);
//! máy chủ giữ khung MỚI NHẤT và phát lại thành luồng MJPEG đúng nhịp cho ffmpeg qua ống `pipe:0` (ffmpeg không chạm mạng). Chưa có khung ⇒ hình đen.
use std::{collections::VecDeque, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tokio::{io::AsyncWriteExt, process::ChildStdin, sync::{Notify, watch}};

pub const MAX_JPEG: usize = 256 * 1024;
const MAX_FRAMES_PER_SECOND: usize = 30;
pub const FEED_FPS: u64 = 24;
const FIRST_FRAME_WAIT: Duration = Duration::from_millis(1500);
static BLACK: &[u8] = include_bytes!("black.jpg");

#[derive(Debug, PartialEq, Eq)]
pub enum FeedError { TooLarge, BadFrame, TooFast, NoSource }

pub struct BrowserFeed {
    frame: watch::Sender<Arc<Vec<u8>>>,
    real_frame_dims: watch::Sender<Option<(u32, u32)>>,
    preview: watch::Sender<Option<super::media::VideoPicture>>,
    preview_closed: Mutex<watch::Sender<bool>>,
    pushes: Mutex<VecDeque<Instant>>,
    first_frame_ready: AtomicBool,
    first_frame_wait_done: AtomicBool,
    first_frame_notify: Notify,
}

impl BrowserFeed {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            frame: watch::Sender::new(Arc::new(BLACK.to_vec())),
            real_frame_dims: watch::Sender::new(None),
            preview: watch::Sender::new(None),
            preview_closed: Mutex::new(watch::Sender::new(false)),
            pushes: Mutex::new(VecDeque::new()),
            first_frame_ready: AtomicBool::new(false),
            first_frame_wait_done: AtomicBool::new(false),
            first_frame_notify: Notify::new(),
        })
    }

    /// Nhận một khung JPEG hoàn chỉnh. Khung cũ bị thay (không xếp hàng); quá nhanh ⇒ từ chối.
    pub fn push(&self, jpeg: &[u8]) -> Result<(), FeedError> {
        if jpeg.len() > MAX_JPEG { return Err(FeedError::TooLarge); }
        if jpeg.len() < 4 || jpeg[..2] != [0xFF, 0xD8] || jpeg[jpeg.len() - 2..] != [0xFF, 0xD9] { return Err(FeedError::BadFrame); }
        let now = Instant::now();
        {
            let mut pushes = self.pushes.lock().unwrap();
            while pushes.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1)) { pushes.pop_front(); }
            if pushes.len() >= MAX_FRAMES_PER_SECOND { return Err(FeedError::TooFast); }
            pushes.push_back(now);
        }
        let buf = Arc::new(jpeg.to_vec());
        self.frame.send_replace(Arc::clone(&buf));
        if let Some(dims) = jpeg_dimensions(jpeg) {
            self.real_frame_dims.send_replace(Some(dims));
        }
        self.first_frame_ready.store(true, Ordering::Release);
        self.first_frame_notify.notify_waiters();
        let _closed = self.preview_closed.lock().unwrap();
        self.preview.send_replace(Some(super::media::VideoPicture { jpeg: buf, at: now }));
        Ok(())
    }

    pub fn clear_preview(&self) {
        let mut closed = self.preview_closed.lock().unwrap();
        let prev = std::mem::replace(&mut *closed, watch::Sender::new(false));
        prev.send_replace(true);
        self.preview.send_replace(None);
    }

    pub fn latest_preview(&self) -> Option<Vec<u8>> {
        self.preview.borrow().as_ref().filter(|p| p.at.elapsed() <= super::video::FRESH).map(|p| (*p.jpeg).clone())
    }

    pub fn subscribe_preview(&self) -> Option<super::media::VideoViewer> {
        let closed = self.preview_closed.lock().unwrap();
        if self.preview.receiver_count() >= 8 { return None; }
        Some(super::media::VideoViewer::new(self.preview.subscribe(), None).with_closed(closed.subscribe()))
    }

    async fn wait_for_first_frame(&self) {
        if !self.first_frame_ready.load(Ordering::Acquire)
            && !self.first_frame_wait_done.load(Ordering::Acquire)
        {
            let notified = self.first_frame_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.first_frame_ready.load(Ordering::Acquire) {
                let _ = tokio::time::timeout(FIRST_FRAME_WAIT, notified).await;
            }
            self.first_frame_wait_done.store(true, Ordering::Release);
        }
    }

    pub async fn wait_first_frame_dimensions(&self) -> Option<(u32, u32)> {
        if let Some(dims) = *self.real_frame_dims.borrow() {
            return Some(dims);
        }
        if self.first_frame_wait_done.load(Ordering::Acquire) {
            return *self.real_frame_dims.borrow();
        }
        let mut rx = self.real_frame_dims.subscribe();
        let _ = tokio::time::timeout(FIRST_FRAME_WAIT, async {
            loop {
                if rx.borrow_and_update().is_some() {
                    break;
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        self.first_frame_wait_done.store(true, Ordering::Release);
        *self.real_frame_dims.borrow()
    }

    pub fn subscribe_frame_dimensions(&self) -> watch::Receiver<Option<(u32, u32)>> {
        self.real_frame_dims.subscribe()
    }

    #[cfg(test)]
    /// Wait without timeout until a pushed frame has readable JPEG dimensions.
    pub async fn wait_until_first_frame_dimensions(&self) -> Option<(u32, u32)> {
        let mut rx = self.subscribe_frame_dimensions();
        loop {
            if let Some(dims) = *rx.borrow_and_update() {
                return Some(dims);
            }
            if rx.changed().await.is_err() {
                return None;
            }
        }
    }

    /// Ghi khung mới nhất vào ffmpeg mỗi 1/24 s cho tới khi ffmpeg đóng ống (lỗi ghi ⇒ dừng, không phải lỗi cuộc gọi).
    pub async fn feed(self: Arc<Self>, mut stdin: ChildStdin) -> Result<(), ()> {
        // Chờ tối đa `FIRST_FRAME_WAIT` cho khung thật đầu tiên; `black.jpg` (64x36) chỉ là ảnh tạm khi hết thời gian chờ, còn `video.rs` đã cố định khung xuất nên `BLACK` không thể khóa encoder ở 64x36.
        self.wait_for_first_frame().await;
        // 1000/24 = 41.67 ms (~24 fps).
        let mut tick = tokio::time::interval(Duration::from_micros(1_000_000u64 / FEED_FPS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let frame = self.frame.borrow().clone();
            if stdin.write_all(&frame).await.is_err() { return Ok(()); }
        }
    }
}

pub fn jpeg_dimensions(jpeg: &[u8]) -> Option<(u32, u32)> {
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }
    let mut i: usize = 2usize;
    loop {
        if i >= jpeg.len() || jpeg[i] != 0xFF {
            return None;
        }
        while i < jpeg.len() && jpeg[i] == 0xFF {
            i += 1usize;
        }
        if i >= jpeg.len() {
            return None;
        }
        let marker: u8 = jpeg[i];
        i += 1usize;
        if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
            continue;
        }
        if matches!(marker, 0xD9 | 0xDA) {
            return None;
        }
        if i + 2 > jpeg.len() {
            return None;
        }
        let seg_len = usize::from(u16::from_be_bytes([jpeg[i], jpeg[i + 1]]));
        if seg_len < 2 || i + seg_len > jpeg.len() {
            return None;
        }
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            if seg_len < 7 {
                return None;
            }
            let h = u32::from(u16::from_be_bytes([jpeg[i + 3], jpeg[i + 4]]));
            let w = u32::from(u16::from_be_bytes([jpeg[i + 5], jpeg[i + 6]]));
            return (w > 0u32 && h > 0u32).then_some((w, h));
        }
        i += seg_len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(tag: u8) -> Vec<u8> { vec![0xFF, 0xD8, tag, 0xFF, 0xD9] }

    #[test]
    fn frames_are_validated_replace_each_other_and_are_rate_limited() {
        let feed = BrowserFeed::new();
        assert_eq!(&feed.frame.borrow()[..2], &[0xFF, 0xD8], "mặc định là hình đen JPEG hợp lệ");
        assert_eq!(feed.push(&[1, 2, 3]), Err(FeedError::BadFrame));
        assert_eq!(feed.push(&vec![0xFF; MAX_JPEG + 1]), Err(FeedError::TooLarge));
        feed.push(&jpeg(1)).unwrap();
        feed.push(&jpeg(2)).unwrap();
        assert_eq!(feed.frame.borrow().as_slice(), jpeg(2).as_slice(), "khung mới thay khung cũ, không xếp hàng");
        for _ in 0..40 { let _ = feed.push(&jpeg(3)); }
        assert_eq!(feed.push(&jpeg(3)), Err(FeedError::TooFast), "quá 30 khung/giây bị chặn");
    }

    #[tokio::test]
    async fn feed_waits_for_first_real_frame_and_falls_back_to_black_on_timeout() {
        // Case 1: pushed shortly after feed starts -> emits the real frame instead of BLACK.
        let child = tokio::process::Command::new("head")
            .args(["-c", "5"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let feed = BrowserFeed::new();
        let mut child = child;
        let stdin = child.stdin.take().unwrap();
        let feed_task = tokio::spawn(feed.clone().feed(stdin));
        tokio::time::sleep(Duration::from_millis(30)).await;
        feed.push(&jpeg(42)).unwrap();
        let out = tokio::time::timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .expect("head exited")
            .unwrap();
        assert_eq!(out.stdout, jpeg(42));
        feed_task.await.unwrap().unwrap();

        // Case 2: no frame pushed before timeout -> falls back to BLACK after FIRST_FRAME_WAIT.
        let mut child2 = tokio::process::Command::new("head")
            .args(["-c", &BLACK.len().to_string()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let feed2 = BrowserFeed::new();
        let stdin2 = child2.stdin.take().unwrap();
        let feed_task2 = tokio::spawn(feed2.clone().feed(stdin2));
        let out2 = tokio::time::timeout(Duration::from_secs(4), child2.wait_with_output())
            .await
            .expect("head exited after timeout")
            .unwrap();
        assert_eq!(out2.stdout, BLACK);
        feed_task2.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn feed_writes_the_latest_frame_at_the_set_pace_until_the_pipe_closes() {
        let mut child = tokio::process::Command::new("sh").args(["-c", "head -c 40 > /dev/null"]).stdin(std::process::Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let feed = BrowserFeed::new();
        feed.push(&jpeg(9)).unwrap();
        let stdin = child.stdin.take().unwrap();
        // `head` thoát sau 40 byte ⇒ ống đóng ⇒ feed phải kết thúc (không treo).
        tokio::time::timeout(Duration::from_secs(5), feed.clone().feed(stdin)).await.expect("feed không dừng khi ống đóng").unwrap();
        let _ = child.wait().await;
    }

    #[tokio::test]
    async fn preview_is_initially_none_updates_on_push_and_clears() {
        let feed = BrowserFeed::new();
        assert!(feed.latest_preview().is_none(), "mặc định không được trả black.jpg cho preview");
        let mut rx = feed.subscribe_preview().unwrap();
        assert!(rx.borrow().is_none());

        feed.push(&jpeg(7)).unwrap();
        assert_eq!(feed.latest_preview(), Some(jpeg(7)));
        rx.changed().await.unwrap();
        assert_eq!(rx.borrow_and_update().as_ref().map(|p| (*p.jpeg).clone()), Some(jpeg(7)));

        feed.clear_preview();
        assert!(feed.latest_preview().is_none());
        assert!(rx.changed().await.is_err());
        assert!(rx.is_closed());

        feed.push(&jpeg(8)).unwrap();
        assert!(rx.changed().await.is_err());
        assert!(rx.is_closed());

        let rx2 = feed.subscribe_preview().unwrap();
        assert!(!rx2.is_closed());
        assert_eq!(rx2.borrow().as_ref().map(|p| (*p.jpeg).clone()), Some(jpeg(8)));
    }

    #[test]
    fn jpeg_dimensions_parses_sof_and_rejects_invalid() {
        let sof0 = [
            0xFF, 0xD8,
            0xFF, 0xC0, 0x00, 0x0B, 8, 0x01, 0x68, 0x02, 0x80, 1, 1, 0x11, 0,
            0xFF, 0xD9,
        ];
        assert_eq!(jpeg_dimensions(&sof0), Some((640, 360)));

        let sof2_with_app0 = [
            0xFF, 0xD8,
            0xFF, 0xE0, 0x00, 0x06, b'J', b'F', b'I', b'F',
            0xFF, 0xC2, 0x00, 0x0B, 8, 0x02, 0xD0, 0x05, 0x00, 1, 1, 0x11, 0,
            0xFF, 0xD9,
        ];
        assert_eq!(jpeg_dimensions(&sof2_with_app0), Some((1280, 720)));

        assert_eq!(jpeg_dimensions(&[]), None);
        assert_eq!(jpeg_dimensions(&[0xFF, 0xD8, 0xFF, 0xC0, 0x00]), None);
        assert_eq!(jpeg_dimensions(&[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 8, 0x01]), None);
        assert_eq!(
            jpeg_dimensions(&[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x06, 8, 0x01, 0x00, 0x01]),
            None
        );

        let sos_without_sof = [
            0xFF, 0xD8,
            0xFF, 0xDA, 0x00, 0x04, 0x00, 0x00,
            0xFF, 0xD9,
        ];
        assert_eq!(jpeg_dimensions(&sos_without_sof), None);
    }

    #[tokio::test]
    async fn wait_until_first_frame_dimensions_resolves_after_late_push() {
        let feed = BrowserFeed::new();
        let feed_clone = Arc::clone(&feed);
        let task = tokio::spawn(async move { feed_clone.wait_until_first_frame_dimensions().await });
        tokio::time::sleep(Duration::from_millis(30)).await;
        let sof0_640x360 = [
            0xFF, 0xD8,
            0xFF, 0xC0, 0x00, 0x0B, 8, 0x01, 0x68, 0x02, 0x80, 1, 1, 0x11, 0,
            0xFF, 0xD9,
        ];
        feed.push(&sof0_640x360).unwrap();
        let dims = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("timed out waiting for late frame dimensions")
            .unwrap();
        assert_eq!(dims, Some((640u32, 360u32)));
        assert_eq!(feed.wait_until_first_frame_dimensions().await, Some((640u32, 360u32)));
    }

    #[tokio::test]
    async fn wait_until_first_frame_dimensions_skips_unreadable_jpeg_until_valid_sof() {
        let feed = BrowserFeed::new();
        let unreadable = [0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xD9];
        assert_eq!(jpeg_dimensions(&unreadable), None);
        feed.push(&unreadable).unwrap();

        let feed_clone = Arc::clone(&feed);
        let task = tokio::spawn(async move { feed_clone.wait_until_first_frame_dimensions().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!task.is_finished());

        let sof0_192x108 = [
            0xFF, 0xD8,
            0xFF, 0xC0, 0x00, 0x0B, 8, 0x00, 0x6C, 0x00, 0xC0, 1, 1, 0x11, 0,
            0xFF, 0xD9,
        ];
        feed.push(&sof0_192x108).unwrap();

        let dims = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("timed out waiting for valid SOF dimensions")
            .unwrap();
        assert_eq!(dims, Some((192u32, 108u32)));
    }
}
