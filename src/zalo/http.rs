use std::{fmt, fs::OpenOptions, io::{self, Write}, net::IpAddr, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};

use reqwest::{cookie::Jar, dns::{Name, Resolve, Resolving}, header, Client, StatusCode, Url};
use serde_json::Value;

// protocol.py:34 (auth); media_view.py:13 (miền Zalo/ảnh/video).
const AUTH: &str = "https://wpa.zalo.me";
const ZALO_DOMAINS: &[&str] = &["zalo.me", "zaloapp.com", "zdn.vn", "zadn.vn", "zalocdn.com", "dlfl.vn", "dlmd.me"];
const MAX_REDIRECTS: usize = 5;
const MAX_JSON: usize = 2 * 1024 * 1024;
/// Trần số cookie Zalo giữ trong `captured_cookies` (phiên bình thường chỉ vài cookie; chống máy chủ
/// gửi vô hạn tên cookie khác nhau làm phình RAM suốt đời phiên).
const MAX_CAPTURED_COOKIES: usize = 128;
/// Trần cứng CẤP CLIENT cho mọi yêu cầu (chống treo vĩnh viễn nếu một đường gọi quên bọc
/// `tokio::time::timeout`). Cố ý > 3605 s (long-poll `Poller` tối đa `clamp(1,3600)+5` s) và > 120 s
/// của tải tệp, nên KHÔNG đổi hành vi; hạn thật vẫn là timeout từng lời gọi.
const CLIENT_BACKSTOP_TIMEOUT: Duration = Duration::from_secs(3_700);

#[derive(Clone)]
pub struct ZaloEndpoints {
    auth: Url,
    proxy_store: Option<PathBuf>,
    #[cfg(test)]
    loopback: bool,
    #[cfg(test)]
    loopback_extra: Vec<Url>,
}

impl Default for ZaloEndpoints {
    fn default() -> Self {
        Self {
            auth: Url::parse(AUTH).unwrap(),
            proxy_store: None,
            #[cfg(test)]
            loopback: false,
            #[cfg(test)]
            loopback_extra: Vec::new(),
        }
    }
}

pub(crate) fn is_zalo_domain(url: &Url) -> bool {
    url.domain().is_some_and(|host| ZALO_DOMAINS.iter().any(|domain| {
        host == *domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.'))
    }))
}

impl ZaloEndpoints {
    pub(crate) fn with_proxy_store(mut self,path:PathBuf)->Self {self.proxy_store=Some(path);self}
    pub(crate) fn active_proxy(&self) -> Option<String> {
        self.proxy_store.as_ref().and_then(|path| crate::proxy::active_url(path))
    }
    // Cùng chính sách host/port và DNS với HTTP. Chỉ test được mở ws loopback.
    pub(crate) fn ws_url(&self, raw: &str) -> Result<Url, Error> {
        let url = Url::parse(raw).map_err(|_| Error::BlockedUrl)?;
        let mut checked = url.clone();
        match url.scheme() {
            "wss" => checked.set_scheme("https").map_err(|_| Error::BlockedUrl)?,
            #[cfg(test)]
            "ws" if self.loopback => checked.set_scheme("http").map_err(|_| Error::BlockedUrl)?,
            _ => return Err(Error::BlockedUrl),
        }
        self.check(&checked)?;
        Ok(url)
    }

    pub(crate) async fn ws_addresses(&self, raw: &str) -> Result<Vec<std::net::SocketAddr>, Error> {
        let url = self.ws_url(raw)?; // Kiểm lại ngay trước connect, kể cả sau xoay host.
        let host = url.host_str().ok_or(Error::BlockedUrl)?;
        let port = url.port_or_known_default().ok_or(Error::BlockedUrl)?;
        let addresses = tokio::net::lookup_host((host, port)).await.map_err(|_| Error::Network)?;
        #[cfg(test)]
        if self.loopback { return Ok(addresses.filter(|a| a.ip().is_loopback()).collect()); }
        let addresses: Vec<_> = addresses.filter(|a| public_ip(a.ip())).collect();
        if addresses.is_empty() { return Err(Error::BlockedUrl); }
        Ok(addresses)
    }

    #[cfg(test)]
    pub(crate) fn loopback(addr: std::net::SocketAddr) -> Self {
        assert!(addr.ip().is_loopback());
        Self {
            auth: Url::parse(&format!("http://{addr}")).unwrap(),
            proxy_store: None,
            loopback: true,
            loopback_extra: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn loopback_multi(addr: std::net::SocketAddr, extra: &[std::net::SocketAddr]) -> Self {
        assert!(addr.ip().is_loopback());
        assert!(extra.iter().all(|a| a.ip().is_loopback()));
        Self {
            auth: Url::parse(&format!("http://{addr}")).unwrap(),
            proxy_store: None,
            loopback: true,
            loopback_extra: extra.iter().map(|a| Url::parse(&format!("http://{a}")).unwrap()).collect(),
        }
    }

    pub fn auth_url(&self, path: &str, query: &str) -> Url {
        let mut url = self.auth.clone();
        url.set_path(path);
        if !query.is_empty() { url.set_query(Some(query)); }
        url
    }

    pub fn web_url(&self, host: &str, path: &str, query: &str) -> Result<Url, Error> {
        let mut url = self.service_url(host, path)?;
        if !query.is_empty() {
            url.set_query(Some(query));
        }
        Ok(url)
    }

    pub(crate) fn service_url(&self, host: &str, path: &str) -> Result<Url, Error> {
        #[cfg(test)]
        if self.loopback {
            if !self.loopback_extra.is_empty() {
                if let Ok(parsed) = Url::parse(&format!("{host}{path}")) {
                    if parsed.origin() == self.auth.origin()
                        || self.loopback_extra.iter().any(|u| u.origin() == parsed.origin())
                    {
                        return Ok(parsed);
                    }
                }
            }
            return Ok(self.auth_url(path, ""));
        }
        self.server_url(&format!("{host}{path}"))
    }

    pub fn server_url(&self, raw: &str) -> Result<Url, Error> {
        let url = Url::parse(raw).map_err(|_| Error::BlockedUrl)?;
        self.check(&url)?;
        Ok(url)
    }

    fn check(&self, url: &Url) -> Result<(), Error> {
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::BlockedUrl);
        }
        #[cfg(test)]
        if self.loopback {
            return if url.origin() == self.auth.origin()
                || self.loopback_extra.iter().any(|u| u.origin() == url.origin())
            {
                Ok(())
            } else {
                Err(Error::BlockedUrl)
            };
        }
        if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
            return Err(Error::BlockedUrl);
        }
        if is_zalo_domain(url) { Ok(()) } else { Err(Error::BlockedUrl) }
    }
}

// Kiem dia chi duoc tra thang cho HTTP connector, khong phan giai DNS hai lan.
struct PublicDns;

