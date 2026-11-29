use std::{fmt, fs::OpenOptions, io::{self, Write}, net::IpAddr, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};

use reqwest::{cookie::Jar, dns::{Name, Resolve, Resolving}, header, Client, StatusCode, Url};
use serde_json::Value;

// protocol.py:34 (auth); media_view.py:13 (miền Zalo/ảnh/video).
const AUTH: &str = "https://wpa.zalo.me";
const ZALO_DOMAINS: &[&str] = &["zalo.me", "zaloapp.com", "zdn.vn", "zadn.vn", "zalocdn.com", "dlfl.vn", "dlmd.me"];
const MAX_REDIRECTS: usize = 5;
const MAX_JSON: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct ZaloEndpoints {
    auth: Url,
    proxy_store: Option<PathBuf>,
    #[cfg(test)]
    loopback: bool,
}

impl Default for ZaloEndpoints {
    fn default() -> Self {
        Self { auth: Url::parse(AUTH).unwrap(), proxy_store:None, #[cfg(test)] loopback: false }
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
        Self { auth: Url::parse(&format!("http://{addr}")).unwrap(), proxy_store:None, loopback: true }
    }

    pub fn auth_url(&self, path: &str, query: &str) -> Url {
        let mut url = self.auth.clone();
        url.set_path(path);
        if !query.is_empty() { url.set_query(Some(query)); }
        url
    }

    pub(crate) fn service_url(&self, host: &str, path: &str) -> Result<Url, Error> {
        #[cfg(test)]
        if self.loopback { return Ok(self.auth_url(path,"")); }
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
            return if url.origin() == self.auth.origin() { Ok(()) } else { Err(Error::BlockedUrl) };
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

#[derive(Debug, PartialEq, Eq)]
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

pub struct ZaloHttp {
    client: Client,
    jar: Arc<Jar>,
    endpoints: ZaloEndpoints,
    session_cookie: Option<header::HeaderValue>,
    proxy_client: Mutex<Option<(String,Client)>>,
    user_agent:String,
}

pub(super) fn valid_cookie_value(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| matches!(b, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e))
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
            .connect_timeout(Duration::from_secs(10))
            .referer(false).redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never())
            .build().map_err(|_| Error::Client)?;
        Ok(Self { client, jar, endpoints, session_cookie: None,proxy_client:Mutex::new(None),user_agent:user_agent.into() })
    }

    async fn request_client(&self,url:&Url)->Result<Client,Error> {
        let active=self.endpoints.active_proxy();
        let Some(proxy)=active else {self.proxy_client.lock().unwrap().take();return Ok(self.client.clone());};
        // URL và redirect vẫn qua allowlist. Kiểm DNS đích cả khi CONNECT sẽ do proxy phân giải.
        #[cfg(test)]
        let check_dns=!self.endpoints.loopback;
        #[cfg(not(test))]
        let check_dns=true;
        if check_dns {
            let host=url.host_str().ok_or(Error::BlockedUrl)?;
            let addresses:Vec<_>=tokio::net::lookup_host((host,443)).await.map_err(|_|Error::Network)?.collect();
            if addresses.is_empty()||addresses.iter().any(|addr|!public_ip(addr.ip())){return Err(Error::BlockedUrl);}
        }
        let mut cached=self.proxy_client.lock().unwrap();
        if let Some((key,client))=&*cached {if key==&proxy{return Ok(client.clone());}}
        let client=proxy_client(&proxy,&self.user_agent,self.jar.clone())?;
        *cached=Some((proxy,client.clone()));Ok(client)
    }

