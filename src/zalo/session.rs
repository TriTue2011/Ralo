use std::{collections::BTreeMap, fs, io, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{http::{valid_cookie_name, valid_cookie_value}, qr_login::{ClientKind, LoginResult, ServerFlags}};
use crate::storage::write_private_atomic;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Session {
    pub device_id: String,
    computer: String,
    pub uid: Value,
    dkey: Value,
    pub phonenum: String,
    zpw_sek: String,
    zpw_kt: String,
    zpw_enk: String,
    service_map: Value,
    ws_endpoint: Value,
    poll_msg_urls: Vec<String>,
    poll_ctl_urls: Vec<String>,
    poll_msg_timeout: u64,
    poll_ctl_timeout: u64,
    trusted_device: Value,
    login_type: String,
    status: String,
    client: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    send2me_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    business_categories: Vec<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    uin: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    web_cookies: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    user_agent: String,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            device_id: String::new(), computer: String::new(), uid: json!(""), dkey: json!(""),
            phonenum: String::new(), zpw_sek: String::new(), zpw_kt: String::new(), zpw_enk: String::new(),
            service_map: json!({}), ws_endpoint: json!(""), poll_msg_urls: Vec::new(), poll_ctl_urls: Vec::new(),
            poll_msg_timeout: 30, poll_ctl_timeout: 30,
            trusted_device: json!({"self_g":false,"qr_format_trust_device":false,"logo_qr":true}),
            login_type: "qr".into(), status: "chua_dang_nhap".into(), client: String::new(),
            business_categories: Vec::new(), send2me_id: String::new(), uin: String::new(), web_cookies: BTreeMap::new(),
            user_agent: String::new(),
        }
    }
}

fn string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        _ => String::new(),
    }
}

fn urls(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten()
        .filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

fn poll_timeout(conf: Option<&Value>, key: &str) -> u64 {
    conf.and_then(|c| c.get(key)).and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .filter(|&n| n > 0).unwrap_or(30)
}

fn valid_uin(raw: &str) -> bool {
    let s = raw.trim();
    (5..=15).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_digit())
        && s.parse::<u64>().is_ok_and(|n| n > 0)
}

/// Tách mã UIN (5-15 chữ số) từ cookie `zpw_sek` dạng `<prefix>.<uin>.<tag>.<token>`.
pub fn extract_uin_from_zpw_sek(zpw_sek: &str) -> Option<String> {
    let mut parts = zpw_sek.trim().split('.');
    let prefix = parts.next()?;
    let uin = parts.next()?;
    let tag = parts.next()?;
    if !prefix.is_empty()
        && prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !tag.is_empty()
        && valid_uin(uin)
    {
        Some(uin.trim().to_owned())
    } else {
        None
    }
}

fn pick_valid_uin(v: Option<&Value>) -> Option<String> {
    let s = string(v?).trim().to_owned();
    valid_uin(&s).then_some(s)
}

fn extract_explicit_uin(map: &serde_json::Map<String, Value>) -> Option<String> {
    // Chỉ đọc trường `uin` tường minh; không dùng `uid`/`dkey` vì Ralo dùng `uid` 18 chữ số.
    pick_valid_uin(map.get("uin")).or_else(|| {
        ["account", "profile", "user"]
            .into_iter()
            .find_map(|k| pick_valid_uin(map.get(k).and_then(|sub| sub.get("uin"))))
    })
}

fn extract_service_map(config: &serde_json::Map<String, Value>) -> Option<Value> {
    let mut merged = serde_json::Map::new();
    for key in ["zpw_service_map", "zpw_service_map_new", "zpw_service_map_v3"] {
        if let Some(Value::Object(map)) = config.get(key) {
            for (k, v) in map {
                let has_url = v.as_str().is_some_and(|s| !s.trim().is_empty())
                    || v.as_array().is_some_and(|a| {
                        a.iter().any(|x| x.as_str().is_some_and(|s| !s.trim().is_empty()))
                    });
                if has_url {
                    merged.insert(k.clone(), v.clone());
                }
            }
        }
    }
    (!merged.is_empty()).then_some(Value::Object(merged))
}

