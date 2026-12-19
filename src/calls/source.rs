//! Resolve configured media sources without exposing credentials to logs.
use std::{net::{IpAddr, SocketAddr}, os::fd::AsRawFd, path::{Component, Path}, time::Duration};
use reqwest::Url;
use std::process::Stdio;
use tokio::{io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream}, process::{Child, ChildStdin, Command}};

pub enum Source {
    Test,
    File(std::fs::File),
    Network(Url),
    /// Webcam của trình duyệt: khung JPEG do `POST /api/call/video/in/<call_id>` đẩy vào (không phải URL; không chạm mạng).
    Browser(std::sync::Arc<super::browser_cam::BrowserFeed>),
}

fn blocked(ip: IpAddr, allow_loopback: bool) -> bool {
    if ip.is_loopback() { return !allow_loopback; }
    match ip {
        IpAddr::V4(ip) => ip.is_unspecified() || ip.is_link_local() || ip.is_multicast()
            || ip.is_broadcast() || ip.octets()[0] == 0 || ip.octets()[0] >= 240
            || ip.octets()[..2] == [100,100] && ip.octets()[2..] == [100,200],
        IpAddr::V6(ip) => ip.is_unspecified() || ip.is_unicast_link_local() || ip.is_multicast()
            || ip.to_ipv4().is_some() || ip.segments()[0] == 0x2002
            || ip.segments()[..2] == [0x2001,0] || ip.segments()[..2] == [0x64,0xff9b]
            || ip.segments() == [0xfd00,0x0ec2,0,0,0,0,0,0x0254]
            || ip.segments() == [0xfd20,0x00ce,0,0,0,0,0,0x0254],
    }
}

impl Source {
    pub fn replay(&self) -> Result<Self, ()> {
        match self {
            Self::Test => Ok(Self::Test),
            Self::File(file) => file.try_clone().map(Self::File).map_err(|_| ()),
            Self::Network(url) => Ok(Self::Network(url.clone())),
            Self::Browser(feed) => Ok(Self::Browser(feed.clone())),
        }
    }

    pub fn parse(raw: &str, root: Option<&Path>, allow_loopback: bool) -> Result<Self, ()> {
        if raw == "test" { return Ok(Self::Test); }
        let path = Path::new(raw);
        if path.is_absolute() {
            if path.components().any(|c| c == Component::ParentDir) { return Err(()); }
            let root = root.ok_or(())?.canonicalize().map_err(|_| ())?;
            let path = path.canonicalize().map_err(|_| ())?;
            if !path.starts_with(&root) || !path.is_file() { return Err(()); }
            let file = std::fs::File::open(path).map_err(|_| ())?;
            let opened = crate::fd_path::of_fd(file.as_raw_fd()).map_err(|_| ())?;
            return if opened.starts_with(root) && file.metadata().is_ok_and(|m| m.is_file()) { Ok(Self::File(file)) } else { Err(()) };
        }
        if raw.chars().any(|c| c.is_whitespace() || c.is_control()) { return Err(()); }
        let url = Url::parse(raw).map_err(|_| ())?;
        if !matches!(url.scheme(), "http" | "https" | "rtsp" | "rtsps" | "rtmp" | "rtmps") || url.port() == Some(0) { return Err(()); }
        match host_ip(&url) {
            Some(ip) if blocked(ip, allow_loopback) => return Err(()),
            None => {
                let name = url.host_str().ok_or(())?;
                let name = name.trim_end_matches('.').to_ascii_lowercase();
                if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                    || matches!(name.as_str(), "metadata" | "metadata.google.internal" | "instance-data" | "instance-data.ec2.internal")
                    || !allow_loopback && (name == "localhost" || name.ends_with(".localhost")) { return Err(()); }
            }
            _ => {}
        }
        Ok(Self::Network(url))
    }

    /// Validate an HTTP(S)-only device URL (e.g. `speaker_url`) with the exact `Source::parse` policy.
    pub fn parse_http(raw: &str, allow_loopback: bool) -> Result<Url, ()> {
        match Self::parse(raw, None, allow_loopback)? {
            Self::Network(url) if matches!(url.scheme(), "http" | "https") => Ok(url),
            _ => Err(()),
        }
    }
}

fn host_ip(url: &Url) -> Option<IpAddr> {
    url.host_str()?.trim_matches(['[',']']).parse().ok()
}

/// DNS trong app: nhiều ảnh/video cùng máy CDN mở một lúc thì chỉ hỏi DNS MỘT lần (gộp truy vấn đang bay) và nhớ 60 s.
/// Đo 27/11: dồn 30 lần tra cùng lúc trong container ⇒ 10 lần mất ≥ 5 s (DNS nội bộ bỏ rơi truy vấn dồn, glibc gửi lại sau 5 s),
/// trong khi trước đây cắt ở 5 s ⇒ «không tới được Zalo» chập chờn khi mở khung chat nhiều ảnh.
const DNS_TTL: Duration = Duration::from_secs(60);
const DNS_MAX: usize = 256;
const DNS_TIMEOUT: Duration = Duration::from_secs(12);
type DnsCell = std::sync::Arc<tokio::sync::OnceCell<Option<Vec<IpAddr>>>>;
static DNS_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, DnsCell)>>> = std::sync::OnceLock::new();

/// Có đường IPv6 ra Internet không (dò một lần, nhớ suốt tiến trình): `connect` UDP tới DNS IPv6 công khai chỉ hỏi bảng định tuyến,
/// KHÔNG gửi gói nào. Đo 27/11: ha200 và container không có đường IPv6 (curl -6 hỏng, -4 ổn 0,12 s).
fn have_ipv6_route() -> bool {
    static V6: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V6.get_or_init(|| {
        let ok = std::net::UdpSocket::bind("[::]:0")
            .and_then(|s| s.connect("[2001:4860:4860::8888]:53"))
            .is_ok();
        eprintln!("[tai_tep] ipv6={}", if ok { "co_duong" } else { "khong_co_duong" });
        ok
    })
}

/// Chủ máy 27/11: «tự động, có thì dùng, không thì thôi». Có đường IPv6 ⇒ giữ nguyên thứ tự DNS; không có ⇒ bỏ địa chỉ IPv6 (DNS trả AAAA
/// trước cho máy chủ ảnh Zalo ⇒ thử IPv6 hết giờ ⇒ /api/file/view 502) — trừ khi tên miền CHỈ có IPv6 thì vẫn giữ để thử.
fn prefer_reachable(ips: Vec<IpAddr>, have_v6: bool) -> Vec<IpAddr> {
    if have_v6 || ips.iter().all(|ip| ip.is_ipv6()) {
        return ips;
    }
    ips.into_iter().filter(|ip| ip.is_ipv4()).collect()
}

/// Dọn bảng DNS trước khi thêm `host`: bỏ mục hết hạn/mục chờ bị bỏ rơi; nếu vẫn đủ trần thì bỏ mục ĐÃ XONG cũ nhất (không xoá cả bảng).
/// Mục đang chờ (còn bên giữ) không bị đụng nên số mục chỉ vượt trần đúng bằng số truy vấn đang bay.
fn dns_make_room(map: &mut std::collections::HashMap<String, (std::time::Instant, DnsCell)>, host: &str, now: std::time::Instant) {
    map.retain(|_, (at, cell)| (cell.get().is_none() && std::sync::Arc::strong_count(cell) > 1)
        || (cell.get().is_some() && now.duration_since(*at) < DNS_TTL));
    if map.len() >= DNS_MAX && !map.contains_key(host) {
        let oldest = map.iter().filter(|(_, (_, cell))| cell.get().is_some()).min_by_key(|(_, (at, _))| *at).map(|(key, _)| key.clone());
        if let Some(oldest) = oldest { map.remove(&oldest); }
    }
}