// Proxy do người quản trị chọn có thể nằm trong LAN. Ngoại lệ DNS chỉ dành cho host proxy.
struct ProxyDns(String);
impl Resolve for ProxyDns {
    fn resolve(&self,name:Name)->Resolving {
        if name.as_str()!=self.0 {return PublicDns.resolve(name);}
        Box::pin(async move {
            let ips:Vec<_>=tokio::net::lookup_host((name.as_str(),0)).await?.collect();
            Ok(Box::new(ips.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            a != 0 && a < 224 && !ip.is_private() && !ip.is_loopback() && !ip.is_link_local()
                && !ip.is_documentation() && !(a == 100 && (64..=127).contains(&b))
                && !(a == 192 && b == 0 && c == 0) && !(a == 198 && matches!(b, 18 | 19))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            a & 0xe000 == 0x2000 && a != 0x2002 && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
        }
    }
}

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let ips: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?
                .filter(|addr| public_ip(addr.ip())).collect();
            if ips.is_empty() { return Err(io::Error::other("DNS khong co dia chi cong khai").into()); }
            Ok(Box::new(ips.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    BlockedUrl,
    RedirectLimit,
    Client,
    Cookie,
    Timeout,
    Network,
    InvalidJson,
    TooLarge,
    Io,
}

impl Error {
    pub(crate) fn kind_str(self) -> &'static str {
        match self {
            Self::BlockedUrl => "blocked_url",
            Self::RedirectLimit => "redirect_limit",
            Self::Client => "client",
            Self::Cookie => "cookie",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::InvalidJson => "invalid_json",
            Self::TooLarge => "too_large",
            Self::Io => "io",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Loi reqwest co URL; chi xuat ma loi co dinh.
        f.write_str(match self {
            Self::BlockedUrl => "url_zalo_bi_chan",
            Self::RedirectLimit => "qua_nhieu_chuyen_huong",
            Self::Client => "khong_tao_duoc_khach_http",
            Self::Cookie => "cookie_zalo_khong_hop_le",
            Self::Timeout => "het_thoi_gian_cho_http",
            Self::Network => "loi_ket_noi_zalo",
            Self::InvalidJson => "phan_hoi_zalo_khong_phai_json",
            Self::TooLarge => "phan_hoi_zalo_qua_lon",
            Self::Io => "loi_ghi_tep_http",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailedError {
    pub error: Error,
    pub kind: &'static str,
    pub host: String,
}

fn host_of(url: &Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_owned(),
        _ => String::new(),
    }
}

fn detailed(error: Error, kind: &'static str, url: &Url) -> DetailedError {
    DetailedError { error, kind, host: host_of(url) }
}

pub(crate) fn classify_reqwest_error(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        return "timeout";
    }
    let mut current: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(src) = current {
        if let Some(io_err) = src.downcast_ref::<io::Error>() {
            match io_err.kind() {
                io::ErrorKind::TimedOut => return "timeout",
                io::ErrorKind::ConnectionRefused
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::NotConnected
                | io::ErrorKind::AddrNotAvailable => return "connect",
                _ => {}
            }
        }
        let msg = src.to_string().to_ascii_lowercase();
        if [
            "dns",
            "failed to lookup address",
            "lookup address information",
            "name or service not known",
            "nodename nor servname",
            "no such host",
            "temporary failure in name resolution",
            "getaddrinfo",
        ]
        .iter()
        .any(|needle| msg.contains(needle))
        {
            return "dns";
        }
        if [
            "tls",
            "ssl",
            "rustls",
            "webpki",
            "certificate",
            "handshake",
            "unknown issuer",
        ]
        .iter()
        .any(|needle| msg.contains(needle))
        {
            return "tls";
        }
        if [
            "connection refused",
            "connection reset",
            "network is unreachable",
            "no route to host",
            "host is unreachable",
            "tcp connect error",
        ]
        .iter()
        .any(|needle| msg.contains(needle))
        {
            return "connect";
        }
        current = src.source();
    }
    if err.is_connect() {
        "connect"
    } else if err.is_body() || err.is_decode() {
        "body"
    } else if err.is_redirect() {
        "redirect"
    } else if err.is_builder() {
        "builder"
    } else if err.is_request() {
        "request"
    } else {
        "network"
    }
}

pub struct ZaloHttp {
    client: Client,
    jar: Arc<Jar>,
    endpoints: ZaloEndpoints,
    session_cookie: Option<header::HeaderValue>,
    captured_cookies: Mutex<std::collections::BTreeMap<String, String>>,
    proxy_client: Mutex<Option<(String,Client)>>,
    user_agent:String,
}

pub(super) fn valid_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-'
                        | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
                )
        })
}

pub(super) fn valid_cookie_value(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| matches!(b, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e))
}

fn parse_set_cookie_pair(raw: &str) -> Option<(String, Option<String>)> {
    let mut parts = raw.split(';');
    let pair = parts.next()?.trim();
    let (name, value) = pair.split_once('=')?;
    let name = name.trim();
    let value = value.trim();
    if !valid_cookie_name(name) {
        return None;
    }
    let expired = parts.any(|attr| {
        attr.trim()
            .split_once('=')
            .is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("max-age")
                    && v.trim().parse::<i64>().is_ok_and(|n| n <= 0)
            })
    });
    if expired || value.is_empty() {
        return Some((name.to_owned(), None));
    }
    if valid_cookie_value(value) {
        Some((name.to_owned(), Some(value.to_owned())))
    } else {
        None
    }
}

fn set_cookie_domain(raw: &str) -> Option<&str> {
    for attr in raw.split(';').skip(1) {
        let trimmed = attr.trim();
        if trimmed.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("domain=")) {
            let domain = trimmed[7..].trim().trim_start_matches('.');
            if !domain.is_empty() {
                return Some(domain);
            }
        }
    }
    None
}

