//! Persistent mobile device identity & session store (`mobile_session.json`, POSIX 0600 atomic writes).

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

use crate::mobile::{
    constants::*,
    crypto::{generate_zcid, platform_string},
    login::MobileError,
    redact::{mask_id, mask_phone, mask_secret},
};

fn random_uuid_v4_upper() -> Result<String, MobileError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| MobileError::Crypto("getrandom failed for UUID".into()))?;
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    Ok(format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3],
        bytes[4], bytes[5],
        bytes[6], bytes[7],
        bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
    ))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MobileDeviceIdentity {
    pub idfa: String,
    pub vendor_id: String,
    pub zcid: String,
    #[serde(default)]
    pub zcid_timestamp_ms: i64,
    #[serde(default = "default_hardware_model")]
    pub hardware_model: String,
    #[serde(default = "default_platform_model")]
    pub platform_model: String,
    #[serde(default = "default_device_name")]
    pub device_name: String,
    #[serde(default = "default_width")]
    pub width: i32,
    #[serde(default = "default_height")]
    pub height: i32,
    #[serde(default = "default_scale")]
    pub scale: String,
    #[serde(default)]
    pub zdk_sdk_id: Option<String>,
    #[serde(default)]
    pub device_identifier: Option<String>,
    #[serde(default)]
    pub device_identifier_expires_at_ms: Option<i64>,
}

impl fmt::Debug for MobileDeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MobileDeviceIdentity")
            .field("idfa", &mask_secret(&self.idfa))
            .field("vendor_id", &mask_secret(&self.vendor_id))
            .field("zcid", &mask_secret(&self.zcid))
            .field("hardware_model", &self.hardware_model)
            .field("platform_model", &self.platform_model)
            .field("has_zdk_sdk_id", &self.zdk_sdk_id.is_some())
            .field("has_device_identifier", &self.device_identifier.is_some())
            .finish()
    }
}

fn default_hardware_model() -> String {
    "iPhone17,1".to_owned()
}

fn default_platform_model() -> String {
    platform_string(DEFAULT_SHORT_MODEL, DEFAULT_IOS_VERSION, false)
}

fn default_device_name() -> String {
    "iPhone 16 Pro".to_owned()
}

fn default_width() -> i32 {
    402
}

fn default_height() -> i32 {
    874
}

fn default_scale() -> String {
    "3.00".to_owned()
}

/// Hồ sơ thiết bị khai khi đăng nhập chế độ Điện thoại.
/// `Iphone` (mặc định, giữ nguyên hành vi cũ) = «điện thoại chính»; `Ipad` = «máy tính bảng».
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceProfile {
    Iphone,
    Ipad,
}

impl DeviceProfile {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "iphone" | "phone" | "dien_thoai" => Some(Self::Iphone),
            "ipad" | "tablet" | "may_tinh_bang" => Some(Self::Ipad),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Iphone => "iphone",
            Self::Ipad => "ipad",
        }
    }

    /// (hardware_model, short_model, device_name, width, height, scale)
    fn spec(self) -> (&'static str, &'static str, &'static str, i32, i32, &'static str) {
        match self {
            // Phải khớp default_* ở trên: iPhone 16 Pro 402x874 @3x.
            Self::Iphone => ("iPhone17,1", DEFAULT_SHORT_MODEL, "iPhone 16 Pro", 402, 874, "3.00"),
            // ZolaLogin.swift:329-330: iPad16,3 → iPadPro / iPad Pro / 834x1210 @2x.
            Self::Ipad => ("iPad16,3", "iPadPro", "iPad Pro", 834, 1210, "2.00"),
        }
    }
}

impl MobileDeviceIdentity {
    /// Hồ sơ hiện tại suy từ `hardware_model` (iPad… ⇒ Ipad, còn lại ⇒ Iphone).
    pub fn profile(&self) -> DeviceProfile {
        if self.hardware_model.trim().to_ascii_lowercase().starts_with("ipad") {
            DeviceProfile::Ipad
        } else {
            DeviceProfile::Iphone
        }
    }

    /// Đổi hồ sơ thiết bị. Trả `Ok(false)` và KHÔNG đổi gì nếu đã đúng hồ sơ.
    /// Khi đổi: giữ idfa/vendor_id/phiên bản hệ điều hành, tạo lại zcid (zcid mã hoá chuỗi nền tảng
    /// «<shortModel>_@<os>_@NJ») và xoá sdkId/device_identifier của ZDK để cấp lại theo model mới.
    pub fn apply_profile(&mut self, profile: DeviceProfile, now_ms: i64) -> Result<bool, MobileError> {
        if self.profile() == profile {
            return Ok(false);
        }
        let (hw, short, name, width, height, scale) = profile.spec();
        let platform_model = platform_string(short, &self.os_version(), false);
        let zcid = generate_zcid(&self.idfa, &platform_model, now_ms)?;
        self.hardware_model = hw.to_owned();
        self.platform_model = platform_model;
        self.device_name = name.to_owned();
        self.width = width;
        self.height = height;
        self.scale = scale.to_owned();
        self.zcid = zcid;
        self.zcid_timestamp_ms = now_ms;
        self.zdk_sdk_id = None;
        self.device_identifier = None;
        self.device_identifier_expires_at_ms = None;
        Ok(true)
    }

