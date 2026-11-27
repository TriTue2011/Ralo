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

impl Session {
    pub fn from_login(result: LoginResult, flags: Option<&ServerFlags>) -> Self {
        let LoginResult { options, grant, config } = result;
        let conf = config.get("zpw_conf");
        let mut session = Self {
            device_id: options.device_id, computer: options.computer,
            uid: grant["uid"].clone(), dkey: grant["dkey"].clone(), phonenum: string(&grant["profile"]["phonenum"]),
            zpw_sek: string(&grant["zpw_sek"]), zpw_kt: string(&grant["zpw_kt"]),
            zpw_enk: config.get("zpw_enk").map(string).unwrap_or_default(),
            poll_msg_urls: urls(config.get("zpw_chts_new")), poll_ctl_urls: urls(config.get("zpw_ctrs_new")),
            poll_msg_timeout: poll_timeout(conf, "lp_msg_timeout"), poll_ctl_timeout: poll_timeout(conf, "lp_ctl_timeout"),
            status: "da_dang_nhap".into(), client: options.client.name().into(), ..Self::default()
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

    pub fn cookie(&self) -> &str { &self.zpw_sek }
    pub fn encryption_key(&self) -> &str { &self.zpw_enk }
    pub fn computer_name(&self) -> &str { &self.computer }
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
        if let Some(map) = config.get("zpw_service_map_new").filter(|v| v.is_object()) {
            self.service_map = map.clone();
        }
        if let Some(ws) = config.get("zpw_ws").filter(|v| v.is_string() || v.is_array()) {
            self.ws_endpoint = ws.clone();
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
}