// Chỉ giữ danh mục ngành công khai, không đưa cấu hình/khóa phiên ra WebUI.
fn extract_business_categories(config: &serde_json::Map<String, Value>) -> Option<Vec<Value>> {
    let categories = config.get("features")?.get("ba_config")?.get("extra")?.get("cate_shop")?.as_array()?;
    Some(categories.iter().filter_map(|category| {
        let id = category.get("id").filter(|id| id.is_number()
            || id.as_str().is_some_and(|id| !id.trim().is_empty()))?;
        let vi = category.get("vi")?.as_str()?.trim();
        if vi.is_empty() || vi.starts_with("STR_") { return None; }
        Some(json!({"id": id, "vi": vi}))
    }).collect())
}

impl Session {
    pub fn from_login(result: LoginResult, flags: Option<&ServerFlags>) -> Self {
        let saved_ua = match result.options.client {
            ClientKind::Web => result.options.effective_user_agent(),
            ClientKind::Pc => String::new(),
        };
        let LoginResult { options, grant, config, web_cookies } = result;
        let conf = config.get("zpw_conf");
        let zpw_sek = string(&grant["zpw_sek"]);
        let uin = extract_explicit_uin(&config)
            .or_else(|| grant.as_object().and_then(extract_explicit_uin))
            .or_else(|| extract_uin_from_zpw_sek(&zpw_sek))
            .unwrap_or_default();
        let filtered_web_cookies = web_cookies
            .into_iter()
            .filter(|(k, v)| k != &options.cookie_name && valid_cookie_name(k) && valid_cookie_value(v))
            .collect();
        let mut session = Self {
            device_id: options.device_id, computer: options.computer,
            uid: grant["uid"].clone(), dkey: grant["dkey"].clone(), phonenum: string(&grant["profile"]["phonenum"]),
            zpw_sek, zpw_kt: string(&grant["zpw_kt"]),
            zpw_enk: config.get("zpw_enk").map(string).unwrap_or_default(),
            poll_msg_urls: urls(config.get("zpw_chts_new")), poll_ctl_urls: urls(config.get("zpw_ctrs_new")),
            poll_msg_timeout: poll_timeout(conf, "lp_msg_timeout"), poll_ctl_timeout: poll_timeout(conf, "lp_ctl_timeout"),
            status: "da_dang_nhap".into(), client: options.client.name().into(),
            business_categories: extract_business_categories(&config).unwrap_or_default(),
            send2me_id: config.get("send2me_id").map(string).unwrap_or_default(), uin,
            web_cookies: filtered_web_cookies, user_agent: saved_ua, ..Self::default()
        };
        if let Some(map) = extract_service_map(&config) {
            session.service_map = map;
        }
        if let Some(ws) = config.get("zpw_ws").filter(|v| v.is_string() || v.is_array()) {
            session.ws_endpoint = ws.clone();
        }
        if let Some(flags) = flags.filter(|flags| flags.known) {
            session.trusted_device = json!({"self_g": flags.self_generated,
                "qr_format_trust_device": flags.trusted, "logo_qr": flags.logo});
        }
        session
    }

    pub fn client(&self) -> Option<ClientKind> { ClientKind::parse(&self.client) }

    pub fn uid_text(&self) -> String { string(&self.uid) }

    /// Trả về UIN (mã số tài khoản Zalo 5-15 chữ số) từ trường đã lưu hoặc cookie `zpw_sek`.
    pub fn uin_text(&self) -> String {
        if !self.uin.is_empty() {
            self.uin.clone()
        } else {
            extract_uin_from_zpw_sek(&self.zpw_sek).unwrap_or_default()
        }
    }

