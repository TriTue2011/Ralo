use std::{fs::{self, DirBuilder, File}, io::{self, Read}, os::{fd::AsRawFd, unix::fs::{DirBuilderExt, MetadataExt}},
    path::{Path, PathBuf}, sync::Arc, time::{Duration, UNIX_EPOCH}};

use md5::{Digest, Md5};
use reqwest::{StatusCode, header::{self, HeaderMap, HeaderValue}};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{chat, http::ZaloEndpoints};

const MAX_BYTES: usize = 150 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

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
        let url = message["file_url"].as_str().unwrap_or("");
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

    pub(crate) fn expected_size(&self) -> Option<u64> { chat::integer(&self.message["file_size"]) }

    fn key(&self) -> String { crate::auth::digest(&json!([self.kind,self.thread,self.id,self.url]).to_string()) }

    pub(crate) fn auto_download(&self) -> bool {
        let photos = std::env::var("ZALO_PC_SAVE_PHOTOS").is_ok_and(|value|
            matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
        self.message["is_self"] != true && !self.url.is_empty()
            && (self.message["kind"] == "file" || photos && self.message["kind"] == "photo")
    }
}

pub(crate) struct Fetched {
    pub data: Vec<u8>,
    pub status: StatusCode,
    pub headers: HeaderMap,
}

#[derive(Clone, Copy)]
pub(crate) enum Error {
    Blocked, TooLarge, Network, Upstream(u16), Integrity, Local,
}

impl Error {
    pub(crate) fn message(self) -> String {
        match self {
            Self::Blocked => "dia chi khong thuoc ten mien Zalo".into(),
            Self::TooLarge => "tep qua lon".into(),
            Self::Network => "khong toi duoc Zalo".into(),
            Self::Upstream(code) => format!("Zalo tra HTTP {code}"),
            Self::Integrity => "tep sai kich thuoc hoac checksum".into(),
            Self::Local => "khong mo hoac ghi duoc tep".into(),
        }
    }
}

pub(crate) struct FileInbox {
    dir: PathBuf,
    namespace: String,
    endpoints: ZaloEndpoints,
    headers: HeaderMap,
    slots: Semaphore,
    valid: Arc<std::sync::atomic::AtomicBool>,
}