    pub fn generate_new() -> Result<Self, MobileError> {
        let idfa = random_uuid_v4_upper()?;
        let vendor_id = random_uuid_v4_upper()?;
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let platform_model = default_platform_model();
        let zcid = generate_zcid(&idfa, &platform_model, now_ms)?;
        Ok(Self {
            idfa,
            vendor_id,
            zcid,
            zcid_timestamp_ms: now_ms,
            hardware_model: default_hardware_model(),
            platform_model,
            device_name: default_device_name(),
            width: default_width(),
            height: default_height(),
            scale: default_scale(),
            zdk_sdk_id: None,
            device_identifier: None,
            device_identifier_expires_at_ms: None,
        })
    }

    pub fn os_version(&self) -> String {
        self.platform_model
            .split("_@")
            .nth(1)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_IOS_VERSION)
            .to_owned()
    }

    pub fn short_model(&self) -> String {
        self.platform_model
            .split("_@")
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_SHORT_MODEL)
            .to_owned()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SocketServerEntry {
    #[serde(default)]
    pub host_name: String,
    #[serde(default)]
    pub host_port: u16,
    #[serde(default)]
    pub key: i32,
    #[serde(default)]
    pub pub_key: String,
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub aes_key: String,
}

impl fmt::Debug for SocketServerEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SocketServerEntry")
            .field("host_name", &self.host_name)
            .field("host_port", &self.host_port)
            .field("key", &self.key)
            .field("pub_key", &mask_secret(&self.pub_key))
            .field("tag_name", &self.tag_name)
            .finish()
    }
}

impl SocketServerEntry {
    pub fn effective_port(&self) -> u16 {
        if self.host_port > 0 { self.host_port } else { 443 }
    }