impl ZaloHttp {
    pub fn new(endpoints: ZaloEndpoints, user_agent: &str) -> Result<Self, Error> {
        #[cfg(test)]
        let https_only = !endpoints.loopback;
        #[cfg(not(test))]
        let https_only = true;
        let jar = Arc::new(Jar::default());
        let client = Client::builder().user_agent(user_agent).cookie_provider(jar.clone())
            .https_only(https_only).no_proxy().dns_resolver(Arc::new(PublicDns))
            .connect_timeout(Duration::from_secs(10)).timeout(CLIENT_BACKSTOP_TIMEOUT)
            .referer(false).redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never())
            .build().map_err(|_| Error::Client)?;
        Ok(Self {
            client,
            jar,
            endpoints,
            session_cookie: None,
            captured_cookies: Mutex::new(std::collections::BTreeMap::new()),
            proxy_client: Mutex::new(None),
            user_agent: user_agent.into(),
        })
    }

    async fn request_client_detailed(&self, url: &Url) -> Result<Client, DetailedError> {
        let active = self.endpoints.active_proxy();
        let Some(proxy) = active else {
            self.proxy_client.lock().unwrap().take();
            return Ok(self.client.clone());
        };
        // URL và redirect vẫn qua allowlist. Kiểm DNS đích cả khi CONNECT sẽ do proxy phân giải.
        #[cfg(test)]
        let check_dns = !self.endpoints.loopback;
        #[cfg(not(test))]
        let check_dns = true;
        if check_dns {
            let host = url
                .host_str()
                .ok_or_else(|| detailed(Error::BlockedUrl, Error::BlockedUrl.kind_str(), url))?;
            let addresses: Vec<_> = tokio::net::lookup_host((host, 443))
                .await
                .map_err(|_| detailed(Error::Network, "dns", url))?
                .collect();
            if addresses.is_empty() || addresses.iter().any(|addr| !public_ip(addr.ip())) {
                return Err(detailed(Error::BlockedUrl, Error::BlockedUrl.kind_str(), url));
            }
        }
        let mut cached = self.proxy_client.lock().unwrap();
        if let Some((key, client)) = &*cached {
            if key == &proxy {
                return Ok(client.clone());
            }
        }
        let client = proxy_client(&proxy, &self.user_agent, self.jar.clone())
            .map_err(|err| detailed(err, err.kind_str(), url))?;
        *cached = Some((proxy, client.clone()));
        Ok(client)
    }

    #[allow(dead_code)]
    async fn request_client(&self, url: &Url) -> Result<Client, Error> {
        self.request_client_detailed(url).await.map_err(|e| e.error)
    }

    pub fn session_cookie(&mut self, name: &str, value: &str) -> Result<(), Error> {
        if header::HeaderName::from_bytes(name.as_bytes()).is_err() || !valid_cookie_value(value) { return Err(Error::Cookie); }
        self.session_cookie = Some(format!("{name}={value}").parse().map_err(|_| Error::Cookie)?);
        Ok(())
    }

    pub fn session_cookie_header(&mut self, header_value: &str) -> Result<(), Error> {
        if header_value.contains(['\r', '\n']) {
            return Err(Error::Cookie);
        }
        let mut pairs = Vec::new();
        for part in header_value.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let Some((name, val)) = part.split_once('=') else {
                return Err(Error::Cookie);
            };
            let name = name.trim();
            let val = val.trim();
            if !valid_cookie_name(name) || !valid_cookie_value(val) {
                return Err(Error::Cookie);
            }
            pairs.push(format!("{name}={val}"));
        }
        if pairs.is_empty() {
            return Err(Error::Cookie);
        }
        self.session_cookie = Some(pairs.join("; ").parse().map_err(|_| Error::Cookie)?);
        Ok(())
    }

    pub fn captured_cookies(&self) -> std::collections::BTreeMap<String, String> {
        self.captured_cookies.lock().unwrap().clone()
    }

    pub fn apply_captured_cookies_to(&self, target: &Url) {
        if self.endpoints.check(target).is_err() {
            return;
        }
        let snapshot = self.captured_cookies.lock().unwrap().clone();
        let secure = if target.scheme() == "https" { "; Secure" } else { "" };
        for (name, value) in snapshot {
            if valid_cookie_name(&name) && valid_cookie_value(&value) {
                self.jar.add_cookie_str(&format!("{name}={value}; Path=/{secure}"), target);
            }
        }
    }

    fn record_set_cookies(&self, url: &Url, headers: &header::HeaderMap) {
        let mut updates = Vec::new();
        for value in headers.get_all(header::SET_COOKIE) {
            let Ok(raw) = value.to_str() else {
                continue;
            };
            let parsed = parse_set_cookie_pair(raw);
            if let Some(ref pair) = parsed {
                updates.push(pair.clone());
            }
            if is_zalo_domain(url) {
                if let Some(domain) = set_cookie_domain(raw) {
                    if let Ok(target) = Url::parse(&format!("https://{domain}/")) {
                        if is_zalo_domain(&target) {
                            self.jar.add_cookie_str(raw, &target);
                        }
                    }
                }
            }
            #[cfg(test)]
            if self.endpoints.loopback {
                if let Some((name, Some(val))) = &parsed {
                    if set_cookie_domain(raw).is_some_and(|d| d == "zalo.me" || d.ends_with(".zalo.me")) {
                        self.jar.add_cookie_str(&format!("{name}={val}; Path=/"), url);
                    }
                }
            }
        }
        if !updates.is_empty() {
            let mut guard = self.captured_cookies.lock().unwrap();
            for (name, val) in updates {
                match val {
                    Some(v) => {
                        if guard.len() < MAX_CAPTURED_COOKIES || guard.contains_key(&name) {
                            guard.insert(name, v);
                        }
                    }
                    None => {
                        guard.remove(&name);
                    }
                }
            }
        }
    }

    pub fn set_auth_cookie(&self, name: &str, value: &str) -> Result<(), Error> {
        if header::HeaderName::from_bytes(name.as_bytes()).is_err() || !valid_cookie_value(value) {
            return Err(Error::Cookie);
        }
        let secure = if self.endpoints.auth.scheme() == "https" { "; Secure" } else { "" };
        self.jar.add_cookie_str(&format!("{name}={value}; Path=/{secure}"), &self.endpoints.auth);
        Ok(())
    }

    pub async fn get_json(&self, url: Url, timeout: Duration) -> Result<(StatusCode, Value), Error> {
        self.get_json_with_options(url, timeout, None, true).await
    }

    pub async fn get_json_detailed(&self, url: Url, timeout: Duration) -> Result<(StatusCode, Value), DetailedError> {
        let host = host_of(&url);
        tokio::time::timeout(timeout, self.request_json_detailed(url, None, false, None, true))
            .await
            .map_err(|_| DetailedError { error: Error::Timeout, kind: "timeout", host })?
    }

    pub async fn get_bytes(&self, url: Url, timeout: Duration, max_bytes: usize) -> Result<(StatusCode, Vec<u8>), Error> {
        tokio::time::timeout(timeout, self.request_raw(url, None, None, true, max_bytes))
            .await
            .map_err(|_| Error::Timeout)?
    }

    pub async fn get_to_file(
        &self,
        url: Url,
        dest: &Path,
        timeout: Duration,
        max_bytes: u64,
    ) -> Result<(StatusCode, u64), Error> {
        tokio::time::timeout(timeout, self.request_to_file(url, dest, max_bytes))
            .await
            .map_err(|_| Error::Timeout)?
    }

    pub async fn get_json_with_options(&self, url: Url, timeout: Duration, user_agent: Option<&str>, send_origin: bool) -> Result<(StatusCode, Value), Error> {
        tokio::time::timeout(timeout, self.request_json(url, None, false, user_agent, send_origin)).await.map_err(|_| Error::Timeout)?
    }

    pub async fn poll_json(&self, url: Url, timeout: Duration) -> Result<(StatusCode, Value), Error> {
        tokio::time::timeout(timeout, self.request_json(url, None, true, None, true)).await.map_err(|_| Error::Timeout)?
    }

    pub async fn post_form(&self, url: Url, form: String, timeout: Duration) -> Result<(StatusCode, Value), Error> {
        self.post_body(url,"application/x-www-form-urlencoded".into(),form.into_bytes(),timeout).await
    }

    pub async fn post_form_detailed(&self, url: Url, form: String, timeout: Duration) -> Result<(StatusCode, Value), DetailedError> {
        let host = host_of(&url);
        tokio::time::timeout(
            timeout,
            self.request_json_detailed(
                url,
                Some(("application/x-www-form-urlencoded".into(), form.into_bytes())),
                false,
                None,
                true,
            ),
        )
        .await
        .map_err(|_| DetailedError { error: Error::Timeout, kind: "timeout", host })?
    }

    pub async fn post_body(&self,url:Url,content_type:String,body:Vec<u8>,timeout:Duration)->Result<(StatusCode,Value),Error>{
        self.post_body_with_options(url, content_type, body, timeout, None, true).await
    }

    pub async fn post_body_with_options(&self,url:Url,content_type:String,body:Vec<u8>,timeout:Duration,user_agent:Option<&str>,send_origin:bool)->Result<(StatusCode,Value),Error>{
        tokio::time::timeout(timeout,self.request_json(url,Some((content_type,body)),false,user_agent,send_origin)).await.map_err(|_|Error::Timeout)?
    }

    pub async fn get_text_with_headers(
        &self,
        url: Url,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<(StatusCode, String), Error> {
        let (status, bytes) = tokio::time::timeout(
            timeout,
            self.request_raw_detailed_with_headers(url, None, None, false, MAX_JSON, headers),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|e| e.error)?;
        Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
    }

    pub async fn get_status_with_headers(
        &self,
        url: Url,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<StatusCode, Error> {
        let reply = tokio::time::timeout(
            timeout,
            self.send_with_redirects_detailed(url, None, None, false, headers),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|e| e.error)?;
        Ok(reply.status())
    }

    pub async fn get_json_with_headers(
        &self,
        url: Url,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<(StatusCode, Value), Error> {
        tokio::time::timeout(
            timeout,
            self.request_json_detailed_with_headers(url, None, false, None, false, headers),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|e| e.error)
    }

    pub async fn post_form_with_headers(
        &self,
        url: Url,
        form: String,
        headers: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<(StatusCode, Value), Error> {
        tokio::time::timeout(
            timeout,
            self.request_json_detailed_with_headers(
                url,
                Some(("application/x-www-form-urlencoded".into(), form.into_bytes())),
                false,
                None,
                false,
                headers,
            ),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|e| e.error)
    }

    async fn send_with_redirects_detailed(
        &self,
        mut url: Url,
        form: Option<(String, Vec<u8>)>,
        user_agent: Option<&str>,
        send_origin: bool,
        extra_headers: &[(&str, &str)],
    ) -> Result<reqwest::Response, DetailedError> {
        let mut redirect_referer: Option<String> = None;
        let initial_id_referer = extra_headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("referer") && v.contains("id.zalo.me"));
        for hop in 0..=MAX_REDIRECTS {
            self.endpoints.check(&url).map_err(|e| detailed(e, e.kind_str(), &url))?;
            let client = self.request_client_detailed(&url).await?;
            let mut request = if let Some((content_type, body)) = &form {
                client.post(url.clone()).header(header::CONTENT_TYPE, content_type).body(body.clone())
            } else {
                client.get(url.clone())
            };
            if let Some(agent) = user_agent {
                let value = header::HeaderValue::from_str(agent)
                    .map_err(|_| detailed(Error::Client, Error::Client.kind_str(), &url))?;
                request = request.header(header::USER_AGENT, value);
            }
            for &(k, v) in extra_headers {
                if redirect_referer.is_some() && k.eq_ignore_ascii_case("referer") {
                    continue;
                }
                let name = header::HeaderName::from_bytes(k.to_ascii_lowercase().as_bytes())
                    .map_err(|_| detailed(Error::Client, Error::Client.kind_str(), &url))?;
                let val = header::HeaderValue::from_str(v)
                    .map_err(|_| detailed(Error::Client, Error::Client.kind_str(), &url))?;
                request = request.header(name, val);
            }
            if let Some(ref ref_val) = redirect_referer {
                request = request.header(header::REFERER, ref_val.as_str());
            }
            if send_origin
                && !url.path().contains("/api/voicecall/")
                && !extra_headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("origin"))
            {
                request = request.header(header::ORIGIN, "https://chat.zalo.me");
            }
            if let Some(cookie) = &self.session_cookie {
                request = request.header(header::COOKIE, cookie);
            }
            let reply = request.send().await.map_err(|e| {
                let kind = classify_reqwest_error(&e);
                let error = if e.is_timeout() { Error::Timeout } else { Error::Network };
                detailed(error, kind, &url)
            })?;
            self.record_set_cookies(&url, reply.headers());
            let status = reply.status();
            if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                if form.is_some() {
                    return Err(detailed(Error::BlockedUrl, Error::BlockedUrl.kind_str(), &url));
                }
                let location = reply
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| detailed(Error::BlockedUrl, Error::BlockedUrl.kind_str(), &url))?;
                if hop == MAX_REDIRECTS {
                    return Err(detailed(Error::RedirectLimit, Error::RedirectLimit.kind_str(), &url));
                }
                #[cfg(test)]
                let is_id_hop = url.host_str().is_some_and(|h| h == "id.zalo.me")
                    || initial_id_referer
                    || (self.endpoints.loopback && url.path().starts_with("/account"));
                #[cfg(not(test))]
                let is_id_hop = url.host_str().is_some_and(|h| h == "id.zalo.me") || initial_id_referer;
                if is_id_hop {
                    redirect_referer = Some("https://id.zalo.me/".to_owned());
                }
                url = url
                    .join(location)
                    .map_err(|_| detailed(Error::BlockedUrl, Error::BlockedUrl.kind_str(), &url))?;
                continue;
            }
            return Ok(reply);
        }
        unreachable!()
    }

    async fn send_with_redirects(
        &self,
        url: Url,
        form: Option<(String, Vec<u8>)>,
        user_agent: Option<&str>,
        send_origin: bool,
    ) -> Result<reqwest::Response, Error> {
        self.send_with_redirects_detailed(url, form, user_agent, send_origin, &[])
            .await
            .map_err(|e| e.error)
    }

    async fn request_raw_detailed_with_headers(
        &self,
        url: Url,
        form: Option<(String, Vec<u8>)>,
        user_agent: Option<&str>,
        send_origin: bool,
        max_bytes: usize,
        extra_headers: &[(&str, &str)],
    ) -> Result<(StatusCode, Vec<u8>), DetailedError> {
        let mut reply = self
            .send_with_redirects_detailed(url, form, user_agent, send_origin, extra_headers)
            .await?;
        let host = host_of(reply.url());
        let status = reply.status();
        if status != StatusCode::OK {
            return Ok((status, Vec::new()));
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|e| {
            let kind = classify_reqwest_error(&e);
            let error = if e.is_timeout() { Error::Timeout } else { Error::Network };
            DetailedError { error, kind, host: host.clone() }
        })? {
            if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
                return Err(DetailedError {
                    error: Error::TooLarge,
                    kind: Error::TooLarge.kind_str(),
                    host,
                });
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, bytes))
    }

    async fn request_raw_detailed(
        &self,
        url: Url,
        form: Option<(String, Vec<u8>)>,
        user_agent: Option<&str>,
        send_origin: bool,
        max_bytes: usize,
    ) -> Result<(StatusCode, Vec<u8>), DetailedError> {
        self.request_raw_detailed_with_headers(url, form, user_agent, send_origin, max_bytes, &[]).await
    }

    async fn request_raw(
        &self,
        url: Url,
        form: Option<(String, Vec<u8>)>,
        user_agent: Option<&str>,
        send_origin: bool,
        max_bytes: usize,
    ) -> Result<(StatusCode, Vec<u8>), Error> {
        self.request_raw_detailed(url, form, user_agent, send_origin, max_bytes)
            .await
            .map_err(|e| e.error)
    }

    async fn request_to_file(
        &self,
        url: Url,
        dest: &Path,
        max_bytes: u64,
    ) -> Result<(StatusCode, u64), Error> {
        struct PartialFileGuard<'a> {
            path: &'a Path,
            active: bool,
        }
        impl Drop for PartialFileGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let _ = std::fs::remove_file(self.path);
                }
            }
        }

        let mut reply = self.send_with_redirects(url, None, None, true).await?;
        let status = reply.status();
        if status != StatusCode::OK {
            return Ok((status, 0));
        }
        if reply.content_length().is_some_and(|len| len > max_bytes) {
            return Err(Error::TooLarge);
        }

        let mut opts = OpenOptions::new();
        opts.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(dest).map_err(|_| Error::Io)?;
        let mut guard = PartialFileGuard { path: dest, active: true };
        let mut writer = io::BufWriter::with_capacity(64 * 1024, file);
        let mut written: u64 = 0;

        loop {
            let chunk = match reply.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(e) => {
                    drop(writer);
                    return Err(if e.is_timeout() { Error::Timeout } else { Error::Network });
                }
            };
            if (chunk.len() as u64) > max_bytes.saturating_sub(written) {
                drop(writer);
                return Err(Error::TooLarge);
            }
            if writer.write_all(&chunk).is_err() {
                drop(writer);
                return Err(Error::Io);
            }
            written += chunk.len() as u64;
        }
        if writer.flush().is_err() {
            drop(writer);
            return Err(Error::Io);
        }
        drop(writer);
        guard.active = false;
        Ok((status, written))
    }

    async fn request_json_detailed_with_headers(
        &self,
        url: Url,
        form: Option<(String, Vec<u8>)>,
        allow_empty: bool,
        user_agent: Option<&str>,
        send_origin: bool,
        extra_headers: &[(&str, &str)],
    ) -> Result<(StatusCode, Value), DetailedError> {
        let fallback_host = host_of(&url);
        let (status, bytes) = self
            .request_raw_detailed_with_headers(url, form, user_agent, send_origin, MAX_JSON, extra_headers)
            .await?;
        if status != StatusCode::OK {
            return Ok((status, Value::Null));
        }
        let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        if allow_empty && raw.iter().all(u8::is_ascii_whitespace) {
            return Ok((status, Value::Null));
        }
        let data = serde_json::from_slice::<Value>(raw).map_err(|_| DetailedError {
            error: Error::InvalidJson,
            kind: Error::InvalidJson.kind_str(),
            host: fallback_host.clone(),
        })?;
        if !data.is_object() {
            return Err(DetailedError {
                error: Error::InvalidJson,
                kind: Error::InvalidJson.kind_str(),
                host: fallback_host,
            });
        }
        Ok((status, data))
    }

    async fn request_json_detailed(
        &self,
        url: Url,
        form: Option<(String, Vec<u8>)>,
        allow_empty: bool,
        user_agent: Option<&str>,
        send_origin: bool,
    ) -> Result<(StatusCode, Value), DetailedError> {
        self.request_json_detailed_with_headers(url, form, allow_empty, user_agent, send_origin, &[]).await
    }

    async fn request_json(&self, url: Url, form: Option<(String,Vec<u8>)>, allow_empty: bool, user_agent: Option<&str>, send_origin: bool) -> Result<(StatusCode, Value), Error> {
        self.request_json_detailed(url, form, allow_empty, user_agent, send_origin)
            .await
            .map_err(|e| e.error)
    }
}

