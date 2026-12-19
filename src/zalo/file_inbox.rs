use std::{fs::{self, DirBuilder, File}, io::{self, Read}, os::{fd::AsRawFd, unix::fs::{DirBuilderExt, MetadataExt}},
    path::{Path, PathBuf}, sync::Arc, time::{Duration, UNIX_EPOCH}};

use md5::{Digest, Md5};
use reqwest::{StatusCode, header::{self, HeaderMap, HeaderValue}};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{chat, http::ZaloEndpoints};

const MAX_BYTES: usize = 150 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// Thân phản hồi ≤ ngưỡng này (theo Content-Length) đệm RAM thoải mái; lớn hơn/không rõ phải xếp hàng qua `big` (mỗi lúc 1 thân lớn)
/// để RAM đỉnh không thành 2 × MAX_BYTES khi `slots` = 2 (container chỉ 512 MiB).
const SMALL_BODY: u64 = 8 * 1024 * 1024;
/// Trần cứng thư mục tệp đã tải khi người dùng để `max_cache_mb` = 0 («không trần»): tránh đầy đĩa vô hạn.
const HARD_CACHE_CAP: u64 = 16 * 1024 * 1024 * 1024;
/// Tệp `probe-*` (nén tạm để ffprobe) chỉ hợp lệ trong thời gian ngắn; sót lại (tiến trình chết giữa chừng) quá hạn này thì dọn.
const PROBE_STALE: Duration = Duration::from_secs(600);
const THUMB_CONCURRENCY: usize = 4;
const THUMB_HASH_CACHE_CAP: usize = 2048;

mod thumb_hash {
    use std::{fmt::Write as _, io::{self, Read}};
    use sha2::{Digest, Sha256};

    fn hex_prefix16(digest: &[u8]) -> String {
        let mut out = String::with_capacity(32);
        for b in digest.iter().take(16) {
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    pub(super) fn bytes_prefix16(data: &[u8]) -> String {
        let digest = Sha256::digest(data);
        hex_prefix16(digest.as_slice())
    }

    pub(super) fn file_prefix16(file: &mut std::fs::File) -> io::Result<String> {
        crate::fd_path::rewind(file)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total: u64 = 0;
        let max = super::MAX_BYTES as u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > max {
                return Err(io::Error::other("tep qua lon"));
            }
            hasher.update(&buf[..n]);
        }
        crate::fd_path::rewind(file)?;
        let digest = hasher.finalize();
        Ok(hex_prefix16(digest.as_slice()))
    }
}

pub(crate) fn sha256_bytes_prefix16(data: &[u8]) -> String {
    thumb_hash::bytes_prefix16(data)
}

pub(crate) fn thumb_file_name(orig_key: &str, content_hash: &str) -> String {
    format!("{orig_key}.thumb-{content_hash}.jpg")
}

#[derive(Clone)]
pub(crate) struct Attachment {
    pub kind: String,
    pub thread: String,
    pub id: String,
    pub name: String,
    pub url: String,
    pub message: Value,
}

impl Attachment {
    pub(crate) fn from_message(kind: &str, thread: &str, id: &str, message: Value) -> Option<Self> {
        if id.is_empty() { return None; }
        if !matches!(message["kind"].as_str(), Some("file" | "photo" | "video" | "voice")) { return None; }
        let url = [message["file_url"].as_str(), message["raw"]["content"]["href"].as_str()]
            .into_iter().flatten().find(|s| !s.is_empty()).unwrap_or("");
        let name = message["file_name"].as_str().unwrap_or("");
        let name = if name.is_empty() { reqwest::Url::parse(url).ok()
            .and_then(|url| url.path_segments()?.next_back().map(str::to_owned)).unwrap_or_default() } else { name.to_owned() };
        let name: String = name.rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|ch| !ch.is_control()).take(220).collect();
        let name = name.trim().trim_matches('.').trim();
        Some(Self { kind: kind.into(), thread: thread.into(), id: id.into(), name: if name.is_empty() { "file" } else { name }.into(),
            url: url.into(), message })
    }

    pub(crate) fn view_url(&self, thumb: bool) -> &str {
        let thumbnail = [self.message["thumb_url"].as_str(), self.message["raw"]["content"]["thumb"].as_str()]
            .into_iter().flatten().find(|url| !url.is_empty()).unwrap_or("");
        if thumb && !thumbnail.is_empty() || self.url.is_empty() { thumbnail } else { &self.url }
    }

    pub(crate) fn has_thumb(&self) -> bool {
        [self.message["thumb_url"].as_str(), self.message["raw"]["content"]["thumb"].as_str()]
            .into_iter().flatten().any(|url| !url.is_empty())
    }

    pub(crate) fn expected_size(&self) -> Option<u64> { chat::integer(&self.message["file_size"]) }

    fn key(&self) -> String { crate::auth::digest(&json!([self.kind,self.thread,self.id,self.url]).to_string()) }

    /// Tự tải về máy chủ chỉ khi chế độ «local», loại tệp này được bật và (nếu biết) không vượt ngưỡng `max_mb`; chế độ «stream» không tự tải gì.
    pub(crate) fn auto_download(&self, settings: &Value) -> bool {
        let kind = self.message["kind"].as_str().unwrap_or("");
        let rule = &settings["auto_download"][kind];
        settings["mode"] != "stream" && self.message["is_self"] != true && !self.url.is_empty() && rule["on"] == true
            && self.expected_size().zip(rule["max_mb"].as_u64()).is_none_or(|(size, mb)| size <= mb * 1024 * 1024)
    }
}