async fn lookup_cached(host: &str) -> Option<Vec<IpAddr>> {
    let cell = {
        let mut map = DNS_CACHE.get_or_init(Default::default).lock().unwrap();
        let now = std::time::Instant::now();
        dns_make_room(&mut map, host, now);
        map.entry(host.to_owned()).or_insert_with(|| (now, DnsCell::default())).1.clone()
    };
    let result = cell.get_or_init(|| async {
        match tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, 0))).await {
            Ok(Ok(addrs)) => Some(prefer_reachable(addrs.map(|a| a.ip()).collect::<Vec<_>>(), have_ipv6_route())).filter(|v: &Vec<IpAddr>| !v.is_empty()),
            Ok(Err(e)) => { eprintln!("[tai_tep] dns_loi host={host} loi={e}"); None }
            Err(_) => { eprintln!("[tai_tep] dns_het_gio host={host}"); None }
        }
    }).await.clone();
    if result.is_none() {      // lỗi không được nhớ: lần sau hỏi lại
        let mut map = DNS_CACHE.get_or_init(Default::default).lock().unwrap();
        if map.get(host).is_some_and(|(_, c)| std::sync::Arc::ptr_eq(c, &cell)) { map.remove(host); }
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HttpError {
    Blocked,
    Timeout,
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ZaloFileHttpPolicy {
    pub connect_timeout: Duration,
    pub first_byte_timeout: Duration,
    pub chunk_read_timeout: Duration,
    pub max_retries: usize,
    pub backoff_base: Duration,
}

impl Default for ZaloFileHttpPolicy {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(8),
            first_byte_timeout: Duration::from_secs(20),
            chunk_read_timeout: Duration::from_secs(10),
            max_retries: 2,
            backoff_base: Duration::from_millis(300),
        }
    }
}

const CLIENT_POOL_TTL: Duration = Duration::from_secs(120);
const CLIENT_POOL_MAX: usize = 64;

#[derive(Clone, PartialEq, Eq, Hash)]
struct ClientKey {
    host: String,
    addrs: Vec<SocketAddr>,
    connect_timeout_ms: u64,
}

static CLIENT_POOL: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<ClientKey, (std::time::Instant, reqwest::Client)>>> = std::sync::OnceLock::new();

fn pinned_client(host: &str, addrs: &[SocketAddr], connect_timeout: Duration) -> Result<reqwest::Client, HttpError> {
    let now = std::time::Instant::now();
    let key = ClientKey {
        host: host.to_ascii_lowercase(),
        addrs: addrs.to_vec(),
        connect_timeout_ms: u64::try_from(connect_timeout.as_millis()).unwrap_or(u64::MAX),
    };
    {
        let mut map = CLIENT_POOL
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (at, _)| now.duration_since(*at) < CLIENT_POOL_TTL);
        if let Some((at, client)) = map.get_mut(&key) {
            *at = now;
            return Ok(client.clone());
        }
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .resolve_to_addrs(host, addrs)
        .connect_timeout(connect_timeout)
        .pool_idle_timeout(Some(Duration::from_secs(60)))
        .pool_max_idle_per_host(4)
        .tcp_keepalive(Some(Duration::from_secs(30)))
        .build()
        .map_err(|_| HttpError::Network)?;
    let mut map = CLIENT_POOL
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    map.retain(|_, (at, _)| now.duration_since(*at) < CLIENT_POOL_TTL);
    if map.len() >= CLIENT_POOL_MAX && !map.contains_key(&key) {
        if let Some(oldest_key) = map.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone()) {
            map.remove(&oldest_key);
        }
    }
    let entry = map.entry(key).or_insert((now, client));
    entry.0 = now;
    Ok(entry.1.clone())
}

async fn addresses_typed(url: &Url, allow_loopback: bool) -> Result<Vec<SocketAddr>, HttpError> {
    let port = match url.port_or_known_default() {
        Some(port) => port,
        None => match url.scheme() {
            "rtsp" => 554, "rtsps" => 322, "rtmp" => 1935, "rtmps" => 443, _ => return Err(HttpError::Blocked),
        },
    };
    // Nhật ký chẩn đoán (chỉ tên máy + IP, không đường dẫn/token): lỗi tải tệp Zalo chập chờn 26/11 bị gộp thành một «không tới được».
    let host = url.host_str().unwrap_or("").to_owned();
    let addrs = match host_ip(url) {
        None => {
            if host.is_empty() { return Err(HttpError::Blocked); }
            lookup_cached(&host).await.ok_or(HttpError::Network)?.into_iter().map(|ip| SocketAddr::new(ip, port)).collect::<Vec<_>>()
        }
        Some(ip) => vec![SocketAddr::new(ip, port)],
    };
    if addrs.is_empty() { eprintln!("[tai_tep] dns_rong host={host}"); return Err(HttpError::Network); }
    if let Some(a) = addrs.iter().find(|a| blocked(a.ip(), allow_loopback)) {
        eprintln!("[tai_tep] dia_chi_bi_chan host={host} ip={} (trong {} dia chi)", a.ip(), addrs.len());
        return Err(HttpError::Blocked);
    }
    Ok(addrs)
}

pub(crate) async fn addresses(url: &Url, allow_loopback: bool) -> Result<Vec<SocketAddr>, ()> {
    addresses_typed(url, allow_loopback).await.map_err(|_| ())
}

const MAX_ZALO_FILE_REDIRECTS: usize = 3;

fn is_redirect_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

pub(crate) fn validate_zalo_redirect_url(url: &Url) -> Result<(), ()> {
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return Err(());
    }
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(());
    }
    match host_ip(url) {
        Some(ip) => {
            if blocked(ip, false) || !crate::zalo::http::public_ip(ip) {
                return Err(());
            }
        }
        None => {
            let name = url.host_str().ok_or(())?;
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            if name.is_empty()
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                || matches!(name.as_str(), "metadata" | "metadata.google.internal" | "instance-data" | "instance-data.ec2.internal")
                || name == "localhost"
                || name.ends_with(".localhost")
            {
                return Err(());
            }
        }
    }
    Ok(())
}

async fn public_addresses_typed(url: &Url) -> Result<Vec<SocketAddr>, HttpError> {
    let addrs = addresses_typed(url, false).await?;
    if let Some(a) = addrs.iter().find(|a| !crate::zalo::http::public_ip(a.ip())) {
        eprintln!("[tai_tep] chuyen_huong_dia_chi_rieng host={} ip={}", url.host_str().unwrap_or(""), a.ip());
        return Err(HttpError::Blocked);
    }
    Ok(addrs)
}

async fn send_pinned(url: Url, addrs: &[SocketAddr], headers: reqwest::header::HeaderMap) -> Result<reqwest::Response, ()> {
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(url.host_str().ok_or(())?, addrs)
        .connect_timeout(Duration::from_secs(5)).read_timeout(Duration::from_secs(10))
        .build().map_err(|_| ())?;
    client.get(url).headers(headers).send().await.map_err(|e| {
        eprintln!("[tai_tep] gui_loi ket_noi={} het_gio={} loi={}", e.is_connect(), e.is_timeout(), e.without_url());
    })
}

