use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{StatusCode, Url};
use serde_json::{Value, json};

use super::{crypto, http::{self, ZaloEndpoints, ZaloHttp}};

const QR_RENEWALS: usize = 3;
const CONFIRM_RECHECKS: usize = 3;
const CONFIRM_GAP: Duration = Duration::from_secs(2);

pub const WEB_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
pub const MAX_WEB_USER_AGENT_LEN: usize = 512;
pub const WEB_COMPUTER_NAME: &str = "Web";

pub fn sanitize_web_user_agent(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.len() <= MAX_WEB_USER_AGENT_LEN
        && trimmed.starts_with("Mozilla/5.0")
        && trimmed.bytes().all(|b| (0x20..=0x7E).contains(&b))
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum ClientKind {
    #[default]
    Web,
    Pc,
}

impl ClientKind {
    pub fn parse(name: &str) -> Option<Self> {
        match name { "web" => Some(Self::Web), "pc" => Some(Self::Pc), _ => None }
    }

    pub fn from_identity((kind, _): (i64, i64)) -> Self {
        if kind == 24 { Self::Pc } else { Self::Web }
    }

    pub fn name(self) -> &'static str {
        match self { Self::Web => "web", Self::Pc => "pc" }
    }

    pub fn identity(self) -> (i64, i64) {
        match self { Self::Web => (30, 695), Self::Pc => (24, 697) }
    }

    pub fn user_agent(self, identity: (i64, i64)) -> String {
        self.resolve_user_agent(identity, None)
    }

    pub fn resolve_user_agent(self, (kind, version): (i64, i64), custom: Option<&str>) -> String {
        match self {
            Self::Web => sanitize_web_user_agent(custom).unwrap_or_else(|| WEB_USER_AGENT.into()),
            Self::Pc => format!("ZaloPC-win32-{kind}v{version}"),
        }
    }

    pub fn default_computer_name(self) -> &'static str {
        match self {
            Self::Web => WEB_COMPUTER_NAME,
            Self::Pc => "ZaloPC",
        }
    }

    pub fn resolve_computer_name<'a>(self, saved: &'a str, fallback: &'a str) -> &'a str {
        match self {
            Self::Web => WEB_COMPUTER_NAME,
            Self::Pc if !saved.is_empty() => saved,
            Self::Pc if !fallback.is_empty() => fallback,
            Self::Pc => self.default_computer_name(),
        }
    }
}

pub fn new_device_id() -> Result<String, crypto::Error> {
    new_device_id_for(ClientKind::Web, ClientKind::Web.identity())
}

pub fn new_device_id_for_ua(user_agent: &str) -> Result<String, crypto::Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| crypto::Error::Random)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..],
        crypto::md5_hex(user_agent),
    ))
}

pub fn new_device_id_for(client: ClientKind, identity: (i64, i64)) -> Result<String, crypto::Error> {
    new_device_id_for_ua(&client.user_agent(identity))
}

pub fn device_id_matches_ua(device_id: &str, user_agent: &str) -> bool {
    let expected_suffix = crypto::md5_hex(user_agent);
    let Some(prefix) = device_id.strip_suffix(&expected_suffix) else {
        return false;
    };
    let Some(uuid) = prefix.strip_suffix('-') else {
        return false;
    };
    let bytes = uuid.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
}

pub fn device_id_matches_client(device_id: &str, client: ClientKind, identity: (i64, i64)) -> bool {
    device_id_matches_ua(device_id, &client.user_agent(identity))
}

pub struct LoginOptions {
    pub client: ClientKind,
    pub identity: (i64, i64),
    pub device_id: String,
    pub computer: String,
    pub logged_uid: Option<Value>,
    pub cookie_name: String,
    pub cipher_key: Option<Vec<u8>>,
    pub user_agent: String,
}

impl LoginOptions {
    pub fn effective_user_agent(&self) -> String {
        self.client.resolve_user_agent(
            self.identity,
            (!self.user_agent.is_empty()).then_some(self.user_agent.as_str()),
        )
    }
}

#[derive(Default)]
pub struct ServerFlags {
    pub known: bool,
    pub trusted: bool,
    pub self_generated: bool,
    pub logo: bool,
    pub detail: String,
}

impl ServerFlags {
    pub fn warning(&self) -> Option<&'static str> {
        if self.trusted {
            Some("Máy chủ yêu cầu QR thiết bị tin cậy. App vẫn thử ảnh QR do máy chủ cấp.")
        } else if self.self_generated {
            Some("Máy chủ bật self_g=1. App vẫn thử ảnh QR do máy chủ cấp.")
        } else {
            None
        }
    }
}