pub(crate) struct Fetched {
    pub data: Vec<u8>,
    pub status: StatusCode,
    pub headers: HeaderMap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Error {
    Blocked, TooLarge, Network, Timeout, Upstream(u16), Integrity, Local,
}

impl Error {
    pub(crate) fn message(self) -> String {
        match self {
            Self::Blocked => "dia chi khong thuoc ten mien cho phep".into(),
            Self::TooLarge => "tep qua lon".into(),
            Self::Network => "khong toi duoc may chu".into(),
            Self::Timeout => "may chu phan hoi cham (het gio)".into(),
            Self::Upstream(code) => format!("may chu tra HTTP {code}"),
            Self::Integrity => "tep sai kich thuoc hoac checksum".into(),
            Self::Local => "khong mo hoac ghi duoc tep".into(),
        }
    }
}

pub(crate) struct FileInbox {
    dir: PathBuf,
    namespace: String,
    drive_uid: String,
    endpoints: ZaloEndpoints,
    headers: HeaderMap,
    slots: Semaphore,
    big: Semaphore,
    valid: Arc<std::sync::atomic::AtomicBool>,
    thumb_slots: Semaphore,
    thumb_inflight: std::sync::Mutex<std::collections::HashMap<String, tokio::sync::watch::Receiver<Option<bool>>>>,
    thumb_hashes: std::sync::Mutex<std::collections::HashMap<String, (u64, u64, i64, i64, String)>>,
    thumb_gen_calls: std::sync::atomic::AtomicUsize,
}

impl FileInbox {
    pub(crate) fn new(dir: &Path, uid: &str, endpoints: ZaloEndpoints, cookie: &str, agent: &str,
        valid: Arc<std::sync::atomic::AtomicBool>) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(cookie).expect("cookie already validated"));
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_str(agent)
                .unwrap_or_else(|_| HeaderValue::from_static(super::qr_login::WEB_USER_AGENT)),
        );
        Self { dir: dir.into(), drive_uid:uid.into(), namespace: format!("m7-downloads-{}", crate::auth::digest(uid)),
            endpoints, headers, slots: Semaphore::new(2), big: Semaphore::new(1), valid,
            thumb_slots: Semaphore::new(THUMB_CONCURRENCY),
            thumb_inflight: std::sync::Mutex::new(std::collections::HashMap::new()),
            thumb_hashes: std::sync::Mutex::new(std::collections::HashMap::new()),
            thumb_gen_calls: std::sync::atomic::AtomicUsize::new(0) }
    }

    pub(crate) async fn fetch(&self, url: &str, range: Option<HeaderValue>, timeout: Duration) -> Result<Fetched, Error> {
        self.fetch_with_policy(url, range, timeout, crate::calls::source::ZaloFileHttpPolicy::default()).await
    }

    pub(crate) async fn fetch_with_policy(
        &self,
        url: &str,
        range: Option<HeaderValue>,
        timeout: Duration,
        policy: crate::calls::source::ZaloFileHttpPolicy,
    ) -> Result<Fetched, Error> {
        let url = self.endpoints.server_url(url).map_err(|_| Error::Blocked)?;
        if url.fragment().is_some() { return Err(Error::Blocked); }
        let mut headers = self.headers.clone();
        if let Some(range) = range { headers.insert(header::RANGE, range); }
        let started = std::time::Instant::now();
        let result = tokio::time::timeout(timeout, async {
            let max_accepted_retries: usize = if policy.max_retries > 0 { policy.max_retries.max(3) } else { 0 };
            for accepted_attempt in 0..=max_accepted_retries {
                let outcome: Option<Result<Fetched, Error>> = {
                    let _slot = self.slots.acquire().await.map_err(|_| Error::Network)?;
                    if !self.valid.load(std::sync::atomic::Ordering::Acquire) {
                        Some(Err(Error::Network))
                    } else {
                        // Test endpoints require their exact synthetic loopback origin before this call.
                        match crate::calls::source::http_request_zalo_file_with_policy(url.clone(), cfg!(test), headers.clone(), policy)
                            .await
                            .map_err(|err| match err {
                                crate::calls::source::HttpError::Blocked => Error::Blocked,
                                crate::calls::source::HttpError::Timeout => Error::Timeout,
                                crate::calls::source::HttpError::Network => Error::Network,
                            }) {
                            Err(err) => Some(Err(err)),
                            Ok(mut response) => {
                                let status = response.status();
                                let headers = response.headers().clone();
                                if status == StatusCode::ACCEPTED {
                                    None
                                } else if status == StatusCode::RANGE_NOT_SATISFIABLE {
                                    Some(Ok(Fetched { data: Vec::new(), status, headers }))
                                } else if !matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT) {
                                    Some(Err(Error::Upstream(status.as_u16())))
                                } else if response.content_length().is_some_and(|size| size > MAX_BYTES as u64) {
                                    Some(Err(Error::TooLarge))
                                } else {
                                    // Thân lớn/không rõ cỡ: mỗi lúc chỉ 1 thân đang đệm RAM; giữ permit tới hết vòng đọc.
                                    let declared = response.content_length();
                                    let _big = if declared.is_some_and(|n| n <= SMALL_BODY) { None }
                                        else { Some(self.big.acquire().await.map_err(|_| Error::Network)?) };
                                    // Đặt trước đúng dung lượng khai báo (≤ MAX_BYTES): tránh Vec nhân đôi khi lớn dần (đỉnh RAM ≤ ~1× thay vì ~2×).
                                    let mut data: Vec<u8> = Vec::with_capacity(declared.unwrap_or(0).min(MAX_BYTES as u64) as usize);
                                    let mut read_err: Option<Error> = None;
                                    loop {
                                        let read_limit = if data.is_empty() { policy.first_byte_timeout } else { policy.chunk_read_timeout };
                                        let chunk = match tokio::time::timeout(read_limit, response.chunk()).await {
                                            Ok(Ok(Some(chunk))) => chunk,
                                            Ok(Ok(None)) => break,
                                            Ok(Err(e)) => {
                                                read_err = Some(if e.is_timeout() { Error::Timeout } else { Error::Network });
                                                break;
                                            }
                                            Err(_) => {
                                                eprintln!("[tai_tep] doc_chunk_het_gio da_nhan={}B gioi_han={}ms", data.len(), read_limit.as_millis());
                                                read_err = Some(Error::Timeout);
                                                break;
                                            }
                                        };
                                        if data.len() + chunk.len() > MAX_BYTES {
                                            read_err = Some(Error::TooLarge);
                                            break;
                                        }
                                        data.extend_from_slice(&chunk);
                                    }
                                    match read_err {
                                        Some(err) => Some(Err(err)),
                                        None => Some(Ok(Fetched { data, status, headers })),
                                    }
                                }
                            }
                        }
                    }
                };
                if let Some(done) = outcome {
                    return done;
                }
                if accepted_attempt < max_accepted_retries {
                    let shift: u32 = accepted_attempt.min(4) as u32;
                    let delay = policy.backoff_base.saturating_mul(1u32 << shift).min(Duration::from_millis(1500));
                    eprintln!("[tai_tep] zalo_202_thu_lai lan={}/{} sau={}ms", accepted_attempt + 1, max_accepted_retries, delay.as_millis());
                    tokio::time::sleep(delay).await;
                }
            }
            Err(Error::Upstream(StatusCode::ACCEPTED.as_u16()))
        }).await;
        match result {
            Ok(inner) => inner,
            Err(_) => {
                eprintln!("[tai_tep] het_gio_tong sau {:.1}s (gom ca cho slot)", started.elapsed().as_secs_f64());
                Err(Error::Timeout)
            }
        }
    }

    pub(crate) async fn fetch_full(&self, file: &Attachment) -> Result<Vec<u8>, Error> {
        let size = file.expected_size();
        if size.is_some_and(|size| size > MAX_BYTES as u64) { return Err(Error::TooLarge); }
        let fetched = self.fetch(file.view_url(false), None, DOWNLOAD_TIMEOUT).await?;
        if fetched.status != StatusCode::OK { return Err(Error::Network); }
        if size.is_some_and(|size| size != fetched.data.len() as u64) || file.message["file_checksum"].as_str().filter(|s| !s.is_empty())
            .is_some_and(|checksum| !checksum.eq_ignore_ascii_case(&format!("{:x}", Md5::digest(&fetched.data)))) {
            return Err(Error::Integrity);
        }
        Ok(fetched.data)
    }

    pub(crate) async fn download(self: &Arc<Self>, file: Attachment) -> Result<usize, Error> {
        let result = self.fetch_full(&file).await;
        let inbox = self.clone();
        tokio::task::spawn_blocking(move || {
            let key = file.key();
            let dir = inbox.directory(true).map_err(|_| Error::Local)?;
            match result {
                Ok(data) => {
                    dir.write(&key, &data).map_err(|_| Error::Local)?;
                    let _ = dir.write(&format!("{key}.ready"), b"1");
                    Ok(data.len())
                }
                Err(error) => {
                    let _ = dir.write(&format!("{key}.error"), error.message().as_bytes());
                    Err(error)
                }
            }
        }).await.map_err(|_| Error::Local)?
    }

    /// Tổng dung lượng thư mục tệp đã tải (chỉ tệp thường).
    pub(crate) fn cache_bytes(&self) -> u64 {
        let Ok(dir) = self.directory(false) else { return 0 };
        fs::read_dir(&dir.descriptor).into_iter().flatten().flatten()
            .filter_map(|e| fs::symlink_metadata(e.path()).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
    }

    /// Áp chính sách lưu trữ: «stream» giữ tệp `stream_ttl_s` giây; «local» giữ `files_days` ngày (0 = mãi); thêm trần `max_cache_mb` (0 = không trần).
    pub(crate) fn apply_policy(&self, settings: &Value) -> (usize, u64) { self.apply_policy_run(settings, true) }
    /// Xem trước: cùng phép tính như `apply_policy` nhưng KHÔNG xóa tệp nào.
    pub(crate) fn apply_policy_preview(&self, settings: &Value) -> (usize, u64) { self.apply_policy_run(settings, false) }
    fn apply_policy_run(&self, settings: &Value, apply: bool) -> (usize, u64) {
        let age = if settings["mode"] == "stream" { settings["stream_ttl_s"].as_u64().map(Duration::from_secs) }
            else { settings["files_days"].as_u64().filter(|d| *d > 0).map(|d| Duration::from_secs(d * 86400)) };
        // 0 = «không trần» theo người dùng, nhưng vẫn có trần cứng an toàn (HARD_CACHE_CAP) để đĩa không đầy vô hạn.
        let cap = settings["max_cache_mb"].as_u64().filter(|m| *m > 0).map(|m| (m * 1024 * 1024).min(HARD_CACHE_CAP)).or(Some(HARD_CACHE_CAP));
        let now = std::time::SystemTime::now();
        if apply { self.remove_stale_probes(now); }
        self.sweep_run(age, cap, now, apply)
    }

    /// Xóa tệp `probe-*` sót quá `PROBE_STALE` (sweep_run cố ý bỏ qua `probe-*` để không xóa nhầm tệp đang dùng). Trả số tệp đã xóa.
    pub(crate) fn remove_stale_probes(&self, now: std::time::SystemTime) -> usize {
        let Ok(dir) = self.directory(false) else { return 0 };
        let mut removed = 0usize;
        for entry in fs::read_dir(&dir.descriptor).into_iter().flatten().flatten() {
            if !entry.file_name().to_string_lossy().starts_with("probe-") { continue; }
            let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
            let age = now.duration_since(meta.modified().unwrap_or(now)).unwrap_or_default();
            if meta.is_file() && age > PROBE_STALE && fs::remove_file(entry.path()).is_ok() { removed += 1; }
        }
        // Tệp tạm `.zrs-*.tmp` của lần ghi bị ngắt giữa chừng cũng không nằm lại.
        removed + crate::storage::remove_stale_tmp(&dir.descriptor, crate::storage::STALE_TMP)
    }

    /// Dọn tệp đã tải: xóa tệp cũ hơn `max_age`, rồi xóa tệp cũ nhất tới khi tổng ≤ `max_bytes`. Trả (số tệp đã xóa, byte giải phóng).
    #[cfg(test)]
    pub(crate) fn sweep(&self, max_age: Option<Duration>, max_bytes: Option<u64>, now: std::time::SystemTime) -> (usize, u64) { self.sweep_run(max_age, max_bytes, now, true) }
    fn sweep_run(&self, max_age: Option<Duration>, max_bytes: Option<u64>, now: std::time::SystemTime, apply: bool) -> (usize, u64) {
        let Ok(dir) = self.directory(false) else { return (0, 0) };
        let mut files: Vec<(PathBuf, std::time::SystemTime, u64)> = fs::read_dir(&dir.descriptor).into_iter().flatten().flatten()
            .filter_map(|e| { let m = fs::symlink_metadata(e.path()).ok()?; (m.is_file() && !e.file_name().to_string_lossy().starts_with("probe-"))
                .then(|| (e.path(), m.modified().unwrap_or(now), m.len())) }).collect();
        files.sort_by_key(|f| f.1);
        let (mut deleted, mut freed, mut total) = (0usize, 0u64, files.iter().map(|f| f.2).sum::<u64>());
        for (path, modified, size) in files {
            let too_old = max_age.is_some_and(|age| now.duration_since(modified).unwrap_or_default() > age);
            let too_big = max_bytes.is_some_and(|cap| total > cap);
            if !(too_old || too_big) { continue; }
            if !apply || fs::remove_file(&path).is_ok() { deleted += 1; freed += size; total = total.saturating_sub(size); }
        }
        (deleted, freed)
    }

    pub(crate) fn save(&self, kind: &str, thread: &str, id: &str, _url: &str, data: &[u8]) -> io::Result<()> {
        let key_no_url = crate::auth::digest(&json!([kind, thread, id, ""]).to_string());
        let dir = self.directory(true)?;
        dir.write(&key_no_url, data)?;
        let _ = dir.write(&format!("{key_no_url}.ready"), b"1");
        Ok(())
    }

    pub(crate) fn read(&self, file: &Attachment) -> io::Result<Vec<u8>> {
        if let Ok(dir) = self.directory(false) {
            if let Ok(data) = dir.read(&file.key(), MAX_BYTES) {
                return Ok(data);
            }
            let key_no_url = crate::auth::digest(&json!([file.kind, file.thread, file.id, ""]).to_string());
            if let Ok(data) = dir.read(&key_no_url, MAX_BYTES) {
                return Ok(data);
            }
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "khong tim thay tep cuc bo"))
    }

    /// Mở tệp cục bộ đã tải KHÔNG đọc vào RAM (để đọc theo khoảng Range): trả (tệp, độ dài). Cùng kiểm an toàn đường dẫn như `read`; > MAX_BYTES bị từ chối.
    pub(crate) async fn hydrate_drive(&self,file:&Attachment) {
        let keys=[file.key(),crate::auth::digest(&json!([file.kind,file.thread,file.id,""]).to_string())];
        let _=crate::drive_backup::hydrate(&self.dir,&self.drive_uid,&keys).await;
    }

    pub(crate) fn open_local_with_key(&self, file: &Attachment) -> io::Result<(File, u64, String)> {
        let dir = self.directory(false)?;
        let key = file.key();
        let (opened, matched_key) = match dir.open_file(&key) {
            Ok(opened) => (opened, key),
            Err(_) => {
                let key_no_url = crate::auth::digest(&json!([file.kind, file.thread, file.id, ""]).to_string());
                let opened = dir.open_file(&key_no_url)
                    .map_err(|_| io::Error::new(io::ErrorKind::NotFound, "khong tim thay tep cuc bo"))?;
                (opened, key_no_url)
            }
        };
        let len = opened.metadata()?.len();
        if len > MAX_BYTES as u64 { return Err(io::Error::other("tep qua lon")); }
        Ok((opened, len, matched_key))
    }

    pub(crate) fn open_local(&self, file: &Attachment) -> io::Result<(File, u64)> {
        self.open_local_with_key(file).map(|(opened, len, _)| (opened, len))
    }

    /// Băm 16 byte đầu SHA-256 (hex thường, 32 ký tự), có cache theo `(ino, len, mtime, mtime_nsec)`.
    /// Khi cache miss, tệp có thể bị tua về offset 0.
    pub(crate) fn content_hash_for_file(&self, key: &str, file: &mut File) -> io::Result<String> {
        let meta = file.metadata()?;
        let stamp = (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
        {
            let cache = self.thumb_hashes.lock().unwrap();
            if let Some((ino, len, mtime, mtime_nsec, hash)) = cache.get(key)
                && (*ino, *len, *mtime, *mtime_nsec) == stamp
            {
                return Ok(hash.clone());
            }
        }
        let hash = thumb_hash::file_prefix16(file)?;
        {
            let mut cache = self.thumb_hashes.lock().unwrap();
            if cache.len() >= THUMB_HASH_CACHE_CAP {
                cache.clear();
            }
            cache.insert(key.to_owned(), (stamp.0, stamp.1, stamp.2, stamp.3, hash.clone()));
        }
        Ok(hash)
    }

    pub(crate) fn open_cached_thumb(&self, thumb_name: &str) -> io::Result<(File, u64)> {
        let dir = self.directory(false)?;
        let opened = dir.open_file(thumb_name)?;
        let len = opened.metadata()?.len();
        if len > MAX_BYTES as u64 { return Err(io::Error::other("tep qua lon")); }
        Ok((opened, len))
    }

    pub(crate) async fn ensure_image_thumb(
        self: &Arc<Self>,
        orig_key: &str,
        content_hash: &str,
        orig_file: File,
    ) -> Option<(File, u64)> {
        let thumb_name = thumb_file_name(orig_key, content_hash);

        let inbox = self.clone();
        let name = thumb_name.clone();
        if let Ok(Ok(found)) = tokio::task::spawn_blocking(move || inbox.open_cached_thumb(&name)).await {
            return Some(found);
        }

        enum Role {
            Follower(tokio::sync::watch::Receiver<Option<bool>>),
            Leader(tokio::sync::watch::Sender<Option<bool>>),
        }

        let role = {
            let mut inflight = self.thumb_inflight.lock().unwrap();
            if let Some(rx) = inflight.get(&thumb_name) {
                Role::Follower(rx.clone())
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None::<bool>);
                inflight.insert(thumb_name.clone(), rx);
                Role::Leader(tx)
            }
        };

        match role {
            Role::Follower(mut rx) => {
                let ok = rx.wait_for(|v| v.is_some()).await.ok().and_then(|v| *v).unwrap_or(false);
                if !ok {
                    return None;
                }
                let inbox = self.clone();
                let name = thumb_name;
                tokio::task::spawn_blocking(move || inbox.open_cached_thumb(&name)).await.ok()?.ok()
            }
            Role::Leader(tx) => {
                struct InflightGuard<'a> {
                    inbox: &'a FileInbox,
                    key: String,
                    tx: Option<tokio::sync::watch::Sender<Option<bool>>>,
                    ok: bool,
                }
                impl Drop for InflightGuard<'_> {
                    fn drop(&mut self) {
                        {
                            let mut inflight = self.inbox.thumb_inflight.lock().unwrap();
                            inflight.remove(&self.key);
                        }
                        if let Some(tx) = self.tx.take() {
                            let _ = tx.send(Some(self.ok));
                        }
                    }
                }

                let mut guard = InflightGuard {
                    inbox: self,
                    key: thumb_name.clone(),
                    tx: Some(tx),
                    ok: false,
                };

                let inbox = self.clone();
                let name = thumb_name.clone();
                if let Ok(Ok(found)) = tokio::task::spawn_blocking(move || inbox.open_cached_thumb(&name)).await {
                    guard.ok = true;
                    return Some(found);
                }

                let _permit = self.thumb_slots.acquire().await.ok()?;

                let inbox = self.clone();
                let name = thumb_name.clone();
                if let Ok(Ok(found)) = tokio::task::spawn_blocking(move || inbox.open_cached_thumb(&name)).await {
                    guard.ok = true;
                    return Some(found);
                }

                self.thumb_gen_calls.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                let thumb_bytes = super::file_probe::make_image_thumb(orig_file).await?;

                let inbox = self.clone();
                let name = thumb_name;
                let saved = tokio::task::spawn_blocking(move || {
                    let dir = inbox.directory(true).ok()?;
                    dir.write(&name, &thumb_bytes).ok()?;
                    let opened = dir.open_file(&name).ok()?;
                    let len = opened.metadata().ok()?.len();
                    Some((opened, len))
                })
                .await
                .ok()??;

                guard.ok = true;
                Some(saved)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn thumb_gen_calls(&self) -> usize {
        self.thumb_gen_calls.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn probe_file(&self, data: &[u8]) -> io::Result<File> {
        let dir = self.directory(true)?;
        let name = format!("probe-{}",crate::auth::random_token().map_err(io::Error::other)?);
        dir.write(&name, data)?;
        let file = dir.open_file(&name);
        let removed = fs::remove_file(dir.descriptor.join(&name));
        removed?;
        file
    }

    pub(crate) async fn probe_video(self: &Arc<Self>, data: Vec<u8>) -> (Value, Option<Vec<u8>>) {
        let inbox = self.clone();
        match tokio::task::spawn_blocking(move || inbox.probe_file(&data)).await {
            Ok(Ok(file)) => super::file_probe::probe(file).await,
            _ => (json!({}),None),
        }
    }

    pub(crate) fn describe(&self, file: &Attachment) -> Value {
        let key = file.key();
        let key_no_url = crate::auth::digest(&json!([file.kind, file.thread, file.id, ""]).to_string());
        let dir = self.directory(false).ok();
        let meta = dir.as_ref().and_then(|dir| dir.open_file(&key).or_else(|_| dir.open_file(&key_no_url)).ok()?.metadata().ok());
        let error = if meta.is_none() {
            dir.as_ref().and_then(|dir| String::from_utf8(dir.read(&format!("{key}.error"), 256).ok()?).ok()).unwrap_or_default()
        } else { String::new() };
        let saved = dir.as_ref().is_some_and(|dir| dir.open_file(&format!("{key}.ready")).is_ok() || dir.open_file(&format!("{key_no_url}.ready")).is_ok());
        let status = if meta.is_some() { "downloaded" } else if saved { "missing" } else if error.is_empty() { "pending" } else { "failed" };
        let downloaded_at = meta.as_ref().and_then(|meta| meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()).map(|time| time.as_secs_f64());
        json!({"thread_type":file.kind,"thread_id":file.thread,"msg_id":file.id,"sender_id":super::cursor::text(&file.message["sender_id"]),
            "sender_name":super::cursor::text(&file.message["sender_name"]),"file_name":file.name,"file_url":file.url,
            "size_bytes":meta.map(|meta| meta.len()).unwrap_or(0),"expected_size":file.expected_size(),
            "checksum":file.message["file_checksum"].as_str().unwrap_or(""),"status":status,"error":error,"downloaded_at":downloaded_at})
    }

    fn directory(&self, create: bool) -> io::Result<CacheDir> {
        open_cache_dir(&self.dir, &self.namespace, create)
    }
}

fn open_cache_dir(base: &Path, namespace: &str, create: bool) -> io::Result<CacheDir> {
    let canonical = base.canonicalize()?.join(namespace);
    if create && let Err(error) = DirBuilder::new().mode(0o700).create(&canonical)
        && error.kind() != io::ErrorKind::AlreadyExists { return Err(error); }
    if !fs::symlink_metadata(&canonical)?.is_dir() || canonical.canonicalize()? != canonical { return Err(unsafe_path()); }
    let handle = File::open(&canonical)?;
    if !handle.metadata()?.is_dir() || crate::fd_path::of_fd(handle.as_raw_fd())? != canonical { return Err(unsafe_path()); }
    let descriptor = crate::fd_path::dir_base(handle.as_raw_fd(), &canonical);
    Ok(CacheDir { handle, canonical, descriptor })
}

pub(crate) fn attachment_cache_keys(kind: &str, thread: &str, ids: &[String], urls: &[String]) -> Vec<String> {
    let mut seen_urls: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut url_candidates: Vec<&str> = vec![""];
    seen_urls.insert("");
    for url in urls {
        if !url.is_empty() && seen_urls.insert(url.as_str()) {
            url_candidates.push(url.as_str());
        }
    }
    let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut keys: Vec<String> = Vec::new();
    for id in ids {
        if id.is_empty() {
            continue;
        }
        for u in &url_candidates {
            let key = crate::auth::digest(&json!([kind, thread, id, u]).to_string());
            if seen_keys.insert(key.clone()) {
                keys.push(key);
            }
        }
    }
    keys
}

fn remove_cache_entry(dir: &CacheDir, name: &str, apply: bool) -> Option<u64> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return None;
    }
    let path = dir.descriptor.join(name);
    let expected = dir.canonical.join(name);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.nlink() != 1 || path.canonicalize().ok()? != expected {
        return None;
    }
    let size = meta.len();
    if apply {
        fs::remove_file(&path).ok()?;
    }
    Some(size)
}