    pub fn decoded_pub_key(&self) -> Option<[u8; 32]> {
        let trimmed = self.pub_key.trim();
        if trimmed.is_empty() {
            return None;
        }
        STANDARD.decode(trimmed).ok()?.try_into().ok()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SessionBoxToken {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub expires_at_ms: i64,
}

impl fmt::Debug for SessionBoxToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionBoxToken")
            .field("name", &self.name)
            .field("value", &mask_secret(&self.value))
            .field("domain", &self.domain)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CachedUploadTargets {
    #[serde(default)]
    pub list_urls: Vec<String>,
    #[serde(default)]
    pub chunk_size: Option<usize>,
    #[serde(default)]
    pub fetched_at_ms: i64,
    #[serde(default)]
    pub expires_at_ms: i64,
}

impl CachedUploadTargets {
    pub fn is_fresh(&self, now_ms: i64) -> bool {
        !self.list_urls.is_empty() && self.expires_at_ms > now_ms
    }

    pub fn effective_chunk_size(&self, default_bytes: usize) -> usize {
        self.chunk_size
            .map(|s| s.clamp(256 * 1024, 8 * 1024 * 1024))
            .unwrap_or(default_bytes)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MobileSession {
    pub uid: i64,
    pub session_key: String,
    #[serde(default)]
    pub crypt_key: Vec<u8>,
    #[serde(default)]
    pub zcid: String,
    #[serde(default)]
    pub zcid_is_native: bool,
    #[serde(default = "default_api_key")]
    pub api_key: String,
    #[serde(default = "default_api_secret")]
    pub api_secret: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub avatar_url: String,
    #[serde(default = "default_femc_host")]
    pub femc_host: String,
    #[serde(default = "default_mfetch_host")]
    pub mfetch_host: String,
    #[serde(default = "default_group_api_host")]
    pub group_api_host: String,
    #[serde(default = "default_tapi_host")]
    pub tapi_host: String,
    #[serde(default = "default_friend_host")]
    pub friend_host: String,
    #[serde(default = "default_failover_host")]
    pub failover_url: String,
    #[serde(default = "default_failover_e2ee")]
    pub failover_url_e2ee: String,
    #[serde(default = "default_send_to_me")]
    pub send_to_me_id: i64,
    #[serde(default)]
    pub group_ids: Vec<i64>,
    #[serde(default)]
    pub session_box_tokens: BTreeMap<String, SessionBoxToken>,
    #[serde(default)]
    pub service_hosts: BTreeMap<String, String>,
    #[serde(default)]
    pub service_host_lists: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub service_map_synced_at_ms: i64,
    #[serde(default)]
    pub upload_target_cache: BTreeMap<String, CachedUploadTargets>,
    #[serde(default)]
    pub socket_servers: Vec<SocketServerEntry>,
    #[serde(default)]
    pub key_set_id: Option<String>,
    #[serde(default)]
    pub key_set_value: Option<String>,
    #[serde(default)]
    pub aes_public_id: Option<i64>,
    #[serde(default)]
    pub aes_private_id: Option<i64>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub login_phone: Option<String>,
    #[serde(default)]
    pub expired_code: Option<i32>,
    #[serde(default)]
    pub expired_reason: Option<String>,
    #[serde(default)]
    pub feed_reactions_json: Option<String>,
}

fn default_api_key() -> String {
    DEFAULT_API_KEY.to_owned()
}
fn default_api_secret() -> String {
    DEFAULT_API_SECRET.to_owned()
}
fn default_femc_host() -> String {
    DEFAULT_FEMC_HOST.to_owned()
}
fn default_mfetch_host() -> String {
    DEFAULT_MFETCH_HOST.to_owned()
}
fn default_group_api_host() -> String {
    DEFAULT_GROUP_API_HOST.to_owned()
}
fn default_tapi_host() -> String {
    DEFAULT_TAPI_HOST.to_owned()
}
fn default_friend_host() -> String {
    DEFAULT_FRIEND_HOST.to_owned()
}
fn default_failover_host() -> String {
    DEFAULT_FAILOVER_HOST.to_owned()
}
fn default_failover_e2ee() -> String {
    DEFAULT_FAILOVER_URL_E2EE.to_owned()
}
fn default_send_to_me() -> i64 {
    DEFAULT_SEND_TO_ME_ID
}

impl fmt::Debug for MobileSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MobileSession")
            .field("uid", &mask_id(self.uid))
            .field("session_key", &mask_secret(&self.session_key))
            .field("crypt_key_len", &self.crypt_key.len())
            .field("zcid_is_native", &self.zcid_is_native)
            .field("key_set_id", &self.key_set_id)
            .field("has_key_set_value", &self.key_set_value.is_some())
            .field("has_access_token", &self.access_token.is_some())
            .field(
                "login_phone",
                &self.login_phone.as_deref().map(mask_phone),
            )
            .field("expired_code", &self.expired_code)
            .finish()
    }
}

pub fn normalize_friend_host(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.to_ascii_lowercase().contains("friend.talk.zing.vn") {
        DEFAULT_FRIEND_HOST.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn is_friend_host_key(key: &str) -> bool {
    matches!(key, "friend" | "friend_talk" | "friend_talk_s")
}

fn canonical_alias_keys(key: &str) -> &'static [&'static str] {
    match key {
        "friend" => &["friend", "friend_talk_s", "friend_talk"],
        "tapi" => &["tapi", "tapi_m_s"],
        "api_talk" => &["api_talk", "api_talk_s"],
        "register" => &["register", "register_talk_m_s", "register_talk_m"],
        "register_talk_m_s" => &["register_talk_m_s", "register_talk_m", "register"],
        "setting" | "system_setting_s" => &["system_setting_s", "setting"],
        "alias" | "alias_api_s" => &["alias_api_s", "alias"],
        "failover" | "failover_zaloapp_s" => &["failover_zaloapp_s", "failover"],
        _ => &[],
    }
}

fn normalize_host_for_key(key: &str, raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if is_friend_host_key(key) {
        normalize_friend_host(trimmed)
    } else {
        trimmed.to_owned()
    }
}

pub fn sanitize_service_hosts(hosts: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut clean = BTreeMap::new();
    for (k, v) in hosts {
        let trimmed = v.trim();
        if trimmed.is_empty() || is_forbidden_web_host(trimmed) {
            continue;
        }
        let val = if is_friend_host_key(&k) {
            normalize_friend_host(trimmed)
        } else {
            trimmed.to_owned()
        };
        clean.insert(k, val);
    }
    clean
}

pub fn sanitize_service_host_lists(
    lists: BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, Vec<String>> {
    let mut clean = BTreeMap::new();
    for (k, urls) in lists {
        let mut deduped: Vec<String> = Vec::new();
        for raw in urls {
            let trimmed = raw.trim();
            if trimmed.is_empty() || is_forbidden_web_host(trimmed) {
                continue;
            }
            let val = if is_friend_host_key(&k) {
                normalize_friend_host(trimmed)
            } else {
                trimmed.to_owned()
            };
            let norm = val.trim().trim_end_matches('/');
            if norm.is_empty()
                || deduped
                    .iter()
                    .any(|existing| existing.trim().trim_end_matches('/') == norm)
            {
                continue;
            }
            deduped.push(val);
        }
        if !deduped.is_empty() {
            clean.insert(k, deduped);
        }
    }
    clean
}

fn upload_target_dedup_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("//") {
        let candidate = format!("https:{trimmed}");
        return reqwest::Url::parse(&candidate)
            .map(|u| {
                let s = u.as_str();
                s.strip_prefix("https:").unwrap_or(s).to_owned()
            })
            .unwrap_or_else(|_| trimmed.to_owned());
    }
    reqwest::Url::parse(trimmed)
        .map(|u| u.as_str().to_owned())
        .unwrap_or_else(|_| trimmed.to_owned())
}

fn sanitize_upload_target_urls(urls: Vec<String>) -> Vec<String> {
    let mut deduped: Vec<String> = Vec::new();
    let mut seen_keys: Vec<String> = Vec::new();
    for raw in urls {
        let trimmed = raw.trim().to_owned();
        if trimmed.is_empty() || is_forbidden_web_host(&trimmed) {
            continue;
        }
        let key = upload_target_dedup_key(&trimmed);
        if seen_keys.iter().any(|existing| existing == &key) {
            continue;
        }
        seen_keys.push(key);
        deduped.push(trimmed);
    }
    deduped
}

pub fn sanitize_upload_target_cache(
    cache: BTreeMap<String, CachedUploadTargets>,
) -> BTreeMap<String, CachedUploadTargets> {
    let mut clean = BTreeMap::new();
    for (k, mut entry) in cache {
        let key = k.trim().to_owned();
        if key.is_empty() {
            continue;
        }
        entry.list_urls = sanitize_upload_target_urls(entry.list_urls);
        if entry.list_urls.is_empty() {
            continue;
        }
        clean.insert(key, entry);
    }
    clean
}

impl MobileSession {
    pub fn sanitize(&mut self) {
        self.friend_host = normalize_friend_host(&self.friend_host);
        if self.send_to_me_id <= 0 {
            self.send_to_me_id = DEFAULT_SEND_TO_ME_ID;
        }
        let taken = std::mem::take(&mut self.service_hosts);
        self.service_hosts = sanitize_service_hosts(taken);
        let taken_lists = std::mem::take(&mut self.service_host_lists);
        self.service_host_lists = sanitize_service_host_lists(taken_lists);
        for (k, list) in &self.service_host_lists {
            if !self.service_hosts.contains_key(k) {
                if let Some(first) = list.first() {
                    self.service_hosts.insert(k.clone(), first.clone());
                }
            }
        }
        let taken_upload_cache = std::mem::take(&mut self.upload_target_cache);
        self.upload_target_cache = sanitize_upload_target_cache(taken_upload_cache);
        self.socket_servers
            .retain(|srv| !srv.host_name.trim().is_empty());
        if let Some(ref mut ks_id) = self.key_set_id {
            let trimmed = ks_id.trim().to_owned();
            if trimmed.is_empty() || trimmed == "0" {
                self.key_set_id = None;
            } else {
                *ks_id = trimmed;
            }
        }
        if let Some(ref mut ks_val) = self.key_set_value {
            let trimmed = ks_val.trim().to_owned();
            if trimmed.is_empty() {
                self.key_set_value = None;
            } else {
                *ks_val = trimmed;
            }
        }
        if self.aes_public_id.is_some_and(|v| v < 1) {
            self.aes_public_id = None;
        }
        if self.aes_private_id.is_some_and(|v| v < 1) {
            self.aes_private_id = None;
        }
    }

    pub fn resolved_service_host(&self, key: &str, default_url: &str) -> String {
        if let Some(val) = self.service_hosts.get(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !is_forbidden_web_host(trimmed) {
                return if is_friend_host_key(key) {
                    normalize_friend_host(trimmed)
                } else {
                    trimmed.to_owned()
                };
            }
        }
        if let Some(first) = self
            .service_host_lists
            .get(key)
            .and_then(|list| list.iter().find(|u| !u.trim().is_empty() && !is_forbidden_web_host(u)))
        {
            return if is_friend_host_key(key) {
                normalize_friend_host(first)
            } else {
                first.trim().to_owned()
            };
        }
        for &alias in canonical_alias_keys(key) {
            if alias == key {
                continue;
            }
            if let Some(val) = self.service_hosts.get(alias) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && !is_forbidden_web_host(trimmed) {
                    return if is_friend_host_key(key) || is_friend_host_key(alias) {
                        normalize_friend_host(trimmed)
                    } else {
                        trimmed.to_owned()
                    };
                }
            }
            if let Some(first) = self
                .service_host_lists
                .get(alias)
                .and_then(|list| list.iter().find(|u| !u.trim().is_empty() && !is_forbidden_web_host(u)))
            {
                return if is_friend_host_key(key) || is_friend_host_key(alias) {
                    normalize_friend_host(first)
                } else {
                    first.trim().to_owned()
                };
            }
        }
        if key == "friend" {
            normalize_friend_host(default_url)
        } else {
            default_url.to_owned()
        }
    }

    /// Resolves ordered, deduplicated host candidates from `service_hosts`, `service_host_lists`, and `defaults`.
    pub fn resolved_service_hosts(&self, keys: &[&str], defaults: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push_unique = |candidate: String| {
            let norm = candidate.trim().trim_end_matches('/').to_owned();
            if norm.is_empty() || is_forbidden_web_host(&norm) {
                return;
            }
            if !out
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&norm))
            {
                out.push(norm);
            }
        };

        for &key in keys {
            if let Some(raw) = self.service_hosts.get(key) {
                if !raw.trim().is_empty() && !is_forbidden_web_host(raw) {
                    push_unique(normalize_host_for_key(key, raw));
                }
            }
            if let Some(list) = self.service_host_lists.get(key) {
                for raw in list {
                    if !raw.trim().is_empty() && !is_forbidden_web_host(raw) {
                        push_unique(normalize_host_for_key(key, raw));
                    }
                }
            }
        }

        let has_friend = keys.iter().any(|k| is_friend_host_key(k));
        for &def in defaults {
            let trimmed = def.trim().trim_end_matches('/');
            if trimmed.is_empty() || is_forbidden_web_host(trimmed) {
                continue;
            }
            let val = if has_friend {
                normalize_friend_host(trimmed)
            } else {
                trimmed.to_owned()
            };
            push_unique(val);
        }
        out
    }