    pub fn cookie(&self) -> &str { &self.zpw_sek }
    pub fn cookie_header(&self, cookie_name: &str) -> String {
        let mut parts = Vec::with_capacity(1 + self.web_cookies.len());
        parts.push(format!("{cookie_name}={}", self.zpw_sek));
        for (k, v) in &self.web_cookies {
            if k != cookie_name && valid_cookie_name(k) && valid_cookie_value(v) {
                parts.push(format!("{k}={v}"));
            }
        }
        parts.join("; ")
    }
    pub fn encryption_key(&self) -> &str { &self.zpw_enk }
    /// Dấu vân tay ngắn (64-bit hex từ SHA-256 của `zpw_sek` + `zpw_enk`) phân tách bộ nhớ đệm
    /// theo phiên khi cùng `uid` và `device_id` đăng nhập lại (QR) mà không lưu bí mật thô trong khoá cache.
    pub fn session_fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(self.zpw_sek.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.zpw_enk.as_bytes());
        let hex = format!("{:x}", hasher.finalize());
        hex[..16].to_owned()
    }
    pub fn computer_name(&self) -> &str { &self.computer }
    pub fn business_categories(&self) -> &[Value] { &self.business_categories }
    pub fn send2me_id(&self) -> &str { &self.send2me_id }
    pub fn saved_user_agent(&self) -> Option<&str> {
        (!self.user_agent.is_empty()).then_some(self.user_agent.as_str())
    }

    pub fn user_agent(&self, identity: (i64, i64)) -> String {
        let client = self
            .client()
            .unwrap_or_else(|| ClientKind::from_identity(identity));
        client.resolve_user_agent(identity, self.saved_user_agent())
    }
    pub fn apply_login_info(&mut self, config: &serde_json::Map<String, Value>) -> bool {
        if let Some(categories) = extract_business_categories(config) {
            self.business_categories = categories;
        }
        let conf = config.get("zpw_conf");
        let msg_urls = urls(config.get("zpw_chts_new"));
        if !msg_urls.is_empty() {
            self.poll_msg_urls = msg_urls;
        }
        let ctl_urls = urls(config.get("zpw_ctrs_new"));
        if !ctl_urls.is_empty() {
            self.poll_ctl_urls = ctl_urls;
        }
        if conf.and_then(|c| c.get("lp_msg_timeout")).is_some() {
            self.poll_msg_timeout = poll_timeout(conf, "lp_msg_timeout");
        }
        if conf.and_then(|c| c.get("lp_ctl_timeout")).is_some() {
            self.poll_ctl_timeout = poll_timeout(conf, "lp_ctl_timeout");
        }
        if let Some(enk) = config.get("zpw_enk").map(string).filter(|s| !s.is_empty()) {
            self.zpw_enk = enk;
        }
        if let Some(dkey) = config.get("dkey").filter(|v| !v.is_null() && *v != "") {
            self.dkey = dkey.clone();
        }
        if let Some(s2m) = config.get("send2me_id").map(string).filter(|s| !s.is_empty()) {
            self.send2me_id = s2m;
        }
        if let Some(map) = extract_service_map(config) {
            self.service_map = map;
        }
        if let Some(ws) = config.get("zpw_ws").filter(|v| v.as_str().is_some_and(|s| !s.is_empty()) || !urls(Some(*v)).is_empty()) {
            self.ws_endpoint = ws.clone();
        }
        if let Some(u) = extract_explicit_uin(config) {
            self.uin = u;
        } else if self.uin.is_empty() {
            if let Some(u) = extract_uin_from_zpw_sek(&self.zpw_sek) {
                self.uin = u;
            }
        }
        !self.poll_msg_urls.is_empty() || !self.poll_ctl_urls.is_empty()
    }

    /// Chỉ cập nhật danh mục ngành từ phản hồi `getLoginInfo`, giữ nguyên URL và khóa phiên.
    pub fn apply_business_categories(&mut self, config: &serde_json::Map<String, Value>) -> bool {
        let Some(categories) = extract_business_categories(config) else {
            return false;
        };
        self.business_categories = categories;
        !self.business_categories.is_empty()
    }
    pub(crate) fn service(&self,name:&str)->Option<&str>{
        self.service_map[name].as_str().or_else(||self.service_map[name].as_array()?.first()?.as_str())
    }
    pub(crate) fn service_urls(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut push_unique = |s: &str| {
            let trimmed = s.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing.as_str() == trimmed) {
                out.push(trimmed.to_owned());
            }
        };
        match self.service_map.get(name) {
            Some(Value::String(s)) => push_unique(s),
            Some(Value::Array(arr)) => {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        push_unique(s);
                    }
                }
            }
            _ => {}
        }
        out
    }
    pub fn ws_urls(&self) -> Vec<String> {
        if let Some(url) = self.ws_endpoint.as_str().filter(|u| !u.is_empty()) { vec![url.into()] }
        else { urls(Some(&self.ws_endpoint)) }
    }
    pub fn poll(&self, channel: super::cursor::Channel) -> (&[String], u64) {
        match channel { super::cursor::Channel::Msg => (&self.poll_msg_urls,self.poll_msg_timeout), super::cursor::Channel::Ctrl => (&self.poll_ctl_urls,self.poll_ctl_timeout) }
    }
}