pub enum Progress {
    Flags(ServerFlags),
    Image { data_url: String, countdown: u64 },
    Scanned,
}

#[derive(Debug)]
pub enum Error {
    Expired,
    RateLimited(u64),
    Protocol(&'static str),
    Code(&'static str, Option<i64>),
    HttpStatus(&'static str, StatusCode),
    Http(http::Error),
    Crypto(crypto::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Expired => f.write_str("qr_het_han"),
            Self::RateLimited(_) => f.write_str("gioi_han_tao_qr"),
            Self::Protocol(code) => f.write_str(code),
            Self::Code(step, Some(code)) => write!(f, "{step}: error_code={code}"),
            Self::Code(step, None) => write!(f, "{step}: error_code_khong_hop_le"),
            Self::HttpStatus(step, status) => write!(f, "{step}: HTTP {}", status.as_u16()),
            Self::Http(error) => error.fmt(f),
            Self::Crypto(error) => error.fmt(f),
        }
    }
}

impl From<http::Error> for Error {
    fn from(error: http::Error) -> Self { Self::Http(error) }
}

impl From<crypto::Error> for Error {
    fn from(error: crypto::Error) -> Self { Self::Crypto(error) }
}

impl Error {
    pub fn is_auth_error(&self) -> bool {
        matches!(
            self,
            Self::HttpStatus(_, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
                | Self::Code(_, Some(600 | 102))
                | Self::Crypto(crypto::Error::Outer(Some(600 | 102)) | crypto::Error::Inner(Some(600 | 102)))
        )
    }
}

pub struct LoginResult {
    pub options: LoginOptions,
    pub grant: Value,
    pub config: serde_json::Map<String, Value>,
    pub web_cookies: std::collections::BTreeMap<String, String>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn text(value: &Value) -> Option<&str> { value.as_str().filter(|s| !s.is_empty()) }

fn positive(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok()).filter(|&n| n > 0)
}

fn code(payload: &Value) -> Option<i64> { payload["error_code"].as_i64() }

struct Ticket {
    image: String,
    scan: Url,
    confirm: Url,
    timeout: u64,
    attempts: u64,
}

impl Ticket {
    fn parse(endpoints: &ZaloEndpoints, data: &Value, previous: Option<&Self>) -> Result<Self, Error> {
        let scan = text(&data["chk_wait_scan"]).ok_or(Error::Protocol("qr_thieu_url_cho_quet"))?;
        let confirm = text(&data["chk_wait_cfirm"]).ok_or(Error::Protocol("qr_thieu_url_xac_nhan"))?;
        let scan = endpoints.server_url(scan)?;
        let confirm = endpoints.server_url(confirm)?;
        let image = if let Some(encoded) = text(&data["base64_qr"]) {
            let bytes = STANDARD.decode(encoded).map_err(|_| Error::Protocol("anh_qr_khong_hop_le"))?;
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err(Error::Protocol("anh_qr_khong_hop_le"));
            }
            format!("data:image/png;base64,{encoded}")
        } else {
            previous.ok_or(Error::Protocol("thieu_anh_qr"))?.image.clone()
        };
        // Chặn timeout/số lần thử bất thường từ phản hồi upstream.
        let timeout = positive(&data["qr_timeout"]).unwrap_or_else(|| previous.map_or(90, |qr| qr.timeout)).min(120);
        let attempts = positive(&data["qr_retry"]).unwrap_or_else(|| previous.map_or(1, |qr| qr.attempts)).min(10);
        Ok(Self { image, scan, confirm, timeout, attempts })
    }

    fn adopt(&mut self, endpoints: &ZaloEndpoints, data: &Value) -> Result<bool, Error> {
        if text(&data["chk_wait_scan"]).is_none() || text(&data["chk_wait_cfirm"]).is_none() {
            return Ok(false);
        }
        *self = Self::parse(endpoints, data, Some(self))?;
        Ok(true)
    }

    fn publish(&self, progress: &mut impl FnMut(Progress)) {
        progress(Progress::Image { data_url: self.image.clone(), countdown: self.timeout });
    }

    async fn poll(&self, http: &ZaloHttp, url: &Url) -> Result<Value, Error> {
        for _ in 0..self.attempts {
            match http.get_json(url.clone(), Duration::from_secs(self.timeout + 5)).await {
                Ok((StatusCode::OK, payload)) => return Ok(payload),
                Ok((StatusCode::REQUEST_TIMEOUT, _)) | Err(http::Error::Timeout) => continue,
                Ok((status, _)) => return Err(Error::HttpStatus("poll", status)),
                Err(error) => return Err(error.into()),
            }
        }
        Err(Error::Expired)
    }
}

struct Flow<'a> {
    http: ZaloHttp,
    endpoints: &'a ZaloEndpoints,
    options: &'a LoginOptions,
}

impl Flow<'_> {
    async fn request(&self, name: &'static str, path: &str, params: &[(&str, Value)], key: Option<&[u8]>,
                     timeout: u64) -> Result<(crypto::Envelope, Value), Error> {
        let envelope = crypto::envelope(name, params, self.options.identity,
            key.map(|k| (k, self.options.device_id.as_str(), now_ms())))?;
        let (status, payload) = self.http.get_json(self.endpoints.auth_url(path, &envelope.query), Duration::from_secs(timeout)).await?;
        if status != StatusCode::OK { return Err(Error::HttpStatus(name, status)); }
        Ok((envelope, payload))
    }

