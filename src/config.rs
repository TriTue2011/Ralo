use std::path::PathBuf;
use crate::{auth::Password, storage};

pub struct Config {
    pub username: String,
    pub password: Password,
    pub managed_by_hash: bool,
    pub session_seconds: f64,
    pub max_fails: usize,
    pub cookie_secure: bool,
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub version: String,
    pub ui: bool,
    pub native_app: bool,
    pub ingress: bool,
    pub pin: Option<Password>,
    pub pin_seconds: f64,
    pub autologin_hash: Option<String>,
    pub zalo_identity: (i64, i64),
    pub zalo_cookie_name: String,
    pub zalo_cipher_key: Option<Vec<u8>>,
    pub zalo_computer: String,
    pub ws_enabled: bool,
    pub ws_ping_seconds: u64,
    pub contacts_warm_delay_ms: u64,
    pub profile_lookup_pause_ms: u64,
    pub sync_retry_check_ms: u64,
    pub sync_retry_interval_ms: u64,
    pub poll_backoff_ms: u64,
    pub poll_max_backoff_ms: u64,
    pub ws_backoff_ms: u64,
    pub ws_max_backoff_ms: u64,
    pub ws_deaf_silent_seconds: u64,
    pub ws_deaf_cooldown_seconds: u64,
    pub recall_poll_ms: u64,
    pub read_sync_interval_ms: u64,
    pub webhook_seed: serde_json::Value,
    pub media:crate::calls::udp::UdpConfig,
    pub personal_mode: bool,
    pub personal_token: Option<String>,
    pub desktop: Option<String>,
    pub mobile_auto_reconcile: bool,
}