fn proxy_client(proxy:&str,agent:&str,jar:Arc<Jar>)->Result<Client,Error> {
    let parsed=Url::parse(proxy).map_err(|_|Error::Client)?;
    let host=parsed.host_str().ok_or(Error::Client)?.to_owned();
    Client::builder().user_agent(agent).cookie_provider(jar).no_proxy()
        .proxy(reqwest::Proxy::all(proxy).map_err(|_|Error::Client)?)
        .dns_resolver(Arc::new(ProxyDns(host))).referer(false)
        .connect_timeout(Duration::from_secs(10)).timeout(CLIENT_BACKSTOP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never())
        .build().map_err(|_|Error::Client)
}

pub(crate) async fn test_proxy(proxy: &str, user_agent: &str) -> Value {
    let started = std::time::Instant::now();
    let client = match proxy_client(proxy, user_agent, Arc::new(Jar::default())) {
        Ok(client)=>client,Err(_)=>return serde_json::json!({"ok":false,"error":"khong_tao_duoc_khach_proxy"}),
    };
    let result=tokio::time::timeout(Duration::from_secs(8),client.get(AUTH).send()).await;
    match result {
        Ok(Ok(response))=>serde_json::json!({"ok":true,"status":response.status().as_u16(),"ms":started.elapsed().as_millis() as u64}),
        _=>serde_json::json!({"ok":false,"error":"khong_ket_noi_duoc_qua_proxy"}),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use axum::{extract::State, http::HeaderMap, response::Redirect, routing::get, Json, Router};
    use serde_json::json;
    use super::*;
    use crate::test_support::FakeZalo;

    const TIMEOUT: Duration = Duration::from_secs(2);

    #[test]
    fn captured_cookies_are_capped_and_client_backstop_exceeds_long_poll() {
        assert!(CLIENT_BACKSTOP_TIMEOUT > Duration::from_secs(3605));
        let http = ZaloHttp::new(ZaloEndpoints::default(), "fake-agent").unwrap();
        let url = Url::parse("https://wpa.zalo.me/").unwrap();
        let mut headers = header::HeaderMap::new();
        for n in 0_usize..(MAX_CAPTURED_COOKIES * 3) {
            let raw = format!("fake-cookie-{n}=v{n}; Path=/");
            headers.append(header::SET_COOKIE, header::HeaderValue::from_str(&raw).unwrap());
        }
        http.record_set_cookies(&url, &headers);
        let captured = http.captured_cookies();
        assert_eq!(captured.len(), MAX_CAPTURED_COOKIES);
        // Cookie đã có vẫn cập nhật được khi đã đạt trần.
        let mut update = header::HeaderMap::new();
        update.append(header::SET_COOKIE, header::HeaderValue::from_static("fake-cookie-0=moi; Path=/"));
        http.record_set_cookies(&url, &update);
        assert_eq!(http.captured_cookies().get("fake-cookie-0").map(String::as_str), Some("moi"));
        assert_eq!(http.captured_cookies().len(), MAX_CAPTURED_COOKIES);
    }

    #[test]
    fn production_policy_checks_scheme_host_port_and_resolved_ip() {
        let endpoints = ZaloEndpoints::default();
        assert!(endpoints.server_url("https://wpa.zalo.me/a").is_ok());
        assert!(endpoints.server_url("https://qr.zaloapp.com:443/a").is_ok());
        assert!(endpoints.server_url("https://img.zdn.vn/a").is_ok());
        assert!(endpoints.server_url("https://video-stal-6.dlmd.me/a").is_ok());
        assert!(endpoints.server_url("https://fg41.dlfl.vn/a").is_ok());
        for url in ["http://wpa.zalo.me/", "https://notzalo.me/", "https://zalo.me.example/",
                    "https://127.0.0.1/", "https://[::1]/", "https://localhost/",
                    "https://wpa.zalo.me:444/", "https://user:fake@wpa.zalo.me/", "file:///session.json"] {
            assert_eq!(endpoints.server_url(url), Err(Error::BlockedUrl), "{url}");
        }
        for ip in ["127.0.0.1", "192.168.1.3", "169.254.169.254", "100.100.100.200", "0.0.0.0",
                   "::1", "::ffff:127.0.0.1", "fc00::2", "fe80::1", "ff02::1"] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_ip("8.8.8.8".parse().unwrap()));
        assert!(public_ip("2606:4700::1".parse().unwrap()));
    }

    #[tokio::test]
    async fn follows_same_origin_without_leaking_cookie_to_another_origin() {
        let hits = Arc::new(AtomicUsize::new(0));
        let other = FakeZalo::spawn(Router::new().route("/", get(|State(hits): State<Arc<AtomicUsize>>| async move {
            hits.fetch_add(1, Ordering::Relaxed);
            Json(json!({}))
        })).with_state(hits.clone())).await;
        let foreign = format!("http://{}/", other.addr);
        let upstream = FakeZalo::spawn(Router::new()
            .route("/seed", get(|| async { ([(header::SET_COOKIE, "ticket=fake-ticket; Path=/")], Redirect::temporary("/check")) }))
            .route("/check", get(|headers: HeaderMap| async move {
                let cookie = headers.get(header::COOKIE).and_then(|h| h.to_str().ok()).unwrap_or("");
                Json(json!({"ticket":cookie.contains("ticket=fake-ticket"),"grant":cookie.contains("zpw_sek=fake-grant")}))
            }))
            .route("/go", get(move || async move { Redirect::temporary(&foreign) }))
            .route("/loop", get(|| async { Redirect::temporary("/loop") }))).await;
        let endpoints = ZaloEndpoints::loopback(upstream.addr);
        let first = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
        let second = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
        assert_eq!(first.get_json(endpoints.auth_url("/seed", ""), TIMEOUT).await.unwrap().1, json!({"ticket":true,"grant":false}));
        assert_eq!(second.get_json(endpoints.auth_url("/check", ""), TIMEOUT).await.unwrap().1, json!({"ticket":false,"grant":false}));
        assert_eq!(first.set_auth_cookie("zpw_sek", "fake-grant; Domain=example.net"), Err(Error::Cookie));
        first.set_auth_cookie("zpw_sek", "fake-grant").unwrap();
        assert_eq!(first.get_json(endpoints.auth_url("/check", ""), TIMEOUT).await.unwrap().1, json!({"ticket":true,"grant":true}));
        assert_eq!(first.get_json(endpoints.auth_url("/go", ""), TIMEOUT).await, Err(Error::BlockedUrl));
        assert_eq!(first.get_json(endpoints.auth_url("/loop", ""), TIMEOUT).await, Err(Error::RedirectLimit));
        assert_eq!(hits.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn proxy_activation_changes_existing_http_client_and_keeps_destination_policy() {
        use tokio::io::{AsyncReadExt,AsyncWriteExt};
        let root=crate::test_support::Fixture::new();
        let direct=FakeZalo::spawn(Router::new().route("/",get(||async{Json(json!({"via":"direct"}))}))).await;
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr=listener.local_addr().unwrap();
        let proxy=tokio::spawn(async move {
            for response in [
                &b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"via\":\"proxy\"}"[..],
                &b"HTTP/1.1 302 Found\r\nLocation: http://localhost/not-allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"[..],
            ] {
                let (mut stream,_)=listener.accept().await.unwrap();
                let mut bytes=Vec::new();
                while !bytes.windows(4).any(|b|b==b"\r\n\r\n") {
                    let mut part=[0;2048];let size=stream.read(&mut part).await.unwrap();assert!(size>0);bytes.extend_from_slice(&part[..size]);
                }
                let request=String::from_utf8(bytes).unwrap().to_ascii_lowercase();
                assert!(request.starts_with("get http://127.0.0.1:"));
                assert!(request.contains("proxy-authorization: basic "));
                stream.write_all(response).await.unwrap();
            }
        });
        let endpoints=ZaloEndpoints::loopback(direct.addr).with_proxy_store(root.0.join("proxy.json"));
        let http=ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap();
        assert_eq!(http.get_json(endpoints.auth_url("/",""),TIMEOUT).await.unwrap().1,json!({"via":"direct"}));
        let store=crate::proxy::ProxyStore::new(&root.0);
        let public=store.update(&json!({"action":"add","url":format!("http://fake-user:fake-proxy-secret@{addr}")})).unwrap();
        let id=public["items"][0]["id"].as_str().unwrap();
        store.update(&json!({"action":"activate","id":id})).unwrap();
        assert_eq!(http.get_json(Url::parse("http://localhost/blocked").unwrap(),TIMEOUT).await,Err(Error::BlockedUrl));
        assert_eq!(http.get_json(endpoints.auth_url("/",""),TIMEOUT).await.unwrap().1,json!({"via":"proxy"}));
        assert_eq!(http.get_json(endpoints.auth_url("/redirect",""),TIMEOUT).await,Err(Error::BlockedUrl));
        proxy.await.unwrap();
        store.update(&json!({"action":"deactivate"})).unwrap();
        assert_eq!(http.get_json(endpoints.auth_url("/",""),TIMEOUT).await.unwrap().1,json!({"via":"direct"}));
        store.update(&json!({"action":"activate","id":id})).unwrap();
        assert_eq!(http.get_json(endpoints.auth_url("/",""),TIMEOUT).await,Err(Error::Network));
    }

    #[tokio::test]
    async fn voicecall_path_overrides_user_agent_and_omits_origin_header() {
        let seen = Arc::new(Mutex::new(Vec::<(String, String, Option<String>)>::new()));
        let rec = seen.clone();
        let server = FakeZalo::spawn(Router::new().fallback(move |request: axum::extract::Request| {
            let rec = rec.clone();
            async move {
                let path = request.uri().path().to_owned();
                let ua = request.headers().get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
                let origin = request.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).map(str::to_owned);
                rec.lock().unwrap().push((path, ua, origin));
                Json(json!({"ok": true}))
            }
        })).await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let http = ZaloHttp::new(endpoints.clone(), "zalo-pc-qr/1.0").unwrap();
        http.get_json(endpoints.auth_url("/api/message/sms", ""), TIMEOUT).await.unwrap();
        http.get_json_with_options(endpoints.auth_url("/api/voicecall/answer", ""), TIMEOUT, Some("ZaloPC-win32-24v697"), false).await.unwrap();
        let captured = seen.lock().unwrap().clone();
        assert_eq!(captured[0], ("/api/message/sms".into(), "zalo-pc-qr/1.0".into(), Some("https://chat.zalo.me".into())));
        assert_eq!(captured[1], ("/api/voicecall/answer".into(), "ZaloPC-win32-24v697".into(), None));
    }

    #[tokio::test]
    async fn get_bytes_streams_binary_enforces_limit_and_returns_empty_on_non_200() {
        let server = FakeZalo::spawn(Router::new()
            .route("/ok", get(|| async { vec![1u8, 2, 3, 4, 5] }))
            .route("/redir", get(|| async { Redirect::temporary("/ok") }))
            .route("/err", get(|| async { StatusCode::NOT_FOUND }))).await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let http = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
        assert_eq!(http.get_bytes(endpoints.auth_url("/ok", ""), TIMEOUT, 16).await.unwrap(), (StatusCode::OK, vec![1, 2, 3, 4, 5]));
        assert_eq!(http.get_bytes(endpoints.auth_url("/redir", ""), TIMEOUT, 16).await.unwrap(), (StatusCode::OK, vec![1, 2, 3, 4, 5]));
        assert_eq!(http.get_bytes(endpoints.auth_url("/err", ""), TIMEOUT, 16).await.unwrap(), (StatusCode::NOT_FOUND, Vec::new()));
        assert_eq!(http.get_bytes(endpoints.auth_url("/ok", ""), TIMEOUT, 4).await, Err(Error::TooLarge));
    }

    #[tokio::test]
    async fn get_to_file_streams_to_disk_enforces_limit_and_cleans_on_error() {
        let root = crate::test_support::Fixture::new();
        let server = FakeZalo::spawn(Router::new()
            .route("/big", get(|| async { vec![0x5Au8; 100_000] }))
            .route("/redir", get(|| async { Redirect::temporary("/big") }))
            .route("/err", get(|| async { StatusCode::NOT_FOUND }))).await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let http = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();

        let big_path = root.0.join("big.bin");
        assert_eq!(
            http.get_to_file(endpoints.auth_url("/big", ""), &big_path, TIMEOUT, 200_000).await.unwrap(),
            (StatusCode::OK, 100_000)
        );
        assert_eq!(std::fs::read(&big_path).unwrap(), vec![0x5Au8; 100_000]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&big_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let redir_path = root.0.join("redir.bin");
        assert_eq!(
            http.get_to_file(endpoints.auth_url("/redir", ""), &redir_path, TIMEOUT, 200_000).await.unwrap(),
            (StatusCode::OK, 100_000)
        );
        assert_eq!(std::fs::read(&redir_path).unwrap(), vec![0x5Au8; 100_000]);

        let err_path = root.0.join("err.bin");
        assert_eq!(
            http.get_to_file(endpoints.auth_url("/err", ""), &err_path, TIMEOUT, 200_000).await.unwrap(),
            (StatusCode::NOT_FOUND, 0)
        );
        assert!(!err_path.exists());

        let too_big_path = root.0.join("too_big.bin");
        assert_eq!(
            http.get_to_file(endpoints.auth_url("/big", ""), &too_big_path, TIMEOUT, 50_000).await,
            Err(Error::TooLarge)
        );
        assert!(!too_big_path.exists());
    }

    #[tokio::test]
    async fn get_json_returns_timeout_on_slow_response() {
        let server = FakeZalo::spawn(Router::new().route("/slow", get(|| async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            Json(json!({"ok": true}))
        }))).await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let http = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
        assert_eq!(
            http.get_json(endpoints.auth_url("/slow", ""), Duration::from_millis(30)).await,
            Err(Error::Timeout)
        );
    }

    #[tokio::test]
    async fn get_json_detailed_classifies_connect_and_timeout_errors_without_leaking_query() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = listener.local_addr().unwrap();
        drop(listener);
        let endpoints = ZaloEndpoints::loopback_multi(dead_addr, &[]);
        let http = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
        let det = http
            .get_json_detailed(endpoints.auth_url("/api/test", "params=SECRET_PARAM"), TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(det.error, Error::Network);
        assert_eq!(det.kind, "connect");
        assert_eq!(det.host, dead_addr.to_string());
        assert!(!det.host.contains("SECRET_PARAM"));

        let slow = FakeZalo::spawn(Router::new().route("/slow", get(|| async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            Json(json!({"ok": true}))
        }))).await;
        let slow_endpoints = ZaloEndpoints::loopback(slow.addr);
        let slow_http = ZaloHttp::new(slow_endpoints.clone(), "fake-agent").unwrap();
        let det = slow_http
            .get_json_detailed(slow_endpoints.auth_url("/slow", ""), Duration::from_millis(30))
            .await
            .unwrap_err();
        assert_eq!(det.error, Error::Timeout);
        assert_eq!(det.kind, "timeout");
        assert_eq!(det.host, slow.addr.to_string());
    }

    #[test]
    fn loopback_multi_routes_known_extra_host_and_falls_back_unknown_to_auth() {
        let auth: std::net::SocketAddr = "127.0.0.1:41001".parse().unwrap();
        let extra: std::net::SocketAddr = "127.0.0.1:41002".parse().unwrap();
        let unknown: std::net::SocketAddr = "127.0.0.1:41003".parse().unwrap();
        let endpoints = ZaloEndpoints::loopback_multi(auth, &[extra]);

        let extra_url = endpoints.service_url(&format!("http://{extra}"), "/p").unwrap();
        assert_eq!(extra_url.origin(), Url::parse(&format!("http://{extra}")).unwrap().origin());
        assert_eq!(extra_url.path(), "/p");

        let fallback_url = endpoints.service_url("https://tt-convers-wpa.chat.zalo.me", "/p").unwrap();
        assert_eq!(fallback_url.origin(), Url::parse(&format!("http://{auth}")).unwrap().origin());
        assert_eq!(fallback_url.path(), "/p");

        assert_eq!(endpoints.server_url(&format!("http://{unknown}/p")), Err(Error::BlockedUrl));
    }

    #[test]
    fn session_cookie_header_accepts_multiple_cookies_and_rejects_invalid() {
        let mut http = ZaloHttp::new(ZaloEndpoints::default(), "fake-agent").unwrap();
        assert!(http
            .session_cookie_header("zpw_sek=fake-sek; zpsid=fake-sid; _zlang=vn")
            .is_ok());
        assert_eq!(
            http.session_cookie.as_ref().and_then(|v| v.to_str().ok()),
            Some("zpw_sek=fake-sek; zpsid=fake-sid; _zlang=vn")
        );
        assert!(http.session_cookie_header("ZPW.SEK_1-2=val1; zpsid=val2;").is_ok());
        assert_eq!(http.session_cookie_header(""), Err(Error::Cookie));
        assert_eq!(http.session_cookie_header("  ;  "), Err(Error::Cookie));
        assert_eq!(
            http.session_cookie_header("zpw_sek=abc\r\nX-Test: 1"),
            Err(Error::Cookie)
        );
        assert_eq!(
            http.session_cookie_header("zpw_sek=abc; zpsid=def\n"),
            Err(Error::Cookie)
        );
        assert_eq!(
            http.session_cookie_header("zpw_sek=abc; malformed"),
            Err(Error::Cookie)
        );
        assert_eq!(http.session_cookie_header("=abc"), Err(Error::Cookie));
        assert_eq!(http.session_cookie_header("zpw_sek="), Err(Error::Cookie));
        assert_eq!(http.session_cookie_header("bad name=abc"), Err(Error::Cookie));
    }

    #[tokio::test]
    async fn get_status_with_headers_sets_id_referer_captures_cookies_and_applies_within_endpoints() {
        let foreign_hits = Arc::new(AtomicUsize::new(0));
        let foreign = FakeZalo::spawn(
            Router::new()
                .route(
                    "/",
                    get(|State(hits): State<Arc<AtomicUsize>>| async move {
                        hits.fetch_add(1, Ordering::Relaxed);
                        Json(json!({}))
                    }),
                )
                .with_state(foreign_hits.clone()),
        )
        .await;

        let seen_referers = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let seen_ref_clone = seen_referers.clone();
        let chat = FakeZalo::spawn(
            Router::new()
                .route(
                    "/index.html",
                    get(move |headers: HeaderMap| {
                        let seen = seen_ref_clone.clone();
                        async move {
                            let refs: Vec<String> = headers
                                .get_all(header::REFERER)
                                .iter()
                                .filter_map(|v| v.to_str().ok())
                                .map(str::to_owned)
                                .collect();
                            seen.lock().unwrap().push(refs);
                            StatusCode::OK
                        }
                    }),
                )
                .route(
                    "/next",
                    get(|headers: HeaderMap| async move {
                        let cookie = headers
                            .get(header::COOKIE)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        Json(json!({
                            "zpsid": cookie.contains("zpsid=fake-zpsid"),
                            "zpw_sek": cookie.contains("zpw_sek=fake-sek"),
                        }))
                    }),
                ),
        )
        .await;

        let chat_index_url = format!("http://{}/index.html", chat.addr);
        let id = FakeZalo::spawn(Router::new().route(
            "/account/checksession",
            get(move || {
                let target = chat_index_url.clone();
                async move {
                    let mut headers = HeaderMap::new();
                    headers.append(
                        header::SET_COOKIE,
                        "zpsid=fake-zpsid; Domain=.zalo.me; Path=/".parse().unwrap(),
                    );
                    headers.append(
                        header::SET_COOKIE,
                        "zpw_sek=fake-sek; Domain=.zalo.me; Path=/; Secure".parse().unwrap(),
                    );
                    headers.insert(header::LOCATION, target.parse().unwrap());
                    (StatusCode::FOUND, headers)
                }
            }),
        ))
        .await;

        let endpoints = ZaloEndpoints::loopback_multi(id.addr, &[chat.addr]);
        let http = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();

        let check_url = endpoints
            .web_url(
                &format!("http://{}", id.addr),
                "/account/checksession",
                "continue=https%3A%2F%2Fchat.zalo.me%2F",
            )
            .unwrap();
        let status = http
            .get_status_with_headers(
                check_url,
                &[("Referer", "https://id.zalo.me/login"), ("Accept", "text/html")],
                TIMEOUT,
            )
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            *seen_referers.lock().unwrap(),
            vec![vec!["https://id.zalo.me/".to_owned()]]
        );

        let captured = http.captured_cookies();
        assert_eq!(captured.get("zpsid").map(String::as_str), Some("fake-zpsid"));
        assert_eq!(captured.get("zpw_sek").map(String::as_str), Some("fake-sek"));

        let next_url = endpoints
            .web_url(&format!("http://{}", chat.addr), "/next", "")
            .unwrap();
        http.apply_captured_cookies_to(&next_url);
        assert_eq!(
            http.get_json_with_headers(next_url, &[], TIMEOUT).await.unwrap().1,
            json!({"zpsid": true, "zpw_sek": true})
        );

        let evil_url = Url::parse("https://evil.example/").unwrap();
        http.apply_captured_cookies_to(&evil_url);
        assert!(reqwest::cookie::CookieStore::cookies(&*http.jar, &evil_url).is_none());

        let other_loopback = Url::parse("http://127.0.0.2/").unwrap();
        http.apply_captured_cookies_to(&other_loopback);
        assert!(reqwest::cookie::CookieStore::cookies(&*http.jar, &other_loopback).is_none());

        // Cổng lạ trên cùng 127.0.0.1: jar theo RFC 6265 gộp theo host (bỏ qua cổng),
        // nhưng mọi request tới foreign_url vẫn bị chặn bởi endpoints.check trước khi gửi.
        let foreign_url = Url::parse(&format!("http://{}/", foreign.addr)).unwrap();
        http.apply_captured_cookies_to(&foreign_url);
        assert_eq!(http.get_json(foreign_url, TIMEOUT).await, Err(Error::BlockedUrl));
        assert_eq!(foreign_hits.load(Ordering::Relaxed), 0);
    }
}