pub(crate) fn remove_cached_keys_in_dir(dir: &Path, uid: &str, keys: &[String], apply: bool) -> (usize, u64) {
    if uid.is_empty() || keys.is_empty() {
        return (0, 0);
    }
    let namespace = format!("m7-downloads-{}", crate::auth::digest(uid));
    let Ok(cache_dir) = open_cache_dir(dir, &namespace, false) else {
        return (0, 0);
    };
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::with_capacity(keys.len());
    let mut files_deleted: usize = 0;
    let mut freed_bytes: u64 = 0;
    for key in keys {
        if !seen.insert(key.as_str()) {
            continue;
        }
        if let Some(size) = remove_cache_entry(&cache_dir, key, apply) {
            files_deleted += 1;
            freed_bytes += size;
        }
        if apply {
            let _ = remove_cache_entry(&cache_dir, &format!("{key}.ready"), true);
            let _ = remove_cache_entry(&cache_dir, &format!("{key}.error"), true);
        }
    }
    if apply {
        for entry in fs::read_dir(&cache_dir.descriptor).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some((orig_key, rest)) = name.split_once(".thumb-")
                && seen.contains(orig_key)
                && rest.ends_with(".jpg")
            {
                let _ = remove_cache_entry(&cache_dir, &name, true);
            }
        }
    }
    (files_deleted, freed_bytes)
}