impl Config {
    pub fn from_env() -> Result<Self, &'static str> {
        Self::from_values(|key| std::env::var(key).ok())
    }

    pub fn from_values(get: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        let value = |key: &str, default: &str| get(key).filter(|s| !s.is_empty()).unwrap_or_else(|| default.into());
        let personal_mode = crate::ha_ingress::env_enabled(get("ZALO_PC_PERSONAL_MODE").as_deref())
            || crate::ha_ingress::env_enabled(get("ZALO_PC_DESKTOP_MODE").as_deref());
        let host = value("ZALO_PC_HOST", "127.0.0.1");
        if personal_mode && !is_loopback_host(&host) {
            return Err("Chế độ máy cá nhân chỉ chấp nhận địa chỉ loopback (127.0.0.1 hoặc ::1).");
        }
        let mut username = value("ZALO_PC_APP_USER", "").trim().to_owned();
        if username.is_empty() {
            if personal_mode {
                username = "personal".to_owned();
            } else {
                return Err("Thiếu ZALO_PC_APP_USER; không có tài khoản mặc định.");
            }
        }
        let hash = value("ZALO_PC_APP_PASSWORD_HASH", "");
        let managed_by_hash = !hash.is_empty();
        let mut plain = value("ZALO_PC_APP_PASSWORD", "");
        if !managed_by_hash && plain.is_empty() {
            if personal_mode {
                // Máy cá nhân xác thực bằng khoá phiên trao cho cửa sổ app; mật khẩu chỉ để không rỗng — NGẪU NHIÊN, không hằng số đoán được.
                plain = random_hex().ok_or("Không sinh được số ngẫu nhiên cho chế độ máy cá nhân.")?;
            } else {
                return Err("Thiếu ZALO_PC_APP_PASSWORD hoặc ZALO_PC_APP_PASSWORD_HASH.");
            }
        }
        let hours = value("ZALO_PC_APP_SESSION_HOURS", "8").parse::<f64>()
            .ok().filter(|n| n.is_finite() && *n > 0.0 && (*n * 3600.0).is_finite() && *n * 3600.0 <= u64::MAX as f64)
            .ok_or("ZALO_PC_APP_SESSION_HOURS phải là số hữu hạn > 0 (giờ).")?;
        let max_fails = value("ZALO_PC_APP_LOGIN_MAX_FAILS", "5").parse::<usize>()
            .ok().filter(|n| *n > 0).ok_or("ZALO_PC_APP_LOGIN_MAX_FAILS phải là số nguyên > 0.")?;
        let port = value("ZALO_PC_PORT", "8080").parse::<u16>()
            .ok().filter(|n| *n > 0).ok_or("ZALO_PC_PORT phải là số nguyên từ 1 đến 65535.")?;
        let parsed_hash = if managed_by_hash { Some(Password::parse(&hash)?) } else { None };
        let udp_port=value("ZALO_PC_UDP_PORT","0").parse::<u16>().map_err(|_|"ZALO_PC_UDP_PORT phải từ 0 đến 65535.")?;
        let dead=value("ZALO_PC_DEAD_MEDIA_SECONDS","8").parse::<f64>().ok().filter(|n|n.is_finite()&&(0.0..=300.0).contains(n)).ok_or("ZALO_PC_DEAD_MEDIA_SECONDS phải từ 0 đến 300.")?;
        let retries=value("ZALO_PC_SETUP_RETRY","3").parse::<usize>().ok().filter(|n|*n<=10).ok_or("ZALO_PC_SETUP_RETRY phải từ 0 đến 10.")?;
        let agc=!matches!(value("ZALO_PC_MIC_AGC","1").trim().to_ascii_lowercase().as_str(),"0"|"false"|"no"|"off");
        let allow_loopback=personal_mode || crate::ha_ingress::env_enabled(get("ZALO_PC_ALLOW_LOOPBACK").as_deref());
        let ingress=crate::ha_ingress::env_enabled(get("ZALO_PC_INGRESS").as_deref());
        let agc_max_db=value("ZALO_PC_MIC_AGC_MAX_DB","18").parse::<f64>().ok().filter(|n|n.is_finite()&&(0.0..=30.0).contains(n)).ok_or("ZALO_PC_MIC_AGC_MAX_DB phải từ 0 đến 30.")?;
        let echo_delay=value("ZALO_PC_ECHO_DELAY_MS","300-750");
        let echo_delay=echo_delay.trim().split_once('-').and_then(|(lo,hi)|lo.parse::<u64>().ok().zip(hi.parse::<u64>().ok()))
            .filter(|&(lo,hi)|lo>0&&lo<hi&&hi<=3000).unwrap_or((0,0));
        let echo_ratio=value("ZALO_PC_ECHO_RATIO","2.0").parse::<f64>().ok().filter(|n|n.is_finite()&&*n>0.0).unwrap_or(2.0);
        let data_dir: PathBuf = value("ZALO_PC_DATA_DIR", "./data").into();
        storage::private_dir(&data_dir).map_err(|_| "Không chuẩn bị được thư mục dữ liệu riêng tư.")?;
        let password = if let Some(password) = parsed_hash { password } else { load_password(&data_dir, &plain)? };
        let pin_hash = value("ZALO_PC_APP_PIN_HASH", "").trim().to_owned();
        let pin_plain = value("ZALO_PC_APP_PIN", "");
        let pin = if !pin_hash.is_empty() {
            Some(Password::parse(&pin_hash).map_err(|_| "ZALO_PC_APP_PIN_HASH sai định dạng PBKDF2-SHA256.")?)
        } else if !pin_plain.is_empty() {
            if !(4..=32).contains(&pin_plain.chars().count()) { return Err("ZALO_PC_APP_PIN phải dài 4–32 ký tự."); }
            Some(Password::new(&pin_plain)?)
        } else { None };
        let pin_seconds = value("ZALO_PC_APP_PIN_MINUTES", "10").parse::<f64>().ok()
            .filter(|n| n.is_finite() && *n > 0.0).unwrap_or(10.0).max(1.0) * 60.0;
        let common_webhook = value("ZALO_PC_WEBHOOK_URL", "");
        let mut webhook_seed = serde_json::json!({});
        for kind in crate::webhooks::KINDS {
            let url = value(&format!("ZALO_PC_WEBHOOK_{}_URL",kind.to_uppercase()),&common_webhook);
            if !url.is_empty() { webhook_seed[format!("{kind}_webhook_url")] = serde_json::json!(url); }
        }
        let personal_token = if personal_mode {
            // KHÔNG có khoá dự phòng hằng số: không sinh được ngẫu nhiên thì dừng (khoá đoán được = ai cũng vào được).
            let token = match get("ZALO_PC_PERSONAL_TOKEN").filter(|s| !s.is_empty()) {
                Some(token) => token,
                None => random_hex().ok_or("Không sinh được khoá phiên ngẫu nhiên cho chế độ máy cá nhân.")?,
            };
            Some(token)
        } else {
            None
        };
        let desktop = get("ZALO_PC_DESKTOP")
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let ws_deaf_silent_seconds = get("ZALO_PC_WS_DEAF_SILENT_SECONDS")
            .filter(|s| !s.is_empty())
            .and_then(|s| s.parse::<u64>().ok())
            .map(|s| s.min(86_400))
            .or_else(|| {
                get("ZALO_PC_WS_DEAF_SILENT_MINUTES")
                    .filter(|s| !s.is_empty())
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(|m| m.min(1440).saturating_mul(60))
            })
            .unwrap_or(150);
        Ok(Self {
            username, password, managed_by_hash, session_seconds: hours * 3600.0, max_fails,
            cookie_secure: value("ZALO_PC_APP_COOKIE_SECURE", "") == "1",
            host, port,
            data_dir:data_dir.clone(),
            version: value("ZALO_PC_VERSION", env!("CARGO_PKG_VERSION")),
            ui: !matches!(value("ZALO_PC_UI", "1").trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off"),
            native_app: value("ZALO_PC_NATIVE_APP", "") == "1",
            ingress,
            pin, pin_seconds,
            autologin_hash: get("ZALO_PC_AUTOLOGIN_TOKEN").filter(|s| !s.is_empty()).map(|s| crate::auth::digest(&s)),
            zalo_identity: (value("ZALO_PC_API_TYPE", "30").parse().unwrap_or(30),
                value("ZALO_PC_API_VERSION", "695").parse().unwrap_or(695)),
            zalo_cookie_name: value("ZALO_PC_COOKIE_NAME", "zpw_sek"),
            zalo_cipher_key: get("ZALO_PC_PARAM_CIPHER_KEY").filter(|key| !key.is_empty()).map(String::into_bytes),
            zalo_computer: value("ZALO_PC_COMPUTER_NAME", "").trim().chars().take(40).collect(),
            ws_enabled: !matches!(value("ZALO_PC_WS","1").trim().to_ascii_lowercase().as_str(),"0"|"false"|"no"|"off"),
            ws_ping_seconds: value("ZALO_PC_WS_PING_SECONDS","60").parse::<u64>().unwrap_or(60).clamp(5,3600),
            contacts_warm_delay_ms: value("ZALO_PC_CONTACTS_WARM_DELAY_MS","3000").parse::<u64>().unwrap_or(3000).min(60_000),
            profile_lookup_pause_ms: value("ZALO_PC_PROFILE_LOOKUP_PAUSE_MS","400").parse::<u64>().unwrap_or(400).min(5_000),
            sync_retry_check_ms: value("ZALO_PC_SYNC_RETRY_CHECK_MS","60000").parse::<u64>().unwrap_or(60_000).clamp(10,3_600_000),
            sync_retry_interval_ms: value("ZALO_PC_SYNC_RETRY_INTERVAL_MS","300000").parse::<u64>().unwrap_or(300_000).clamp(10,3_600_000),
            poll_backoff_ms: value("ZALO_PC_POLL_BACKOFF_MS","3000").parse::<u64>().unwrap_or(3_000).clamp(2,60_000),
            poll_max_backoff_ms: value("ZALO_PC_POLL_MAX_BACKOFF_MS","60000").parse::<u64>().unwrap_or(60_000).clamp(5,300_000),
            ws_backoff_ms: value("ZALO_PC_WS_BACKOFF_MS","5000").parse::<u64>().unwrap_or(5_000).clamp(2,60_000),
            ws_max_backoff_ms: value("ZALO_PC_WS_MAX_BACKOFF_MS","60000").parse::<u64>().unwrap_or(60_000).clamp(5,300_000),
            ws_deaf_silent_seconds,
            ws_deaf_cooldown_seconds: value("ZALO_PC_WS_DEAF_COOLDOWN_SECONDS", "30").parse::<u64>().unwrap_or(30).min(3600),
            recall_poll_ms: value("ZALO_PC_RECALL_POLL_MS","1000").parse::<u64>().unwrap_or(1_000).clamp(10,60_000),
            read_sync_interval_ms: value("ZALO_PC_READ_SYNC_INTERVAL_MS", "720000").parse::<u64>().unwrap_or(720_000).clamp(50, 3_600_000),
            webhook_seed,
            media:crate::calls::udp::UdpConfig {port:udp_port,dead_media:std::time::Duration::from_secs_f64(dead),setup_retries:retries,mic_agc:agc,mic_agc_max_db:agc_max_db,echo_delay,echo_ratio,source_root:Some(data_dir),allow_loopback,..Default::default()},
            personal_mode,
            personal_token,
            desktop,
            mobile_auto_reconcile: !matches!(
                value("ZALO_PC_MOBILE_AUTO_RECONCILE", "1").trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ),
        })
    }
}

