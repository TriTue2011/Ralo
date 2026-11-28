use std::{fs, io, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{http::valid_cookie_value, qr_login::{ClientKind, LoginResult, ServerFlags}};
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    uin: String,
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
            send2me_id: String::new(), uin: String::new(),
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

impl Session {
    pub fn from_login(result: LoginResult, flags: Option<&ServerFlags>) -> Self {
        let LoginResult { options, grant, config } = result;
        let conf = config.get("zpw_conf");
        let zpw_sek = string(&grant["zpw_sek"]);
        let uin = extract_explicit_uin(&config)
            .or_else(|| grant.as_object().and_then(extract_explicit_uin))
            .or_else(|| extract_uin_from_zpw_sek(&zpw_sek))
            .unwrap_or_default();
        let mut session = Self {
            device_id: options.device_id, computer: options.computer,
            uid: grant["uid"].clone(), dkey: grant["dkey"].clone(), phonenum: string(&grant["profile"]["phonenum"]),
            zpw_sek, zpw_kt: string(&grant["zpw_kt"]),
            zpw_enk: config.get("zpw_enk").map(string).unwrap_or_default(),
            poll_msg_urls: urls(config.get("zpw_chts_new")), poll_ctl_urls: urls(config.get("zpw_ctrs_new")),
            poll_msg_timeout: poll_timeout(conf, "lp_msg_timeout"), poll_ctl_timeout: poll_timeout(conf, "lp_ctl_timeout"),
            status: "da_dang_nhap".into(), client: options.client.name().into(),
            send2me_id: config.get("send2me_id").map(string).unwrap_or_default(), uin, ..Self::default()
        };
        if let Some(map) = config.get("zpw_service_map_new").filter(|v| v.is_object()) {
            session.service_map = map.clone();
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
    pub fn encryption_key(&self) -> &str { &self.zpw_enk }
    pub fn computer_name(&self) -> &str { &self.computer }
    pub fn send2me_id(&self) -> &str { &self.send2me_id }
    pub fn apply_login_info(&mut self, config: &serde_json::Map<String, Value>) -> bool {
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
        if let Some(map) = config.get("zpw_service_map_new").filter(|v| v.as_object().is_some_and(|m| !m.is_empty())) {
            self.service_map = map.clone();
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
    pub(crate) fn service(&self,name:&str)->Option<&str>{
        self.service_map[name].as_str().or_else(||self.service_map[name].as_array()?.first()?.as_str())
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
    fn matches_python_schema_and_round_trips_private_file() {
        let dir = Fixture::new();
        let store = SessionStore::new(&dir.0);
        let result = LoginResult {
            options: LoginOptions { client: ClientKind::Pc, identity: (24, 697), device_id: "fake-device".into(),
                computer: "fake-computer".into(), logged_uid: None, cookie_name: "zpw_sek".into(), cipher_key: None },
            grant: json!({"uid":123,"dkey":"fake-key","profile":{"phonenum":"fake-phone"},
                "zpw_sek":"fake-cookie","zpw_kt":"fake-refresh"}),
            config: json!({"zpw_enk":"fake-aes","zpw_service_map_new":{"fake":["https://example.invalid"]},
                "zpw_ws":["wss://example.invalid/ws"], "zpw_chts_new":["https://example.invalid/msg"],
                "zpw_ctrs_new":["https://example.invalid/ctl"], "zpw_conf":{"lp_msg_timeout":"15","lp_ctl_timeout":-1}})
                .as_object().unwrap().clone(),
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
            },
            grant,
            config: cfg.as_object().unwrap().clone(),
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
}