fn unsafe_path() -> io::Error { io::Error::new(io::ErrorKind::PermissionDenied, "duong dan tep khong an toan") }

struct CacheDir { handle: File, canonical: PathBuf, descriptor: PathBuf }

impl CacheDir {
    fn open_file(&self, name: &str) -> io::Result<File> {
        let path = self.descriptor.join(name);
        let expected = self.canonical.join(name);
        let before = fs::symlink_metadata(&path)?;
        if !before.is_file() || before.nlink() != 1 || path.canonicalize()? != expected { return Err(unsafe_path()); }
        let file = File::open(path)?;
        let after = file.metadata()?;
        let opened = crate::fd_path::of_fd(file.as_raw_fd())?;
        if !after.is_file() || after.nlink() != 1 || (before.dev(), before.ino()) != (after.dev(), after.ino()) || opened != expected {
            return Err(unsafe_path());
        }
        Ok(file)
    }

    fn read(&self, name: &str, limit: usize) -> io::Result<Vec<u8>> {
        let file = self.open_file(name)?;
        if file.metadata()?.len() > limit as u64 { return Err(io::Error::other("tep qua lon")); }
        let mut data = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut data)?;
        if data.len() > limit { return Err(io::Error::other("tep qua lon")); }
        Ok(data)
    }

    fn write(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let path = self.descriptor.join(name);
        if crate::fd_path::of_fd(self.handle.as_raw_fd())? != self.canonical { return Err(unsafe_path()); }
        if let Ok(meta) = fs::symlink_metadata(&path) && (!meta.is_file() || meta.nlink() != 1) { return Err(unsafe_path()); }
        crate::storage::write_private_atomic(&path, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FakeZalo, Fixture};
    use axum::{Router, body::{Body, Bytes}, response::IntoResponse, routing::get};

    fn inbox_with(root: &Fixture) -> FileInbox {
        FileInbox::new(&root.0, "fake-own", ZaloEndpoints::loopback("127.0.0.1:9".parse().unwrap()), "zpw_sek=fake-cookie", "fake-agent",
            Arc::new(std::sync::atomic::AtomicBool::new(true)))
    }

    /// Tải tự động theo LOẠI tệp + ngưỡng MB; «stream» không tự tải gì; tin của chính mình không bao giờ tự tải; thiếu cấu hình loại ⇒ không tải.
    #[test]
    fn auto_download_follows_mode_kind_switch_and_size_limit() {
        let file = |kind: &str, own: bool, size: Option<u64>| {
            let mut m = json!({"kind":kind,"is_self":own,"file_url":"http://x/y","file_name":"a.bin","text":""});
            if let Some(n) = size { m["file_size"] = json!(n); }
            Attachment::from_message("user", "fake-peer", "m1", m).unwrap()
        };
        let local = json!({"mode":"local","auto_download":{"file":{"on":true,"max_mb":50},"photo":{"on":false,"max_mb":20},"video":{"on":true,"max_mb":10},"voice":{"on":false,"max_mb":10}}});
        assert!(file("file", false, None).auto_download(&local), "tệp bật, không biết cỡ ⇒ tải");
        assert!(!file("photo", false, None).auto_download(&local), "ảnh tắt");
        assert!(!file("voice", false, None).auto_download(&local), "thoại tắt");
        assert!(file("video", false, Some(10 * 1024 * 1024)).auto_download(&local), "đúng ngưỡng 10 MB ⇒ tải");
        assert!(!file("video", false, Some(10 * 1024 * 1024 + 1)).auto_download(&local), "vượt ngưỡng 10 MB ⇒ không tải");
        assert!(file("file", false, Some(50 * 1024 * 1024)).auto_download(&local));
        let photos = json!({"mode":"local","auto_download":{"photo":{"on":true,"max_mb":5}}});
        assert!(file("photo", false, Some(5 * 1024 * 1024)).auto_download(&photos)); assert!(!file("photo", false, Some(6 * 1024 * 1024)).auto_download(&photos));
        assert!(!file("file", false, None).auto_download(&photos), "loại không có trong cấu hình ⇒ không tải");
        let stream = json!({"mode":"stream","auto_download":{"file":{"on":true,"max_mb":50},"photo":{"on":true,"max_mb":50}}});
        assert!(!file("file", false, None).auto_download(&stream), "xem trực tuyến: không tự tải gì dù bật loại");
        assert!(!file("file", true, None).auto_download(&local), "tin của mình không tự tải");
        assert!(!file("file", false, None).auto_download(&json!({})), "cài đặt rỗng ⇒ không tải");
    }

    /// Xem trước «Dọn ngay»: cùng con số như dọn thật nhưng KHÔNG xóa tệp nào.
    #[test]
    fn sweep_preview_counts_exactly_what_a_real_sweep_removes_without_deleting() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let dir = inbox.directory(true).unwrap();
        for (name, secs_old) in [("a", 5000u64), ("b", 3000), ("c", 100)] {
            dir.write(name, &[7u8; 1000]).unwrap();
            File::options().write(true).open(dir.descriptor.join(name)).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(secs_old)).unwrap();
        }
        let policy = json!({"mode":"local","files_days":0,"max_cache_mb":0});
        assert_eq!(inbox.apply_policy_preview(&policy), (0, 0));
        let now = std::time::SystemTime::now();
        let preview = inbox.sweep_run(Some(Duration::from_secs(2000)), None, now, false);
        assert_eq!(preview, (2, 2000), "a và b quá 2000 s");
        assert_eq!(inbox.cache_bytes(), 3000, "xem trước không xóa gì");
        assert_eq!(inbox.sweep(Some(Duration::from_secs(2000)), None, now), preview, "dọn thật cho đúng số đã xem trước");
        assert_eq!(inbox.cache_bytes(), 1000);
    }

    /// Dọn tệp: theo tuổi (stream_ttl_s hoặc files_days), theo trần dung lượng (xóa cũ nhất trước), không đụng tệp probe-.
    #[test]
    fn sweep_removes_by_age_and_by_cap_oldest_first() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let dir = inbox.directory(true).unwrap();
        for (name, secs_old) in [("a", 5000u64), ("b", 3000), ("c", 100), ("probe-x", 9000)] {
            dir.write(name, &[7u8; 1000]).unwrap();
            let t = std::time::SystemTime::now() - Duration::from_secs(secs_old);
            File::options().write(true).open(dir.descriptor.join(name)).unwrap().set_modified(t).unwrap();
        }
        assert_eq!(inbox.cache_bytes(), 4000);
        let now = std::time::SystemTime::now();
        assert_eq!(inbox.sweep(Some(Duration::from_secs(4000)), None, now), (1, 1000), "chỉ «a» quá 4000 s (probe- được giữ)");
        assert_eq!(inbox.sweep(None, Some(1500), now), (1, 1000), "trần 1500 B: bỏ tệp cũ nhất còn lại (b); probe- không bị đụng");
        assert!(inbox.directory(false).unwrap().open_file("c").is_ok());
        assert!(inbox.directory(false).unwrap().open_file("b").is_err());
        assert!(inbox.directory(false).unwrap().open_file("probe-x").is_ok());
        // Chính sách: stream giữ theo stream_ttl_s, local giữ theo files_days (0 = mãi).
        assert_eq!(inbox.apply_policy(&json!({"mode":"stream","stream_ttl_s":10,"files_days":0})).0, 1, "tệp «c» 100 s tuổi > 10 s");
        dir.write("d", b"x").unwrap();
        assert_eq!(inbox.apply_policy(&json!({"mode":"local","files_days":0,"max_cache_mb":0})), (0, 0), "files_days=0 và không trần: giữ hết");
    }

    /// Quá trần dung lượng ⇒ sweep còn ≤ trần; tệp MỚI NHẤT còn lại, cũ nhất bị xóa trước.
    #[test]
    fn cache_cap_keeps_total_under_cap_and_newest_files() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let dir = inbox.directory(true).unwrap();
        for i in 0..6u64 {
            let name = format!("f{i}");
            dir.write(&name, &[1u8; 1000]).unwrap();
            File::options().write(true).open(dir.descriptor.join(&name)).unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(600 - i * 10)).unwrap();
        }
        assert_eq!(inbox.cache_bytes(), 6000);
        assert_eq!(inbox.sweep(None, Some(2500), std::time::SystemTime::now()), (4, 4000));
        assert!(inbox.cache_bytes() <= 2500);
        assert!(dir.open_file("f5").is_ok() && dir.open_file("f4").is_ok(), "hai tệp mới nhất còn");
        assert!(dir.open_file("f0").is_err() && dir.open_file("f3").is_err(), "tệp cũ bị xóa");
    }

    /// `probe-*` và `.zrs-*.tmp` sót quá hạn bị dọn; bản mới và tệp thường (dù cũ) không bị đụng.
    #[test]
    fn stale_probe_and_tmp_files_are_removed_but_fresh_and_regular_ones_stay() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let dir = inbox.directory(true).unwrap();
        let now = std::time::SystemTime::now();
        for (name, secs_old) in [("probe-old", 9000u64), ("probe-new", 5), (".zrs-old.tmp", 9000), (".zrs-new.tmp", 5), ("keep-me", 9000)] {
            fs::write(dir.descriptor.join(name), b"x").unwrap();
            File::options().write(true).open(dir.descriptor.join(name)).unwrap().set_modified(now - Duration::from_secs(secs_old)).unwrap();
        }
        assert_eq!(inbox.remove_stale_probes(now), 2);
        for (name, kept) in [("probe-old", false), ("probe-new", true), (".zrs-old.tmp", false), (".zrs-new.tmp", true), ("keep-me", true)] {
            assert_eq!(dir.descriptor.join(name).exists(), kept, "{name}");
        }
    }

    /// `open_local` mở tệp đã lưu mà không nạp vào RAM (để đọc đúng khoảng Range); tệp vắng ⇒ lỗi.
    #[test]
    fn open_local_gives_a_handle_for_ranged_reads_and_fails_when_missing() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let file = Attachment::from_message("user", "peer", "m1", json!({"kind":"file","file_url":"http://x/y","file_name":"a.bin"})).unwrap();
        assert!(inbox.open_local(&file).is_err());
        inbox.save("user", "peer", "m1", "", b"0123456789").unwrap();
        let (mut handle, len) = inbox.open_local(&file).unwrap();
        assert_eq!(len, 10);
        let mut part = Vec::new();
        {
            use std::io::{Seek, SeekFrom};
            handle.seek(SeekFrom::Start(4)).unwrap();
            handle.take(3).read_to_end(&mut part).unwrap();
        }
        assert_eq!(part, b"456");
    }

    /// Thân phản hồi lớn (> SMALL_BODY) phải qua permit `big` (1 chỗ): giữ permit thì lần tải lớn thứ hai chờ (hết giờ), thả ra thì chạy; permit luôn được trả.
    #[tokio::test]
    async fn large_body_waits_for_the_single_big_permit_and_releases_it() {
        let fake = FakeZalo::spawn(Router::new().route("/large", get(|| async { vec![7u8; SMALL_BODY as usize + 1] }))).await;
        let root = Fixture::new();
        let inbox = Arc::new(FileInbox::new(&root.0, "fake-own", ZaloEndpoints::loopback(fake.addr),
            "zpw_sek=fake-cookie", "fake-agent", Arc::new(std::sync::atomic::AtomicBool::new(true))));
        let url = format!("http://{}/large", fake.addr);
        let fetched = inbox.fetch(&url, None, Duration::from_secs(10)).await.unwrap();
        assert_eq!(fetched.data.len() as u64, SMALL_BODY + 1);
        assert_eq!(inbox.big.available_permits(), 1, "permit được trả sau khi đọc xong");
        let held = inbox.big.acquire().await.unwrap();
        assert!(matches!(inbox.fetch(&url, None, Duration::from_millis(300)).await, Err(Error::Timeout)));
        drop(held);
        assert!(inbox.fetch(&url, None, Duration::from_secs(10)).await.is_ok());
        assert_eq!(inbox.big.available_permits(), 1);
    }

    #[tokio::test]
    async fn download_limits_integrity_and_cache_directory_symlinks_are_rejected() {
        let fake = FakeZalo::spawn(Router::new()
            .route("/ok", get(|| async { "fake bytes" }))
            .route("/empty", get(|| async { "" }))
            .route("/slow", get(|| async { std::future::pending::<String>().await }))
            .route("/big", get(|| async {
                ([(header::CONTENT_LENGTH, (MAX_BYTES as u64 + 1).to_string())],
                    Body::from_stream(futures_util::stream::pending::<Result<Bytes, io::Error>>())).into_response()
            }))).await;
        let root = Fixture::new();
        let inbox = Arc::new(FileInbox::new(&root.0, "fake-own", ZaloEndpoints::loopback(fake.addr),
            "zpw_sek=fake-cookie", "fake-agent", Arc::new(std::sync::atomic::AtomicBool::new(true))));
        let url = format!("http://{}/ok",fake.addr);
        let make = |value:Value| Attachment::from_message("user","peer","message",value).unwrap();
        let too_big = make(json!({"kind":"file","file_url":url,"file_size":MAX_BYTES + 1}));
        assert!(matches!(inbox.fetch_full(&too_big).await,Err(Error::TooLarge)));
        let wrong_size = make(json!({"kind":"file","file_url":url,"file_size":100}));
        assert!(matches!(inbox.fetch_full(&wrong_size).await,Err(Error::Integrity)));
        let wrong_hash = make(json!({"kind":"file","file_url":url,"file_checksum":"fake-wrong-hash"}));
        assert!(matches!(inbox.fetch_full(&wrong_hash).await,Err(Error::Integrity)));
        assert!(matches!(inbox.fetch(&format!("http://{}/big",fake.addr),None,Duration::from_secs(2)).await,Err(Error::TooLarge)));
        assert!(matches!(inbox.fetch(&format!("http://{}/slow",fake.addr),None,Duration::from_millis(20)).await,Err(Error::Timeout)));
        let empty = make(json!({"kind":"file","file_url":format!("http://{}/empty",fake.addr),"file_size":0}));
        assert!(inbox.fetch_full(&empty).await.unwrap_or_else(|_| panic!("empty attachment rejected")).is_empty());
        for url in ["file:///session.json", "http://127.0.0.1:1/file", "http://169.254.169.254/file",
            "https://metadata.google.internal/file", "https://zalo.me.example.invalid/file"] {
            assert!(matches!(inbox.fetch(url,None,Duration::from_secs(1)).await,Err(Error::Blocked)));
        }
        let unsafe_root = root.0.join(&inbox.namespace);
        let external = root.0.join("other");
        fs::create_dir(&external).unwrap();
        std::os::unix::fs::symlink(&external,&unsafe_root).unwrap();
        let file = make(json!({"kind":"file","file_url":url}));
        assert!(matches!(inbox.download(file).await,Err(Error::Local)));
        assert_eq!(fs::read_dir(external).unwrap().count(),0);
    }

    #[test]
    fn attachment_from_group_video_sample_extracts_href_and_thumb_fallback() {
        let sample1 = json!({
            "id": "8525926446307",
            "client_id": "1795569023013",
            "global_msg_id": "",
            "kind": "video",
            "file_name": "🔔 Phát hiện chuyển động!",
            "file_ext": "",
            "file_size": 1007287,
            "file_url": "https://fg41.dlfl.vn/fake/video1",
            "raw": {
                "msgId": "8525926446307",
                "msgType": "chat.video.msg",
                "content": {
                    "href": "https://fg41.dlfl.vn/fake/video1",
                    "thumb": "https://fg40.dlfl.vn/fake/thumb1"
                }
            }
        });
        let att1 = Attachment::from_message("group", "7500000000000006113", "8525926446307", sample1).unwrap();
        assert!(att1.has_thumb());
        assert_eq!(att1.view_url(false), "https://fg41.dlfl.vn/fake/video1");
        assert_eq!(att1.view_url(true), "https://fg40.dlfl.vn/fake/thumb1");

        let sample2 = json!({
            "id": "8533300531212",
            "kind": "video",
            "file_name": "🔔 Phát hiện chuyển động!",
            "file_url": Value::Null,
            "raw": {
                "content": {
                    "href": "https://fg41.dlfl.vn/fake/video2"
                }
            }
        });
        let att2 = Attachment::from_message("group", "7500000000000006113", "8533300531212", sample2).unwrap();
        assert!(!att2.has_thumb());
        assert_eq!(att2.url, "https://fg41.dlfl.vn/fake/video2");
        assert_eq!(att2.view_url(false), "https://fg41.dlfl.vn/fake/video2");
        assert_eq!(att2.view_url(true), "https://fg41.dlfl.vn/fake/video2");
    }

    #[test]
    fn save_and_read_are_scoped_per_thread_and_do_not_leak_across_threads() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let secret = b"secret-thread-a-bytes";
        inbox.save("user", "thread-a", "same-id", "http://x/1", secret).unwrap();

        let att_b = Attachment::from_message("user", "thread-b", "same-id", json!({"kind": "file", "file_name": "a.bin"})).unwrap();
        assert!(inbox.read(&att_b).is_err());

        let att_a = Attachment::from_message("user", "thread-a", "same-id", json!({"kind": "file", "file_url": "http://x/1", "file_name": "a.bin"})).unwrap();
        assert_eq!(inbox.read(&att_a).unwrap(), secret);
        let desc = inbox.describe(&att_a);
        assert_eq!(desc["status"], "downloaded");
        assert_eq!(desc["size_bytes"], secret.len() as u64);
    }

    #[tokio::test]
    async fn mid_stream_stall_returns_timeout_without_retrying() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use futures_util::stream::StreamExt;

        let hits = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(Router::new().route("/stall", get({
            let hits = hits.clone();
            move || {
                let hits = hits.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let first = futures_util::stream::once(async { Ok::<Bytes, io::Error>(Bytes::from_static(b"partial")) });
                    let rest = futures_util::stream::pending::<Result<Bytes, io::Error>>();
                    ([(header::CONTENT_TYPE, "video/mp4")], Body::from_stream(first.chain(rest))).into_response()
                }
            }
        }))).await;

        let root = Fixture::new();
        let inbox = FileInbox::new(
            &root.0,
            "fake-own",
            ZaloEndpoints::loopback(fake.addr),
            "zpw_sek=fake-cookie",
            "fake-agent",
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
        );
        let policy = crate::calls::source::ZaloFileHttpPolicy {
            connect_timeout: Duration::from_secs(2),
            first_byte_timeout: Duration::from_secs(2),
            chunk_read_timeout: Duration::from_millis(80),
            max_retries: 2,
            backoff_base: Duration::from_millis(10),
        };
        let res = inbox
            .fetch_with_policy(&format!("http://{}/stall", fake.addr), None, Duration::from_secs(5), policy)
            .await;
        assert!(matches!(res, Err(Error::Timeout)));
        assert_eq!(hits.load(Ordering::SeqCst), 1, "mid-stream stall must not retry");
    }

    #[tokio::test]
    async fn fetch_retries_http_202_until_200_and_returns_upstream_202_after_ceiling() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let ok_hits = Arc::new(AtomicUsize::new(0));
        let forever_hits = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(Router::new()
            .route("/accept-then-ok", get({
                let ok_hits = ok_hits.clone();
                move || {
                    let ok_hits = ok_hits.clone();
                    async move {
                        let n = ok_hits.fetch_add(1, Ordering::SeqCst);
                        if n < 2 {
                            StatusCode::ACCEPTED.into_response()
                        } else {
                            (StatusCode::OK, "ready-img").into_response()
                        }
                    }
                }
            }))
            .route("/accept-forever", get({
                let forever_hits = forever_hits.clone();
                move || {
                    let forever_hits = forever_hits.clone();
                    async move {
                        forever_hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::ACCEPTED
                    }
                }
            }))).await;

        let root = Fixture::new();
        let inbox = FileInbox::new(
            &root.0,
            "fake-own",
            ZaloEndpoints::loopback(fake.addr),
            "zpw_sek=fake-cookie",
            "fake-agent",
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
        );
        let policy = crate::calls::source::ZaloFileHttpPolicy {
            connect_timeout: Duration::from_secs(2),
            first_byte_timeout: Duration::from_secs(2),
            chunk_read_timeout: Duration::from_secs(2),
            max_retries: 2,
            backoff_base: Duration::from_millis(15),
        };

        let fetched = inbox
            .fetch_with_policy(&format!("http://{}/accept-then-ok", fake.addr), None, Duration::from_secs(5), policy)
            .await
            .unwrap();
        assert_eq!(fetched.status, StatusCode::OK);
        assert_eq!(fetched.data, b"ready-img");
        assert_eq!(ok_hits.load(Ordering::SeqCst), 3);

        let err = inbox
            .fetch_with_policy(&format!("http://{}/accept-forever", fake.addr), None, Duration::from_secs(5), policy)
            .await;
        assert!(matches!(err, Err(Error::Upstream(202))));
        assert_eq!(forever_hits.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn attachment_cache_keys_and_remove_cached_keys_in_dir_respect_scope_and_apply() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let inbox_other = FileInbox::new(
            &root.0,
            "other-own",
            ZaloEndpoints::loopback("127.0.0.1:9".parse().unwrap()),
            "zpw_sek=fake-cookie",
            "fake-agent",
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
        );

        let saved_payload = b"saved-payload";
        let dl_payload = b"downloaded-pdf-bytes";
        let keep_payload = b"keep-in-same-account";
        let other_payload = b"other-account-payload";

        inbox.save("user", "peer-1", "msg-save", "", saved_payload).unwrap();
        inbox.save("user", "peer-1", "msg-keep", "", keep_payload).unwrap();

        let att = Attachment::from_message(
            "user",
            "peer-1",
            "msg-dl",
            json!({"kind": "file", "file_url": "https://cdn.example/doc.pdf"}),
        )
        .unwrap();
        let att_key = att.key();
        let save_key = crate::auth::digest(&json!(["user", "peer-1", "msg-save", ""]).to_string());
        let keep_key = crate::auth::digest(&json!(["user", "peer-1", "msg-keep", ""]).to_string());

        let dir_own = inbox.directory(true).unwrap();
        dir_own.write(&att_key, dl_payload).unwrap();
        dir_own.write(&format!("{att_key}.ready"), b"1").unwrap();
        dir_own.write(&format!("{att_key}.error"), b"transient").unwrap();

        inbox_other.save("user", "peer-1", "msg-save", "", other_payload).unwrap();
        let dir_other = inbox_other.directory(true).unwrap();
        dir_other.write(&att_key, other_payload).unwrap();

        let keys = attachment_cache_keys(
            "user",
            "peer-1",
            &[
                "".to_owned(),
                "msg-save".to_owned(),
                "msg-dl".to_owned(),
                "msg-save".to_owned(),
            ],
            &[
                "".to_owned(),
                "https://cdn.example/doc.pdf".to_owned(),
                "https://cdn.example/doc.pdf".to_owned(),
            ],
        );
        assert!(keys.contains(&save_key));
        assert!(keys.contains(&att_key));
        let unique_keys: std::collections::HashSet<&String> = keys.iter().collect();
        assert_eq!(unique_keys.len(), keys.len());

        let expected_bytes: u64 = (saved_payload.len() + dl_payload.len()) as u64;
        assert_eq!(
            remove_cached_keys_in_dir(&root.0, "fake-own", &keys, false),
            (2, expected_bytes)
        );
        assert!(dir_own.descriptor.join(&save_key).exists());
        assert!(dir_own.descriptor.join(format!("{save_key}.ready")).exists());
        assert!(dir_own.descriptor.join(&att_key).exists());
        assert!(dir_own.descriptor.join(format!("{att_key}.ready")).exists());
        assert!(dir_own.descriptor.join(format!("{att_key}.error")).exists());

        assert_eq!(
            remove_cached_keys_in_dir(&root.0, "fake-own", &keys, true),
            (2, expected_bytes)
        );
        assert!(!dir_own.descriptor.join(&save_key).exists());
        assert!(!dir_own.descriptor.join(format!("{save_key}.ready")).exists());
        assert!(!dir_own.descriptor.join(&att_key).exists());
        assert!(!dir_own.descriptor.join(format!("{att_key}.ready")).exists());
        assert!(!dir_own.descriptor.join(format!("{att_key}.error")).exists());

        assert!(dir_own.descriptor.join(&keep_key).exists());
        assert!(dir_own.descriptor.join(format!("{keep_key}.ready")).exists());
        assert!(dir_other.descriptor.join(&save_key).exists());
        assert!(dir_other.descriptor.join(&att_key).exists());
    }

    #[test]
    fn thumb_file_name_contains_key_hash_and_remove_cached_keys_cleans_thumbs() {
        let root = Fixture::new();
        let inbox = inbox_with(&root);
        let dir = inbox.directory(true).unwrap();
        let key = "a1b2c3d4e5f6";
        let other = "f6e5d4c3b2a1";
        let hash = sha256_bytes_prefix16(b"image-bytes");
        assert_eq!(hash.len(), 32);
        assert!(hash.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        let thumb = thumb_file_name(key, &hash);
        let other_thumb = thumb_file_name(other, &hash);
        assert_eq!(thumb, format!("{key}.thumb-{hash}.jpg"));
        assert!(!thumb.bytes().all(|b| b.is_ascii_hexdigit()), "thumb name must not be all hex");

        dir.write(key, b"orig-image").unwrap();
        dir.write(&thumb, b"thumb-image").unwrap();
        dir.write(&other_thumb, b"other-thumb-image").unwrap();

        assert_eq!(
            remove_cached_keys_in_dir(&root.0, "fake-own", &[key.to_owned()], true),
            (1, 10)
        );
        assert!(!dir.descriptor.join(key).exists());
        assert!(!dir.descriptor.join(&thumb).exists());
        assert!(dir.descriptor.join(&other_thumb).exists());
    }

    #[tokio::test]
    async fn ensure_image_thumb_single_flight_generates_once_for_eight_concurrent_callers() {
        let output = tokio::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-threads",
                "1",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=960x1280",
                "-frames:v",
                "1",
                "-q:v",
                "2",
                "-f",
                "image2pipe",
                "-c:v",
                "mjpeg",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "ffmpeg fixture failed");
        let root = Fixture::new();
        let inbox = Arc::new(inbox_with(&root));
        let orig_path = root.0.join("orig-single-flight.jpg");
        fs::write(&orig_path, &output.stdout).unwrap();
        let orig_key = "a1b2c3d4e5f6";
        let content_hash = sha256_bytes_prefix16(&output.stdout);

        let mut set = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let inbox = inbox.clone();
            let orig_path = orig_path.clone();
            let content_hash = content_hash.clone();
            set.spawn(async move {
                let file = File::open(&orig_path).unwrap();
                let (mut thumb_file, len) = inbox
                    .ensure_image_thumb(orig_key, &content_hash, file)
                    .await
                    .expect("ensure_image_thumb should return Some");
                let mut bytes = Vec::with_capacity(len as usize);
                thumb_file.read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes.len() as u64, len);
                bytes
            });
        }

        let mut results: Vec<Vec<u8>> = Vec::with_capacity(8);
        while let Some(res) = set.join_next().await {
            results.push(res.unwrap());
        }
        assert_eq!(results.len(), 8);
        let first = &results[0];
        assert!(first.starts_with(b"\xff\xd8\xff"));
        for bytes in &results[1..] {
            assert_eq!(bytes, first);
        }
        assert_eq!(inbox.thumb_gen_calls(), 1);
    }
}