    /// Merges a `service_map_all.bin` / `uploadConfig` host map into the session and refreshes convenience fields.
    pub fn apply_service_map(
        &mut self,
        incoming: BTreeMap<String, Vec<String>>,
        synced_at_ms: i64,
    ) {
        let clean = sanitize_service_host_lists(incoming);
        let incoming_keys: std::collections::BTreeSet<String> = clean.keys().cloned().collect();
        for (k, urls) in clean {
            if let Some(first) = urls.first() {
                self.service_hosts.insert(k.clone(), first.clone());
            }
            self.service_host_lists.insert(k, urls);
        }

        const ALIAS_MIRRORS: &[(&str, &[&str])] = &[
            ("tapi", &["tapi_m_s"]),
            ("friend", &["friend_talk_s", "friend_talk"]),
            ("api_talk", &["api_talk_s"]),
            ("register", &["register_talk_m_s", "register_talk_m"]),
            ("setting", &["system_setting_s"]),
            ("alias", &["alias_api_s"]),
            ("failover", &["failover_zaloapp_s"]),
        ];
        for &(target, sources) in ALIAS_MIRRORS {
            if incoming_keys.contains(target) {
                continue;
            }
            for &src in sources {
                if let Some(list) = self.service_host_lists.get(src).cloned() {
                    if let Some(first) = list.first() {
                        self.service_hosts.insert(target.to_owned(), first.clone());
                    }
                    self.service_host_lists.insert(target.to_owned(), list);
                    break;
                }
            }
        }

        if let Some(h) = self.service_hosts.get("fe_mc").cloned() {
            self.femc_host = h;
        }
        if let Some(h) = self.service_hosts.get("fe_gr").cloned() {
            self.mfetch_host = h;
        }
        if let Some(h) = self.service_hosts.get("group_api").cloned() {
            self.group_api_host = h;
        }
        if let Some(h) = self
            .service_hosts
            .get("tapi")
            .or_else(|| self.service_hosts.get("tapi_m_s"))
            .cloned()
        {
            self.tapi_host = h;
        }
        if let Some(h) = self
            .service_hosts
            .get("friend")
            .or_else(|| self.service_hosts.get("friend_talk_s"))
            .or_else(|| self.service_hosts.get("friend_talk"))
            .cloned()
        {
            self.friend_host = normalize_friend_host(&h);
        }
        if let Some(h) = self
            .service_hosts
            .get("failover_zaloapp_s")
            .or_else(|| self.service_hosts.get("failover"))
            .cloned()
        {
            let trimmed = h.trim().trim_end_matches('/');
            if !trimmed.is_empty() && !is_forbidden_web_host(trimmed) {
                self.failover_url = trimmed.to_owned();
                self.failover_url_e2ee = format!("{trimmed}/api/e2e");
            }
        }
        if synced_at_ms > 0 {
            self.service_map_synced_at_ms = synced_at_ms;
        }
        self.sanitize();
    }