impl FileInbox {
    pub(crate) fn new(dir: &Path, uid: &str, endpoints: ZaloEndpoints, cookie: &str, agent: &str,
        valid: Arc<std::sync::atomic::AtomicBool>) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(cookie).expect("cookie already validated"));
        headers.insert(header::USER_AGENT, HeaderValue::from_str(agent).expect("static user agent"));
        Self { dir: dir.into(), namespace: format!("m7-downloads-{}", crate::auth::digest(uid)),
            endpoints, headers, slots: Semaphore::new(2), valid }
    }

    pub(crate) async fn fetch(&self, url: &str, range: Option<HeaderValue>, timeout: Duration) -> Result<Fetched, Error> {
        let url = self.endpoints.server_url(url).map_err(|_| Error::Blocked)?;
        if url.fragment().is_some() { return Err(Error::Blocked); }
        let mut headers = self.headers.clone();
        if let Some(range) = range { headers.insert(header::RANGE, range); }
        tokio::time::timeout(timeout, async {
            let _slot = self.slots.acquire().await.map_err(|_| Error::Network)?;
            if !self.valid.load(std::sync::atomic::Ordering::Acquire) { return Err(Error::Network); }
            // Test endpoints require their exact synthetic loopback origin before this call.
            let mut response = crate::calls::source::http_request(url, cfg!(test), headers).await.map_err(|_| Error::Network)?;
            let status = response.status();
            let headers = response.headers().clone();
            if status == StatusCode::RANGE_NOT_SATISFIABLE { return Ok(Fetched { data: Vec::new(), status, headers }); }
            if !matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT) { return Err(Error::Upstream(status.as_u16())); }
            if response.content_length().is_some_and(|size| size > MAX_BYTES as u64) { return Err(Error::TooLarge); }
            let mut data = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Error::Network)? {
                if data.len() + chunk.len() > MAX_BYTES { return Err(Error::TooLarge); }
                data.extend_from_slice(&chunk);
            }
            Ok(Fetched { data, status, headers })
        }).await.map_err(|_| Error::Network)?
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

    pub(crate) fn read(&self, file: &Attachment) -> io::Result<Vec<u8>> {
        self.directory(false)?.read(&file.key(), MAX_BYTES)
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
        let dir = self.directory(false).ok();
        let meta = dir.as_ref().and_then(|dir| dir.open_file(&key).ok()?.metadata().ok());
        let error = if meta.is_none() {
            dir.as_ref().and_then(|dir| String::from_utf8(dir.read(&format!("{key}.error"), 256).ok()?).ok()).unwrap_or_default()
        } else { String::new() };
        let saved = dir.as_ref().is_some_and(|dir| dir.open_file(&format!("{key}.ready")).is_ok());
        let status = if meta.is_some() { "downloaded" } else if saved { "missing" } else if error.is_empty() { "pending" } else { "failed" };
        let downloaded_at = meta.as_ref().and_then(|meta| meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()).map(|time| time.as_secs_f64());
        json!({"thread_type":file.kind,"thread_id":file.thread,"msg_id":file.id,"sender_id":super::cursor::text(&file.message["sender_id"]),
            "sender_name":super::cursor::text(&file.message["sender_name"]),"file_name":file.name,"file_url":file.url,
            "size_bytes":meta.map(|meta| meta.len()).unwrap_or(0),"expected_size":file.expected_size(),
            "checksum":file.message["file_checksum"].as_str().unwrap_or(""),"status":status,"error":error,"downloaded_at":downloaded_at})
    }

    fn directory(&self, create: bool) -> io::Result<CacheDir> {
        let canonical = self.dir.canonicalize()?.join(&self.namespace);
        if create && let Err(error) = DirBuilder::new().mode(0o700).create(&canonical)
            && error.kind() != io::ErrorKind::AlreadyExists { return Err(error); }
        if !fs::symlink_metadata(&canonical)?.is_dir() || canonical.canonicalize()? != canonical { return Err(unsafe_path()); }
        let handle = File::open(&canonical)?;
        let descriptor = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
        if !handle.metadata()?.is_dir() || fs::read_link(&descriptor)? != canonical { return Err(unsafe_path()); }
        Ok(CacheDir { _handle: handle, canonical, descriptor })
    }
}

fn unsafe_path() -> io::Error { io::Error::new(io::ErrorKind::PermissionDenied, "duong dan tep khong an toan") }

struct CacheDir { _handle: File, canonical: PathBuf, descriptor: PathBuf }

impl CacheDir {
    fn open_file(&self, name: &str) -> io::Result<File> {
        let path = self.descriptor.join(name);
        let expected = self.canonical.join(name);
        let before = fs::symlink_metadata(&path)?;
        if !before.is_file() || before.nlink() != 1 || path.canonicalize()? != expected { return Err(unsafe_path()); }
        let file = File::open(path)?;
        let after = file.metadata()?;
        let opened = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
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
        if fs::read_link(&self.descriptor)? != self.canonical { return Err(unsafe_path()); }
        if let Ok(meta) = fs::symlink_metadata(&path) && (!meta.is_file() || meta.nlink() != 1) { return Err(unsafe_path()); }
        crate::storage::write_private_atomic(&path, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FakeZalo, Fixture};
    use axum::{Router, body::{Body, Bytes}, response::IntoResponse, routing::get};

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
        assert!(matches!(inbox.fetch(&format!("http://{}/slow",fake.addr),None,Duration::from_millis(20)).await,Err(Error::Network)));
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
}