async fn send_pinned_once(
    url: Url,
    addrs: &[SocketAddr],
    headers: reqwest::header::HeaderMap,
    policy: ZaloFileHttpPolicy,
) -> Result<reqwest::Response, HttpError> {
    let host = url.host_str().ok_or(HttpError::Blocked)?;
    let client = pinned_client(host, addrs, policy.connect_timeout)?;
    match tokio::time::timeout(policy.first_byte_timeout, client.get(url).headers(headers).send()).await {
        Ok(Ok(resp)) => Ok(resp),
        Ok(Err(e)) => {
            let het_gio = e.is_timeout();
            eprintln!("[tai_tep] gui_loi ket_noi={} het_gio={} loi={}", e.is_connect(), het_gio, e.without_url());
            Err(if het_gio { HttpError::Timeout } else { HttpError::Network })
        }
        Err(_) => {
            eprintln!("[tai_tep] gui_loi ket_noi=false het_gio=true loi=cho_byte_dau_qua_{}ms", policy.first_byte_timeout.as_millis());
            Err(HttpError::Timeout)
        }
    }
}

async fn send_zalo_hop_with_retry(
    url: Url,
    allow_loopback: bool,
    headers: reqwest::header::HeaderMap,
    policy: ZaloFileHttpPolicy,
) -> Result<reqwest::Response, HttpError> {
    let mut last_err = HttpError::Network;
    for attempt in 0..=policy.max_retries {
        let step = async {
            let addrs = if allow_loopback {
                addresses_typed(&url, true).await?
            } else {
                public_addresses_typed(&url).await?
            };
            send_pinned_once(url.clone(), &addrs, headers.clone(), policy).await
        };
        match step.await {
            Ok(resp) => return Ok(resp),
            Err(HttpError::Blocked) => return Err(HttpError::Blocked),
            Err(err) => {
                last_err = err;
                if attempt < policy.max_retries {
                    let delay = policy.backoff_base.saturating_mul(1u32 << (attempt.min(10) as u32));
                    eprintln!(
                        "[tai_tep] thu_lai lan={}/{} sau={}ms host={} loai={:?}",
                        attempt + 1,
                        policy.max_retries,
                        delay.as_millis(),
                        url.host_str().unwrap_or(""),
                        err
                    );
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }
    Err(last_err)
}

async fn follow_zalo_redirects<F, Fut, E>(
    mut url: Url,
    mut headers: reqwest::header::HeaderMap,
    mut send_hop: F,
) -> Result<reqwest::Response, E>
where
    F: FnMut(Url, reqwest::header::HeaderMap, bool) -> Fut,
    Fut: std::future::Future<Output = Result<reqwest::Response, E>>,
{
    for hop in 0..=MAX_ZALO_FILE_REDIRECTS {
        let response = send_hop(url.clone(), headers.clone(), hop == 0).await?;
        if !is_redirect_status(response.status()) {
            return Ok(response);
        }
        if hop == MAX_ZALO_FILE_REDIRECTS {
            eprintln!("[tai_tep] qua_nhieu_chuyen_huong");
            return Ok(response);
        }
        let Some(location) = response.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) else {
            return Ok(response);
        };
        let Ok(next_url) = url.join(location) else {
            eprintln!("[tai_tep] chuyen_huong_url_loi");
            return Ok(response);
        };
        if validate_zalo_redirect_url(&next_url).is_err() {
            eprintln!("[tai_tep] chuyen_huong_bi_chan host={}", next_url.host_str().unwrap_or(""));
            return Ok(response);
        }
        if next_url.origin() != url.origin() {
            headers.remove(reqwest::header::AUTHORIZATION);
        }
        if !crate::zalo::http::is_zalo_domain(&next_url) {
            headers.remove(reqwest::header::COOKIE);
        }
        url = next_url;
    }
    unreachable!()
}

pub async fn http(url: Url, allow_loopback: bool) -> Result<reqwest::Response, ()> {
    let response = http_request(url, allow_loopback, reqwest::header::HeaderMap::new()).await?;
    if !response.status().is_success() { return Err(()); }
    Ok(response)
}

/// Pinned HTTP(S) POST for streaming device sinks (e.g. `speaker_url`), using the same DNS/IP policy as `http`.
pub async fn http_post(url: Url, allow_loopback: bool, content_type: &'static str, body: reqwest::Body) -> Result<reqwest::Response, ()> {
    let addrs = addresses(&url, allow_loopback).await?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(url.host_str().ok_or(())?, &addrs)
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| ())?;
    let response = client
        .post(url)
        .header("Content-Type", content_type)
        .body(body)
        .send()
        .await
        .map_err(|_| ())?;
    if !response.status().is_success() { return Err(()); }
    Ok(response)
}

// M7: same pinned transport, with session and Range headers for stored attachments (never follows redirects for call sources).
pub(crate) async fn http_request(url: Url, allow_loopback: bool, headers: reqwest::header::HeaderMap) -> Result<reqwest::Response, ()> {
    let addrs = addresses(&url, allow_loopback).await?;
    send_pinned(url, &addrs, headers).await
}

/// Tải/xem tệp Zalo với chính sách timeout + retry tùy biến: đi theo tối đa 3 bước chuyển hướng (vd. CDN Zalo trả 301), mỗi bước đều kiểm lại HTTPS + máy chủ công khai trước khi nối.
pub(crate) async fn http_request_zalo_file_with_policy(
    url: Url,
    allow_loopback_initial: bool,
    headers: reqwest::header::HeaderMap,
    policy: ZaloFileHttpPolicy,
) -> Result<reqwest::Response, HttpError> {
    follow_zalo_redirects(url, headers, move |hop_url, hop_headers, is_initial| async move {
        let allow = is_initial && allow_loopback_initial;
        send_zalo_hop_with_retry(hop_url, allow, hop_headers, policy).await
    }).await
}

/// Tải/xem tệp Zalo: đi theo tối đa 3 bước chuyển hướng (vd. CDN Zalo trả 301), mỗi bước đều kiểm lại HTTPS + máy chủ công khai trước khi nối.
#[cfg(test)]
pub(crate) async fn http_request_zalo_file(
    url: Url,
    allow_loopback_initial: bool,
    headers: reqwest::header::HeaderMap,
) -> Result<reqwest::Response, HttpError> {
    http_request_zalo_file_with_policy(url, allow_loopback_initial, headers, ZaloFileHttpPolicy::default()).await
}

/// Native RTSP/RTMP use an IP literal so FFmpeg cannot resolve the name a second time.
pub async fn pinned(mut url: Url, allow_loopback: bool) -> Result<Url, ()> {
    let addr = addresses(&url, allow_loopback).await?[0];
    url.set_ip_host(addr.ip()).map_err(|_| ())?;
    url.set_port(Some(addr.port())).map_err(|_| ())?;
    Ok(url)
}

pub const FILE_FORMATS: &str = "aac,ac3,aiff,asf,avi,flac,flv,h264,hevc,matroska,mjpeg,mov,mp3,mpeg,mpegts,mpjpeg,ogg,wav";

struct Rtsp {
    listener: TcpListener,
    upstream: Vec<SocketAddr>,
    tls: Option<tokio_rustls::rustls::pki_types::ServerName<'static>>,
}

impl Rtsp {
    async fn prepare(url: &Url, allow_loopback: bool) -> Result<(Self, String), ()> {
        let upstream = addresses(url, allow_loopback).await?;
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.map_err(|_| ())?;
        let address = listener.local_addr().map_err(|_| ())?;
        let tls = if url.scheme() == "rtsps" {
            Some(tokio_rustls::rustls::pki_types::ServerName::try_from(url.host_str().ok_or(())?.trim_matches(['[',']']).to_owned()).map_err(|_| ())?)
        } else { None };
        let userinfo = if url.username().is_empty() && url.password().is_none() { String::new() }
            else { format!("{}{}@", url.username(), url.password().map_or(String::new(), |p| format!(":{p}"))) };
        let query = url.query().map_or(String::new(), |q| format!("?{q}"));
        let local_url = format!("rtsp://{userinfo}{address}{}{query}", url.path());
        Ok((Self { listener, upstream, tls }, local_url))
    }

    async fn run(self) -> Result<(), ()> {
        let timeout = Duration::from_secs(5);
        let (local, _) = tokio::time::timeout(timeout, self.listener.accept()).await.map_err(|_| ())?.map_err(|_| ())?;
        let upstream = tokio::time::timeout(timeout, TcpStream::connect(self.upstream.as_slice())).await.map_err(|_| ())?.map_err(|_| ())?;
        if let Some(name) = self.tls {
            use tokio_rustls::rustls::{ClientConfig, RootCertStore};
            let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
            let upstream = tokio::time::timeout(timeout, tokio_rustls::TlsConnector::from(std::sync::Arc::new(config)).connect(name, upstream))
                .await.map_err(|_| ())?.map_err(|_| ())?;
            Self::exchange(local, upstream).await
        } else {
            Self::exchange(local, upstream).await
        }
    }

    async fn exchange(local: TcpStream, upstream: impl AsyncRead + AsyncWrite + Unpin) -> Result<(), ()> {
        let (mut request, response) = local.into_split();
        let (remote_read, mut remote_write) = tokio::io::split(upstream);
        tokio::select! {
            result = tokio::io::copy(&mut request, &mut remote_write) => result.map(|_| ()).map_err(|_| ()),
            result = Self::responses(remote_read, response) => result.map_err(|_| ()),
        }
    }

    // FFmpeg follows RTSP Location by opening a new connection. Keep the RTSP socket
    // pinned, forwarding interleaved RTP and responses only after checking each header.
    async fn responses(remote: impl AsyncRead + Unpin, mut local: impl AsyncWrite + Unpin) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind};
        let invalid = || Error::from(ErrorKind::InvalidData);
        let mut remote = BufReader::new(remote);
        let mut headers = Vec::new();
        let mut payload = Vec::new();
        loop {
            let Some(&first) = remote.fill_buf().await?.first() else { return Ok(()); };
            let len = if first == b'$' {
                headers.resize(4, 0);
                remote.read_exact(&mut headers).await?;
                usize::from(u16::from_be_bytes([headers[2], headers[3]]))
            } else {
                headers.clear();
                let mut content_length = None;
                loop {
                    let offset = headers.len();
                    (&mut remote).take(16_384u64.saturating_sub(offset as u64)).read_until(b'\n', &mut headers).await?;
                    let line = headers[offset..].strip_suffix(b"\r\n").ok_or_else(invalid)?;
                    if offset == 0 {
                        let line = std::str::from_utf8(line).map_err(|_| invalid())?;
                        let mut fields = line.split_ascii_whitespace();
                        if fields.next() != Some("RTSP/1.0") { return Err(invalid()); }
                        let status = fields.next().and_then(|v| v.parse::<u16>().ok()).ok_or_else(invalid)?;
                        if !(100..600).contains(&status) || (300..400).contains(&status) { return Err(invalid()); }
                    } else if line.is_empty() {
                        break;
                    } else {
                        let separator = line.iter().position(|&b| b == b':').ok_or_else(invalid)?;
                        if line[..separator].eq_ignore_ascii_case(b"content-length") {
                            let length = std::str::from_utf8(&line[separator+1..]).map_err(|_| invalid())?.trim()
                                .parse::<usize>().ok().filter(|&n| n <= 1024*1024).ok_or_else(invalid)?;
                            if content_length.replace(length).is_some() { return Err(invalid()); }
                        }
                    }
                }
                content_length.unwrap_or(0)
            };
            payload.resize(len, 0);
            remote.read_exact(&mut payload).await?;
            local.write_all(&headers).await?;
            local.write_all(&payload).await?;
        }
    }
}