    async fn flags(&self) -> ServerFlags {
        let params = [("imei", json!(self.options.device_id)), ("computer_name", json!(self.options.computer)),
            ("sp_mtn", json!(-1)), ("bkt", json!(-1))];
        let data = match self.request("getserverinfo", "/api/login/getServerInfo", &params, None, 15).await
            .and_then(|(envelope, payload)| Ok(envelope.decode(&payload)?)) {
            Ok(data) if data.is_object() => data,
            Ok(_) => return ServerFlags { detail: "getServerInfo: thieu data".into(), ..ServerFlags::default() },
            Err(error) => return ServerFlags { detail: error.to_string(), ..ServerFlags::default() },
        };
        let node = &data["setttings"]["authen"]["trusted_device"];
        let parsed;
        let node = if let Some(value) = node.as_str() {
            parsed = serde_json::from_str(value).unwrap_or(Value::Null);
            &parsed
        } else { node };
        let flag = |key: &str| matches!(node[key].as_str(), Some("1" | "true" | "True"))
            || node[key] == true || node[key] == 1;
        ServerFlags { known: true, trusted: flag("qr_format_trust_device"), self_generated: flag("self_g"),
            logo: flag("logo_qr"), detail: if node.is_object() { String::new() } else { "thieu authen.trusted_device".into() } }
    }

    async fn ticket(&self) -> Result<Ticket, Error> {
        let uids: Vec<_> = self.options.logged_uid.iter().collect();
        let params = [("language", json!("vi")), ("client_time", json!(now_ms() / 1000)),
            ("imei", json!(self.options.device_id)), ("computer_name", json!(self.options.computer)),
            ("logged_uids", json!(uids)), ("self_g", json!(0)), ("qr_form", json!(0))];
        let key = self.options.cipher_key.as_deref();
        let request = |key| self.request("reqqr", "/api/login/reqqr", &params, key, 30);
        let (mut envelope, mut payload) = request(key).await?;
        if key.is_some() && code(&payload) == Some(19000) {
            (envelope, payload) = request(None).await?;
        }
        if code(&payload) != Some(0) {
            if let Ok(data) = envelope.data(&payload) {
                if let Some(wait) = data.get("time_left").filter(|value| !value.is_null()) {
                    let seconds = wait.as_f64().map_or(90, |ms| (ms / 1000.0).round_ties_even() as u64);
                    return Err(Error::RateLimited(seconds.saturating_add(5 - seconds % 5).max(20)));
                }
            }
            return Err(Error::Code("reqqr", code(&payload)));
        }
        Ticket::parse(self.endpoints, &envelope.decode(&payload)?, None)
    }