pub struct SessionStore(PathBuf);

impl SessionStore {
    pub fn new(data_dir: &Path) -> Self { Self(data_dir.join("session.json")) }

    pub fn load(&self) -> Option<Session> {
        let session: Session = serde_json::from_slice(&fs::read(&self.0).ok()?).ok()?;
        // Đọc lỗi không đổi nội dung tệp. Giữ lại để chủ kho có thể khôi phục.
        valid_cookie_value(&session.zpw_sek).then_some(session)
    }

    pub fn save(&self, session: &Session) -> io::Result<()> {
        write_private_atomic(&self.0, &serde_json::to_vec_pretty(session)?)
    }

    pub fn clear(&self) -> io::Result<()> {
        match fs::remove_file(&self.0) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::Fixture, zalo::qr_login::LoginOptions};

    #[test]
    fn business_categories_follow_login_refresh_and_private_round_trip() {
        let result = LoginResult {
            options: LoginOptions { client: ClientKind::Pc, identity: (24, 697), device_id: "fake-device".into(),
                computer: "fake-computer".into(), logged_uid: None, cookie_name: "zpw_sek".into(), cipher_key: None,
                user_agent: String::new() },
            grant: json!({"uid":"fake-owner", "zpw_sek":"fake-cookie"}),
            config: json!({"features":{"secret":"fake-secret", "ba_config":{"extra":{"cate_shop":[
                {"id":42,"vi":"Mua sắm & Bán lẻ","secret":"fake-hidden"},
                {"id":43,"vi":"STR_UNKNOWN"}, {"id":44,"vi":" "}, {"vi":"Thiếu mã"}
            ]}}}}).as_object().unwrap().clone(),
            web_cookies: BTreeMap::new(),
        };
        let session = Session::from_login(result, None);
        let expected = vec![json!({"id":42,"vi":"Mua sắm & Bán lẻ"})];
        assert_eq!(session.business_categories(), expected.as_slice());
        let dir = Fixture::new();
        let store = SessionStore::new(&dir.0);
        store.save(&session).unwrap();
        let mut restored = store.load().unwrap();
        assert_eq!(restored.business_categories(), expected.as_slice());
        restored.apply_login_info(&serde_json::Map::new());
        assert_eq!(restored.business_categories(), expected.as_slice());
        let update = json!({"features":{"ba_config":{"extra":{"cate_shop":[{"id":"45","vi":"Ngành mới"}]}}}});
        restored.apply_login_info(update.as_object().unwrap());
        assert_eq!(restored.business_categories(), &[json!({"id":"45","vi":"Ngành mới"})]);
        let clear = json!({"features":{"ba_config":{"extra":{"cate_shop":[]}}}});
        restored.apply_login_info(clear.as_object().unwrap());
        assert!(restored.business_categories().is_empty());
        let with_urls = json!({
            "zpw_enk": "other-key",
            "zpw_chts_new": ["https://other.invalid/msg"],
            "features": {"ba_config": {"extra": {"cate_shop": [{"id": 46, "vi": "Ngành riêng"}]}}}
        });
        assert!(restored.apply_business_categories(with_urls.as_object().unwrap()));
        assert_eq!(restored.business_categories(), &[json!({"id": 46, "vi": "Ngành riêng"})]);
        assert!(restored.encryption_key().is_empty());
        assert!(restored.poll(crate::zalo::cursor::Channel::Msg).0.is_empty());
        assert!(Session::default().business_categories().is_empty());
    }

