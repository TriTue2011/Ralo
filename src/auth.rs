use std::{collections::{BTreeMap, HashMap}, net::IpAddr, time::{SystemTime, UNIX_EPOCH}};
use base64::{Engine as _, engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}};
use pbkdf2::pbkdf2_hmac;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const ITERATIONS: u32 = 210_000;
pub const WINDOW: f64 = 900.0;

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("Đồng hồ trước Unix epoch").as_secs_f64()
}

pub fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

pub fn random_token() -> Result<String, &'static str> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Không lấy được ngẫu nhiên mật mã.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub struct Password {
    pub encoded: String,
    iterations: u32,
    salt: Vec<u8>,
    expected: [u8; 32],
}

impl Password {
    pub fn parse(encoded: &str) -> Result<Self, &'static str> {
        let invalid = "ZALO_PC_APP_PASSWORD_HASH sai định dạng PBKDF2-SHA256.";
        let fields: Vec<_> = encoded.split('$').collect();
        if fields.len() != 5 || fields[0] != "" || fields[1] != "pbkdf2-sha256" {
            return Err(invalid);
        }
        let iterations = fields[2].parse::<u32>().ok().filter(|n| *n > 0).ok_or(invalid)?;
        let salt = STANDARD.decode(fields[3]).map_err(|_| invalid)?;
        let expected: [u8; 32] = STANDARD.decode(fields[4]).map_err(|_| invalid)?.try_into().map_err(|_| invalid)?;
        Ok(Self { encoded: encoded.into(), iterations, salt, expected })
    }

    pub fn new(password: &str) -> Result<Self, &'static str> {
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(|_| "Không lấy được ngẫu nhiên mật mã.")?;
        let mut expected = [0; 32];
        pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, ITERATIONS, &mut expected);
        Self::parse(&format!("$pbkdf2-sha256${ITERATIONS}${}${}", STANDARD.encode(salt), STANDARD.encode(expected)))
    }

    pub fn verify(&self, password: &str) -> bool {
        let mut candidate = [0; 32];
        pbkdf2_hmac::<Sha256>(password.as_bytes(), &self.salt, self.iterations, &mut candidate);
        bool::from(candidate.ct_eq(&self.expected))
    }
}

#[derive(Default)]
pub struct Auth {
    pub sessions: BTreeMap<String, (String, f64)>,
    failures: HashMap<IpAddr, Vec<f64>>,
    password: Option<Password>,
    autologin: Option<(String, f64)>,
}