    async fn scan(&self, ticket: &mut Ticket, progress: &mut impl FnMut(Progress)) -> Result<(), Error> {
        for round in 0..=QR_RENEWALS {
            let payload = ticket.poll(&self.http, &ticket.scan).await?;
            let data = &payload["data"];
            match code(&payload) {
                Some(0) => {
                    let link = &data["link_data"];
                    if text(&link["enc_link_data"]).is_some() || text(&link["enc_link_hmac"]).is_some() {
                        return Err(Error::Protocol("qr_thiet_bi_tin_cay_chua_ho_tro"));
                    }
                    return Ok(());
                }
                Some(-20) => {
                    let has_renewal = text(&data["chk_wait_scan"]).is_some() && text(&data["chk_wait_cfirm"]).is_some();
                    if has_renewal {
                        if round == QR_RENEWALS {
                            return Err(Error::Expired);
                        }
                        if ticket.adopt(self.endpoints, data)? {
                            ticket.publish(progress);
                        }
                    } else {
                        return Ok(()); // Với QR cũ, bước xác nhận quyết định kết quả.
                    }
                }
                other => return Err(Error::Code("wait_scan", other)),
            }
        }
        unreachable!()
    }

    async fn confirm(&self, ticket: &mut Ticket, progress: &mut impl FnMut(Progress)) -> Result<Value, Error> {
        for attempt in 0..=CONFIRM_RECHECKS {
            let payload = ticket.poll(&self.http, &ticket.confirm).await?;
            match code(&payload) {
                Some(18012) if attempt < CONFIRM_RECHECKS => {
                    if ticket.adopt(self.endpoints, &payload["data"])? { ticket.publish(progress); }
                    tokio::time::sleep(CONFIRM_GAP).await;
                }
                Some(0) => {
                    let grant = &payload["data"];
                    if !["uid", "dkey"].iter().all(|&key| text(&grant[key]).is_some() || positive(&grant[key]).is_some()) {
                        return Err(Error::Protocol("confirm_thieu_uid_hoac_dkey"));
                    }
                    let cookie = text(&grant["zpw_sek"]).ok_or(Error::Protocol("confirm_thieu_zpw_sek"))?;
                    self.http.set_auth_cookie(&self.options.cookie_name, cookie)?;
                    return Ok(payload["data"].clone());
                }
                other => return Err(Error::Code("wait_confirm", other)),
            }
        }
        unreachable!()
    }

    async fn login_info(&self) -> Result<serde_json::Map<String, Value>, Error> {
        fetch_login_info(
            self.endpoints,
            &self.http,
            self.options.identity,
            &self.options.device_id,
            &self.options.computer,
            self.options.cipher_key.as_deref(),
        ).await
    }
}

pub async fn fetch_login_info(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    identity: (i64, i64),
    device_id: &str,
    computer: &str,
    cipher_key: Option<&[u8]>,
) -> Result<serde_json::Map<String, Value>, Error> {
    if ClientKind::from_identity(identity) == ClientKind::Web {
        return web::fetch_web_login_info(endpoints, http, identity, device_id, cipher_key).await;
    }
    let params = [
        ("imei", json!(device_id)),
        ("computer_name", json!(computer)),
        ("language", json!("vi")),
        ("ts", json!(now_ms())),
    ];
    let envelope = crypto::envelope(
        "getlogininfo",
        &params,
        identity,
        cipher_key.map(|k| (k, device_id, now_ms())),
    )?;
    let (status, payload) = http
        .get_json(endpoints.auth_url("/api/login/getLoginInfo", &envelope.query), Duration::from_secs(30))
        .await?;
    if status != StatusCode::OK {
        return Err(Error::HttpStatus("getlogininfo", status));
    }
    let mut data = envelope.decode(&payload)?;
    let data = data.as_object_mut().ok_or(Error::Protocol("getLoginInfo_thieu_data"))?;
    let mut config = data.remove("config").and_then(|value| value.as_object().cloned()).unwrap_or_default();
    config.extend(std::mem::take(data));
    Ok(config)
}

pub async fn login(endpoints: &ZaloEndpoints, options: LoginOptions,
                   mut progress: impl FnMut(Progress)) -> Result<LoginResult, Error> {
    if options.client == ClientKind::Web {
        return web::login(endpoints, options, progress).await;
    }
    let http = ZaloHttp::new(endpoints.clone(), &options.client.user_agent(options.identity))?;
    let flow = Flow { http, endpoints, options: &options };
    progress(Progress::Flags(flow.flags().await));
    let mut ticket = flow.ticket().await?;
    ticket.publish(&mut progress);
    flow.scan(&mut ticket, &mut progress).await?;
    progress(Progress::Scanned);
    let grant = flow.confirm(&mut ticket, &mut progress).await?;
    let config = flow.login_info().await?;
    Ok(LoginResult { options, grant, config, web_cookies: std::collections::BTreeMap::new() })
}

mod web;

#[cfg(test)]
mod tests;