    #[test]
    fn matches_python_schema_and_round_trips_private_file() {
        let dir = Fixture::new();
        let store = SessionStore::new(&dir.0);
        let result = LoginResult {
            options: LoginOptions { client: ClientKind::Pc, identity: (24, 697), device_id: "fake-device".into(),
                computer: "fake-computer".into(), logged_uid: None, cookie_name: "zpw_sek".into(), cipher_key: None,
                user_agent: String::new() },
            grant: json!({"uid":123,"dkey":"fake-key","profile":{"phonenum":"fake-phone"},
                "zpw_sek":"fake-cookie","zpw_kt":"fake-refresh"}),
            config: json!({"zpw_enk":"fake-aes","zpw_service_map_new":{"fake":["https://example.invalid"]},
                "zpw_ws":["wss://example.invalid/ws"], "zpw_chts_new":["https://example.invalid/msg"],
                "zpw_ctrs_new":["https://example.invalid/ctl"], "zpw_conf":{"lp_msg_timeout":"15","lp_ctl_timeout":-1}})
                .as_object().unwrap().clone(),
            web_cookies: BTreeMap::new(),
        };
        store.save(&Session::from_login(result, None)).unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&store.0).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let expected = json!({"device_id":"fake-device","computer":"fake-computer","uid":123,"dkey":"fake-key",
            "phonenum":"fake-phone","zpw_sek":"fake-cookie","zpw_kt":"fake-refresh","zpw_enk":"fake-aes",
            "service_map":{"fake":["https://example.invalid"]},"ws_endpoint":["wss://example.invalid/ws"],
            "poll_msg_urls":["https://example.invalid/msg"],"poll_ctl_urls":["https://example.invalid/ctl"],
            "poll_msg_timeout":15,"poll_ctl_timeout":30,"trusted_device":{"self_g":false,"qr_format_trust_device":false,"logo_qr":true},
            "login_type":"qr","status":"da_dang_nhap","client":"pc"});
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&store.0).unwrap()).unwrap(), expected);
        let restored = store.load().unwrap();
        assert_eq!(restored.uid_text(), "123");
        assert_eq!(restored.client().unwrap().name(), "pc");
        assert_eq!(serde_json::to_value(restored).unwrap(), expected);
        store.clear().unwrap();
        store.clear().unwrap();
        assert!(store.load().is_none());
    }

    #[test]
    fn restores_legacy_file_and_leaves_corrupt_file_untouched() {
        let dir = Fixture::new();
        let store = SessionStore::new(&dir.0);
        write_private_atomic(&store.0, br#"{"zpw_sek":"fake-legacy","uid":"fake-uid"}"#).unwrap();
        let live = store.load().unwrap();
        assert!(live.client().is_none());
        let bad = br#"{"zpw_sek":"fake"#;
        write_private_atomic(&store.0, bad).unwrap();
        assert!(store.load().is_none());
        assert_eq!(fs::read(&store.0).unwrap(), bad);
        assert_eq!(live.uid_text(), "fake-uid");
    }

    #[test]
    fn apply_login_info_updates_poll_urls_ws_and_enk_without_wiping_non_empty() {
        let mut session: Session = serde_json::from_value(json!({
            "uid": "u1", "zpw_sek": "fake-cookie", "client": "pc"
        })).unwrap();
        let empty = serde_json::Map::new();
        assert!(!session.apply_login_info(&empty));

        let info = json!({
            "zpw_enk": "new-enk",
            "zpw_chts_new": ["https://msg.zalo.me/99100"],
            "zpw_ctrs_new": ["https://ctrl.zalo.me/99101"],
            "zpw_ws": ["wss://ws1-msg.chat.zalo.me/ws"],
            "zpw_conf": {"lp_msg_timeout": 45, "lp_ctl_timeout": 25}
        }).as_object().unwrap().clone();
        assert!(session.apply_login_info(&info));
        assert_eq!(session.encryption_key(), "new-enk");
        assert_eq!(session.poll(super::super::cursor::Channel::Msg), (&["https://msg.zalo.me/99100".into()][..], 45));
        assert_eq!(session.poll(super::super::cursor::Channel::Ctrl), (&["https://ctrl.zalo.me/99101".into()][..], 25));
        assert_eq!(session.ws_urls(), vec!["wss://ws1-msg.chat.zalo.me/ws".to_owned()]);
    }

    #[test]
    fn apply_login_info_ignores_empty_ws_and_service_map() {
        let mut session: Session = serde_json::from_value(json!({
            "uid": "u1", "zpw_sek": "fake-cookie", "client": "pc"
        })).unwrap();
        let initial = json!({
            "zpw_service_map_new": {"chat": ["https://chat.zalo.me"]},
            "zpw_ws": ["wss://ws1-msg.chat.zalo.me/ws"]
        }).as_object().unwrap().clone();
        session.apply_login_info(&initial);
        assert_eq!(session.service("chat"), Some("https://chat.zalo.me"));
        assert_eq!(session.ws_urls(), vec!["wss://ws1-msg.chat.zalo.me/ws".to_owned()]);

        let empty_updates = json!({
            "zpw_ws": [],
            "zpw_service_map_new": {}
        }).as_object().unwrap().clone();
        session.apply_login_info(&empty_updates);
        assert_eq!(session.service("chat"), Some("https://chat.zalo.me"));
        assert_eq!(session.ws_urls(), vec!["wss://ws1-msg.chat.zalo.me/ws".to_owned()]);
    }

    #[test]
    fn extract_uin_from_zpw_sek_parses_cookie_and_rejects_invalid() {
        assert_eq!(
            extract_uin_from_zpw_sek("K5cT.900000311.a0.tok123"),
            Some("900000311".into())
        );
        assert_eq!(extract_uin_from_zpw_sek("fake-cookie"), None);
        assert_eq!(extract_uin_from_zpw_sek("a.1.b"), None);
        assert_eq!(extract_uin_from_zpw_sek("a.0.b"), None);
        assert_eq!(extract_uin_from_zpw_sek(""), None);
    }

    #[test]
    fn from_login_prefers_explicit_uin_and_falls_back_to_zpw_sek() {
        let mk = |grant: Value, cfg: Value| LoginResult {
            options: LoginOptions {
                client: ClientKind::Pc,
                identity: (24, 697),
                device_id: "dev-1".into(),
                computer: "pc-1".into(),
                logged_uid: None,
                cookie_name: "zpw_sek".into(),
                cipher_key: None,
                user_agent: String::new(),
            },
            grant,
            config: cfg.as_object().unwrap().clone(),
            web_cookies: BTreeMap::new(),
        };

        let s_cfg = Session::from_login(
            mk(
                json!({"uid": "900000000000001393", "uin": 111222333, "zpw_sek": "K5cT.900000311.a0.tok"}),
                json!({"uin": "222333444"}),
            ),
            None,
        );
        assert_eq!(s_cfg.uin_text(), "222333444");

        let s_grant = Session::from_login(
            mk(
                json!({"uid": "900000000000001393", "profile": {"uin": 555666777}, "zpw_sek": "K5cT.900000311.a0.tok"}),
                json!({}),
            ),
            None,
        );
        assert_eq!(s_grant.uin_text(), "555666777");

        let s_cookie = Session::from_login(
            mk(
                json!({"uid": "900000000000001393", "zpw_sek": "K5cT.900000311.a0.tok"}),
                json!({}),
            ),
            None,
        );
        assert_eq!(s_cookie.uin_text(), "900000311");
    }

    #[test]
    fn apply_login_info_updates_uin_and_legacy_session_resolves_from_zpw_sek() {
        let legacy: Session = serde_json::from_value(json!({
            "uid": "900000000000001393",
            "zpw_sek": "K5cT.900000311.a0.tok123",
            "client": "pc"
        }))
        .unwrap();
        assert_eq!(legacy.uin_text(), "900000311");

        let mut updated = legacy.clone();
        let info = json!({"account": {"uin": "987654321"}})
            .as_object()
            .unwrap()
            .clone();
        updated.apply_login_info(&info);
        assert_eq!(updated.uin_text(), "987654321");

        let mut inferred = legacy;
        let empty = serde_json::Map::new();
        inferred.apply_login_info(&empty);
        assert_eq!(inferred.uin_text(), "900000311");
    }

    #[test]
    fn from_login_and_apply_login_info_merge_service_map_v3_and_ignore_empty() {
        let mk = |cfg: Value| LoginResult {
            options: LoginOptions {
                client: ClientKind::Pc,
                identity: (24, 697),
                device_id: "dev-1".into(),
                computer: "pc-1".into(),
                logged_uid: None,
                cookie_name: "zpw_sek".into(),
                cipher_key: None,
                user_agent: String::new(),
            },
            grant: json!({"uid": "100", "zpw_sek": "fake-cookie"}),
            config: cfg.as_object().unwrap().clone(),
            web_cookies: BTreeMap::new(),
        };

        let s_empty = Session::from_login(
            mk(json!({
                "zpw_service_map": {},
                "zpw_service_map_new": {},
                "zpw_service_map_v3": {}
            })),
            None,
        );
        assert_eq!(s_empty.service_map, json!({}));
        assert!(s_empty.service("file").is_none());

        let mut session = Session::from_login(
            mk(json!({
                "zpw_service_map": {"legacy": ["https://legacy.zalo.me"], "chat": ["https://chat-v1.zalo.me"], "file": ["https://file-v1.zalo.me"]},
                "zpw_service_map_new": {"chat": ["https://chat-new.zalo.me"], "file": ["https://file-new.zalo.me"]},
                "zpw_service_map_v3": {"file": ["https://file-v3.zalo.me"], "sticker": "https://sticker-v3.zalo.me"}
            })),
            None,
        );
        assert_eq!(session.service("legacy"), Some("https://legacy.zalo.me"));
        assert_eq!(session.service("chat"), Some("https://chat-new.zalo.me"));
        assert_eq!(session.service("file"), Some("https://file-v3.zalo.me"));
        assert_eq!(session.service("sticker"), Some("https://sticker-v3.zalo.me"));

        let empty_update = json!({
            "zpw_service_map": {},
            "zpw_service_map_new": {},
            "zpw_service_map_v3": {}
        })
        .as_object()
        .unwrap()
        .clone();
        session.apply_login_info(&empty_update);
        assert_eq!(session.service("file"), Some("https://file-v3.zalo.me"));

        let v3_update = json!({
            "zpw_service_map_new": {"file": ["https://file-new2.zalo.me"], "group": ["https://group-new2.zalo.me"]},
            "zpw_service_map_v3": {"file": ["https://file-v3-updated.zalo.me"]}
        })
        .as_object()
        .unwrap()
        .clone();
        session.apply_login_info(&v3_update);
        assert_eq!(session.service("file"), Some("https://file-v3-updated.zalo.me"));
        assert_eq!(session.service("group"), Some("https://group-new2.zalo.me"));
    }

    #[test]
    fn extract_service_map_does_not_clobber_with_empty_v3_entries() {
        let cfg = json!({
            "zpw_service_map": {
                "file": ["https://file-v1.zalo.me"],
                "chat": "https://chat-v1.zalo.me"
            },
            "zpw_service_map_new": {
                "group_cloud_message": ["https://group-cloud-new.zalo.me"],
                "file": ["https://file-new.zalo.me"]
            },
            "zpw_service_map_v3": {
                "group_cloud_message": [],
                "file": "",
                "chat": null
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let merged = extract_service_map(&cfg).unwrap();
        assert_eq!(
            merged["group_cloud_message"],
            json!(["https://group-cloud-new.zalo.me"])
        );
        assert_eq!(merged["file"], json!(["https://file-new.zalo.me"]));
        assert_eq!(merged["chat"], json!("https://chat-v1.zalo.me"));
    }

    #[test]
    fn service_urls_returns_deduped_urls_from_array_and_single_string() {
        let session: Session = serde_json::from_value(json!({
            "uid": "u1",
            "zpw_sek": "fake-cookie",
            "client": "pc",
            "service_map": {
                "file": [" https://f1.zalo.me ", "", "   ", "https://f2.zalo.me", "https://f1.zalo.me", 123, "https://f2.zalo.me "],
                "single": "  https://single.zalo.me  ",
                "blank": "   "
            }
        }))
        .unwrap();

        assert_eq!(
            session.service_urls("file"),
            vec!["https://f1.zalo.me".to_owned(), "https://f2.zalo.me".to_owned()]
        );
        assert_eq!(
            session.service_urls("single"),
            vec!["https://single.zalo.me".to_owned()]
        );
        assert!(session.service_urls("blank").is_empty());
        assert!(session.service_urls("missing").is_empty());
    }

    #[test]
    fn web_cookies_round_trip_and_cookie_header_formats_pc_and_web() {
        let dir = Fixture::new();
        let store = SessionStore::new(&dir.0);

        let pc = Session::from_login(
            LoginResult {
                options: LoginOptions {
                    client: ClientKind::Pc,
                    identity: (24, 697),
                    device_id: "pc-dev".into(),
                    computer: "ZaloPC".into(),
                    logged_uid: None,
                    cookie_name: "zpw_sek".into(),
                    cipher_key: None,
                    user_agent: String::new(),
                },
                grant: json!({"uid": "100", "zpw_sek": "pc-sek"}),
                config: serde_json::Map::new(),
                web_cookies: BTreeMap::new(),
            },
            None,
        );
        assert_eq!(pc.cookie_header("zpw_sek"), "zpw_sek=pc-sek");

        let mut web_cookies = BTreeMap::new();
        web_cookies.insert("zpsid".into(), "fake-zpsid".into());
        web_cookies.insert("_zlang".into(), "vn".into());
        web_cookies.insert("zpw_sek".into(), "ignored-dup".into());
        web_cookies.insert("bad name".into(), "bad".into());
        web_cookies.insert("good".into(), "bad;val".into());

        let web = Session::from_login(
            LoginResult {
                options: LoginOptions {
                    client: ClientKind::Web,
                    identity: (30, 695),
                    device_id: "web-dev".into(),
                    computer: "Web".into(),
                    logged_uid: None,
                    cookie_name: "zpw_sek".into(),
                    cipher_key: None,
                    user_agent: String::new(),
                },
                grant: json!({"uid": "200", "zpw_sek": "web-sek"}),
                config: serde_json::Map::new(),
                web_cookies,
            },
            None,
        );
        store.save(&web).unwrap();
        let restored = store.load().unwrap();
        assert_eq!(restored.cookie_header("zpw_sek"), "zpw_sek=web-sek; _zlang=vn; zpsid=fake-zpsid");
    }

    #[test]
    fn web_session_persists_custom_user_agent_and_legacy_defaults_safely() {
        let dir = Fixture::new();
        let store = SessionStore::new(&dir.0);
        let firefox_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:136.0) Gecko/20100101 Firefox/136.0";
        let web_result = LoginResult {
            options: LoginOptions {
                client: ClientKind::Web,
                identity: (30, 695),
                device_id: "fake-web-device".into(),
                computer: "Web".into(),
                logged_uid: None,
                cookie_name: "zpw_sek".into(),
                cipher_key: None,
                user_agent: firefox_ua.into(),
            },
            grant: json!({"uid": "123", "dkey": "fake-key", "zpw_sek": "fake-cookie"}),
            config: serde_json::Map::new(),
            web_cookies: BTreeMap::new(),
        };
        store.save(&Session::from_login(web_result, None)).unwrap();
        let saved_json: Value = serde_json::from_slice(&fs::read(&store.0).unwrap()).unwrap();
        assert_eq!(saved_json["user_agent"], firefox_ua);
        let loaded = store.load().unwrap();
        assert_eq!(loaded.saved_user_agent(), Some(firefox_ua));
        assert_eq!(loaded.user_agent((30, 695)), firefox_ua);

        write_private_atomic(
            &store.0,
            br#"{"uid":"123","zpw_sek":"fake-cookie","client":"web"}"#,
        )
        .unwrap();
        let legacy = store.load().unwrap();
        assert_eq!(legacy.saved_user_agent(), None);
        assert_eq!(legacy.user_agent((30, 695)), crate::zalo::qr_login::WEB_USER_AGENT);

        write_private_atomic(
            &store.0,
            br#"{"uid":"123","zpw_sek":"fake-cookie","client":"web","user_agent":"curl/8.0\nBad: 1"}"#,
        )
        .unwrap();
        let garbage = store.load().unwrap();
        assert_eq!(garbage.user_agent((30, 695)), crate::zalo::qr_login::WEB_USER_AGENT);

        let pc_result = LoginResult {
            options: LoginOptions {
                client: ClientKind::Pc,
                identity: (24, 697),
                device_id: "fake-pc-device".into(),
                computer: "WIN-PC".into(),
                logged_uid: None,
                cookie_name: "zpw_sek".into(),
                cipher_key: None,
                user_agent: firefox_ua.into(),
            },
            grant: json!({"uid": "123", "dkey": "fake-key", "zpw_sek": "fake-cookie"}),
            config: serde_json::Map::new(),
            web_cookies: BTreeMap::new(),
        };
        store.save(&Session::from_login(pc_result, None)).unwrap();
        let pc_json: Value = serde_json::from_slice(&fs::read(&store.0).unwrap()).unwrap();
        assert!(pc_json.get("user_agent").is_none());
        let pc_loaded = store.load().unwrap();
        assert_eq!(pc_loaded.saved_user_agent(), None);
        assert_eq!(pc_loaded.user_agent((24, 697)), "ZaloPC-win32-24v697");
    }
}
