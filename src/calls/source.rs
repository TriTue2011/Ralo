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
            let opened = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|_| ())?;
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

/// IPv4 trước IPv6 (giữ thứ tự trong từng họ). Đo 27/11: ha200 và container KHÔNG có đường IPv6 (curl -6 hỏng, -4 ổn 0,12 s) mà
/// DNS trả AAAA trước cho mọi máy chủ ảnh Zalo (zdn.vn, dlfl.vn, dlmd.me) ⇒ kết nối thử IPv6 trước, hết giờ ⇒ /api/file/view 502.
fn ipv4_first(mut ips: Vec<IpAddr>) -> Vec<IpAddr> {
    ips.sort_by_key(|ip| ip.is_ipv6());
    ips
}

async fn lookup_cached(host: &str) -> Option<Vec<IpAddr>> {
    let cell = {
        let mut map = DNS_CACHE.get_or_init(Default::default).lock().unwrap();
        let now = std::time::Instant::now();
        map.retain(|_, (at, cell)| cell.get().is_none() || now.duration_since(*at) < DNS_TTL);
        if map.len() >= DNS_MAX && !map.contains_key(host) { map.retain(|_, (_, cell)| cell.get().is_none()); }
        map.entry(host.to_owned()).or_insert_with(|| (now, DnsCell::default())).1.clone()
    };
    let result = cell.get_or_init(|| async {
        match tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, 0))).await {
            Ok(Ok(addrs)) => Some(ipv4_first(addrs.map(|a| a.ip()).collect::<Vec<_>>())).filter(|v: &Vec<IpAddr>| !v.is_empty()),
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

async fn addresses(url: &Url, allow_loopback: bool) -> Result<Vec<SocketAddr>, ()> {
    let port = match url.port_or_known_default() {
        Some(port) => port,
        None => match url.scheme() {
            "rtsp" => 554, "rtsps" => 322, "rtmp" => 1935, "rtmps" => 443, _ => return Err(()),
        },
    };
    // Nhật ký chẩn đoán (chỉ tên máy + IP, không đường dẫn/token): lỗi tải tệp Zalo chập chờn 26/11 bị gộp thành một «không tới được».
    let host = url.host_str().unwrap_or("").to_owned();
    let addrs = match host_ip(url) {
        None => {
            if host.is_empty() { return Err(()); }
            lookup_cached(&host).await.ok_or(())?.into_iter().map(|ip| SocketAddr::new(ip, port)).collect::<Vec<_>>()
        }
        Some(ip) => vec![SocketAddr::new(ip, port)],
    };
    if addrs.is_empty() { eprintln!("[tai_tep] dns_rong host={host}"); return Err(()); }
    if let Some(a) = addrs.iter().find(|a| blocked(a.ip(), allow_loopback)) {
        eprintln!("[tai_tep] dia_chi_bi_chan host={host} ip={} (trong {} dia chi)", a.ip(), addrs.len());
        return Err(());
    }
    Ok(addrs)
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

async fn public_addresses(url: &Url) -> Result<Vec<SocketAddr>, ()> {
    let addrs = addresses(url, false).await?;
    if let Some(a) = addrs.iter().find(|a| !crate::zalo::http::public_ip(a.ip())) {
        eprintln!("[tai_tep] chuyen_huong_dia_chi_rieng host={} ip={}", url.host_str().unwrap_or(""), a.ip());
        return Err(());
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

async fn follow_zalo_redirects<F, Fut>(
    mut url: Url,
    mut headers: reqwest::header::HeaderMap,
    mut send_hop: F,
) -> Result<reqwest::Response, ()>
where
    F: FnMut(Url, reqwest::header::HeaderMap, bool) -> Fut,
    Fut: std::future::Future<Output = Result<reqwest::Response, ()>>,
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

// M7: same pinned transport, with session and Range headers for stored attachments (never follows redirects for call sources).
pub(crate) async fn http_request(url: Url, allow_loopback: bool, headers: reqwest::header::HeaderMap) -> Result<reqwest::Response, ()> {
    let addrs = addresses(&url, allow_loopback).await?;
    send_pinned(url, &addrs, headers).await
}

/// Tải/xem tệp Zalo: đi theo tối đa 3 bước chuyển hướng (vd. CDN Zalo trả 301), mỗi bước đều kiểm lại HTTPS + máy chủ công khai trước khi nối.
pub(crate) async fn http_request_zalo_file(url: Url, allow_loopback_initial: bool, headers: reqwest::header::HeaderMap) -> Result<reqwest::Response, ()> {
    follow_zalo_redirects(url, headers, |hop_url, hop_headers, is_initial| async move {
        let allow = is_initial && allow_loopback_initial;
        let addrs = if allow {
            addresses(&hop_url, true).await?
        } else {
            public_addresses(&hop_url).await?
        };
        send_pinned(hop_url, &addrs, hop_headers).await
    }).await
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
    rtsp: Option<Rtsp>,
    browser: Option<std::sync::Arc<super::browser_cam::BrowserFeed>>,
}
impl Input {
    pub async fn prepare(source: Source, allow_loopback: bool) -> Result<Self, ()> {
        let mut input = Self { args: Vec::new(), test: false, file: None, http: None, rtsp: None, browser: None };
        let args: &[&str] = match source {
            Source::Test => { input.test = true; &[] }
            Source::File(file) => {
                input.file = Some(file);
                &["-re", "-stream_loop", "-1", "-protocol_whitelist", "file", "-format_whitelist", FILE_FORMATS, "-i", "/proc/self/fd/0"]
            }
            Source::Browser(feed) => {
                input.browser = Some(feed);
                &["-protocol_whitelist", "pipe", "-f", "mjpeg", "-use_wallclock_as_timestamps", "1", "-i", "pipe:0"]
            }
            Source::Network(url) if matches!(url.scheme(), "http" | "https") => {
                input.http = Some(http(url, allow_loopback).await?);
                &["-protocol_whitelist", "pipe", "-format_whitelist", FILE_FORMATS, "-i", "pipe:0"]
            }
            Source::Network(url) if matches!(url.scheme(), "rtsp" | "rtsps") => {
                let (rtsp, local_url) = Rtsp::prepare(&url, allow_loopback).await?;
                input.rtsp = Some(rtsp);
                input.args = ["-protocol_whitelist", "rtp,tcp", "-rtsp_transport", "tcp", "-f", "rtsp", "-i"]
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
        let binary = std::env::var_os("FFMPEG_BIN").unwrap_or_else(|| "ffmpeg".into());
        let stdin = if let Some(file) = self.file.take() { Stdio::from(file) }
            else if self.http.is_some() || self.browser.is_some() { Stdio::piped() } else { Stdio::null() };
        Command::new(binary).args(args).env_remove("http_proxy").env_remove("https_proxy")
            .env_remove("HTTP_PROXY").env_remove("HTTPS_PROXY").stdin(stdin)
            .stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().map_err(|_| ())
    }

    pub async fn feed(self, stdin: Option<ChildStdin>) -> Result<(), ()> {
        if let Some(rtsp) = self.rtsp { return rtsp.run().await; }
        if let Some(feed) = self.browser { return feed.feed(stdin.ok_or(())?).await; }
        let Some(mut response) = self.http else { return Ok(()); };
        let mut stdin = stdin.ok_or(())?;
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            stdin.write_all(&chunk).await.map_err(|_| ())?;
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
    fn ipv4_first_puts_ipv4_before_ipv6_keeping_order() {
        let v6a: IpAddr = "2405:4800:ae00:1b01::431".parse().unwrap();
        let v6b: IpAddr = "2001:df0:13:1::93".parse().unwrap();
        let v4a: IpAddr = "203.0.113.7".parse().unwrap();
        let v4b: IpAddr = "198.51.100.9".parse().unwrap();
        assert_eq!(ipv4_first(vec![v6a, v4a, v6b, v4b]), vec![v4a, v4b, v6a, v6b]);
        assert_eq!(ipv4_first(vec![v6a]), vec![v6a]);
    }

}