    pub fn needs_service_map_sync(&self, now_ms: i64) -> bool {
        (self.service_hosts.is_empty() && self.service_host_lists.is_empty())
            || self.service_map_synced_at_ms <= 0
            || now_ms.saturating_sub(self.service_map_synced_at_ms)
                >= DEFAULT_SERVICE_MAP_SYNC_TTL_MS
    }

    pub fn upload_target_cache_key(upload_feature: u8) -> String {
        upload_feature.to_string()
    }

    pub fn get_upload_target_cache(&self, upload_feature: u8) -> Option<&CachedUploadTargets> {
        self.upload_target_cache
            .get(&Self::upload_target_cache_key(upload_feature))
    }

    pub fn set_upload_target_cache(&mut self, upload_feature: u8, mut entry: CachedUploadTargets) {
        let key = Self::upload_target_cache_key(upload_feature);
        entry.list_urls = sanitize_upload_target_urls(entry.list_urls);
        if entry.list_urls.is_empty() {
            self.upload_target_cache.remove(&key);
        } else {
            self.upload_target_cache.insert(key, entry);
        }
    }

    pub fn apply_refreshed_key_set(&mut self, refreshed: &MobileSession) {
        self.key_set_id = refreshed.key_set_id.clone();
        self.key_set_value = refreshed.key_set_value.clone();
        if let Some(aes_public_id) = refreshed.aes_public_id {
            self.aes_public_id = Some(aes_public_id);
        }
        if let Some(aes_private_id) = refreshed.aes_private_id {
            self.aes_private_id = Some(aes_private_id);
        }
        self.sanitize();
    }

    pub fn decoded_key_set_value(&self) -> Option<[u8; 32]> {
        let raw = self.key_set_value.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        STANDARD.decode(raw).ok()?.try_into().ok()
    }

    pub fn has_valid_key_set(&self) -> bool {
        let Some(ks_id) = self.key_set_id.as_deref().map(str::trim) else {
            return false;
        };
        !ks_id.is_empty()
            && ks_id != "0"
            && ks_id.len() <= 255
            && self.decoded_key_set_value().is_some()
    }

    pub fn is_expired(&self) -> bool {
        self.expired_code.is_some()
    }

    pub fn mark_expired(&mut self, code: i32, reason: &str) {
        self.expired_code = Some(code);
        self.expired_reason = Some(reason.to_owned());
    }