impl Auth {
    pub fn load(config: &crate::config::Config) -> Self {
        use serde_json::Value;
        let mut auth = Self::default();
        auth.autologin = config.autologin_hash.clone().map(|hash| (hash, now() + 60.0));
        if !config.personal_mode {
            let record = std::fs::read(config.data_dir.join("app_sessions.json")).ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            if let Some(record) = record {
                let fingerprint = digest(&config.password.encoded);
                if record["fp"].as_str().is_some_and(|s| bool::from(s.as_bytes().ct_eq(fingerprint[..16].as_bytes()))) {
                    if let Some(sessions) = record["sessions"].as_object() {
                        let at = now();
                        for (key, value) in sessions {
                            if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) { continue; }
                            if let Some(pair) = value.as_array().filter(|pair| pair.len() == 2) {
                                if let (Some(user), Some(expires)) = (pair[0].as_str(), pair[1].as_f64()) {
                                    if user == config.username && expires.is_finite() && expires > at {
                                        auth.sessions.insert(key.clone(), (user.into(), expires));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if config.personal_mode {
            if let Some(ref tok) = config.personal_token {
                auth.sessions.insert(digest(tok), (config.username.clone(), f64::INFINITY));
            }
        }
        auth
    }

    pub fn persist(&mut self, config: &crate::config::Config) {
        if config.personal_mode { return; }
        let at = now();
        self.sessions.retain(|_, (user, expires)| user == &config.username && *expires > at);
        let fingerprint = digest(&self.password(config).encoded);
        let bytes = serde_json::to_vec(&serde_json::json!({"fp":&fingerprint[..16],"sessions":self.sessions})).unwrap();
        // Như Python: lỗi ghi không mất phiên trong bộ nhớ hay tệp trước đó.
        let _ = crate::storage::write_private_atomic(&config.data_dir.join("app_sessions.json"), &bytes);
    }

    pub fn blocked(&mut self, ip: IpAddr, at: f64, max_fails: usize) -> bool {
        // Cửa sổ trượt như LoginLimiter Python; không tin X-Forwarded-For.
        self.failures.retain(|_, times| { times.retain(|t| at - t < WINDOW); !times.is_empty() });
        self.failures.get(&ip).is_some_and(|v| v.len() >= max_fails)
    }

    pub fn fail(&mut self, ip: IpAddr, at: f64) {
        self.failures.entry(ip).or_default().push(at);
    }

    pub fn reset(&mut self, ip: IpAddr) { self.failures.remove(&ip); }

    pub fn password<'a>(&'a self, config: &'a crate::config::Config) -> &'a Password {
        self.password.as_ref().unwrap_or(&config.password)
    }

    pub fn blocked_count(&mut self, at: f64, max_fails: usize) -> usize {
        self.failures.retain(|_, times| { times.retain(|t| at - t < WINDOW); !times.is_empty() });
        self.failures.values().filter(|times| times.len() >= max_fails).count()
    }

    pub fn revoke_all(&mut self, keep: &str, config: &crate::config::Config) -> usize {
        let count = self.sessions.len();
        let key = if keep.is_empty() { String::new() } else { digest(keep) };
        self.sessions.retain(|k, _| *k == key);
        self.persist(config);
        count - self.sessions.len()
    }

    pub fn create_session(&mut self, config: &crate::config::Config) -> Result<String, &'static str> {
        let token = random_token()?;
        self.sessions.insert(digest(&token), (config.username.clone(), now() + config.session_seconds));
        self.persist(config);
        Ok(token)
    }

    pub fn autologin(&mut self, candidate: &str, at: f64, config: &crate::config::Config) -> Result<Option<String>, &'static str> {
        let matches = self.autologin.as_ref().is_some_and(|(hash, expiry)|
            at <= *expiry && bool::from(hash.as_bytes().ct_eq(digest(candidate).as_bytes())));
        if !matches { return Ok(None); }
        let token = self.create_session(config)?;
        self.autologin = None;
        Ok(Some(token))
    }

    pub fn change_password(&mut self, old: Option<&str>, new: Option<&str>, keep: &str, config: &crate::config::Config) -> Result<usize, &'static str> {
        if config.managed_by_hash { return Err("managed_by_env"); }
        if !old.is_some_and(|p| self.password(config).verify(p)) { return Err("sai_mat_khau_cu"); }
        let new = new.filter(|p| p.chars().count() >= 8).ok_or("mat_khau_qua_ngan")?;
        if new.chars().count() > 256 { return Err("mat_khau_qua_dai"); }
        if Some(new) == old { return Err("mat_khau_trung"); }
        let password = Password::new(new).map_err(|_| "khong_doi_duoc_mat_khau")?;
        let path = config.data_dir.join("app_auth.json");
        let record: serde_json::Value = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let env_hash = record["env_hash"].as_str().unwrap_or(&config.password.encoded);
        let bytes = serde_json::to_vec(&serde_json::json!({"password_hash":password.encoded,"source":"ui","env_hash":env_hash})).unwrap();
        crate::storage::write_private_atomic(&path, &bytes).map_err(|_| "khong_doi_duoc_mat_khau")?;
        self.password = Some(password);
        Ok(self.revoke_all(keep, config))
    }

    pub fn validate(&self, token: &str, username: &str, at: f64) -> bool {
        !token.is_empty() && self.sessions.get(&digest(token))
            .is_some_and(|(user, expires)| user == username && *expires > at)
    }

    pub fn verify(username: &str, password: &str, expected_user: &str, verifier: &Password) -> bool {
        let user_ok = Sha256::digest(username.as_bytes()).ct_eq(&Sha256::digest(expected_user.as_bytes()));
        // Luôn chạy PBKDF2 kể cả khi tên đăng nhập không đúng.
        let password_ok = verifier.verify(password);
        bool::from(user_ok) & password_ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn limiter_window_reset_and_ip_isolation() {
        let mut auth = Auth::default();
        let ip = "127.0.0.1".parse().unwrap();
        let other = "127.0.0.2".parse().unwrap();
        for _ in 0..5 { assert!(!auth.blocked(ip, 1000.0, 5)); auth.fail(ip, 1000.0); }
        assert!(auth.blocked(ip, 1899.9, 5));
        assert!(!auth.blocked(other, 1899.9, 5));
        assert!(!auth.blocked(ip, 1900.0, 5));
        for _ in 0..5 { auth.fail(ip,2000.0); }
        auth.reset(ip);
        assert!(!auth.blocked(ip,2000.0,5));
    }

    #[test]
    fn autologin_is_one_time_constant_time_and_expires() {
        let root = Fixture::new();
        let config = root.config(&[("ZALO_PC_AUTOLOGIN_TOKEN", "fake-launcher-token")]).unwrap();
        let mut auth = Auth::load(&config);
        let expiry = auth.autologin.as_ref().unwrap().1;
        assert!(auth.autologin("wrong", expiry - 1.0, &config).unwrap().is_none());
        assert!(auth.autologin("fake-launcher-token", expiry + 1.0, &config).unwrap().is_none());
        assert!(auth.autologin("fake-launcher-token", expiry - 1.0, &config).unwrap().is_some());
        assert!(auth.autologin("fake-launcher-token", expiry - 1.0, &config).unwrap().is_none());
    }

    #[test]
    fn sessions_restore_expire_and_revoke_after_credential_change() {
        let root = Fixture::new();
        let config = root.config(&[]).unwrap();
        let token = random_token().unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(&token).unwrap().len(), 32);
        let mut auth = Auth::load(&config);
        auth.sessions.insert(digest(&token), (config.username.clone(), now()+3600.0));
        auth.sessions.insert(digest("expired-fake-token"), (config.username.clone(), now()-1.0));
        auth.persist(&config);
        let saved = std::fs::read_to_string(root.0.join("app_sessions.json")).unwrap();
        assert!(!saved.contains(&token));
        assert!(!saved.contains("expired-fake-token"));
        let restarted = root.config(&[]).unwrap();
        assert_eq!(config.password.encoded, restarted.password.encoded);
        let restored = Auth::load(&restarted);
        assert!(restored.validate(&token, &config.username, now()));
        assert!(!restored.validate(&token, &config.username, now()+3601.0));
        assert!(!restored.validate("wrong-fake-cookie", &config.username, now()));
        assert_eq!(restored.sessions.len(), 1);
        let new_user = root.config(&[("ZALO_PC_APP_USER","autre-utilisateur")]).unwrap();
        assert!(Auth::load(&new_user).sessions.is_empty());
        let changed = root.config(&[("ZALO_PC_APP_PASSWORD","autre-mot-de-passe-fictif")]).unwrap();
        assert!(Auth::load(&changed).sessions.is_empty());
    }

    #[test]
    fn corrupt_sessions_do_not_crash_or_overwrite_file() {
        let root = Fixture::new();
        let config = root.config(&[]).unwrap();
        let path = root.0.join("app_sessions.json");
        for corrupt in ["{broken", "[]", "null", r#"{"sessions":false}"#] {
            std::fs::write(&path, corrupt).unwrap();
            assert!(Auth::load(&config).sessions.is_empty());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), corrupt);
        }
    }

    #[test]
    fn failed_persistence_keeps_live_memory_and_existing_data() {
        let root = Fixture::new();
        let config = root.config(&[]).unwrap();
        let path = root.0.join("app_sessions.json");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("old"), b"old fake data").unwrap();
        let mut auth = Auth::default();
        auth.sessions.insert(digest("fake-token"), (config.username.clone(), now()+3600.0));
        auth.persist(&config);
        assert!(auth.validate("fake-token", &config.username, now()));
        assert_eq!(std::fs::read(path.join("old")).unwrap(), b"old fake data");
    }

    #[test]
    fn personal_mode_session_validation_without_app_login() {
        let root = Fixture::new();
        let config = crate::config::Config::from_values(|k| match k {
            "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
            "ZALO_PC_PERSONAL_TOKEN" => Some("personal-secret-test-token".into()),
            "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
            _ => None,
        }).unwrap();
        std::fs::write(root.0.join("app_sessions.json"), r#"{"fp":"0000000000000000","sessions":{}}"#).unwrap();
        let auth = Auth::load(&config);
        assert!(auth.validate("personal-secret-test-token", &config.username, now()));
        assert!(auth.validate("personal-secret-test-token", &config.username, now() + 1_000_000.0));
        assert!(!auth.validate("wrong-token", &config.username, now()));
    }
}