fn load_password(dir: &std::path::Path, plain: &str) -> Result<Password, &'static str> {
    use serde_json::{Value, json};
    let path = dir.join("app_auth.json");
    let record = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    if let Some(record) = record {
        let stored = record["password_hash"].as_str().and_then(|s| Password::parse(s).ok());
        if let Some(stored) = stored {
            let env_hash = record["env_hash"].as_str().and_then(|s| Password::parse(s).ok());
            if record["source"] == "ui" && env_hash.as_ref().is_some_and(|p| p.verify(plain)) { return Ok(stored); }
            if stored.verify(plain) { return Ok(stored); }
        }
    }
    let password = Password::new(plain)?;
    let bytes = serde_json::to_vec(&json!({"password_hash":password.encoded,"source":"env","env_hash":password.encoded})).unwrap();
    storage::write_private_atomic(&path, &bytes).map_err(|_| "Không lưu được bộ kiểm mật khẩu riêng tư.")?;
    Ok(password)
}

fn random_hex() -> Option<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    // Sinh bằng hashlib.pbkdf2_hmac Python, salt và mật khẩu hoàn toàn giả.
    const PYTHON_HASH: &str = "$pbkdf2-sha256$210000$bTAtZmFrZS1zYWx0LTEyMzQ=$Qt/QiwYnsIHdmUzZHO+UEDwWEIYTWqKlWBUYcUjfLaQ=";

    #[test]
    fn python_pbkdf2_vector_and_hash_precedence() {
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_APP_PASSWORD_HASH", PYTHON_HASH), ("ZALO_PC_APP_PASSWORD", "ignored-fake-password")]).unwrap();
        assert!(config.password.verify("mat-khau-gia-de-thu"));
        assert!(!config.password.verify("ignored-fake-password"));
        assert!(config.managed_by_hash);
        assert!(!root.0.join("app_auth.json").exists());
        let config2 = root.config(&[("ZALO_PC_APP_PASSWORD_HASH", PYTHON_HASH)]).unwrap();
        assert_eq!(config.password.encoded, config2.password.encoded);
    }

    #[test]
    fn invalid_configuration_is_rejected_without_values() {
        assert!(Config::from_values(|_| None).err().unwrap().contains("ZALO_PC_APP_USER"));
        let root = Fixture::new();
        for (key, value) in [
            ("ZALO_PC_APP_USER", "  "), ("ZALO_PC_APP_PASSWORD", ""),
            ("ZALO_PC_APP_PASSWORD_HASH", "fake-secret-do-not-print"),
            ("ZALO_PC_APP_PASSWORD_HASH", "$pbkdf2-sha256$0$YQ==$YQ=="),
            ("ZALO_PC_APP_PASSWORD_HASH", "$pbkdf2-sha256$1$%%%$%%%"),
            ("ZALO_PC_APP_SESSION_HOURS", "0"), ("ZALO_PC_APP_SESSION_HOURS", "-1"),
            ("ZALO_PC_APP_SESSION_HOURS", "NaN"), ("ZALO_PC_APP_SESSION_HOURS", "inf"),
            ("ZALO_PC_APP_SESSION_HOURS", "1e300"), ("ZALO_PC_APP_LOGIN_MAX_FAILS", "0"),
            ("ZALO_PC_APP_LOGIN_MAX_FAILS", "wrong"), ("ZALO_PC_PORT", "0"), ("ZALO_PC_PORT", "65536"),
        ] {
            let error = root.config(&[(key,value)]).err().expect("Phải từ chối cấu hình sai");
            assert!(error.contains(key));
            assert!(!error.contains("fake-secret-do-not-print"));
        }
    }

    #[test]
    fn defaults_overrides_and_python_ui_verifier_are_preserved() {
        let root = Fixture::new();
        let config = root.config(&[]).unwrap();
        assert_eq!((config.host.as_str(),config.port,config.max_fails), ("127.0.0.1",8080,5));
        assert_eq!(config.session_seconds,28800.0);
        assert!(!config.cookie_secure);
        let changed = root.config(&[("ZALO_PC_HOST","0.0.0.0"),("ZALO_PC_PORT","8099"),
            ("ZALO_PC_APP_SESSION_HOURS","0.5"),("ZALO_PC_APP_COOKIE_SECURE","1"),
            ("ZALO_PC_APP_LOGIN_MAX_FAILS","7"),("ZALO_PC_VERSION","m0-thu")]).unwrap();
        assert_eq!((changed.host.as_str(),changed.port,changed.max_fails),("0.0.0.0",8099,7));
        assert_eq!(changed.session_seconds,1800.0);
        assert_eq!(changed.version,"m0-thu");
        assert!(changed.cookie_secure);
        let ui_password = Password::new("fake-new-ui-password").unwrap();
        let record = serde_json::json!({"password_hash":ui_password.encoded,"source":"ui","env_hash":config.password.encoded});
        storage::write_private_atomic(&root.0.join("app_auth.json"), &serde_json::to_vec(&record).unwrap()).unwrap();
        let restarted = root.config(&[]).unwrap();
        assert!(restarted.password.verify("fake-new-ui-password"));
        assert!(!restarted.password.verify("mat-khau-gia-de-thu"));
    }

    #[test]
    fn media_defaults_and_invalid_env_are_checked_before_start(){
        let root=Fixture::new();let cfg=root.config(&[]).unwrap();assert_eq!(cfg.media.port,0);assert_eq!(cfg.media.dead_media.as_secs(),8);assert_eq!(cfg.media.setup_retries,3);
        for (key,value) in [("ZALO_PC_UDP_PORT","65536"),("ZALO_PC_UDP_PORT","-1"),("ZALO_PC_DEAD_MEDIA_SECONDS","NaN"),("ZALO_PC_DEAD_MEDIA_SECONDS","-1"),("ZALO_PC_SETUP_RETRY","11"),("ZALO_PC_MIC_AGC_MAX_DB","NaN")] {
            assert!(root.config(&[(key,value)]).err().unwrap().contains(key));
        }
        let cfg=root.config(&[("ZALO_PC_UDP_PORT","14200"),("ZALO_PC_DEAD_MEDIA_SECONDS","0"),("ZALO_PC_SETUP_RETRY","0")]).unwrap();assert_eq!(cfg.media.port,14200);assert!(cfg.media.dead_media.is_zero());
    }

    #[test]
    fn pin_hash_precedence_disabled_default_and_invalid_values_do_not_echo_secrets() {
        let root=crate::test_support::Fixture::new();
        assert!(root.config(&[]).unwrap().pin.is_none());
        let hash=Password::new("fake-pin-hash").unwrap();
        let config=root.config(&[("ZALO_PC_APP_PIN_HASH",&hash.encoded),("ZALO_PC_APP_PIN","ignored-pin"),("ZALO_PC_APP_PIN_MINUTES","0.5")]).unwrap();
        assert!(config.pin.unwrap().verify("fake-pin-hash")); assert_eq!(config.pin_seconds,60.0);
        for (key,value) in [("ZALO_PC_APP_PIN_HASH","fake-secret-hash"),("ZALO_PC_APP_PIN","abc"),("ZALO_PC_APP_PIN","fake-secret-pin-longer-than-thirty-two-chars")] {
            let error=root.config(&[(key,value)]).err().unwrap();assert!(error.contains(key));assert!(!error.contains(value));
        }
    }

    #[test]
    fn b55_ingress_and_allow_loopback_flags_default_off_and_parse_env() {
        let root = Fixture::new();
        let def = root.config(&[]).unwrap();
        assert!(!def.ingress);
        assert!(!def.media.allow_loopback);
        let on = root.config(&[("ZALO_PC_INGRESS", "1"), ("ZALO_PC_ALLOW_LOOPBACK", "true")]).unwrap();
        assert!(on.ingress);
        assert!(on.media.allow_loopback);
        let off = root.config(&[("ZALO_PC_INGRESS", "0"), ("ZALO_PC_ALLOW_LOOPBACK", "false")]).unwrap();
        assert!(!off.ingress);
        assert!(!off.media.allow_loopback);
    }

    #[test]
    fn personal_mode_defaults_and_host_enforcement() {
        let root = Fixture::new();
        let def = root.config(&[]).unwrap();
        assert!(!def.personal_mode);
        assert!(def.personal_token.is_none());

        let personal = Config::from_values(|k| match k {
            "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
            "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
            _ => None,
        }).unwrap();
        assert!(personal.personal_mode);
        assert_eq!(personal.username, "personal");
        assert!(personal.personal_token.is_some());
        assert!(personal.media.allow_loopback);
        assert_eq!(personal.host, "127.0.0.1");

        let custom_tok = Config::from_values(|k| match k {
            "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
            "ZALO_PC_PERSONAL_TOKEN" => Some("my-secret-session-token".into()),
            "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
            _ => None,
        }).unwrap();
        assert_eq!(custom_tok.personal_token.as_deref(), Some("my-secret-session-token"));

        for bad_host in ["0.0.0.0", "192.168.1.50", "10.0.0.1", "example.com"] {
            let err = Config::from_values(|k| match k {
                "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
                "ZALO_PC_HOST" => Some(bad_host.into()),
                "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
                _ => None,
            }).err().unwrap();
            assert!(err.contains("loopback"), "Phải từ chối host không phải loopback: {bad_host}");
        }

        for ok_host in ["127.0.0.1", "localhost", "::1", "127.0.0.2"] {
            let cfg = Config::from_values(|k| match k {
                "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
                "ZALO_PC_HOST" => Some(ok_host.into()),
                "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
                _ => None,
            }).unwrap();
            assert_eq!(cfg.host, ok_host);
        }
    }

    #[test]
    fn desktop_config_parses_trimmed_lowercase_and_is_independent_of_personal_mode() {
        let root = Fixture::new();
        assert_eq!(root.config(&[]).unwrap().desktop, None);

        let personal = Config::from_values(|k| match k {
            "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
            "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
            _ => None,
        }).unwrap();
        assert!(personal.personal_mode);
        assert_eq!(personal.desktop, None);

        assert_eq!(root.config(&[("ZALO_PC_DESKTOP", "macos")]).unwrap().desktop.as_deref(), Some("macos"));
        assert_eq!(root.config(&[("ZALO_PC_DESKTOP", " MacOS ")]).unwrap().desktop.as_deref(), Some("macos"));
        assert_eq!(root.config(&[("ZALO_PC_DESKTOP", "")]).unwrap().desktop, None);
        assert_eq!(root.config(&[("ZALO_PC_DESKTOP", "   ")]).unwrap().desktop, None);
    }

    #[test]
    fn personal_mode_rejects_127_prefix_hostnames() {
        let root = Fixture::new();
        for bad_host in ["127.evil.com", "127.0.0.1.nip.io", "127.999.0.1"] {
            let err = Config::from_values(|k| match k {
                "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
                "ZALO_PC_HOST" => Some(bad_host.into()),
                "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
                _ => None,
            }).err().unwrap();
            assert!(err.contains("loopback"), "Phải từ chối hostname bắt đầu bằng 127.: {bad_host}");
        }
    }

    #[test]
    fn ws_deaf_watchdog_defaults_overrides_clamping_and_invalid_fallback() {
        let root = Fixture::new();
        let def = root.config(&[]).unwrap();
        assert_eq!((def.ws_deaf_silent_seconds, def.ws_deaf_cooldown_seconds, def.ws_ping_seconds), (150, 30, 60));

        let custom = root.config(&[
            ("ZALO_PC_WS_DEAF_SILENT_SECONDS", "0"),
            ("ZALO_PC_WS_DEAF_COOLDOWN_SECONDS", "45"),
        ]).unwrap();
        assert_eq!((custom.ws_deaf_silent_seconds, custom.ws_deaf_cooldown_seconds), (0, 45));

        let custom_secs = root.config(&[("ZALO_PC_WS_DEAF_SILENT_SECONDS", "180")]).unwrap();
        assert_eq!(custom_secs.ws_deaf_silent_seconds, 180);

        let clamped = root.config(&[
            ("ZALO_PC_WS_DEAF_SILENT_SECONDS", "999999"),
            ("ZALO_PC_WS_DEAF_COOLDOWN_SECONDS", "99999"),
        ]).unwrap();
        assert_eq!((clamped.ws_deaf_silent_seconds, clamped.ws_deaf_cooldown_seconds), (86_400, 3600));

        let compat_zero = root.config(&[("ZALO_PC_WS_DEAF_SILENT_MINUTES", "0")]).unwrap();
        assert_eq!(compat_zero.ws_deaf_silent_seconds, 0);

        let compat_three = root.config(&[("ZALO_PC_WS_DEAF_SILENT_MINUTES", "3")]).unwrap();
        assert_eq!(compat_three.ws_deaf_silent_seconds, 180);

        let compat_clamped = root.config(&[("ZALO_PC_WS_DEAF_SILENT_MINUTES", "99999")]).unwrap();
        assert_eq!(compat_clamped.ws_deaf_silent_seconds, 86_400);

        let precedence = root.config(&[
            ("ZALO_PC_WS_DEAF_SILENT_SECONDS", "120"),
            ("ZALO_PC_WS_DEAF_SILENT_MINUTES", "10"),
        ]).unwrap();
        assert_eq!(precedence.ws_deaf_silent_seconds, 120);

        for bad in ["abc", "-1"] {
            let fallback = root.config(&[
                ("ZALO_PC_WS_DEAF_SILENT_SECONDS", bad),
                ("ZALO_PC_WS_DEAF_SILENT_MINUTES", bad),
                ("ZALO_PC_WS_DEAF_COOLDOWN_SECONDS", bad),
            ]).unwrap();
            assert_eq!((fallback.ws_deaf_silent_seconds, fallback.ws_deaf_cooldown_seconds), (150, 30));
        }
    }

    #[test]
    fn mobile_auto_reconcile_defaults_on_in_prod_and_off_in_fixture() {
        let root = Fixture::new();
        let prod = Config::from_values(|k| match k {
            "ZALO_PC_APP_USER" => Some("nguoi-thu".into()),
            "ZALO_PC_APP_PASSWORD" => Some("mat-khau-gia-de-thu".into()),
            "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
            _ => None,
        })
        .unwrap();
        assert!(prod.mobile_auto_reconcile);
        assert!(!root.config(&[]).unwrap().mobile_auto_reconcile);
        assert!(
            root.config(&[("ZALO_PC_MOBILE_AUTO_RECONCILE", "1")])
                .unwrap()
                .mobile_auto_reconcile
        );
        assert!(
            !root
                .config(&[("ZALO_PC_MOBILE_AUTO_RECONCILE", "false")])
                .unwrap()
                .mobile_auto_reconcile
        );
    }
}