    pub fn session_cookie(&mut self, name: &str, value: &str) -> Result<(), Error> {
        if header::HeaderName::from_bytes(name.as_bytes()).is_err() || !valid_cookie_value(value) { return Err(Error::Cookie); }
        self.session_cookie = Some(format!("{name}={value}").parse().map_err(|_| Error::Cookie)?);
        Ok(())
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

    pub async fn post_body(&self,url:Url,content_type:String,body:Vec<u8>,timeout:Duration)->Result<(StatusCode,Value),Error>{
        self.post_body_with_options(url, content_type, body, timeout, None, true).await
    }

    pub async fn post_body_with_options(&self,url:Url,content_type:String,body:Vec<u8>,timeout:Duration,user_agent:Option<&str>,send_origin:bool)->Result<(StatusCode,Value),Error>{
        tokio::time::timeout(timeout,self.request_json(url,Some((content_type,body)),false,user_agent,send_origin)).await.map_err(|_|Error::Timeout)?
    }

    async fn send_with_redirects(
        &self,
        mut url: Url,
        form: Option<(String, Vec<u8>)>,
        user_agent: Option<&str>,
        send_origin: bool,
    ) -> Result<reqwest::Response, Error> {
        for hop in 0..=MAX_REDIRECTS {
            self.endpoints.check(&url)?;
            let client = self.request_client(&url).await?;
            let mut request = if let Some((content_type, body)) = &form {
                client.post(url.clone()).header(header::CONTENT_TYPE, content_type).body(body.clone())
            } else {
                client.get(url.clone())
            };
            if let Some(agent) = user_agent {
                let value = header::HeaderValue::from_str(agent).map_err(|_| Error::Client)?;
                request = request.header(header::USER_AGENT, value);
            }
            if send_origin && !url.path().contains("/api/voicecall/") {
                request = request.header(header::ORIGIN, "https://chat.zalo.me");
            }
            if let Some(cookie) = &self.session_cookie {
                request = request.header(header::COOKIE, cookie);
            }
            let reply = request
                .send()
                .await
                .map_err(|e| if e.is_timeout() { Error::Timeout } else { Error::Network })?;
            let status = reply.status();
            if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
                if form.is_some() {
                    return Err(Error::BlockedUrl);
                }
                let location = reply
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or(Error::BlockedUrl)?;
                if hop == MAX_REDIRECTS {
                    return Err(Error::RedirectLimit);
                }
                url = url.join(location).map_err(|_| Error::BlockedUrl)?;
                continue;
            }
            return Ok(reply);
        }
        unreachable!()
    }

    async fn request_raw(
        &self,
        url: Url,
        form: Option<(String, Vec<u8>)>,
        user_agent: Option<&str>,
        send_origin: bool,
        max_bytes: usize,
    ) -> Result<(StatusCode, Vec<u8>), Error> {
        let mut reply = self.send_with_redirects(url, form, user_agent, send_origin).await?;
        let status = reply.status();
        if status != StatusCode::OK {
            return Ok((status, Vec::new()));
        }

        let mut bytes = Vec::new();
        while let Some(chunk) = reply
            .chunk()
            .await
            .map_err(|e| if e.is_timeout() { Error::Timeout } else { Error::Network })?
        {
            if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
                return Err(Error::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, bytes))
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

    async fn request_json(&self, url: Url, form: Option<(String,Vec<u8>)>, allow_empty: bool, user_agent: Option<&str>, send_origin: bool) -> Result<(StatusCode, Value), Error> {
        let (status, bytes) = self.request_raw(url, form, user_agent, send_origin, MAX_JSON).await?;
        if status != StatusCode::OK { return Ok((status, Value::Null)); }
        let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        if allow_empty && raw.iter().all(u8::is_ascii_whitespace) { return Ok((status, Value::Null)); }
        let data = serde_json::from_slice::<Value>(raw).map_err(|_| Error::InvalidJson)?;
        if !data.is_object() { return Err(Error::InvalidJson); }
        Ok((status, data))
    }
}

fn proxy_client(proxy:&str,agent:&str,jar:Arc<Jar>)->Result<Client,Error> {
    let parsed=Url::parse(proxy).map_err(|_|Error::Client)?;
    let host=parsed.host_str().ok_or(Error::Client)?.to_owned();
    Client::builder().user_agent(agent).cookie_provider(jar).no_proxy()
        .proxy(reqwest::Proxy::all(proxy).map_err(|_|Error::Client)?)
        .dns_resolver(Arc::new(ProxyDns(host))).referer(false)
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never())
        .build().map_err(|_|Error::Client)
}

pub(crate) async fn test_proxy(proxy:&str)->Value {
    let started=std::time::Instant::now();
    let client=match proxy_client(proxy,super::qr_login::WEB_USER_AGENT,Arc::new(Jar::default())) {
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
}