pub struct Input {
    pub args: Vec<String>,
    pub test: bool,
    file: Option<std::fs::File>,
    http: Option<reqwest::Response>,
    http_prefix: Vec<u8>,
    rtsp: Option<Rtsp>,
    browser: Option<std::sync::Arc<super::browser_cam::BrowserFeed>>,
}
impl Input {
    pub async fn prepare(source: Source, allow_loopback: bool) -> Result<Self, ()> {
        let mut input = Self { args: Vec::new(), test: false, file: None, http: None, http_prefix: Vec::new(), rtsp: None, browser: None };
        let args: &[&str] = match source {
            Source::Test => { input.test = true; &[] }
            Source::File(file) => {
                input.file = Some(file);
                &["-re", "-stream_loop", "-1", "-protocol_whitelist", "file", "-format_whitelist", FILE_FORMATS, "-i", crate::fd_path::STDIN_FILE]
            }
            Source::Browser(feed) => {
                input.browser = Some(feed);
                input.args = ["-protocol_whitelist", "pipe", "-fflags", "nobuffer", "-f", "mjpeg", "-framerate"]
                    .into_iter()
                    .map(str::to_owned)
                    .chain([
                        super::browser_cam::FEED_FPS.to_string(),
                        "-i".to_owned(),
                        "pipe:0".to_owned(),
                    ])
                    .collect();
                return Ok(input);
            }
            Source::Network(url) if matches!(url.scheme(), "http" | "https") => {
                input.http = Some(http(url, allow_loopback).await?);
                &["-protocol_whitelist", "pipe", "-format_whitelist", FILE_FORMATS, "-fflags", "nobuffer", "-flags", "low_delay", "-probesize", "500000", "-analyzeduration", "500000", "-i", "pipe:0"]
            }
            Source::Network(url) if matches!(url.scheme(), "rtsp" | "rtsps") => {
                let (rtsp, local_url) = Rtsp::prepare(&url, allow_loopback).await?;
                input.rtsp = Some(rtsp);
                input.args = ["-protocol_whitelist", "rtp,tcp", "-rtsp_transport", "tcp", "-fflags", "nobuffer", "-flags", "low_delay", "-probesize", "500000", "-analyzeduration", "500000", "-f", "rtsp", "-i"]
                    .into_iter().map(str::to_owned).chain([local_url]).collect();
                return Ok(input);
            }
            Source::Network(url) => {
                let hostname=url.host_str().ok_or(())?.trim_matches(['[',']']).to_owned();
                let tls=url.scheme()=="rtmps";
                let url = pinned(url, allow_loopback).await?;
                input.args = ["-protocol_whitelist", "rtmp,rtmps,tcp,tls", "-f", "flv", "-i"]
                    .into_iter().map(str::to_owned).chain([url.to_string()]).collect();
                if tls {input.args.splice(..0,["-tls_verify".into(),"1".into(),"-verifyhost".into(),hostname]);}
                return Ok(input);
            }
        };
        input.args = args.iter().map(|s| (*s).to_owned()).collect();
        Ok(input)
    }