    pub fn can_refresh_key_set(&self) -> bool {
        self.access_token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty())
            && self
                .login_phone
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty())
    }

    pub fn effective_socket_endpoints(&self) -> Vec<(String, u16, String)> {
        let mut endpoints: Vec<(String, u16, String)> = self
            .socket_servers
            .iter()
            .filter_map(|srv| {
                let host = srv.host_name.trim();
                if host.is_empty() || srv.decoded_pub_key().is_none() {
                    return None;
                }
                Some((
                    host.to_owned(),
                    srv.effective_port(),
                    srv.pub_key.trim().to_owned(),
                ))
            })
            .collect();
        if endpoints.is_empty() {
            for &(host, port, pub_key) in DEFAULT_VERIFIED_ENDPOINTS {
                endpoints.push((host.to_owned(), port, pub_key.to_owned()));
            }
        }
        endpoints
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MobileStateFile {
    #[serde(default)]
    pub device: Option<MobileDeviceIdentity>,
    #[serde(default)]
    pub session: Option<MobileSession>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl MobileStateFile {
    pub fn sanitize(&mut self) {
        if let Some(ref mut session) = self.session {
            session.sanitize();
        }
    }
}

#[derive(Clone)]
pub struct MobileSessionStore {
    path: PathBuf,
}

impl MobileSessionStore {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join("mobile_session.json"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<MobileStateFile, MobileError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(MobileStateFile::default());
            }
            Err(e) => return Err(MobileError::Storage(format!("read mobile session failed: {e}"))),
        };
        let mut state: MobileStateFile = serde_json::from_slice(&bytes)
            .map_err(|e| MobileError::Storage(format!("parse mobile session failed: {e}")))?;
        state.sanitize();
        Ok(state)
    }

    pub fn save(&self, state: &MobileStateFile) -> Result<(), MobileError> {
        let mut copy = state.clone();
        copy.sanitize();
        if let Some(parent) = self.path.parent() {
            crate::storage::private_dir(parent)
                .map_err(|e| MobileError::Storage(format!("private_dir failed: {e}")))?;
        }
        let bytes = serde_json::to_vec_pretty(&copy)
            .map_err(|e| MobileError::Storage(format!("serialize mobile session failed: {e}")))?;
        crate::storage::write_private_atomic(&self.path, &bytes)
            .map_err(|e| MobileError::Storage(format!("write mobile session failed: {e}")))
    }

    pub async fn save_async(&self, state: &MobileStateFile) -> Result<(), MobileError> {
        let mut copy = state.clone();
        copy.sanitize();
        if let Some(parent) = self.path.parent().map(Path::to_path_buf) {
            tokio::task::spawn_blocking(move || crate::storage::private_dir(&parent))
                .await
                .map_err(|e| MobileError::Storage(format!("spawn_blocking failed: {e}")))?
                .map_err(|e| MobileError::Storage(format!("private_dir failed: {e}")))?;
        }
        let bytes = serde_json::to_vec_pretty(&copy)
            .map_err(|e| MobileError::Storage(format!("serialize mobile session failed: {e}")))?;
        crate::storage::write_private_atomic_async(&self.path, &bytes)
            .await
            .map_err(|e| MobileError::Storage(format!("write mobile session failed: {e}")))
    }

    pub fn clear_session_keep_device(&self) -> Result<MobileStateFile, MobileError> {
        let mut state = self.load()?;
        state.session = None;
        state.updated_at_ms = (crate::auth::now() * 1000.0) as i64;
        self.save(&state)?;
        Ok(state)
    }

    pub async fn clear_session_keep_device_async(&self) -> Result<MobileStateFile, MobileError> {
        let path = self.path.clone();
        let mut state = match tokio::fs::read(&path).await {
            Ok(bytes) => {
                let mut s: MobileStateFile = serde_json::from_slice(&bytes)
                    .map_err(|e| MobileError::Storage(format!("parse mobile session failed: {e}")))?;
                s.sanitize();
                s
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => MobileStateFile::default(),
            Err(e) => return Err(MobileError::Storage(format!("read mobile session failed: {e}"))),
        };
        state.session = None;
        state.updated_at_ms = (crate::auth::now() * 1000.0) as i64;
        self.save_async(&state).await?;
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    fn sample_session() -> MobileSession {
        let mut service_hosts = BTreeMap::new();
        service_hosts.insert("chat".into(), "https://s1-wpa.chat.zalo.me".into());
        service_hosts.insert("group".into(), "https://wpa.chat.zalo.me".into());
        service_hosts.insert("friend".into(), "https://friend.talk.zing.vn/".into());
        service_hosts.insert("profile".into(), "https://profile.api.zaloapp.com".into());

        MobileSession {
            uid: 100_000_101,
            session_key: "p-5E.100000101.a1.SECRET_SK".into(),
            crypt_key: vec![0x11; 16],
            zcid: "1_ABCDEF".into(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: "Test User".into(),
            avatar_url: "https://ava.zalo.me/x.jpg".into(),
            femc_host: DEFAULT_FEMC_HOST.into(),
            mfetch_host: DEFAULT_MFETCH_HOST.into(),
            group_api_host: DEFAULT_GROUP_API_HOST.into(),
            tapi_host: DEFAULT_TAPI_HOST.into(),
            friend_host: DEFAULT_FRIEND_HOST.into(),
            failover_url: DEFAULT_FAILOVER_HOST.into(),
            failover_url_e2ee: DEFAULT_FAILOVER_URL_E2EE.into(),
            send_to_me_id: 0,
            group_ids: vec![1, 2],
            session_box_tokens: BTreeMap::new(),
            service_hosts,
            service_host_lists: BTreeMap::new(),
            service_map_synced_at_ms: 0,
            upload_target_cache: BTreeMap::new(),
            socket_servers: vec![],
            key_set_id: Some("m8Qp2Vx9Lz4Rn7Tw".into()),
            key_set_value: Some(STANDARD.encode([0x55_u8; 32])),
            aes_public_id: Some(10),
            aes_private_id: Some(20),
            access_token: Some("tok_secret".into()),
            login_phone: Some("+84912345678".into()),
            expired_code: None,
            expired_reason: None,
            feed_reactions_json: None,
        }
    }

    #[test]
    fn save_load_roundtrip_0600_and_filters_forbidden_hosts() {
        let root = Fixture::new();
        let store = MobileSessionStore::new(&root.0);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        assert!(dev.zcid.starts_with("1_"));

        let state = MobileStateFile {
            device: Some(dev.clone()),
            session: Some(sample_session()),
            updated_at_ms: 1_700_000_000_000,
        };
        store.save(&state).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let loaded = store.load().unwrap();
        assert_eq!(loaded.device.as_ref(), Some(&dev));
        let sess = loaded.session.as_ref().unwrap();
        assert_eq!(sess.send_to_me_id, DEFAULT_SEND_TO_ME_ID);
        assert!(!sess.service_hosts.contains_key("chat"));
        assert!(!sess.service_hosts.contains_key("group"));
        assert_eq!(
            sess.service_hosts.get("friend").map(String::as_str),
            Some(DEFAULT_FRIEND_HOST)
        );
        assert_eq!(
            sess.service_hosts.get("profile").map(String::as_str),
            Some("https://profile.api.zaloapp.com")
        );

        let cleared = store.clear_session_keep_device().unwrap();
        assert!(cleared.session.is_none());
        assert_eq!(cleared.device.as_ref(), Some(&dev));

        let dbg = format!("{:?}", sess);
        assert!(!dbg.contains("SECRET_SK"));
        assert!(!dbg.contains("100000101"));
        assert!(!dbg.contains("tok_secret"));
        assert!(!dbg.contains("912345678"));
    }

    #[test]
    fn device_profile_default_is_iphone_and_unchanged() {
        assert_eq!(DeviceProfile::parse("iphone"), Some(DeviceProfile::Iphone));
        assert_eq!(DeviceProfile::parse(" iPad "), Some(DeviceProfile::Ipad));
        assert_eq!(DeviceProfile::parse("tablet"), Some(DeviceProfile::Ipad));
        assert_eq!(DeviceProfile::parse("android"), None);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        assert_eq!(dev.profile(), DeviceProfile::Iphone);
        assert_eq!(dev.hardware_model, "iPhone17,1");
        assert_eq!(dev.platform_model, "iP16Pro_@26.3.1_@NJ");
        assert_eq!(dev.device_name, "iPhone 16 Pro");
        assert_eq!((dev.width, dev.height, dev.scale.as_str()), (402, 874, "3.00"));
        let mut same = dev.clone();
        assert!(!same.apply_profile(DeviceProfile::Iphone, 42).unwrap());
        assert_eq!(same, dev);
        // Tệp cũ (chưa có trường hồ sơ) vẫn đọc ra iPhone.
        let mut old = serde_json::to_value(&dev).unwrap();
        old.as_object_mut().unwrap().remove("hardware_model");
        let old: MobileDeviceIdentity = serde_json::from_value(old).unwrap();
        assert_eq!(old.profile(), DeviceProfile::Iphone);
    }

    #[test]
    fn apply_ipad_profile_rebuilds_zcid_and_persists_per_account_file() {
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        dev.zdk_sdk_id = Some("sdk_old".into());
        dev.device_identifier = Some("2001.OLD".into());
        dev.device_identifier_expires_at_ms = Some(4_102_444_800_000);
        let (idfa, vendor, old_zcid) = (dev.idfa.clone(), dev.vendor_id.clone(), dev.zcid.clone());
        assert!(dev.apply_profile(DeviceProfile::Ipad, 1_700_000_000_123).unwrap());
        assert_eq!(dev.profile(), DeviceProfile::Ipad);
        assert_eq!(dev.hardware_model, "iPad16,3");
        assert_eq!(dev.platform_model, "iPadPro_@26.3.1_@NJ");
        assert_eq!(dev.device_name, "iPad Pro");
        assert_eq!((dev.width, dev.height, dev.scale.as_str()), (834, 1210, "2.00"));
        assert_eq!((dev.idfa.as_str(), dev.vendor_id.as_str()), (idfa.as_str(), vendor.as_str()));
        assert_ne!(dev.zcid, old_zcid);
        assert_eq!(dev.zcid_timestamp_ms, 1_700_000_000_123);
        assert_eq!(
            crate::mobile::crypto::extract_zcid_identity(&dev.zcid),
            (idfa.clone(), "iPadPro_@26.3.1_@NJ".to_owned())
        );
        assert!(dev.zdk_sdk_id.is_none() && dev.device_identifier.is_none());
        assert!(dev.device_identifier_expires_at_ms.is_none());
        assert_eq!(dev.short_model(), "iPadPro");

        let root = Fixture::new();
        let store = MobileSessionStore::new(&root.0);
        store.save(&MobileStateFile { device: Some(dev.clone()), session: None, updated_at_ms: 1 }).unwrap();
        let loaded = store.load().unwrap().device.unwrap();
        assert_eq!(loaded, dev);
        assert_eq!(loaded.profile(), DeviceProfile::Ipad);

        // Quay lại iPhone khôi phục đúng hồ sơ mặc định.
        let mut back = loaded;
        assert!(back.apply_profile(DeviceProfile::Iphone, 1_700_000_000_456).unwrap());
        assert_eq!(back.hardware_model, "iPhone17,1");
        assert_eq!(back.platform_model, "iP16Pro_@26.3.1_@NJ");
        assert_eq!((back.width, back.height, back.scale.as_str()), (402, 874, "3.00"));
    }

    #[test]
    fn upload_target_cache_persists_across_reload_filters_forbidden_and_loads_legacy_json() {
        let root = Fixture::new();
        let store = MobileSessionStore::new(&root.0);
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let mut sess = sample_session();
        sess.set_upload_target_cache(
            1,
            CachedUploadTargets {
                list_urls: vec![
                    "https://s1-wpa.chat.zalo.me/forbidden".into(),
                    "https://a-photo-stal-30.zdn.vn/upload".into(),
                    "https://a-photo-stal-30.zdn.vn/upload".into(),
                    "https://a-photo-stal-15.zdn.vn/upload".into(),
                ],
                chunk_size: Some(2 * 1024 * 1024),
                fetched_at_ms: 1_700_000_000_000,
                expires_at_ms: 1_700_086_400_000,
            },
        );

        let state = MobileStateFile {
            device: Some(dev),
            session: Some(sess),
            updated_at_ms: 1_700_000_000_000,
        };
        store.save(&state).unwrap();

        let reloaded = store.load().unwrap().session.unwrap();
        let cached = reloaded.get_upload_target_cache(1).unwrap();
        assert_eq!(
            cached.list_urls,
            vec![
                "https://a-photo-stal-30.zdn.vn/upload".to_owned(),
                "https://a-photo-stal-15.zdn.vn/upload".to_owned(),
            ]
        );
        assert_eq!(cached.chunk_size, Some(2 * 1024 * 1024));
        assert_eq!(cached.fetched_at_ms, 1_700_000_000_000);
        assert_eq!(cached.expires_at_ms, 1_700_086_400_000);
        assert!(cached.is_fresh(1_700_000_100_000));
        assert!(!cached.is_fresh(1_700_086_400_000));

        // File mobile_session.json đời cũ chưa có trường upload_target_cache vẫn giải mã được.
        let mut legacy_val = serde_json::to_value(&state).unwrap();
        legacy_val
            .get_mut("session")
            .and_then(|s| s.as_object_mut())
            .unwrap()
            .remove("upload_target_cache");
        let legacy_state: MobileStateFile = serde_json::from_value(legacy_val).unwrap();
        assert!(legacy_state.session.unwrap().upload_target_cache.is_empty());
    }

    #[test]
    fn upload_target_cache_preserves_case_sensitive_paths_and_queries() {
        let mut sess = sample_session();
        sess.set_upload_target_cache(
            1,
            CachedUploadTargets {
                list_urls: vec![
                    "https://a-photo-stal-30.zdn.vn/A".into(),
                    "HTTPS://A-PHOTO-STAL-30.ZDN.VN/A".into(),
                    "https://a-photo-stal-30.zdn.vn/a".into(),
                    "https://a-photo-stal-30.zdn.vn/upload?sig=AbC".into(),
                    "https://a-photo-stal-30.zdn.vn/upload?sig=abc".into(),
                ],
                chunk_size: None,
                fetched_at_ms: 1_700_000_000_000,
                expires_at_ms: 1_700_086_400_000,
            },
        );
        let cached = sess.get_upload_target_cache(1).unwrap();
        assert_eq!(
            cached.list_urls,
            vec![
                "https://a-photo-stal-30.zdn.vn/A".to_owned(),
                "https://a-photo-stal-30.zdn.vn/a".to_owned(),
                "https://a-photo-stal-30.zdn.vn/upload?sig=AbC".to_owned(),
                "https://a-photo-stal-30.zdn.vn/upload?sig=abc".to_owned(),
            ]
        );
    }

    #[test]
    fn resolved_service_hosts_isolates_keys_dedups_case_insensitively_and_keeps_default_last() {
        let mut sess = sample_session();
        sess.service_hosts
            .insert("svc_a".into(), "https://Shared.Host.example/".into());
        sess.service_host_lists.insert(
            "svc_a".into(),
            vec![
                "HTTPS://shared.host.example".into(),
                "https://a-secondary.example/".into(),
            ],
        );
        sess.service_host_lists.insert(
            "svc_b".into(),
            vec![
                "https://shared.host.example".into(),
                "https://b-only.example".into(),
            ],
        );

        let a_hosts = sess.resolved_service_hosts(&["svc_a"], &["https://default-a.example/"]);
        assert_eq!(
            a_hosts,
            vec![
                "https://Shared.Host.example".to_owned(),
                "https://a-secondary.example".to_owned(),
                "https://default-a.example".to_owned(),
            ]
        );

        let a_dedup_default = sess.resolved_service_hosts(
            &["svc_a"],
            &["HTTPS://A-SECONDARY.EXAMPLE", "https://default-a.example"],
        );
        assert_eq!(
            a_dedup_default,
            vec![
                "https://Shared.Host.example".to_owned(),
                "https://a-secondary.example".to_owned(),
                "https://default-a.example".to_owned(),
            ]
        );

        let b_hosts = sess.resolved_service_hosts(&["svc_b"], &["https://default-b.example"]);
        assert_eq!(
            b_hosts,
            vec![
                "https://shared.host.example".to_owned(),
                "https://b-only.example".to_owned(),
                "https://default-b.example".to_owned(),
            ]
        );
    }
}