    pub fn spawn(&mut self, args: Vec<String>) -> Result<Child, ()> {
        self.spawn_io(args).map_err(|_| ())
    }

    pub fn spawn_command(&mut self, binary: std::ffi::OsString, args: Vec<String>) -> Result<Child, std::io::Error> {
        let stdin = if let Some(mut file) = self.file.take() {
            // macOS: /dev/fd/0 là dup nên chia sẻ offset với các bản try_clone (replay) — luôn bắt đầu từ đầu tệp.
            let _ = crate::fd_path::rewind(&mut file);
            Stdio::from(file)
        } else if self.http.is_some() || !self.http_prefix.is_empty() || self.browser.is_some() { Stdio::piped() } else { Stdio::null() };
        Command::new(binary).args(args).env_remove("http_proxy").env_remove("https_proxy")
            .env_remove("HTTP_PROXY").env_remove("HTTPS_PROXY").stdin(stdin)
            .stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn()
    }

    pub fn spawn_io(&mut self, args: Vec<String>) -> Result<Child, std::io::Error> {
        self.spawn_command(super::video::ffmpeg_bin(), args)
    }

    /// Stream up to `max_bytes` from the live HTTP response into a probe stdin while keeping
    /// every consumed chunk in `http_prefix` so `feed()` replays from byte 0 on the same GET.
    pub async fn feed_http_probe_prefix(&mut self, stdin: &mut ChildStdin, max_bytes: usize) {
        loop {
            if self.http_prefix.len() >= max_bytes {
                break;
            }
            let Some(response) = self.http.as_mut() else {
                break;
            };
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    let remaining = max_bytes.saturating_sub(self.http_prefix.len());
                    self.http_prefix.extend_from_slice(&chunk);
                    let to_write = chunk.len().min(remaining);
                    if to_write == 0 || stdin.write_all(&chunk[..to_write]).await.is_err() {
                        break;
                    }
                }
                Ok(None) | Err(_) => {
                    self.http = None;
                    break;
                }
            }
        }
    }

    pub async fn feed(self, stdin: Option<ChildStdin>) -> Result<(), ()> {
        if let Some(rtsp) = self.rtsp { return rtsp.run().await; }
        if let Some(feed) = self.browser { return feed.feed(stdin.ok_or(())?).await; }
        if self.http.is_none() && self.http_prefix.is_empty() { return Ok(()); }
        let mut stdin = stdin.ok_or(())?;
        if !self.http_prefix.is_empty() {
            stdin.write_all(&self.http_prefix).await.map_err(|_| ())?;
        }
        if let Some(mut response) = self.http {
            while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
                stdin.write_all(&chunk).await.map_err(|_| ())?;
            }
        }
        stdin.shutdown().await.map_err(|_| ())
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn dns_cache_gop_truy_van_dong_thoi_va_nho_ket_qua() {
        let mut tasks = Vec::new();
        for _ in 0..20 { tasks.push(tokio::spawn(super::lookup_cached("localhost"))); }
        let mut results = Vec::new();
        for t in tasks { results.push(t.await.unwrap()); }
        assert!(results.iter().all(|r| r.as_ref().is_some_and(|v| !v.is_empty())), "mọi lời gọi đồng thời đều có địa chỉ");
        assert!(results.windows(2).all(|w| w[0] == w[1]), "cùng một kết quả (một truy vấn chung)");
        let map = super::DNS_CACHE.get().unwrap().lock().unwrap();
        assert_eq!(map.keys().filter(|k| k.as_str() == "localhost").count(), 1);
    }

    #[tokio::test]
    async fn dns_cache_khong_nho_loi() {
        assert!(super::lookup_cached("khong-ton-tai.invalid").await.is_none());
        let map = super::DNS_CACHE.get().unwrap().lock().unwrap();
        assert!(!map.contains_key("khong-ton-tai.invalid"), "lỗi DNS không được nhớ");
    }

    use super::*;

    #[tokio::test]
    async fn source_rejects_special_addresses_and_out_of_root_files() {
        for input in ["http://127.1/a", "rtsp://127.0.0.1/a", "rtsp://[::1]/a",
            "http://169.254.169.254/", "rtsps://metadata.google.internal./a", "rtmp://[::ffff:7f00:1]/a",
            "http://[fd00:ec2::254]/", "http://[fd20:ce::254]/", "rtmp://100.100.100.200/a", "file:///x"] {
            assert!(Source::parse(input, None, false).is_err(), "{input}");
        }
        assert!(Source::parse("rtsp://192.168.1.2/a", None, false).is_ok());
        let Source::Network(url) = Source::parse("rtsp://127.1/a", None, false).unwrap() else { panic!() };
        assert!(pinned(url, false).await.is_err());
        let fixtures = crate::test_support::Fixture::new();
        let parent = fixtures.0.canonicalize().unwrap();
        let root = parent.join("media");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("source.wav"), b"synthetic").unwrap();
        std::fs::write(parent.join("outside.wav"), b"synthetic").unwrap();
        std::os::unix::fs::symlink(parent.join("outside.wav"), root.join("escape.wav")).unwrap();
        assert!(Source::parse(root.join("source.wav").to_str().unwrap(), Some(&root), false).is_ok());
        for name in ["escape.wav", "../outside.wav"] {
            assert!(Source::parse(root.join(name).to_str().unwrap(), Some(&root), false).is_err());
        }
    }

    #[tokio::test]
    async fn rtsp_forwards_interleaved_media_but_never_a_redirect() {
        let (mut server, remote) = tokio::io::duplex(512);
        let (local, mut player) = tokio::io::duplex(512);
        let expected = b"RTSP/1.0 200 OK\r\nContent-Length: 3\r\n\r\nabc$\x01\x00\x03xyz";
        server.write_all(expected).await.unwrap();
        server.write_all(b"RTSP/1.0 302 Moved\r\nLocation: rtsp://169.254.169.254/\r\n\r\n").await.unwrap();
        assert_eq!(Rtsp::responses(remote,local).await.unwrap_err().kind(),std::io::ErrorKind::InvalidData);
        let mut forwarded = Vec::new();
        player.read_to_end(&mut forwarded).await.unwrap();
        assert_eq!(forwarded, expected);
    }
    #[tokio::test]
    async fn http_redirect_never_opens_another_source_even_with_test_loopback() {
        let target=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let location=format!("http://{}/credentials-must-not-be-forwarded",target.local_addr().unwrap());
        let server=crate::test_support::FakeZalo::spawn(axum::Router::new().route("/camera",axum::routing::get(move||{
            let location=location.clone();async move{(axum::http::StatusCode::FOUND,[("location",location)])}
        }))).await;
        let url=Url::parse(&format!("http://synthetic:synthetic-camera-password@{}/camera",server.addr)).unwrap();
        assert!(http(url,true).await.is_err());
        assert_eq!(target.accept().unwrap_err().kind(),std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn zalo_file_redirect_validates_public_https_and_rejects_private_or_http() {
        for ok in [
            "https://video-stal-40.dlmd.me/video.mp4",
            "https://f40.zdn.vn/a/b.jpg?k=1",
            "https://cdn.example.com/file.bin",
            "https://8.8.8.8/file.bin",
        ] {
            let url = Url::parse(ok).unwrap();
            assert!(validate_zalo_redirect_url(&url).is_ok(), "{ok}");
        }
        for bad in [
            "http://video-stal-40.dlmd.me/video.mp4",
            "https://video-stal-40.dlmd.me:8443/video.mp4",
            "https://127.0.0.1/secret",
            "https://[::1]/secret",
            "https://localhost/secret",
            "https://sub.localhost/secret",
            "https://10.0.0.1/internal",
            "https://10.254.1.2/internal",
            "https://172.16.0.1/internal",
            "https://192.168.1.1/internal",
            "https://169.254.169.254/latest/meta-data",
            "https://[fc00::1]/internal",
            "https://[fe80::1]/internal",
            "https://metadata.google.internal/computeMetadata",
            "https://user:pass@f40.zdn.vn/a.jpg",
            "https://f40.zdn.vn/a.jpg#frag",
            "file:///etc/passwd",
        ] {
            let url = Url::parse(bad).unwrap();
            assert!(validate_zalo_redirect_url(&url).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn zalo_file_redirect_301_to_loopback_or_private_10x_is_blocked() {
        let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let loopback_loc = format!("http://{}/secret", target.local_addr().unwrap());
        let server = crate::test_support::FakeZalo::spawn(axum::Router::new()
            .route("/to-loopback", axum::routing::get(move || {
                let loc = loopback_loc.clone();
                async move { (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", loc)]) }
            }))
            .route("/to-https-loopback", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://127.0.0.1/secret")])
            }))
            .route("/to-10x", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://10.0.0.1/secret")])
            }))
            .route("/to-http", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "http://video-stal-40.dlmd.me/v.mp4")])
            }))).await;

        for path in ["/to-loopback", "/to-https-loopback", "/to-10x", "/to-http"] {
            let url = Url::parse(&format!("http://{}{}", server.addr, path)).unwrap();
            let res = http_request_zalo_file(url, true, reqwest::header::HeaderMap::new()).await.unwrap();
            assert_eq!(res.status(), reqwest::StatusCode::MOVED_PERMANENTLY, "{path}");
        }
        assert_eq!(target.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[tokio::test]
    async fn zalo_file_redirect_301_to_public_https_follows_up_to_3_hops_and_strips_off_domain_cookie() {
        use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};
        let loop4_hits = Arc::new(AtomicUsize::new(0));
        let loop4_counter = loop4_hits.clone();
        let server = crate::test_support::FakeZalo::spawn(axum::Router::new()
            .route("/hop1", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://f40.zdn.vn/hop2")])
            }))
            .route("/hop2", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://cdn.public-example.org/final.mp4")])
            }))
            .route("/final.mp4", axum::routing::get(|| async { b"video-bytes".as_slice() }))
            .route("/loop0", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://f40.zdn.vn/loop1")])
            }))
            .route("/loop1", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://f40.zdn.vn/loop2")])
            }))
            .route("/loop2", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://f40.zdn.vn/loop3")])
            }))
            .route("/loop3", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://f40.zdn.vn/loop4")])
            }))
            .route("/loop4", axum::routing::get(move || {
                let c = loop4_counter.clone();
                async move { c.fetch_add(1, Ordering::Relaxed); b"too-far".as_slice() }
            }))
            .route("/bad-10x", axum::routing::get(|| async {
                (axum::http::StatusCode::MOVED_PERMANENTLY, [("location", "https://10.1.2.3/internal")])
            }))).await;

        let addr = server.addr;
        let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let run = |start: &str, headers: reqwest::header::HeaderMap| {
            let seen = Arc::new(Mutex::new(Vec::<(String, Option<String>, Option<String>)>::new()));
            let seen_ref = seen.clone();
            let client = client.clone();
            let start = start.to_string();
            async move {
                let res = follow_zalo_redirects(Url::parse(&start).unwrap(), headers, move |hop_url, hop_headers, _| {
                    let seen_ref = seen_ref.clone();
                    let client = client.clone();
                    async move {
                        let cookie = hop_headers.get(reqwest::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_owned);
                        let range = hop_headers.get(reqwest::header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_owned);
                        seen_ref.lock().unwrap().push((hop_url.to_string(), cookie, range));
                        let mapped = format!("http://{addr}{}", hop_url.path());
                        client.get(mapped).headers(hop_headers).send().await.map_err(|_| ())
                    }
                }).await.unwrap();
                let hops = seen.lock().unwrap().clone();
                (res, hops)
            }
        };

        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::COOKIE, "zpw_sek=fake".parse().unwrap());
        headers.insert(reqwest::header::RANGE, "bytes=0-3".parse().unwrap());
        let (res, hops) = run("https://video-stal-40.dlmd.me/hop1", headers.clone()).await;
        assert_eq!(res.status(), reqwest::StatusCode::OK);
        assert_eq!(res.bytes().await.unwrap().as_ref(), b"video-bytes");
        assert_eq!(hops, vec![
            ("https://video-stal-40.dlmd.me/hop1".into(), Some("zpw_sek=fake".into()), Some("bytes=0-3".into())),
            ("https://f40.zdn.vn/hop2".into(), Some("zpw_sek=fake".into()), Some("bytes=0-3".into())),
            ("https://cdn.public-example.org/final.mp4".into(), None, Some("bytes=0-3".into())),
        ]);

        let (res_loop, hops_loop) = run("https://video-stal-40.dlmd.me/loop0", headers.clone()).await;
        assert_eq!(res_loop.status(), reqwest::StatusCode::MOVED_PERMANENTLY);
        assert_eq!(hops_loop.len(), 4);
        assert_eq!(loop4_hits.load(Ordering::Relaxed), 0);

        let (res_bad, hops_bad) = run("https://video-stal-40.dlmd.me/bad-10x", headers).await;
        assert_eq!(res_bad.status(), reqwest::StatusCode::MOVED_PERMANENTLY);
        assert_eq!(hops_bad.len(), 1);
    }
    #[test]
    fn prefer_reachable_drops_ipv6_only_without_route_and_keeps_order_with_route() {
        let v6a: IpAddr = "2405:4800:ae00:1b01::431".parse().unwrap();
        let v6b: IpAddr = "2001:df0:13:1::93".parse().unwrap();
        let v4a: IpAddr = "203.0.113.7".parse().unwrap();
        let v4b: IpAddr = "198.51.100.9".parse().unwrap();
        assert_eq!(prefer_reachable(vec![v6a, v4a, v6b, v4b], false), vec![v4a, v4b], "không có IPv6 ⇒ chỉ IPv4");
        assert_eq!(prefer_reachable(vec![v6a, v4a, v6b, v4b], true), vec![v6a, v4a, v6b, v4b], "có IPv6 ⇒ giữ thứ tự DNS");
        assert_eq!(prefer_reachable(vec![v6a, v6b], false), vec![v6a, v6b], "chỉ có IPv6 ⇒ vẫn giữ để thử");
    }

    #[test]
    fn parse_http_enforces_source_policy_and_http_only() {
        for bad in [
            "http://169.254.169.254/latest/meta-data",
            "http://127.0.0.1:8080/internal",
            "http://127.1/internal",
            "http://localhost:8080/internal",
            "http://[::1]:8080/internal",
            "http://metadata.google.internal/",
            "http://[fd00:ec2::254]/",
            "http://100.100.100.200/",
            "rtsp://192.168.1.2/a",
            "test",
            "/etc/passwd",
            "file:///etc/passwd",
        ] {
            assert!(Source::parse_http(bad, false).is_err(), "{bad}");
        }
        assert!(Source::parse_http("http://192.168.1.50:8080/api/r1_speaker/duplex/1", false).is_ok());
        assert!(Source::parse_http("https://speaker.example.com/audio", false).is_ok());

        assert!(Source::parse_http("http://127.0.0.1:8080/internal", true).is_ok());
        assert!(Source::parse_http("http://localhost:8080/internal", true).is_ok());
        assert!(Source::parse_http("http://169.254.169.254/latest/meta-data", true).is_err());
        assert!(Source::parse_http("http://metadata.google.internal/", true).is_err());
    }

    #[tokio::test]
    async fn cancelled_dns_lookup_cell_is_evicted_from_cache() {
        let host = "cancelled-evict-test.invalid";
        let active_host = "in-flight-evict-test.invalid";
        let active_cell = DnsCell::default();
        {
            let mut map = DNS_CACHE.get_or_init(Default::default).lock().unwrap();
            let now = std::time::Instant::now();
            map.insert(host.into(), (now, DnsCell::default()));
            map.insert(active_host.into(), (now, active_cell.clone()));
            assert_eq!(std::sync::Arc::strong_count(&map.get(host).unwrap().1), 1);
            assert_eq!(std::sync::Arc::strong_count(&map.get(active_host).unwrap().1), 2);
        }
        let _ = lookup_cached("localhost").await;
        {
            let map = DNS_CACHE.get().unwrap().lock().unwrap();
            assert!(!map.contains_key(host), "uninitialized cell with strong_count == 1 must be evicted");
            assert!(map.contains_key(active_host), "in-flight cell with strong_count > 1 must be retained");
        }
        drop(active_cell);
        let _ = lookup_cached("localhost").await;
        let map = DNS_CACHE.get().unwrap().lock().unwrap();
        assert!(!map.contains_key(active_host), "dropped in-flight cell must be evicted on next cleanup");
    }

    async fn read_http_headers(stream: &mut TcpStream) -> bool {
        let mut buf = Vec::with_capacity(512);
        let mut tmp = [0u8; 256];
        loop {
            match stream.read(&mut tmp).await {
                Ok(0) | Err(_) => return false,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= 8192 {
                        return true;
                    }
                }
            }
        }
    }

    #[test]
    fn zalo_file_policy_defaults_split_connect_first_byte_chunk_and_retries() {
        let policy = ZaloFileHttpPolicy::default();
        assert_eq!(policy.connect_timeout, Duration::from_secs(8));
        assert_eq!(policy.first_byte_timeout, Duration::from_secs(20));
        assert_eq!(policy.chunk_read_timeout, Duration::from_secs(10));
        assert_eq!(policy.max_retries, 2);
        assert_eq!(policy.backoff_base, Duration::from_millis(300));
    }

    #[tokio::test]
    async fn pinned_client_reuses_keepalive_connection_for_same_host_and_addr() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let requests_srv = requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break; };
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                let reqs = requests_srv.clone();
                tokio::spawn(async move {
                    while read_http_headers(&mut stream).await {
                        reqs.fetch_add(1, Ordering::SeqCst);
                        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                        if stream.write_all(resp).await.is_err() || stream.flush().await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let policy = ZaloFileHttpPolicy::default();
        let url1 = Url::parse(&format!("http://{addr}/one")).unwrap();
        let url2 = Url::parse(&format!("http://{addr}/two")).unwrap();
        let r1 = http_request_zalo_file_with_policy(url1, true, reqwest::header::HeaderMap::new(), policy).await.unwrap();
        assert_eq!(r1.bytes().await.unwrap().as_ref(), b"ok");
        let r2 = http_request_zalo_file_with_policy(url2, true, reqwest::header::HeaderMap::new(), policy).await.unwrap();
        assert_eq!(r2.bytes().await.unwrap().as_ref(), b"ok");

        assert_eq!(requests.load(Ordering::SeqCst), 2);
        assert_eq!(accepts.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn zalo_file_slow_first_byte_3_5s_succeeds_with_default_policy() {
        let server = crate::test_support::FakeZalo::spawn(axum::Router::new().route(
            "/slow",
            axum::routing::get(|| async {
                tokio::time::sleep(Duration::from_millis(3500)).await;
                b"slow-ok".as_slice()
            }),
        )).await;
        let url = Url::parse(&format!("http://{}/slow", server.addr)).unwrap();
        let res = http_request_zalo_file(url, true, reqwest::header::HeaderMap::new()).await.unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::OK);
        assert_eq!(res.bytes().await.unwrap().as_ref(), b"slow-ok");
    }

    #[tokio::test]
    async fn zalo_file_retry_succeeds_when_first_connection_hangs_and_second_responds() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break; };
                let idx = hits_srv.fetch_add(1, Ordering::SeqCst);
                if idx == 0 {
                    let _ = read_http_headers(&mut stream).await;
                    held.push(stream);
                } else if read_http_headers(&mut stream).await {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nretried").await;
                    let _ = stream.flush().await;
                }
            }
        });

        let policy = ZaloFileHttpPolicy {
            connect_timeout: Duration::from_millis(500),
            first_byte_timeout: Duration::from_millis(120),
            chunk_read_timeout: Duration::from_millis(200),
            max_retries: 2,
            backoff_base: Duration::from_millis(20),
        };
        let url = Url::parse(&format!("http://{addr}/video")).unwrap();
        let res = http_request_zalo_file_with_policy(url, true, reqwest::header::HeaderMap::new(), policy).await.unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::OK);
        assert_eq!(res.bytes().await.unwrap().as_ref(), b"retried");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn zalo_file_always_hanging_returns_timeout_after_bounded_retries() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break; };
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = read_http_headers(&mut stream).await;
                held.push(stream);
            }
        });

        let policy = ZaloFileHttpPolicy {
            connect_timeout: Duration::from_millis(500),
            first_byte_timeout: Duration::from_millis(80),
            chunk_read_timeout: Duration::from_millis(80),
            max_retries: 2,
            backoff_base: Duration::from_millis(15),
        };
        let url = Url::parse(&format!("http://{addr}/hang")).unwrap();
        let res = http_request_zalo_file_with_policy(url, true, reqwest::header::HeaderMap::new(), policy).await;
        assert!(matches!(res, Err(HttpError::Timeout)));
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[tokio::test]
    async fn zalo_file_blocked_private_ip_is_never_retried() {
        let target = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let policy = ZaloFileHttpPolicy {
            connect_timeout: Duration::from_millis(500),
            first_byte_timeout: Duration::from_millis(500),
            chunk_read_timeout: Duration::from_millis(500),
            max_retries: 3,
            backoff_base: Duration::from_secs(5),
        };
        let started = std::time::Instant::now();
        for raw in [
            format!("http://{}/secret", target.local_addr().unwrap()),
            "https://10.0.0.1/secret".to_owned(),
            "https://169.254.169.254/latest/meta-data".to_owned(),
        ] {
            let url = Url::parse(&raw).unwrap();
            let res = http_request_zalo_file_with_policy(url, false, reqwest::header::HeaderMap::new(), policy).await;
            assert!(matches!(res, Err(HttpError::Blocked)), "{raw}");
        }
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(target.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    // ---- Tài nguyên (B-cuocgoi): cache có trần + TTL; đạt trần thì bỏ mục cũ nhất ----
    fn done_cell() -> DnsCell {
        let cell = DnsCell::default();
        let _ = cell.set(Some(vec![IpAddr::from([127, 0, 0, 1])]));
        cell
    }

    #[test]
    fn dns_make_room_drops_only_the_oldest_done_entry_at_the_cap_and_everything_after_ttl() {
        let base = std::time::Instant::now();
        let mut map = std::collections::HashMap::new();
        for i in 0..DNS_MAX + 50 {
            let at = base + Duration::from_millis(i as u64);
            dns_make_room(&mut map, &format!("h{i}"), at);
            map.insert(format!("h{i}"), (at, done_cell()));
            assert!(map.len() <= DNS_MAX, "bảng DNS vượt trần {DNS_MAX}: {}", map.len());
        }
        assert_eq!(map.len(), DNS_MAX);
        assert!(!map.contains_key("h0"), "mục cũ nhất bị bỏ");
        assert!(map.contains_key(&format!("h{}", DNS_MAX + 49)), "mục mới nhất còn");
        assert!(map.contains_key("h60"), "chỉ bỏ từng mục cũ, không xoá cả bảng");
        dns_make_room(&mut map, "moi", base + DNS_TTL + Duration::from_secs(10));
        assert!(map.is_empty(), "quá TTL ⇒ mọi mục đã xong bị dọn");
    }

    #[test]
    fn dns_make_room_keeps_in_flight_lookups_and_drops_abandoned_ones() {
        let base = std::time::Instant::now();
        let mut map = std::collections::HashMap::new();
        let holders: Vec<DnsCell> = (0..DNS_MAX).map(|_| DnsCell::default()).collect();
        for (i, cell) in holders.iter().enumerate() { map.insert(format!("p{i}"), (base, cell.clone())); }
        dns_make_room(&mut map, "moi", base);
        assert_eq!(map.len(), DNS_MAX, "truy vấn đang bay (còn bên giữ) không bị xoá");
        drop(holders);
        dns_make_room(&mut map, "moi", base);
        assert!(map.is_empty(), "truy vấn bị bỏ rơi (không còn bên giữ) bị dọn");
    }

    #[tokio::test]
    async fn pinned_client_pool_never_exceeds_the_cap() {
        let addrs = [SocketAddr::from(([127, 0, 0, 1], 9))];
        for i in 0..CLIENT_POOL_MAX + 20 {
            pinned_client(&format!("pool-{i}.invalid"), &addrs, Duration::from_secs(1)).unwrap();
            let len = CLIENT_POOL.get().unwrap().lock().unwrap_or_else(|e| e.into_inner()).len();
            assert!(len <= CLIENT_POOL_MAX, "CLIENT_POOL vượt trần {CLIENT_POOL_MAX}: {len}");
        }
    }

    #[tokio::test]
    async fn browser_source_uses_nobuffer_mjpeg_feed_fps_without_wallclock_timestamps() {
        let input = Input::prepare(
            Source::Browser(crate::calls::browser_cam::BrowserFeed::new()),
            false,
        )
        .await
        .unwrap();
        assert_eq!(crate::calls::browser_cam::FEED_FPS, 24u64);
        let expected_fps = crate::calls::browser_cam::FEED_FPS.to_string();
        assert_eq!(
            input.args,
            [
                "-protocol_whitelist",
                "pipe",
                "-fflags",
                "nobuffer",
                "-f",
                "mjpeg",
                "-framerate",
                expected_fps.as_str(),
                "-i",
                "pipe:0",
            ]
        );
        assert!(!input.args.iter().any(|arg| arg == "-use_wallclock_as_timestamps"));
    }

    #[tokio::test]
    async fn http_and_rtsp_sources_include_low_latency_flags() {
        let server = crate::test_support::FakeZalo::spawn(axum::Router::new().route(
            "/cam",
            axum::routing::get(|| async { b"ok".as_slice() }),
        ))
        .await;
        let http_url = Url::parse(&format!("http://{}/cam", server.addr)).unwrap();
        let http_input = Input::prepare(Source::Network(http_url), true).await.unwrap();
        assert_eq!(
            http_input.args,
            [
                "-protocol_whitelist",
                "pipe",
                "-format_whitelist",
                FILE_FORMATS,
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
                "-probesize",
                "500000",
                "-analyzeduration",
                "500000",
                "-i",
                "pipe:0",
            ]
        );

        let rtsp_url = Url::parse("rtsp://127.0.0.1:554/stream").unwrap();
        let rtsp_input = Input::prepare(Source::Network(rtsp_url), true).await.unwrap();
        assert_eq!(
            rtsp_input.args[..15],
            [
                "-protocol_whitelist",
                "rtp,tcp",
                "-rtsp_transport",
                "tcp",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
                "-probesize",
                "500000",
                "-analyzeduration",
                "500000",
                "-f",
                "rtsp",
                "-i",
            ]
        );
        assert_eq!(rtsp_input.args.len(), 16);
        assert!(rtsp_input.args[15].starts_with("rtsp://127.0.0.1:"));
    }

    #[tokio::test]
    async fn http_probe_prefix_replays_full_body_from_single_get() {
        use tokio::io::AsyncReadExt;

        let hits = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0u64));
        let hits_route = std::sync::Arc::clone(&hits);
        let server = crate::test_support::FakeZalo::spawn(axum::Router::new().route(
            "/once",
            axum::routing::get(move || {
                let hits_inner = std::sync::Arc::clone(&hits_route);
                async move {
                    let n = hits_inner.fetch_add(1u64, std::sync::atomic::Ordering::SeqCst) + 1u64;
                    if n == 1u64 {
                        (axum::http::StatusCode::OK, b"abcdef0123456789".as_slice())
                    } else {
                        (axum::http::StatusCode::GONE, b"".as_slice())
                    }
                }
            }),
        ))
        .await;
        let url = Url::parse(&format!("http://{}/once", server.addr)).unwrap();
        let mut input = super::Input::prepare(super::Source::Network(url), true).await.unwrap();

        let mut probe_child = tokio::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut probe_stdin = probe_child.stdin.take().unwrap();
        input.feed_http_probe_prefix(&mut probe_stdin, 6usize).await;
        drop(probe_stdin);
        let probe_out = probe_child.wait_with_output().await.unwrap();
        assert_eq!(probe_out.stdout, b"abcdef");

        let mut enc_child = input.spawn_command(std::ffi::OsString::from("cat"), Vec::new()).unwrap();
        let enc_stdin = enc_child.stdin.take();
        let mut enc_stdout = enc_child.stdout.take().unwrap();
        input.feed(enc_stdin).await.unwrap();
        let mut full_body = Vec::new();
        enc_stdout.read_to_end(&mut full_body).await.unwrap();
        let _ = enc_child.wait().await;
        assert_eq!(full_body, b"abcdef0123456789");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1u64);
    }
}
