//! Native iOS 261002 contacts, groups, and user profiles over HTTP (Mode 1 & Mode 2 ZCID) and Socket (392/394/151).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{
    StatusCode,
    header::{ACCEPT, COOKIE, HeaderMap, HeaderName, HeaderValue, USER_AGENT},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::{
    mobile::{
        biz_catalog::{
            CMD_OA_PROFILE, SUBCMD_OA_PROFILE, build_oa_profile_params, normalize_oa_profile,
        },
        constants::*,
        crypto::{
            DEFAULT_MAX_DECOMPRESS_BYTES, aes_cbc_decrypt, decrypt_zcid_params,
            encrypt_zcid_params, gunzip_or_inflate, is_hex, make_signature, md5_hex,
        },
        login::MobileError,
        personal::{check_inner_code, unwrap_socket_value},
        session::{MobileSession, SessionBoxToken},
    },
    store::first,
    zalo::{
        contacts::{
            ContactBook, ContactMeta, MY_DOCUMENTS_NAME, attach_name_aliases,
            classify_contact_meta, is_valid_display_name,
        },
        cursor::text,
    },
};

const FORM_SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_');
const SESSION_BOX_HEADER_NAME: &str = "znw-ss-name";
const SESSION_BOX_HEADER_VALUE: &str = "znw-ss-value";
const CONTACTS_CACHE_TTL: Duration = Duration::from_secs(120);
const CONTACTS_DISK_CACHE_FILE: &str = "mobile_contacts_cache.json";
const PROFILE_TTL: Duration = Duration::from_secs(600);
const PROFILE_MISSING_TTL: Duration = Duration::from_secs(60);
const PROFILE_CACHE_LIMIT: usize = 5_000;
const MAX_GROUP_LIST_PAGES: u32 = 20;
const MAX_HTTP_PROFILE_FALLBACK_BATCH: usize = 10;
const MAX_SOCKET_OA_PROFILE_FALLBACK_BATCH: usize = 10;
const SOCKET_BATCH_PROFILES_CHUNK: usize = 200;

pub const CMD_FRIEND_UIDS: i16 = 392;
pub const SUBCMD_FRIEND_UIDS: i8 = 1;
pub const CMD_BATCH_PROFILES: i16 = 394;
pub const SUBCMD_BATCH_PROFILES: i8 = 1;
pub const CMD_SINGLE_PROFILE: i16 = 151;
pub const SUBCMD_SINGLE_PROFILE: i8 = 4;

// ---------------------------------------------------------------------------
// In-memory contacts & profiles caches (sync Mutex, never held across .await)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct ContactsCache {
    data: Option<Value>,
    at: Option<Instant>,
    fetched: u64,
    retry: Option<Instant>,
    backoff: u64,
}

impl Default for ContactsCache {
    fn default() -> Self {
        Self {
            data: None,
            at: None,
            fetched: 0,
            retry: None,
            backoff: 60,
        }
    }
}

#[derive(Debug, Clone)]
struct ProfileEntry {
    row: Option<Value>,
    at: Instant,
}

#[derive(Debug, Default)]
struct ProfileCache {
    entries: HashMap<String, ProfileEntry>,
    next: Option<Instant>,
}

/// Thread-safe mobile contacts and profile cache backed by `ContactBook`.
/// Uses `std::sync::Mutex` for cache maps (locked synchronously before/after `.await`,
/// never held across `.await`) and `tokio::sync::Mutex` to coalesce concurrent fetches.
pub struct MobileContacts {
    book: Arc<ContactBook>,
    cache: Mutex<ContactsCache>,
    profile_cache: Mutex<ProfileCache>,
    fetch_lock: tokio::sync::Mutex<()>,
}

impl MobileContacts {
    pub fn new(book: Arc<ContactBook>) -> Self {
        Self {
            book,
            cache: Mutex::new(ContactsCache::default()),
            profile_cache: Mutex::new(ProfileCache::default()),
            fetch_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Synchronously clears all cached contacts and profiles (safe inside `logout()`).
    pub fn clear(&self) {
        {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            *cache = ContactsCache::default();
        }
        {
            let mut profiles = self.profile_cache.lock().unwrap_or_else(|e| e.into_inner());
            profiles.entries.clear();
            profiles.next = None;
        }
    }

    pub fn book(&self) -> Arc<ContactBook> {
        Arc::clone(&self.book)
    }

    pub(crate) fn cached_data(&self) -> Option<Value> {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.data.clone()
    }

    pub(crate) fn merge_group_row(&self, norm: &Value) {
        let gid = text(&norm["id"]);
        if gid.is_empty() {
            return;
        }
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rows) = cache
            .data
            .as_mut()
            .and_then(|d| d.get_mut("groups"))
            .and_then(|g| g.get_mut("rows"))
            .and_then(Value::as_array_mut)
        else {
            return;
        };

        if let Some(existing) = rows.iter_mut().find(|r| text(&r["id"]) == gid) {
            if let Some(obj) = existing.as_object_mut() {
                for key in ["name", "avatar"] {
                    let val = text(&norm[key]);
                    if !val.is_empty() {
                        obj.insert(key.to_owned(), Value::String(val));
                    }
                }
                for key in ["members", "top_members"] {
                    if let Some(arr) = norm[key].as_array()
                        && !arr.is_empty()
                    {
                        obj.insert(key.to_owned(), Value::Array(arr.clone()));
                    }
                }
                // member_ids / member_count / member_ids_complete là MỘT bộ: cập nhật cùng nhau hoặc giữ nguyên cả bộ.
                // Phản hồi thiếu (chỉ admins/topMember) không được đè danh sách đầy đủ đang có (Codex vòng 4 — app.js
                // dựa vào cờ complete để lọc người nhận thẻ @).
                let new_complete = norm["member_ids_complete"].as_bool() == Some(true);
                let old_complete = obj.get("member_ids_complete").and_then(Value::as_bool) == Some(true);
                let new_ids = norm["member_ids"].as_array().filter(|a| !a.is_empty());
                if let Some(arr) = new_ids
                    && (new_complete || !old_complete)
                {
                    obj.insert("member_ids".to_owned(), Value::Array(arr.clone()));
                    obj.insert("member_ids_complete".to_owned(), Value::Bool(new_complete));
                    if let Some(count) = norm
                        .get("member_count")
                        .and_then(|v| v.as_u64().or_else(|| value_i64(Some(v)).and_then(|i| u64::try_from(i).ok())))
                        && count > 0
                    {
                        obj.insert("member_count".to_owned(), json!(count));
                    }
                }
            }
        } else {
            rows.push(norm.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Generic helpers
// ---------------------------------------------------------------------------

fn now_ms() -> i64 {
    (crate::auth::now() * 1000.0) as i64
}

fn form_encode(s: &str) -> String {
    utf8_percent_encode(s, FORM_SAFE).to_string()
}

fn form_encode_map(params: &BTreeMap<String, String>) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn find_session_box_token<'a>(
    session: &'a MobileSession,
    url_str: &str,
) -> Option<&'a SessionBoxToken> {
    let host = reqwest::Url::parse(url_str)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
    if let Some(ref h) = host {
        if let Some(exact) = session.session_box_tokens.get(h) {
            return Some(exact);
        }
        for (dom, tok) in &session.session_box_tokens {
            let d = dom.trim().to_ascii_lowercase();
            if d.is_empty() || d == "*" {
                continue;
            }
            let bare = d.strip_prefix('.').unwrap_or(&d);
            if !bare.is_empty() && (h == bare || h.ends_with(&format!(".{bare}"))) {
                return Some(tok);
            }
        }
    }
    session.session_box_tokens.get("*")
}

fn insert_header_checked(
    headers: &mut HeaderMap,
    name: HeaderName,
    value: &str,
    label: &str,
) -> Result<(), MobileError> {
    let hv = HeaderValue::from_str(value).map_err(|_| {
        MobileError::InvalidArgument(format!("Giá trị header {label} không hợp lệ"))
    })?;
    headers.insert(name, hv);
    Ok(())
}

fn apply_session_box_headers(
    headers: &mut HeaderMap,
    session: &MobileSession,
    url_str: &str,
) -> Result<(), MobileError> {
    if let Some(tok) = find_session_box_token(session, url_str) {
        if !tok.name.is_empty() && !tok.value.is_empty() {
            insert_header_checked(
                headers,
                HeaderName::from_static(SESSION_BOX_HEADER_NAME),
                &tok.name,
                SESSION_BOX_HEADER_NAME,
            )?;
            insert_header_checked(
                headers,
                HeaderName::from_static(SESSION_BOX_HEADER_VALUE),
                &tok.value,
                SESSION_BOX_HEADER_VALUE,
            )?;
        }
    }
    Ok(())
}

fn value_i64(val: Option<&Value>) -> Option<i64> {
    match val? {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok())),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

fn value_i32(val: Option<&Value>) -> Option<i32> {
    value_i64(val).and_then(|n| i32::try_from(n).ok())
}

fn first_err_msg(env: &Value, code: i32) -> String {
    ["error_message", "errMessage", "message", "msg"]
        .iter()
        .filter_map(|k| env.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("error_code={code}"))
}

fn random_9digit_public_key() -> i64 {
    let mut bytes = [0_u8; 4];
    let _ = getrandom::fill(&mut bytes);
    let raw = u32::from_le_bytes(bytes) as i64;
    100_000_000_i64 + (raw % 900_000_000_i64)
}

fn active_session_or_err(session: Option<MobileSession>) -> Result<MobileSession, MobileError> {
    let session = session
        .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
    if session.is_expired() {
        return Err(MobileError::SessionExpired {
            code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
            message: session
                .expired_reason
                .clone()
                .unwrap_or_else(|| "Phiên Điện thoại đã hết hạn".into()),
        });
    }
    Ok(session)
}

fn contacts_metadata(
    mut data: Value,
    cached: bool,
    fetched: u64,
    at: Option<Instant>,
    retry: u64,
    stale: bool,
) -> Value {
    data["cached"] = json!(cached);
    data["source"] = json!(if stale {
        "stale"
    } else if cached {
        "cache"
    } else {
        "fresh"
    });
    data["rate_limited"] = json!(retry > 0);
    data["stale"] = json!(stale);
    data["fetched_at"] = json!(fetched);
    data["age_seconds"] = json!(at.map(|t| t.elapsed().as_secs()).unwrap_or(0));
    data["retry_after_seconds"] = json!(retry);
    data
}

/// Persistent disk cache entry for cold-start mobile contacts loading.
///
/// Citations:
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/qov.java:35, 151-156, 698-721, 868-962`
///   (local DB cache first, background refresh, single HTTP call `GET_LOGIN_FRIEND` `/api/friend/loginfriend`
///   independent of group list & message history)
#[derive(Debug, Deserialize)]
struct ContactsDiskCache {
    uid: i64,
    fetched: u64,
    data: Value,
}

#[derive(Serialize)]
struct ContactsDiskCacheRef<'a> {
    uid: i64,
    fetched: u64,
    data: &'a Value,
}

fn contacts_data_has_rows(data: &Value) -> bool {
    let has_friends = data
        .get("friends")
        .and_then(|f| f.get("rows"))
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let has_groups = data
        .get("groups")
        .and_then(|g| g.get("rows"))
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    has_friends || has_groups
}

/// Atomically persists mobile contacts data to `mobile_contacts_cache.json` (0600).
fn save_contacts_disk_cache(dir: &Path, uid: i64, fetched: u64, data: &Value) {
    if uid <= 0 {
        return;
    }
    let _ = crate::storage::private_dir(dir);
    if let Ok(bytes) = serde_json::to_vec(&ContactsDiskCacheRef { uid, fetched, data }) {
        let _ = crate::storage::write_private_atomic(&dir.join(CONTACTS_DISK_CACHE_FILE), &bytes);
    }
}

/// Loads persisted mobile contacts from `mobile_contacts_cache.json`, rejecting mismatched UIDs or invalid JSON.
fn load_contacts_disk_cache(dir: &Path, expected_uid: i64) -> Option<(u64, Value)> {
    if expected_uid <= 0 {
        return None;
    }
    let bytes = std::fs::read(dir.join(CONTACTS_DISK_CACHE_FILE)).ok()?;
    let parsed: ContactsDiskCache = serde_json::from_slice(&bytes).ok()?;
    if parsed.uid != expected_uid || !parsed.data.is_object() {
        return None;
    }
    Some((parsed.fetched, parsed.data))
}

// ---------------------------------------------------------------------------
// Verified HTTP & Crypto helpers
// ---------------------------------------------------------------------------

/// Builds a Mode 1 plaintext-signed GET request (`encryptParams` unset).
///
/// Citations:
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaTransport.swift:65-110` (`buildPlaintextSignedGET`)
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaCrypto.swift:450-459` (`makeSignature`)
pub fn build_mode1_signed_get(
    session: &MobileSession,
    base_url: &str,
    extra: &[(&str, String)],
) -> Result<(String, HeaderMap), MobileError> {
    let trimmed_base = base_url.trim();
    if trimmed_base.is_empty() {
        return Err(MobileError::InvalidArgument("URL trống".into()));
    }
    if is_forbidden_web_host(trimmed_base) {
        return Err(MobileError::SafetyGate(
            "Chặn host Zalo Web không hợp lệ cho iOS Native".into(),
        ));
    }

    let mut params = BTreeMap::new();
    params.insert("client_type".to_owned(), CLIENT_TYPE_IOS.to_string());
    params.insert("client_version".to_owned(), CLIENT_VERSION_IOS.to_string());
    params.insert("api_key".to_owned(), session.api_key.clone());
    params.insert("session_key".to_owned(), session.session_key.clone());
    params.insert("v".to_owned(), API_VERSION_V3.to_owned());
    params.insert("error_code_fallback".to_owned(), "1".to_owned());
    params.insert("call_id".to_owned(), now_ms().to_string());
    for (k, v) in extra {
        params.insert((*k).to_owned(), v.clone());
    }

    let sig = make_signature(&params, &session.api_secret);
    let qs = form_encode_map(&params);
    let sep = if trimmed_base.ends_with('?') {
        ""
    } else if trimmed_base.contains('?') {
        "&"
    } else {
        "?"
    };
    let full_url = if qs.is_empty() {
        format!("{trimmed_base}{sep}sig={sig}")
    } else {
        format!("{trimmed_base}{sep}{qs}&sig={sig}")
    };
    reqwest::Url::parse(&full_url)
        .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;

    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    headers.insert(USER_AGENT, HeaderValue::from_static(UA_UX_HTTP));
    let cookie_val = format!(
        "session_key={}; api_key={}; sig={sig}",
        session.session_key, session.api_key
    );
    insert_header_checked(&mut headers, COOKIE, &cookie_val, "Cookie")?;
    apply_session_box_headers(&mut headers, session, &full_url)?;

    Ok((full_url, headers))
}

/// Builds a Mode 2 ZCID-encrypted GET request (`encryptParams=1`, AES-256-CBC with `paramKey(zcid)`).
///
/// Citations:
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaTransport.swift:112-168` (`buildEncryptedRequest`)
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaCrypto.swift:349-362,461-478` (`paramKey`, `encryptZCIDParams`)
/// - Android `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/dbk.java:23-37` (`paramKey` derivation)
pub fn build_mode2_zcid_get(
    session: &MobileSession,
    base_url: &str,
    inner_extra: Value,
) -> Result<(String, HeaderMap), MobileError> {
    let trimmed_base = base_url.trim();
    if trimmed_base.is_empty() {
        return Err(MobileError::InvalidArgument("URL trống".into()));
    }
    if is_forbidden_web_host(trimmed_base) {
        return Err(MobileError::SafetyGate(
            "Chặn host Zalo Web không hợp lệ cho iOS Native".into(),
        ));
    }

    let mut inner = serde_json::Map::new();
    inner.insert("api_key".to_owned(), json!(session.api_key));
    inner.insert("call_id".to_owned(), json!(now_ms()));
    inner.insert("v".to_owned(), json!(API_VERSION_V3));
    inner.insert("error_code_fallback".to_owned(), json!("1"));
    inner.insert("client_type".to_owned(), json!(CLIENT_TYPE_IOS));
    inner.insert("client_version".to_owned(), json!(CLIENT_VERSION_IOS));
    inner.insert("session_key".to_owned(), json!(session.session_key));
    if let Value::Object(extra_map) = inner_extra {
        for (k, v) in extra_map {
            inner.insert(k, v);
        }
    }

    let enc_hex = encrypt_zcid_params(&Value::Object(inner), &session.zcid)?.to_ascii_uppercase();
    let mut outer = BTreeMap::new();
    outer.insert("api_key".to_owned(), session.api_key.clone());
    outer.insert("data".to_owned(), enc_hex);
    outer.insert("encryptParams".to_owned(), "1".to_owned());

    let sig = make_signature(&outer, &session.api_secret);
    let qs = form_encode_map(&outer);
    let sep = if trimmed_base.ends_with('?') {
        ""
    } else if trimmed_base.contains('?') {
        "&"
    } else {
        "?"
    };
    let full_url = format!("{trimmed_base}{sep}{qs}&sig={sig}");
    reqwest::Url::parse(&full_url)
        .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;

    let zcid_clean = session.zcid.strip_prefix("1_").unwrap_or(&session.zcid);
    let mut headers = HeaderMap::new();
    insert_header_checked(
        &mut headers,
        HeaderName::from_static("zcid"),
        zcid_clean,
        "zcid",
    )?;
    insert_header_checked(
        &mut headers,
        HeaderName::from_static("session_key"),
        &session.session_key,
        "session_key",
    )?;
    headers.insert(HeaderName::from_static("v"), HeaderValue::from_static("v2"));
    let cookie_val = format!("session_key={}", session.session_key);
    insert_header_checked(&mut headers, COOKIE, &cookie_val, "cookie")?;
    headers.insert(
        HeaderName::from_static("retry"),
        HeaderValue::from_static("0"),
    );
    headers.insert(ACCEPT, HeaderValue::from_static("*/*"));
    headers.insert(USER_AGENT, HeaderValue::from_static(UA_UX_HTTP));
    apply_session_box_headers(&mut headers, session, &full_url)?;

    Ok((full_url, headers))
}

/// Decrypts an `isNoised=1` group directory Base64 payload using AES-256-CBC (zero IV)
/// with the 32-byte ASCII lowercase MD5 hex key derived from `seed`.
///
/// Citations:
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaCrypto.swift:571-590` (`noisedGroupAESKey`, `decryptNoisedGroupData`)
/// - Android `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/xsg.java:167-176` (`l`, `m`)
/// - Android `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/m6c.java:40-50` (`a`)
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/xff.java:112-120` (`a`)
pub fn decrypt_noised_group_data(b64_data: &str, seed: &str) -> Result<Value, MobileError> {
    let trimmed = b64_data.trim();
    if trimmed.is_empty() {
        return Err(MobileError::Crypto(
            "Dữ liệu nhóm isNoised đang trống".into(),
        ));
    }
    let key = md5_hex(seed.as_bytes()).into_bytes();
    let ct = STANDARD
        .decode(trimmed)
        .map_err(|e| MobileError::Crypto(format!("Base64 nhóm isNoised không hợp lệ: {e}")))?;
    let pt = aes_cbc_decrypt(&key, &[0_u8; 16], &ct)?;
    let raw = gunzip_or_inflate(&pt, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or(pt);
    serde_json::from_slice::<Value>(&raw).map_err(|e| {
        MobileError::Crypto(format!("JSON giải mã nhóm isNoised không hợp lệ: {e}"))
    })
}

/// Gunzips (if compressed), parses JSON, decrypts ZCID-encrypted `data` hex strings when applicable,
/// and validates `error_code` (`102`/`-96` -> `SessionExpired`, `429` -> rate limit `Server`, `!= 0` -> `Server`).
pub fn unwrap_http_response(raw: &[u8], zcid: &str) -> Result<Value, MobileError> {
    let body = gunzip_or_inflate(raw, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or_else(|| raw.to_vec());
    let mut env: Value = serde_json::from_slice(&body)
        .map_err(|e| MobileError::Transport(format!("Phản hồi JSON HTTP không hợp lệ: {e}")))?;

    if let Some(code) = env
        .get("error_code")
        .or_else(|| env.get("e"))
        .and_then(|v| value_i32(Some(v)))
    {
        if code == ERR_SESSION_EXPIRED || code == ERR_FEMC_INVALID_SESSION {
            return Err(MobileError::SessionExpired {
                code,
                message: first_err_msg(&env, code),
            });
        }
        if code == 429 {
            return Err(MobileError::Server {
                code: 429,
                message: first_err_msg(&env, 429),
            });
        }
        if code != 0 {
            return Err(MobileError::Server {
                code,
                message: first_err_msg(&env, code),
            });
        }
    }

    let is_noised = env
        .get("isNoised")
        .and_then(|v| value_i32(Some(v)))
        == Some(1);
    if !is_noised && !zcid.trim().is_empty() {
        if let Some(data_str) = env
            .get("data")
            .and_then(Value::as_str)
            .map(str::trim)
            .map(str::to_owned)
        {
            if !data_str.is_empty() && is_hex(&data_str) {
                let dec = decrypt_zcid_params(&data_str, zcid)?;
                if let Some(map) = env.as_object_mut() {
                    map.insert("data".to_owned(), dec);
                }
            }
        }
    }

    Ok(env)
}

async fn execute_get_json(
    client: &reqwest::Client,
    url: &str,
    headers: HeaderMap,
    zcid: &str,
    endpoint_tag: &str,
) -> Result<Value, MobileError> {
    let resp = client
        .get(url)
        .headers(headers)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| {
            let is_timeout = e.is_timeout();
            let clean = e.without_url();
            if is_timeout {
                MobileError::Timeout(format!("Quá thời gian gọi {endpoint_tag}: {clean}"))
            } else {
                MobileError::Transport(format!("Lỗi kết nối {endpoint_tag}: {clean}"))
            }
        })?;

    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| MobileError::Transport(format!("Đọc phản hồi {endpoint_tag} thất bại: {}", e.without_url())))?;

    if status == StatusCode::TOO_MANY_REQUESTS {
        if let Ok(env) = serde_json::from_slice::<Value>(&bytes) {
            return Err(MobileError::Server {
                code: 429,
                message: first_err_msg(&env, 429),
            });
        }
        return Err(MobileError::Server {
            code: 429,
            message: format!("Giới hạn tốc độ tại {endpoint_tag} (HTTP 429)"),
        });
    }

    if crate::mobile::service_map::is_retryable_http_status(status) {
        return Err(MobileError::Transport(format!(
            "HTTP {status} tại {endpoint_tag}"
        )));
    }

    if !status.is_success() {
        if !bytes.is_empty() {
            if let Err(err @ (MobileError::SessionExpired { .. } | MobileError::Server { .. })) =
                unwrap_http_response(&bytes, zcid)
            {
                return Err(err);
            }
        }
        return Err(MobileError::Server {
            code: i32::from(status.as_u16()),
            message: format!("HTTP {} tại {endpoint_tag}", status.as_u16()),
        });
    }

    if bytes.is_empty() {
        return Err(MobileError::Transport(format!(
            "Phản hồi rỗng từ {endpoint_tag} (HTTP {})",
            status.as_u16()
        )));
    }

    unwrap_http_response(&bytes, zcid)
}

// ---------------------------------------------------------------------------
// Socket binary param builders & HTTP directory fetchers
// ---------------------------------------------------------------------------

/// Builds the empty parameter body for socket `cmd = 392, sub_cmd = 1` (fetch friend UIDs).
///
/// Citations:
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:1650-1672` (`G0`)
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/qov.java:781-796` (`h`)
pub fn build_friend_uids_socket_params() -> Vec<u8> {
    Vec::new()
}

/// Builds the binary parameter body for socket `cmd = 394, sub_cmd = 1` (batch friend profiles).
/// Layout: `u8(platform_type) || i32LE(client_version) || i32LE(160) || i32LE(uids.len()) || [i32LE(uid) || i32LE(0)]*`.
///
/// Citations:
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7579-7617` (`s1`)
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/qov.java:723-779` (`g`)
pub fn build_batch_profiles_socket_params(
    platform_type: u8,
    client_version: i32,
    uids: &[i32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(13 + uids.len() * 8);
    out.push(platform_type);
    out.extend_from_slice(&client_version.to_le_bytes());
    out.extend_from_slice(&160_i32.to_le_bytes());
    out.extend_from_slice(&(uids.len() as i32).to_le_bytes());
    for &uid in uids {
        out.extend_from_slice(&uid.to_le_bytes());
        out.extend_from_slice(&0_i32.to_le_bytes());
    }
    out
}

/// Builds the binary parameter body for socket `cmd = 151, sub_cmd = 4` (single user profile).
/// Layout: `i32LE(target_uid) || i32LE(version_profile) || i32LE(device_type) || u8(0)`.
///
/// Citations:
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7423-7464` (`r1`)
pub fn build_single_profile_socket_params(
    target_uid: i32,
    version_profile: i32,
    device_type: i32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(13);
    out.extend_from_slice(&target_uid.to_le_bytes());
    out.extend_from_slice(&version_profile.to_le_bytes());
    out.extend_from_slice(&device_type.to_le_bytes());
    out.push(0_u8);
    out
}

fn resolve_bases_with_override(
    session: &MobileSession,
    base_override: Option<&str>,
    keys: &[&str],
    session_host: &str,
    default_host: &str,
) -> Vec<String> {
    match base_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => vec![s.trim_end_matches('/').to_owned()],
        None => {
            let defaults: Vec<&str> =
                if crate::mobile::service_map::is_loopback_http_url(session_host) {
                    vec![session_host]
                } else {
                    vec![session_host, default_host]
                };
            let mut out = session.resolved_service_hosts(keys, &defaults);
            if cfg!(test)
                && out
                    .iter()
                    .any(|u| crate::mobile::service_map::is_loopback_http_url(u))
            {
                out.retain(|u| {
                    !u.starts_with("https://")
                        || crate::mobile::service_map::is_loopback_http_url(u)
                });
            }
            out
        }
    }
}

/// Fetches the friend list via `GET {friend_host}/api/friend/loginfriend?` (Mode 2 ZCID).
///
/// Citations:
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:1591-1641` (`listFriends`)
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:1838-1854` (`H1`)
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/qov.java:698-721` (`f`)
pub async fn fetch_friends_http(
    client: &reqwest::Client,
    session: &MobileSession,
    base_override: Option<&str>,
) -> Result<Value, MobileError> {
    let bases = resolve_bases_with_override(
        session,
        base_override,
        &["friend", "friend_talk_s", "friend_talk"],
        &session.friend_host,
        DEFAULT_FRIEND_HOST,
    );
    let inner_extra = json!({
        "avtSize": 120,
        "avatarSize": 120,
        "actiontime": 1,
        "type": CLIENT_TYPE_IOS,
        "isSorted": 1,
    });
    let mut last_err: Option<MobileError> = None;
    let mut env_opt: Option<Value> = None;
    for friend_base in &bases {
        let base_url = format!("{friend_base}/api/friend/loginfriend?");
        let (full_url, headers) = build_mode2_zcid_get(session, &base_url, inner_extra.clone())?;
        match execute_get_json(
            client,
            &full_url,
            headers,
            &session.zcid,
            "api/friend/loginfriend",
        )
        .await
        {
            Ok(env) => {
                env_opt = Some(env);
                break;
            }
            Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    let env = match env_opt {
        Some(env) => env,
        None => {
            return Err(last_err.unwrap_or_else(|| {
                MobileError::InvalidArgument("Không có friend host hợp lệ".into())
            }));
        }
    };
    if !env["data"].is_null() {
        Ok(env["data"].clone())
    } else {
        Ok(env)
    }
}

/// Fetches joined groups with pagination via `GET {group_api_host}/group/list?` (Mode 1),
/// decrypting `isNoised == 1` payloads with `MD5("{uid}{publicKey}")` and normalizing rows.
///
/// Citations:
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:503-541` (`listJoinedGroups`)
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:2670-2688` (`O0`)
/// - Android `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/m6c.java:53-82` (`b`)
/// - Android `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/jg.java:103-220` (`b`)
pub async fn fetch_groups_http(
    client: &reqwest::Client,
    session: &MobileSession,
    base_override: Option<&str>,
) -> Result<(Vec<Value>, Vec<i64>, Value), MobileError> {
    let bases = resolve_bases_with_override(
        session,
        base_override,
        &["group_api"],
        &session.group_api_host,
        DEFAULT_GROUP_API_HOST,
    );
    if bases.is_empty() {
        return Err(MobileError::InvalidArgument(
            "Không có group_api host hợp lệ".into(),
        ));
    }

    let mut active_base: Option<String> = None;
    let mut rows = Vec::new();
    let mut group_ids = Vec::new();
    let mut seen_gids = HashSet::new();
    let mut pages_raw = Vec::new();
    let mut last_group_id = "0".to_owned();

    for page in 1_u32..=MAX_GROUP_LIST_PAGES {
        let public_key = random_9digit_public_key();
        let extra = [
            ("publicKey", public_key.to_string()),
            ("avatar_size", "120".to_owned()),
            ("page", page.to_string()),
            ("last_group_id", last_group_id.clone()),
            ("tip", "0".to_owned()),
            ("reddot", "0".to_owned()),
        ];
        let mut env = if let Some(ref group_base) = active_base {
            let endpoint = format!("{group_base}/group/list?");
            let (full_url, headers) = build_mode1_signed_get(session, &endpoint, &extra)?;
            execute_get_json(client, &full_url, headers, &session.zcid, "group/list").await?
        } else {
            let mut last_err: Option<MobileError> = None;
            let mut found: Option<(String, Value)> = None;
            for candidate in &bases {
                let endpoint = format!("{candidate}/group/list?");
                let (full_url, headers) = build_mode1_signed_get(session, &endpoint, &extra)?;
                match execute_get_json(client, &full_url, headers, &session.zcid, "group/list")
                    .await
                {
                    Ok(v) => {
                        found = Some((candidate.clone(), v));
                        break;
                    }
                    Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                        last_err = Some(err);
                    }
                    Err(err) => return Err(err),
                }
            }
            match found {
                Some((winning_base, v)) => {
                    active_base = Some(winning_base);
                    v
                }
                None => {
                    return Err(last_err.unwrap_or_else(|| {
                        MobileError::InvalidArgument("Không có group_api host hợp lệ".into())
                    }));
                }
            }
        };

        if env.get("isNoised").and_then(|v| value_i32(Some(v))) == Some(1) {
            let b64 = env.get("data").and_then(Value::as_str).ok_or_else(|| {
                MobileError::Crypto("Phản hồi group/list isNoised=1 thiếu chuỗi data".into())
            })?;
            let seed = format!("{}{}", session.uid, public_key);
            let decrypted = decrypt_noised_group_data(b64, &seed)?;
            if let Some(map) = env.as_object_mut() {
                map.insert("data".to_owned(), decrypted);
            }
        }

        let data = env.get("data").unwrap_or(&env).clone();
        pages_raw.push(data.clone());

        let raw_list = data
            .as_array()
            .or_else(|| {
                ["data", "groups", "list", "groupList"]
                    .iter()
                    .find_map(|k| data.get(*k).and_then(Value::as_array))
            });

        if let Some(items) = raw_list {
            for item in items {
                let id_str = first(item, &["groupId", "id", "gid"]);
                if let Ok(gid) = id_str.parse::<i64>() {
                    if gid > 0 && seen_gids.insert(gid) {
                        group_ids.push(gid);
                        rows.push(normalize_group_row(&id_str, item));
                    }
                }
            }
        }

        let has_more = data
            .get("hasMoreList")
            .and_then(|v| v.as_bool().or_else(|| value_i64(Some(v)).map(|n| n != 0)))
            .unwrap_or(false);
        if !has_more {
            break;
        }
        let next_last = first(&data, &["lastGroupId", "last_group_id"]);
        if next_last.is_empty() || next_last == last_group_id {
            break;
        }
        last_group_id = next_last;
    }

    let raw = if pages_raw.len() == 1 {
        pages_raw.into_iter().next().unwrap_or(Value::Null)
    } else {
        json!({ "pages": pages_raw })
    };
    Ok((rows, group_ids, raw))
}

/// Fetches detailed group metadata via `GET {group_api_host}/group/info?` (Mode 1),
/// decrypting `isNoised == 1` payloads with `MD5("{uid}{gid}{publicKey}")`.
///
/// Citations:
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:543-577` (`getGroupInfo`)
/// - Android `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/u6x.java:125-143` (`f`)
/// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/xff.java:51-137` (`a`)
pub async fn fetch_group_info_http(
    client: &reqwest::Client,
    session: &MobileSession,
    gid: i64,
    base_override: Option<&str>,
) -> Result<Value, MobileError> {
    if gid <= 0 {
        return Err(MobileError::InvalidArgument("group_id không hợp lệ".into()));
    }
    let bases = resolve_bases_with_override(
        session,
        base_override,
        &["group_api"],
        &session.group_api_host,
        DEFAULT_GROUP_API_HOST,
    );

    let public_key = random_9digit_public_key();
    let extra = [
        ("group_id", gid.to_string()),
        ("publicKey", public_key.to_string()),
        ("avatar_size", "120".to_owned()),
        ("filterType", "0".to_owned()),
        ("checkStatus", "0".to_owned()),
    ];
    let mut last_err: Option<MobileError> = None;
    let mut env_opt: Option<Value> = None;
    for group_base in &bases {
        let endpoint = format!("{group_base}/group/info?");
        let (full_url, headers) = build_mode1_signed_get(session, &endpoint, &extra)?;
        match execute_get_json(client, &full_url, headers, &session.zcid, "group/info").await {
            Ok(env) => {
                env_opt = Some(env);
                break;
            }
            Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    let mut env = match env_opt {
        Some(env) => env,
        None => {
            return Err(last_err.unwrap_or_else(|| {
                MobileError::InvalidArgument("Không có group_api host hợp lệ".into())
            }));
        }
    };

    if env.get("isNoised").and_then(|v| value_i32(Some(v))) == Some(1) {
        let b64 = env.get("data").and_then(Value::as_str).ok_or_else(|| {
            MobileError::Crypto("Phản hồi group/info isNoised=1 thiếu chuỗi data".into())
        })?;
        let seed = format!("{}{}{}", session.uid, gid, public_key);
        let decrypted = decrypt_noised_group_data(b64, &seed)?;
        if let Some(map) = env.as_object_mut() {
            map.insert("data".to_owned(), decrypted);
        }
    }

    let data = env.get("data").unwrap_or(&env);
    let grp = data
        .get("group")
        .filter(|v| v.is_object())
        .unwrap_or(data);
    Ok(grp.clone())
}

/// Fetches a user's profile via `GET {tapi_host}/api/contact/getProfile?` (Mode 1).
///
/// Citations:
/// - `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:579-610` (`getUserProfile`)
pub async fn fetch_user_profile_http(
    client: &reqwest::Client,
    session: &MobileSession,
    uid: i64,
    base_override: Option<&str>,
) -> Result<Value, MobileError> {
    if uid <= 0 {
        return Err(MobileError::InvalidArgument("uid không hợp lệ".into()));
    }
    let bases = resolve_bases_with_override(
        session,
        base_override,
        &["tapi", "tapi_m_s"],
        &session.tapi_host,
        DEFAULT_TAPI_HOST,
    );

    let extra = [
        ("id", uid.to_string()),
        ("avatarSize", "120".to_owned()),
        ("method", "getProfile".to_owned()),
    ];
    let mut last_err: Option<MobileError> = None;
    let mut env_opt: Option<Value> = None;
    for tapi_base in &bases {
        let endpoint = format!("{tapi_base}/api/contact/getProfile?");
        let (full_url, headers) = build_mode1_signed_get(session, &endpoint, &extra)?;
        match execute_get_json(
            client,
            &full_url,
            headers,
            &session.zcid,
            "api/contact/getProfile",
        )
        .await
        {
            Ok(env) => {
                env_opt = Some(env);
                break;
            }
            Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    let env = match env_opt {
        Some(env) => env,
        None => {
            return Err(last_err.unwrap_or_else(|| {
                MobileError::InvalidArgument("Không có tapi host hợp lệ".into())
            }));
        }
    };

    let data = env.get("data").unwrap_or(&env);
    let mut prof = data
        .get("profile")
        .filter(|v| v.is_object())
        .unwrap_or(data)
        .clone();
    if let Some(obj) = prof.as_object_mut() {
        if !obj.contains_key("userId") && !obj.contains_key("id") && !obj.contains_key("uid") {
            obj.insert("userId".to_owned(), json!(uid));
        }
    }
    Ok(prof)
}

// ---------------------------------------------------------------------------
// Normalization matching `src/zalo/contacts.rs` and `contacts/profiles.rs`
// ---------------------------------------------------------------------------

fn valid_profile_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

pub fn valid_profile_ids(ids: &[String]) -> bool {
    ids.len() <= 50 && ids.iter().all(|id| valid_profile_id(id))
}

fn normalize_profile(value: &Value, fallback: &str) -> Option<Value> {
    let orig = value;
    let value = if value["profile"].is_object() {
        &value["profile"]
    } else {
        value
    };
    let id = first(value, &["id", "userId", "uid"]);
    let id = if id.is_empty() {
        fallback.to_owned()
    } else {
        id
    };
    if !valid_profile_id(&id) {
        return None;
    }
    let name: String = first(
        value,
        &[
            "displayName",
            "dName",
            "dpn",
            "zaloName",
            "name",
            "display_name",
            "zalo_name",
            "username",
        ],
    )
    .chars()
    .filter(|c| !c.is_control())
    .take(256)
    .collect();
    let avatar: String = first(value, &["avatar", "avt", "fullAvt"])
        .chars()
        .filter(|c| !c.is_control())
        .take(4096)
        .collect();
    let mut row = json!({ "id": id, "name": name, "avatar": avatar });
    attach_name_aliases(&mut row, value, &name);
    let meta = classify_contact_meta(orig, false, false);
    meta.attach_to_value(&mut row);
    Some(row)
}

fn oa_profile_to_contact_row(
    raw: &Value,
    zcid: Option<&str>,
    oa_id: i32,
    canon_id: &str,
) -> Result<Option<Value>, MobileError> {
    if !valid_profile_id(canon_id) {
        return Ok(None);
    }
    let prof_val = unwrap_socket_value(raw.clone(), zcid)?;
    check_inner_code(&prof_val)?;
    let norm = normalize_oa_profile(&prof_val, None, oa_id);
    let raw_name = text(&norm["displayName"]);
    let name_src = if raw_name.is_empty() {
        text(&norm["username"])
    } else {
        raw_name
    };
    let name: String = name_src.chars().filter(|c| !c.is_control()).take(256).collect();
    let avatar: String = text(&norm["avatar"])
        .chars()
        .filter(|c| !c.is_control())
        .take(4096)
        .collect();
    if name.is_empty() && avatar.is_empty() {
        return Ok(None);
    }
    let mut row = json!({ "id": canon_id, "name": name, "avatar": avatar });
    let mut meta = classify_contact_meta(&prof_val, false, false);
    if norm["is_oa"] == true || oa_id > 0 {
        meta.merge(&ContactMeta::oa());
    }
    if meta.description.is_empty() {
        let desc: String = text(&norm["description"])
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        if !desc.is_empty() {
            meta.description = desc;
        }
    }
    meta.attach_to_value(&mut row);
    Ok(Some(row))
}

fn parse_profile_rows(raw: &Value) -> Vec<Value> {
    let data = ["changed_profiles", "profiles", "items", "data"]
        .iter()
        .find_map(|key| {
            raw.get(*key)
                .filter(|v| v.is_array() || v.is_object())
        })
        .unwrap_or(raw);
    if let Some(array) = data.as_array() {
        array
            .iter()
            .take(50)
            .filter_map(|v| normalize_profile(v, ""))
            .collect()
    } else {
        data.as_object()
            .into_iter()
            .flatten()
            .take(50)
            .filter_map(|(id, v)| normalize_profile(v, id))
            .collect()
    }
}

fn friend_rows(raw: &Value, send2me_id: &str) -> Vec<Value> {
    let items = raw.as_array().or_else(|| {
        ["friends", "items", "list", "data", "rows"]
            .iter()
            .find_map(|key| raw[*key].as_array())
    });
    let mut rows: Vec<Value> = items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let orig = item;
            let item = if item["profile"].is_object() {
                &item["profile"]
            } else {
                item
            };
            let id = first(item, &["userId", "id", "uid"]);
            let mut name = first(
                item,
                &[
                    "displayName",
                    "dName",
                    "dpn",
                    "zaloName",
                    "name",
                    "display_name",
                    "zalo_name",
                    "username",
                ],
            );
            if id.is_empty() && name.is_empty() {
                None
            } else {
                let is_send2me = !send2me_id.is_empty() && id == send2me_id;
                if is_send2me && !is_valid_display_name(&name, &id) {
                    name = MY_DOCUMENTS_NAME.to_owned();
                }
                let meta = classify_contact_meta(orig, is_send2me, false);
                let mut row = json!({
                    "id": id,
                    "name": name,
                    "avatar": first(item, &["avatar", "avt", "fullAvt"])
                });
                attach_name_aliases(&mut row, item, &name);
                meta.attach_to_value(&mut row);
                Some(row)
            }
        })
        .collect();
    if !send2me_id.is_empty() && !rows.iter().any(|r| text(&r["id"]) == send2me_id) {
        let mut cloud_row = json!({
            "id": send2me_id,
            "name": MY_DOCUMENTS_NAME,
            "avatar": ""
        });
        crate::zalo::contacts::ContactMeta::cloud().attach_to_value(&mut cloud_row);
        rows.insert(0, cloud_row);
    }
    rows
}

fn normalize_group_row(id: &str, info: &Value) -> Value {
    let member_id = |v: &Value| {
        if v.is_object() {
            first(v, &["id", "userId", "uid"])
        } else {
            text(v)
        }
    };
    let top_source = info["topMember"]
        .as_array()
        .or_else(|| info["top_member"].as_array())
        .or_else(|| info["currentMems"].as_array())
        .or_else(|| info["members"].as_array());

    let members: Vec<String> = top_source
        .into_iter()
        .flatten()
        .map(member_id)
        .filter(|s| !s.is_empty())
        .take(20)
        .collect();
    let top_members: Vec<Value> = top_source
        .into_iter()
        .flatten()
        .filter_map(|v| normalize_profile(v, ""))
        .take(20)
        .collect();

    let mut ids = members.clone();
    let mut truncated = false;
    for key in [
        "memberIds",
        "currentMems",
        "updateMems",
        "members",
        "admins",
        "adminIds",
        "memVerList",
    ] {
        for v in info[key].as_array().into_iter().flatten() {
            let mid = member_id(v);
            let mid = if key == "memVerList" {
                mid.split('_').next().unwrap_or("").to_owned()
            } else {
                mid
            };
            if !mid.is_empty() && mid != "0" && !ids.contains(&mid) {
                if ids.len() < 5_000 {
                    ids.push(mid);
                } else {
                    truncated = true;
                }
            }
        }
    }
    for key in ["creatorId", "owner_id", "ownerId"] {
        if let Some(v) = info.get(key) {
            let mid = member_id(v);
            let mid = mid.trim();
            if !mid.is_empty()
                && mid.bytes().all(|b| b.is_ascii_digit())
                && mid.parse::<u64>().is_ok_and(|n| n > 0)
                && !ids.iter().any(|x| x == mid)
            {
                if ids.len() < 5_000 {
                    ids.push(mid.to_owned());
                } else {
                    truncated = true;
                }
            }
        }
    }

    let explicit_count = ["totalMember", "totalMembers", "numMember", "member_count"]
        .iter()
        .find_map(|k| value_i64(info.get(*k)))
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| *n > 0);
    let count = explicit_count.unwrap_or_else(|| {
        info["memberIds"]
            .as_array()
            .filter(|v| !v.is_empty())
            .or_else(|| info["currentMems"].as_array().filter(|v| !v.is_empty()))
            .or_else(|| info["members"].as_array().filter(|v| !v.is_empty()))
            .map_or(members.len(), Vec::len) as u64
    });
    let has_full_member_source = ["memberIds", "currentMems", "members", "memVerList"]
        .iter()
        .any(|k| info[*k].as_array().is_some_and(|v| !v.is_empty()));
    let member_ids_complete = !ids.is_empty()
        && has_full_member_source
        && !truncated
        && explicit_count.map_or(true, |c| (ids.len() as u64) >= c);

    json!({
        "id": id,
        "name": first(info, &["name", "groupName", "title", "displayName"]),
        "avatar": first(info, &["avt", "avatar", "fullAvt"]),
        "members": members,
        "member_ids": ids,
        "member_count": count,
        "member_ids_complete": member_ids_complete,
        "top_members": top_members,
    })
}

fn extract_group_info_socket_object(val: &Value) -> Value {
    let inner = val
        .get("data")
        .filter(|v| v.is_object())
        .unwrap_or(val);
    inner
        .get("group")
        .or_else(|| inner.get("ginfo"))
        .or_else(|| inner.get("groupInfo"))
        .filter(|v| v.is_object())
        .unwrap_or(inner)
        .clone()
}

fn merge_group_info_socket(grp: &mut Value, sock: &Value, gid_str: &str) {
    if !grp.is_object() {
        *grp = json!({});
    }
    let cur_name = first(grp, &["name", "groupName", "title", "displayName"]);
    let cur_avt = first(grp, &["avt", "avatar", "fullAvt"]);
    let cur_desc = first(grp, &["desc", "description"]);
    let has_total = ["totalMembers", "totalMember", "numMember", "member_count"]
        .iter()
        .any(|k| value_i64(grp.get(*k)).is_some_and(|n| n > 0));

    let Some(obj) = grp.as_object_mut() else {
        return;
    };
    let sock_name = first(sock, &["name", "groupName", "title", "displayName"]);
    if !is_valid_display_name(&cur_name, gid_str) && is_valid_display_name(&sock_name, gid_str) {
        obj.insert("name".to_owned(), json!(sock_name.trim()));
    }
    let sock_avt = first(sock, &["avt", "avatar", "fullAvt"]);
    if cur_avt.is_empty() && !sock_avt.is_empty() {
        obj.insert("avt".to_owned(), json!(sock_avt.clone()));
        obj.insert("avatar".to_owned(), json!(sock_avt));
    }
    let sock_desc = first(sock, &["desc", "description"]);
    if cur_desc.is_empty() && !sock_desc.is_empty() {
        obj.insert("desc".to_owned(), json!(sock_desc));
    }
    if !has_total
        && let Some(total) = ["totalMembers", "totalMember", "numMember", "member_count"]
            .iter()
            .find_map(|k| value_i64(sock.get(*k)))
            .filter(|&n| n > 0)
    {
        obj.insert("totalMembers".to_owned(), json!(total));
    }
    for key in [
        "admins",
        "adminIds",
        "currentMems",
        "memberIds",
        "topMember",
        "creatorId",
        "ownerId",
        "type",
        "setting",
        "extraInfo",
    ] {
        let missing = match obj.get(key) {
            None | Some(Value::Null) => true,
            Some(Value::Array(a)) => a.is_empty(),
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        };
        if missing
            && let Some(val) = sock.get(key)
            && !val.is_null()
        {
            obj.insert(key.to_owned(), val.clone());
        }
    }
}

pub(crate) fn check_socket_json_error(val: &Value) -> Result<(), MobileError> {
    if let Some(code) = val
        .get("error_code")
        .or_else(|| val.get("e"))
        .and_then(|v| value_i32(Some(v)))
    {
        if code == ERR_SESSION_EXPIRED || code == ERR_FEMC_INVALID_SESSION {
            return Err(MobileError::SessionExpired {
                code,
                message: first_err_msg(val, code),
            });
        }
        if code != 0 {
            return Err(MobileError::Server {
                code,
                message: first_err_msg(val, code),
            });
        }
    }
    Ok(())
}

fn extract_numeric_uids_from_socket_392(val: &Value) -> Vec<i32> {
    let arr = val
        .get("data")
        .and_then(|d| {
            d.as_array()
                .or_else(|| d.get("data").and_then(Value::as_array))
                .or_else(|| d.get("uids").and_then(Value::as_array))
        })
        .or_else(|| val.as_array());

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in arr.into_iter().flatten() {
        let uid_opt = value_i64(Some(item)).or_else(|| {
            item.as_object()
                .and_then(|_| ["id", "uid", "userId"].iter().find_map(|k| value_i64(item.get(*k))))
        });
        if let Some(uid) = uid_opt {
            if let Ok(u) = u32::try_from(uid) {
                if u > 0 {
                    let uid_i32 = u as i32;
                    if seen.insert(uid_i32) {
                        out.push(uid_i32);
                    }
                }
            }
        }
    }
    out
}

fn remaining_secs(next: Option<Instant>) -> u64 {
    next.map(|at| {
        at.saturating_duration_since(Instant::now())
            .as_secs_f64()
            .ceil() as u64
    })
    .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// MobileRuntime contacts / profiles / user / group API
// ---------------------------------------------------------------------------

impl super::MobileRuntime {
    async fn fetch_friends_socket_fallback(&self) -> Result<Value, MobileError> {
        let uids_resp = self
            .send_socket_command(
                CMD_FRIEND_UIDS,
                SUBCMD_FRIEND_UIDS,
                build_friend_uids_socket_params(),
            )
            .await?;
        check_socket_json_error(&uids_resp)?;
        let uids = extract_numeric_uids_from_socket_392(&uids_resp);
        if uids.is_empty() {
            return Ok(json!([]));
        }

        let mut all_friends = Vec::new();
        for chunk in uids.chunks(SOCKET_BATCH_PROFILES_CHUNK) {
            let params =
                build_batch_profiles_socket_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, chunk);
            let resp = self
                .send_socket_command(CMD_BATCH_PROFILES, SUBCMD_BATCH_PROFILES, params)
                .await?;
            check_socket_json_error(&resp)?;
            let data = resp
                .get("data")
                .and_then(|d| {
                    d.as_array()
                        .or_else(|| d.get("data").and_then(Value::as_array))
                })
                .or_else(|| resp.as_array());
            if let Some(arr) = data {
                all_friends.extend(arr.iter().cloned());
            }
        }
        Ok(Value::Array(all_friends))
    }

    /// Fetches friends (`/api/friend/loginfriend` with socket fallback) and joined groups (`/group/list`) concurrently.
    ///
    /// Citations:
    /// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/qov.java:35, 151-156, 698-721, 868-962`
    async fn fetch_contacts_fresh(
        &self,
        start_gen: u64,
        session: &MobileSession,
    ) -> Result<(Value, Vec<i64>), MobileError> {
        let client = self.http_client()?;

        let friends_fut = async {
            match fetch_friends_http(&client, session, None).await {
                Ok(v) => Ok(v),
                Err(err @ MobileError::SessionExpired { .. }) => Err(err),
                Err(http_err) => {
                    if self.status().connected {
                        self.fetch_friends_socket_fallback()
                            .await
                            .map_err(|fb_err| match fb_err {
                                err @ MobileError::SessionExpired { .. } => err,
                                _ => http_err,
                            })
                    } else {
                        Err(http_err)
                    }
                }
            }
        };
        let groups_fut = fetch_groups_http(&client, session, None);

        let (friends_res, groups_res) = tokio::join!(friends_fut, groups_fut);

        let friends_raw = match friends_res {
            Ok(v) => v,
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired_for_gen(start_gen, code, &message)
                    .await;
                return Err(MobileError::SessionExpired { code, message });
            }
            Err(e) => {
                if let Err(MobileError::SessionExpired { code, message }) = groups_res {
                    self.mark_session_expired_for_gen(start_gen, code, &message)
                        .await;
                    return Err(MobileError::SessionExpired { code, message });
                }
                return Err(e);
            }
        };

        let (group_rows, group_ids, groups_raw) = match groups_res {
            Ok(res) => res,
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired_for_gen(start_gen, code, &message)
                    .await;
                return Err(MobileError::SessionExpired { code, message });
            }
            Err(e) => return Err(e),
        };

        let s2m = if session.send_to_me_id > 0 {
            session.send_to_me_id.to_string()
        } else {
            self.inner.contact_book.send2me_id()
        };
        let friend_rows = friend_rows(&friends_raw, &s2m);
        let data = json!({
            "friends": { "rows": friend_rows, "raw": friends_raw },
            "groups": { "rows": group_rows, "raw": groups_raw },
        });
        Ok((data, group_ids))
    }

    /// Returns friends & joined groups with 120s caching, disk cold-start fallback, and exponential 429 backoff.
    ///
    /// Citations:
    /// - Android `tham-khao/apk-26-11-02/java-dex/sources/defpackage/qov.java:35, 151-156, 698-721, 868-962`
    pub async fn get_contacts(&self, force: bool) -> Result<Value, MobileError> {
        self.get_contacts_inner(force, true).await
    }

    pub(crate) async fn get_contacts_inner(
        &self,
        force: bool,
        trigger_reconcile: bool,
    ) -> Result<Value, MobileError> {
        let (start_gen, session) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        let session = active_session_or_err(Some(session))?;

        // Fast-path cache check (never holds MutexGuard across .await).
        let should_check_disk = {
            let cache = self
                .inner
                .contacts_cache
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let retry = cache
                .retry
                .map(|t| t.saturating_duration_since(Instant::now()).as_secs())
                .unwrap_or(0);
            if retry > 0 || (!force && cache.at.is_some_and(|t| t.elapsed() < CONTACTS_CACHE_TTL))
            {
                if let Some(ref data) = cache.data {
                    return Ok(contacts_metadata(
                        data.clone(),
                        true,
                        cache.fetched,
                        cache.at,
                        retry,
                        retry > 0,
                    ));
                }
                if retry > 0 {
                    return Err(MobileError::Server {
                        code: 429,
                        message: format!("Danh bạ đang bị giới hạn tốc độ, thử lại sau {retry}s"),
                    });
                }
            }
            if !force
                && retry == 0
                && cache.at.is_none()
                && let Some(ref data) = cache.data
                && self.inner.contacts_cache.fetch_lock.try_lock().is_err()
            {
                return Ok(contacts_metadata(
                    data.clone(),
                    true,
                    cache.fetched,
                    None,
                    0,
                    true,
                ));
            }
            !force && retry == 0 && cache.data.is_none()
        };

        if should_check_disk {
            let dir = self.inner.dir.clone();
            let uid = session.uid;
            let disk_hit = tokio::task::spawn_blocking(move || load_contacts_disk_cache(&dir, uid))
                .await
                .ok()
                .flatten()
                .filter(|(_, data)| contacts_data_has_rows(data));
            if let Some((disk_fetched, disk_data)) = disk_hit {
                let mut should_spawn_refresh = false;
                let mut reply_data: Option<(u64, Value)> = None;
                {
                    let core = self.inner.core.lock().unwrap();
                    let session_ok = core.session_gen == start_gen
                        && core.file.session.as_ref().is_some_and(|s| !s.is_expired());
                    if session_ok {
                        let mut cache = self
                            .inner
                            .contacts_cache
                            .cache
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if cache.data.is_none() {
                            let canon_contacts = crate::mobile::id_map::canonicalize_contacts_value(
                                disk_data.clone(),
                                &self.inner.id_map,
                            );
                            self.inner.contact_book.update_contacts(&canon_contacts);
                            cache.data = Some(disk_data.clone());
                            cache.fetched = disk_fetched;
                            should_spawn_refresh = !core.reconnect_stopped;
                            reply_data = Some((disk_fetched, disk_data));
                        } else if let Some(ref existing) = cache.data {
                            reply_data = Some((cache.fetched, existing.clone()));
                        }
                    }
                }
                if should_spawn_refresh && tokio::runtime::Handle::try_current().is_ok() {
                    tokio::spawn(refresh_contacts_in_background(
                        Arc::downgrade(&self.inner),
                        start_gen,
                        trigger_reconcile,
                    ));
                }
                if let Some((fetched_ts, data_val)) = reply_data {
                    return Ok(contacts_metadata(data_val, true, fetched_ts, None, 0, true));
                }
            }
        }

        let (data, fetched, now_inst) = {
            let _fetch_guard = self.inner.contacts_cache.fetch_lock.lock().await;

            // Re-check cache after acquiring fetch_lock in case a peer just populated it.
            {
                let cache = self
                    .inner
                    .contacts_cache
                    .cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let retry = cache
                    .retry
                    .map(|t| t.saturating_duration_since(Instant::now()).as_secs())
                    .unwrap_or(0);
                if retry > 0 || (!force && cache.at.is_some_and(|t| t.elapsed() < CONTACTS_CACHE_TTL))
                {
                    if let Some(ref data) = cache.data {
                        return Ok(contacts_metadata(
                            data.clone(),
                            true,
                            cache.fetched,
                            cache.at,
                            retry,
                            retry > 0,
                        ));
                    }
                    if retry > 0 {
                        return Err(MobileError::Server {
                            code: 429,
                            message: format!(
                                "Danh bạ đang bị giới hạn tốc độ, thử lại sau {retry}s"
                            ),
                        });
                    }
                }
            }

            let (start_gen, session) = self
                .session_with_gen()
                .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
            let session = active_session_or_err(Some(session))?;

            match self.fetch_contacts_fresh(start_gen, &session).await {
                Ok((data, group_ids)) => {
                    let (fetched, now_inst) = {
                        let mut core = self.inner.core.lock().unwrap();
                        if core.session_gen != start_gen {
                            return Err(MobileError::SafetyGate(
                                "Phiên Điện thoại đã thay đổi trong lúc tải danh bạ".into(),
                            ));
                        }
                        if let Some(ref mut s) = core.file.session {
                            s.group_ids = group_ids;
                        }
                        let canon_contacts = crate::mobile::id_map::canonicalize_contacts_value(
                            data.clone(),
                            &self.inner.id_map,
                        );
                        self.inner.contact_book.update_contacts(&canon_contacts);
                        let fetched = crate::auth::now() as u64;
                        let now_inst = Instant::now();
                        {
                            let mut cache = self
                                .inner
                                .contacts_cache
                                .cache
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            cache.data = Some(data.clone());
                            cache.at = Some(now_inst);
                            cache.fetched = fetched;
                            cache.retry = None;
                            cache.backoff = 60;
                        }
                        (fetched, now_inst)
                    };
                    let disk_dir = self.inner.dir.clone();
                    let disk_uid = session.uid;
                    let disk_data = data.clone();
                    let weak_rt = Arc::downgrade(&self.inner);
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Some(rt_arc) = weak_rt.upgrade() {
                            let core = rt_arc.core.lock().unwrap();
                            if core.session_gen != start_gen || core.reconnect_stopped {
                                return;
                            }
                        } else {
                            return;
                        }
                        save_contacts_disk_cache(&disk_dir, disk_uid, fetched, &disk_data);
                    });
                    (data, fetched, now_inst)
                }
                Err(err) => {
                    if matches!(err, MobileError::SessionExpired { .. }) {
                        return Err(err);
                    }
                    let core = self.inner.core.lock().unwrap();
                    if core.session_gen != start_gen {
                        return Err(err);
                    }
                    let limited = err.code() == Some(429);
                    let mut cache = self
                        .inner
                        .contacts_cache
                        .cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let wait = if limited { cache.backoff } else { 0 };
                    if limited {
                        cache.retry = Some(Instant::now() + Duration::from_secs(wait));
                        cache.backoff = (cache.backoff * 2).min(300);
                    }
                    if let Some(ref stale_data) = cache.data {
                        return Ok(contacts_metadata(
                            stale_data.clone(),
                            true,
                            cache.fetched,
                            cache.at,
                            wait,
                            true,
                        ));
                    }
                    return Err(err);
                }
            }
        };

        if trigger_reconcile {
            let ingress = self.inner.chat_ingress.lock().unwrap().clone();
            if let Some(ingress) = ingress {
                self.spawn_background_reconcile(ingress, data.clone());
            }
        }
        Ok(contacts_metadata(data, false, fetched, Some(now_inst), 0, false))
    }

    /// Resolves up to 50 user profiles from `profile_cache`, `contact_book`, socket `394/1`,
    /// or concurrent `fetch_user_profile_http` fallback (up to 10 missing IDs per batch).
    pub async fn get_profiles(&self, ids: &[String]) -> Value {
        if !valid_profile_ids(ids) {
            return json!({ "rows": [], "retry_after_seconds": 0 });
        }
        let Some((start_gen, session)) = self.session_with_gen() else {
            return json!({ "rows": [], "retry_after_seconds": 0 });
        };
        if session.is_expired() {
            return json!({ "rows": [], "retry_after_seconds": 0 });
        }

        let mut book_rows: HashMap<String, Value> = HashMap::new();
        let mut missing_numeric: Vec<(String, String, i64)> = Vec::new();
        let mut seen_missing = HashSet::new();
        let mut retry: u64;
        let connected = self.status().connected;

        {
            let mut cache = self
                .inner
                .contacts_cache
                .profile_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cache.entries.retain(|_, v| {
                v.at.elapsed()
                    < if v.row.is_some() {
                        PROFILE_TTL
                    } else {
                        PROFILE_MISSING_TTL
                    }
            });

            for id in ids {
                let canon_id = self
                    .inner
                    .id_map
                    .canonical_id(crate::mobile::id_map::IdKind::User, id);
                let wire_id = self
                    .inner
                    .id_map
                    .wire_mobile_id(crate::mobile::id_map::IdKind::User, id);
                if cache.entries.contains_key(&canon_id)
                    || cache.entries.contains_key(id)
                    || cache.entries.contains_key(&wire_id)
                    || book_rows.contains_key(&canon_id)
                {
                    continue;
                }
                if let Some(name) = self
                    .inner
                    .contact_book
                    .name("user", &canon_id)
                    .or_else(|| {
                        (canon_id != *id)
                            .then(|| self.inner.contact_book.name("user", id))
                            .flatten()
                    })
                {
                    let av = self
                        .inner
                        .contact_book
                        .avatar(&canon_id)
                        .or_else(|| {
                            (canon_id != *id)
                                .then(|| self.inner.contact_book.avatar(id))
                                .flatten()
                        })
                        .unwrap_or_default();
                    let meta_id = if self.inner.contact_book.meta(&canon_id).is_some() {
                        canon_id.as_str()
                    } else {
                        id.as_str()
                    };
                    let mut row = json!({ "id": canon_id, "name": name, "avatar": av });
                    if let Some(meta) = self.inner.contact_book.meta(meta_id) {
                        meta.attach_to_value(&mut row);
                    }
                    let is_oa_or_bot = self.inner.contact_book.is_oa_or_bot(&canon_id)
                        || (canon_id != *id && self.inner.contact_book.is_oa_or_bot(id));
                    book_rows.insert(canon_id.clone(), row);
                    if !av.is_empty() || !is_oa_or_bot {
                        continue;
                    }
                }
                if seen_missing.insert(canon_id.clone()) {
                    if let Ok(uid) = wire_id.trim().parse::<i64>() {
                        if uid > 0 {
                            missing_numeric.push((canon_id, wire_id, uid));
                        }
                    }
                }
            }

            retry = remaining_secs(cache.next);
            if !missing_numeric.is_empty() && retry == 0 {
                cache.next = Some(Instant::now() + Duration::from_secs(1));
            }
        }

        if !missing_numeric.is_empty() && retry == 0 {
            let mut attempted_ids: Vec<String> = Vec::new();
            let mut fetched_rows: Vec<Value> = Vec::new();
            let mut rate_limited = false;
            let mut had_transport_error = false;
            let mut used_socket = false;

            let (known_oa, non_oa): (Vec<(String, String, i64)>, Vec<(String, String, i64)>) =
                missing_numeric
                    .into_iter()
                    .partition(|(canon_id, wire_id, _)| {
                        self.inner.contact_book.is_oa_or_bot(canon_id)
                            || (canon_id != wire_id
                                && self.inner.contact_book.is_oa_or_bot(wire_id))
                    });

            if connected && !non_oa.is_empty() {
                let i32_uids: Vec<i32> = non_oa
                    .iter()
                    .filter_map(|(_, _, uid)| u32::try_from(*uid).ok().map(|u| u as i32))
                    .collect();
                if !i32_uids.is_empty() {
                    let params = build_batch_profiles_socket_params(
                        CLIENT_TYPE_IOS,
                        CLIENT_VERSION_IOS,
                        &i32_uids,
                    );
                    match tokio::time::timeout(
                        Duration::from_secs(5),
                        self.send_socket_command(
                            CMD_BATCH_PROFILES,
                            SUBCMD_BATCH_PROFILES,
                            params,
                        ),
                    )
                    .await
                    {
                        Ok(Ok(raw)) => {
                            if check_socket_json_error(&raw).is_ok() {
                                used_socket = true;
                                attempted_ids = non_oa
                                    .iter()
                                    .filter(|(_, _, uid)| u32::try_from(*uid).is_ok())
                                    .map(|(canon, _, _)| canon.clone())
                                    .collect();
                                fetched_rows = parse_profile_rows(&raw);
                            }
                        }
                        Ok(Err(MobileError::SessionExpired { .. })) => {
                            return json!({ "rows": [], "retry_after_seconds": 0 });
                        }
                        _ => {}
                    }
                }
            }

            if !used_socket && !non_oa.is_empty() {
                if let Ok(client) = self.http_client() {
                    let mut set = JoinSet::new();
                    for (canon_id, wire_id, uid) in non_oa
                        .iter()
                        .take(MAX_HTTP_PROFILE_FALLBACK_BATCH)
                        .cloned()
                    {
                        attempted_ids.push(canon_id);
                        let c = client.clone();
                        let s = session.clone();
                        set.spawn(async move {
                            let res = fetch_user_profile_http(&c, &s, uid, None).await;
                            (wire_id, res)
                        });
                    }

                    let mut any_ok = false;
                    let mut expired: Option<(i32, String)> = None;
                    let _ = tokio::time::timeout(Duration::from_secs(5), async {
                        while let Some(joined) = set.join_next().await {
                            let Ok((wire_id, res)) = joined else {
                                had_transport_error = true;
                                continue;
                            };
                            match res {
                                Ok(prof) => {
                                    any_ok = true;
                                    if let Some(row) = normalize_profile(&prof, &wire_id) {
                                        fetched_rows.push(row);
                                    }
                                }
                                Err(MobileError::SessionExpired { code, message }) => {
                                    expired = Some((code, message));
                                }
                                Err(MobileError::Server { code: 429, .. }) => {
                                    rate_limited = true;
                                }
                                Err(MobileError::Transport(_) | MobileError::Timeout(_)) => {
                                    had_transport_error = true;
                                }
                                Err(_) => {}
                            }
                        }
                    })
                    .await;

                    if let Some((code, message)) = expired {
                        self.mark_session_expired_for_gen(start_gen, code, &message)
                            .await;
                        return json!({ "rows": [], "retry_after_seconds": 0 });
                    }
                    if any_ok {
                        had_transport_error = false;
                    }
                } else {
                    had_transport_error = true;
                }
            }

            let mut oa_candidates: Vec<(String, String, i64)> = known_oa;
            for (canon_id, wire_id, uid) in non_oa {
                let has_row = fetched_rows.iter().any(|r| {
                    let rid = text(&r["id"]);
                    (rid == canon_id || rid == wire_id)
                        && (r["name"] != "" || r["avatar"] != "")
                });
                if !has_row {
                    oa_candidates.push((canon_id, wire_id, uid));
                }
            }
            oa_candidates.truncate(MAX_SOCKET_OA_PROFILE_FALLBACK_BATCH);

            if connected && !oa_candidates.is_empty() && !rate_limited {
                for (canon_id, _wire_id, uid) in oa_candidates {
                    let Some(oa_i32) = u32::try_from(uid).ok().map(|u| u as i32) else {
                        continue;
                    };
                    match tokio::time::timeout(
                        Duration::from_secs(5),
                        self.send_socket_command_with_meta(
                            CMD_OA_PROFILE,
                            SUBCMD_OA_PROFILE,
                            build_oa_profile_params(oa_i32, 0_i32),
                        ),
                    )
                    .await
                    {
                        Ok(Ok(resp)) => {
                            let zcid = (!resp.zcid.is_empty()).then_some(resp.zcid.as_str());
                            match check_socket_json_error(&resp.value).and_then(|()| {
                                oa_profile_to_contact_row(&resp.value, zcid, oa_i32, &canon_id)
                            }) {
                                Ok(maybe_row) => {
                                    if !attempted_ids.contains(&canon_id) {
                                        attempted_ids.push(canon_id.clone());
                                    }
                                    if let Some(mut row) = maybe_row {
                                        if text(&row["name"]).is_empty()
                                            && let Some(bname) = book_rows
                                                .get(&canon_id)
                                                .and_then(|br| br["name"].as_str())
                                                .filter(|s| !s.is_empty())
                                        {
                                            row["name"] = json!(bname);
                                        }
                                        fetched_rows.push(row);
                                        had_transport_error = false;
                                    }
                                }
                                Err(MobileError::SessionExpired { .. }) => {
                                    return json!({ "rows": [], "retry_after_seconds": 0 });
                                }
                                Err(MobileError::Server { code: 429, .. }) => {
                                    rate_limited = true;
                                    break;
                                }
                                Err(_) => {}
                            }
                        }
                        Ok(Err(MobileError::SessionExpired { .. })) => {
                            return json!({ "rows": [], "retry_after_seconds": 0 });
                        }
                        Ok(Err(MobileError::Server { code: 429, .. })) => {
                            rate_limited = true;
                            break;
                        }
                        Ok(Err(MobileError::Transport(_) | MobileError::Timeout(_))) | Err(_) => {
                            had_transport_error = true;
                        }
                        Ok(Err(_)) => {}
                    }
                }
            }

            let core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen {
                return json!({ "rows": [], "retry_after_seconds": 0 });
            }

            if !fetched_rows.is_empty() {
                for row in &mut fetched_rows {
                    let raw_id = text(&row["id"]);
                    if !raw_id.is_empty() {
                        let canon = self
                            .inner
                            .id_map
                            .canonical_id(crate::mobile::id_map::IdKind::User, &raw_id);
                        if canon != raw_id
                            && let Some(obj) = row.as_object_mut()
                        {
                            obj.insert("id".to_owned(), json!(canon));
                        }
                    }
                }
                self.inner.contact_book.update_profiles(&fetched_rows);
            }

            let mut cache = self
                .inner
                .contacts_cache
                .profile_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());

            if rate_limited {
                retry = 60;
                cache.next = Some(Instant::now() + Duration::from_secs(retry));
            } else if had_transport_error && fetched_rows.is_empty() {
                retry = 15;
                cache.next = Some(Instant::now() + Duration::from_secs(retry));
            } else {
                for id in attempted_ids {
                    if cache.entries.len() >= PROFILE_CACHE_LIMIT {
                        let oldest = cache
                            .entries
                            .iter()
                            .min_by_key(|(_, v)| v.at)
                            .map(|(k, _)| k.clone());
                        if let Some(oldest) = oldest {
                            cache.entries.remove(&oldest);
                        }
                    }
                    let row = fetched_rows
                        .iter()
                        .find(|r| r["id"] == id && (r["name"] != "" || r["avatar"] != ""))
                        .cloned();
                    cache.entries.insert(
                        id,
                        ProfileEntry {
                            row,
                            at: Instant::now(),
                        },
                    );
                }
                retry = 0;
            }
        }

        let core = self.inner.core.lock().unwrap();
        if core.session_gen != start_gen {
            return json!({ "rows": [], "retry_after_seconds": 0 });
        }
        let cache = self
            .inner
            .contacts_cache
            .profile_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut seen_found: HashSet<String> = HashSet::new();
        let found: Vec<Value> = ids
            .iter()
            .filter_map(|id| {
                let canon_id = self
                    .inner
                    .id_map
                    .canonical_id(crate::mobile::id_map::IdKind::User, id);
                if !seen_found.insert(canon_id.clone()) {
                    return None;
                }
                let wire_id = self
                    .inner
                    .id_map
                    .wire_mobile_id(crate::mobile::id_map::IdKind::User, id);
                let mut row = cache
                    .entries
                    .get(&canon_id)
                    .or_else(|| cache.entries.get(id))
                    .or_else(|| cache.entries.get(&wire_id))
                    .and_then(|e| e.row.clone())
                    .or_else(|| book_rows.get(&canon_id).cloned())?;
                if row.get("id").and_then(Value::as_str) != Some(canon_id.as_str())
                    && let Some(obj) = row.as_object_mut()
                {
                    obj.insert("id".to_owned(), json!(canon_id));
                }
                Some(row)
            })
            .collect();
        json!({ "rows": found, "retry_after_seconds": retry })
    }

    /// Fetches detailed user info via `fetch_user_profile_http` (with socket `151/4` fallback when connected)
    /// and updates `ContactBook` and `profile_cache`.
    pub async fn get_user_info(&self, uid: i64) -> Result<Value, MobileError> {
        if uid <= 0 {
            return Err(MobileError::InvalidArgument("uid không hợp lệ".into()));
        }
        let (start_gen, session) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        let session = active_session_or_err(Some(session))?;
        let client = self.http_client()?;

        let mut prof = match fetch_user_profile_http(&client, &session, uid, None).await {
            Ok(p) => p,
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired_for_gen(start_gen, code, &message)
                    .await;
                return Err(MobileError::SessionExpired { code, message });
            }
            Err(http_err) => {
                if http_err.code() != Some(429) && self.status().connected {
                    if let Ok(uid_u32) = u32::try_from(uid) {
                        let params = build_single_profile_socket_params(
                            uid_u32 as i32,
                            0,
                            DEFAULT_DEVICE_TYPE,
                        );
                        match self
                            .send_socket_command(CMD_SINGLE_PROFILE, SUBCMD_SINGLE_PROFILE, params)
                            .await
                        {
                            Ok(raw) => match check_socket_json_error(&raw) {
                                Ok(()) => {
                                    let data = raw.get("data").unwrap_or(&raw);
                                    data.get("profile")
                                        .filter(|v| v.is_object())
                                        .unwrap_or(data)
                                        .clone()
                                }
                                Err(MobileError::SessionExpired { code, message }) => {
                                    self.mark_session_expired_for_gen(start_gen, code, &message)
                                        .await;
                                    return Err(MobileError::SessionExpired { code, message });
                                }
                                Err(e) => return Err(e),
                            },
                            Err(MobileError::SessionExpired { code, message }) => {
                                self.mark_session_expired_for_gen(start_gen, code, &message)
                                    .await;
                                return Err(MobileError::SessionExpired { code, message });
                            }
                            Err(_) => return Err(http_err),
                        }
                    } else {
                        return Err(http_err);
                    }
                } else {
                    return Err(http_err);
                }
            }
        };

        let uid_str = uid.to_string();
        if let Some(mut norm) = normalize_profile(&prof, &uid_str) {
            let canon_uid = self
                .inner
                .id_map
                .canonical_id(crate::mobile::id_map::IdKind::User, &uid_str);
            if canon_uid != uid_str
                && let Some(obj) = norm.as_object_mut()
            {
                obj.insert("id".to_owned(), json!(canon_uid));
            }
            {
                let core = self.inner.core.lock().unwrap();
                if core.session_gen != start_gen {
                    return Err(MobileError::SafetyGate("Phiên Điện thoại đã thay đổi".into()));
                }
                self.inner
                    .contact_book
                    .update_profiles(std::slice::from_ref(&norm));
                if norm["name"] != "" || norm["avatar"] != "" {
                    let mut cache = self
                        .inner
                        .contacts_cache
                        .profile_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if cache.entries.len() >= PROFILE_CACHE_LIMIT {
                        let oldest = cache
                            .entries
                            .iter()
                            .min_by_key(|(_, v)| v.at)
                            .map(|(k, _)| k.clone());
                        if let Some(oldest) = oldest {
                            cache.entries.remove(&oldest);
                        }
                    }
                    cache.entries.insert(
                        canon_uid,
                        ProfileEntry {
                            row: Some(norm.clone()),
                            at: Instant::now(),
                        },
                    );
                }
            }
            if let Some(obj) = prof.as_object_mut() {
                if !obj.contains_key("id") {
                    obj.insert("id".to_owned(), norm["id"].clone());
                }
                if !obj.contains_key("name") && norm["name"] != "" {
                    obj.insert("name".to_owned(), norm["name"].clone());
                }
                if !obj.contains_key("avatar") && norm["avatar"] != "" {
                    obj.insert("avatar".to_owned(), norm["avatar"].clone());
                }
            }
        }

        Ok(prof)
    }

    /// Fetches detailed group info via socket `cmd = 225, sub_cmd = 3` (`u6x.java:377-416`,
    /// `g1v.java:2564-2603`, `m6c.java:539-562`, `pv20.java:177-230`).
    pub async fn fetch_group_info_socket(&self, gid: i64) -> Result<Value, MobileError> {
        if gid <= 0 || gid > u32::MAX as i64 {
            return Err(MobileError::InvalidArgument(
                "group_id không hợp lệ".into(),
            ));
        }
        let raw = self
            .send_socket_command(
                crate::mobile::group_ops::CMD_GROUP_INFO,
                crate::mobile::group_ops::SUBCMD_GROUP_INFO,
                crate::mobile::group_ops::build_group_info_socket_params((gid as u32) as i32),
            )
            .await?;
        check_socket_json_error(&raw)?;
        let zcid = self
            .session_snapshot()
            .map(|s| s.zcid)
            .filter(|z| !z.trim().is_empty());
        let unwrapped = unwrap_socket_value(raw, zcid.as_deref())?;
        check_inner_code(&unwrapped)?;
        Ok(extract_group_info_socket_object(&unwrapped))
    }

    /// Fetches detailed group info via `fetch_group_info_http` (supplemented by socket `225/3`
    /// when `name` is missing or HTTP fails) and updates `ContactBook`.
    pub async fn get_group_info(&self, gid: i64) -> Result<Value, MobileError> {
        if gid <= 0 {
            return Err(MobileError::InvalidArgument(
                "group_id không hợp lệ".into(),
            ));
        }
        let (start_gen, session) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        let session = active_session_or_err(Some(session))?;
        let client = self.http_client()?;
        let gid_str = gid.to_string();
        let socket_available = self.status().connected || self.has_active_socket().await;

        let mut grp = match fetch_group_info_http(&client, &session, gid, None).await {
            Ok(mut g) => {
                let http_name = first(&g, &["name", "groupName", "title", "displayName"]);
                if !is_valid_display_name(&http_name, &gid_str)
                    && gid <= u32::MAX as i64
                    && socket_available
                {
                    match self.fetch_group_info_socket(gid).await {
                        Ok(sock_grp) => merge_group_info_socket(&mut g, &sock_grp, &gid_str),
                        Err(MobileError::SessionExpired { code, message }) => {
                            self.mark_session_expired_for_gen(start_gen, code, &message)
                                .await;
                            return Err(MobileError::SessionExpired { code, message });
                        }
                        Err(_) => {}
                    }
                }
                g
            }
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired_for_gen(start_gen, code, &message)
                    .await;
                return Err(MobileError::SessionExpired { code, message });
            }
            Err(http_err) => {
                if http_err.code() != Some(429) && gid <= u32::MAX as i64 && socket_available {
                    match self.fetch_group_info_socket(gid).await {
                        Ok(sock_grp) => {
                            let mut g = json!({});
                            merge_group_info_socket(&mut g, &sock_grp, &gid_str);
                            g
                        }
                        Err(MobileError::SessionExpired { code, message }) => {
                            self.mark_session_expired_for_gen(start_gen, code, &message)
                                .await;
                            return Err(MobileError::SessionExpired { code, message });
                        }
                        Err(_) => return Err(http_err),
                    }
                } else {
                    return Err(http_err);
                }
            }
        };

        let norm = normalize_group_row(&gid_str, &grp);
        let canon_gid = self
            .inner
            .id_map
            .canonical_id(crate::mobile::id_map::IdKind::Group, &gid_str);
        let group_name = text(&norm["name"]);
        {
            let core = self.inner.core.lock().unwrap();
            if core.session_gen != start_gen {
                return Err(MobileError::SafetyGate("Phiên Điện thoại đã thay đổi".into()));
            }
            self.inner.contact_book.add_group(&canon_gid, &group_name);
            if let Some(top) = norm["top_members"].as_array()
                && !top.is_empty()
            {
                let mut canon_top = top.clone();
                for m in &mut canon_top {
                    let mid = text(&m["id"]);
                    if !mid.is_empty() {
                        let cmid = self
                            .inner
                            .id_map
                            .canonical_id(crate::mobile::id_map::IdKind::User, &mid);
                        if cmid != mid
                            && let Some(obj) = m.as_object_mut()
                        {
                            obj.insert("id".to_owned(), json!(cmid));
                        }
                    }
                }
                self.inner.contact_book.update_profiles(&canon_top);
            }
        }
        self.inner.contacts_cache.merge_group_row(&norm);
        if let Some(obj) = grp.as_object_mut() {
            if !obj.contains_key("id") {
                obj.insert("id".to_owned(), norm["id"].clone());
            }
            if (!obj.contains_key("name")
                || !is_valid_display_name(
                    obj.get("name").and_then(Value::as_str).unwrap_or(""),
                    &gid_str,
                ))
                && norm["name"] != ""
            {
                obj.insert("name".to_owned(), norm["name"].clone());
            }
            if obj
                .get("avatar")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty())
                && norm["avatar"] != ""
            {
                obj.insert("avatar".to_owned(), norm["avatar"].clone());
            }
            if !obj.contains_key("member_count") {
                obj.insert("member_count".to_owned(), norm["member_count"].clone());
            }
        }
        Ok(grp)
    }
}


/// Làm mới danh bạ ở nền sau khi đã trả bản đĩa cho người gọi. Kiểu trả về ghi rõ `Pin<Box<dyn Future + Send>>` để cắt vòng
/// suy kiểu: `get_contacts_inner` tự gọi lại chính nó qua `tokio::spawn` thì trình biên dịch không chứng minh được `Send`.
fn refresh_contacts_in_background(
    weak: std::sync::Weak<super::MobileRuntimeInner>,
    start_gen: u64,
    trigger_reconcile: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let Some(rt_arc) = weak.upgrade() else {
            return;
        };
        let rt = super::MobileRuntime { inner: rt_arc };
        let still_valid = {
            let core = rt.inner.core.lock().unwrap();
            core.session_gen == start_gen
                && !core.reconnect_stopped
                && core.file.session.as_ref().is_some_and(|s| !s.is_expired())
        };
        if still_valid {
            let _ = rt.get_contacts_inner(true, trigger_reconcile).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Json, Router,
        http::{HeaderMap, Uri},
        routing::get,
    };

    use super::*;
    use crate::{
        mobile::crypto::aes_cbc_encrypt,
        test_support::FakeZalo,
    };

    fn test_session() -> MobileSession {
        let mut session = MobileSession {
            uid: 100_000_101,
            feed_reactions_json: None,
            session_key: "sk_mobile_test".into(),
            crypt_key: vec![0x11_u8; 16],
            zcid: "1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: "Mobile Test".into(),
            avatar_url: String::new(),
            femc_host: DEFAULT_FEMC_HOST.into(),
            mfetch_host: DEFAULT_MFETCH_HOST.into(),
            group_api_host: DEFAULT_GROUP_API_HOST.into(),
            tapi_host: DEFAULT_TAPI_HOST.into(),
            friend_host: DEFAULT_FRIEND_HOST.into(),
            failover_url: DEFAULT_FAILOVER_HOST.into(),
            failover_url_e2ee: DEFAULT_FAILOVER_URL_E2EE.into(),
            send_to_me_id: DEFAULT_SEND_TO_ME_ID,
            group_ids: vec![],
            session_box_tokens: BTreeMap::new(),
            service_hosts: BTreeMap::new(),
            service_host_lists: BTreeMap::new(),
            service_map_synced_at_ms: 0,
            socket_servers: vec![],
            key_set_id: None,
            key_set_value: None,
            aes_public_id: None,
            aes_private_id: None,
            access_token: None,
            login_phone: None,
            expired_code: None,
            expired_reason: None,
        };
        session.session_box_tokens.insert(
            "*".into(),
            SessionBoxToken {
                name: "sb_name".into(),
                value: "sb_val".into(),
                domain: "*".into(),
                expires_at_ms: 0,
            },
        );
        session
    }

    fn encrypt_noised(val: &Value, seed: &str) -> String {
        let key = md5_hex(seed.as_bytes()).into_bytes();
        let pt = serde_json::to_vec(val).unwrap();
        let ct = aes_cbc_encrypt(&key, &[0_u8; 16], &pt).unwrap();
        STANDARD.encode(ct)
    }

    fn parse_uri_query(uri: &Uri) -> BTreeMap<String, String> {
        uri.query()
            .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
            .map(|u| {
                u.query_pairs()
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn decrypt_noised_group_data_roundtrip() {
        let seed = "100000101123456789";
        let payload = json!({
            "data": [{ "groupId": "9001", "name": "Nhóm Bảo Mật", "totalMembers": 5 }],
            "hasMoreList": false
        });
        let key = md5_hex(seed.as_bytes()).into_bytes();
        let pt = serde_json::to_vec(&payload).unwrap();
        let ct = aes_cbc_encrypt(&key, &[0_u8; 16], &pt).unwrap();
        let b64 = STANDARD.encode(ct);

        let decoded = decrypt_noised_group_data(&b64, seed).unwrap();
        assert_eq!(decoded, payload);
        assert!(decrypt_noised_group_data(&b64, "wrong_seed").is_err());
    }

    #[test]
    fn socket_param_builders_exact_little_endian_bytes() {
        assert!(build_friend_uids_socket_params().is_empty());

        let batch = build_batch_profiles_socket_params(2_u8, 261_002_802_i32, &[1001_i32, 2002_i32]);
        assert_eq!(batch.len(), 1 + 4 + 4 + 4 + 2 * 8);
        assert_eq!(batch[0], 2_u8);
        assert_eq!(&batch[1..5], &261_002_802_i32.to_le_bytes());
        assert_eq!(&batch[5..9], &160_i32.to_le_bytes());
        assert_eq!(&batch[9..13], &2_i32.to_le_bytes());
        assert_eq!(&batch[13..17], &1001_i32.to_le_bytes());
        assert_eq!(&batch[17..21], &0_i32.to_le_bytes());
        assert_eq!(&batch[21..25], &2002_i32.to_le_bytes());
        assert_eq!(&batch[25..29], &0_i32.to_le_bytes());

        let single = build_single_profile_socket_params(555_i32, 7_i32, 2_i32);
        assert_eq!(single.len(), 13);
        assert_eq!(&single[0..4], &555_i32.to_le_bytes());
        assert_eq!(&single[4..8], &7_i32.to_le_bytes());
        assert_eq!(&single[8..12], &2_i32.to_le_bytes());
        assert_eq!(single[12], 0_u8);
    }

    #[test]
    fn builders_reject_forbidden_wpa_hosts() {
        let session = test_session();
        assert!(matches!(
            build_mode1_signed_get(&session, "https://s1-wpa.chat.zalo.me/group/list?", &[]),
            Err(MobileError::SafetyGate(_))
        ));
        assert!(matches!(
            build_mode2_zcid_get(
                &session,
                "https://wpa.chat.zalo.me/api/friend/loginfriend?",
                json!({})
            ),
            Err(MobileError::SafetyGate(_))
        ));
    }

    #[tokio::test]
    async fn fake_zalo_fetch_friends_mode2_zcid() {
        let session = test_session();
        let zcid_for_srv = session.zcid.clone();
        let captured = Arc::new(StdMutex::new((BTreeMap::new(), BTreeMap::new())));
        let cap_clone = Arc::clone(&captured);

        let fake = FakeZalo::spawn(Router::new().route(
            "/api/friend/loginfriend",
            get(move |headers: HeaderMap, uri: Uri| {
                let zcid = zcid_for_srv.clone();
                let cap = Arc::clone(&cap_clone);
                async move {
                    let q = parse_uri_query(&uri);
                    let mut hmap = BTreeMap::new();
                    for (k, v) in &headers {
                        if let Ok(s) = v.to_str() {
                            hmap.insert(k.as_str().to_ascii_lowercase(), s.to_owned());
                        }
                    }
                    *cap.lock().unwrap() = (q.clone(), hmap);

                    let data_hex = q.get("data").unwrap();
                    let inner = decrypt_zcid_params(data_hex, &zcid).unwrap();
                    assert_eq!(inner["avatarSize"], 120);
                    assert_eq!(inner["isSorted"], 1);
                    assert_eq!(inner["type"], 2);

                    let friends_payload = json!([
                        { "userId": "2001", "displayName": "Nguyễn Văn A", "avatar": "https://a.zadn.vn/1.jpg" },
                        { "userId": "2002", "displayName": "Trần Thị B", "avatar": "https://a.zadn.vn/2.jpg" }
                    ]);
                    let enc_resp = encrypt_zcid_params(&friends_payload, &zcid).unwrap();
                    Json(json!({ "error_code": 0, "data": enc_resp }))
                }
            }),
        ))
        .await;

        let client = reqwest::Client::new();
        let base = format!("http://{}", fake.addr);
        let friends = fetch_friends_http(&client, &session, Some(&base))
            .await
            .unwrap();
        let arr = friends.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["userId"], "2001");

        let (q, h) = captured.lock().unwrap().clone();
        assert_eq!(q.get("encryptParams").map(String::as_str), Some("1"));
        assert_eq!(h.get("v").map(String::as_str), Some("v2"));
        assert_eq!(h.get("retry").map(String::as_str), Some("0"));
        assert_eq!(
            h.get("zcid").map(String::as_str),
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        );
        assert_eq!(
            h.get("session_key").map(String::as_str),
            Some("sk_mobile_test")
        );
        assert_eq!(h.get("znw-ss-name").map(String::as_str), Some("sb_name"));
    }

    #[tokio::test]
    async fn fake_zalo_fetch_groups_noised_and_paginated() {
        let session = test_session();
        let uid = session.uid;
        let page_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&page_hits);

        let fake = FakeZalo::spawn(Router::new().route(
            "/group/list",
            get(move |uri: Uri| {
                let hits = Arc::clone(&hits_clone);
                async move {
                    let q = parse_uri_query(&uri);
                    let page: u32 = q.get("page").and_then(|s| s.parse().ok()).unwrap_or(1);
                    let pub_key = q.get("publicKey").unwrap();
                    hits.fetch_add(1, Ordering::Relaxed);

                    let seed = format!("{uid}{pub_key}");
                    let plain = if page == 1 {
                        json!({
                            "data": [{
                                "groupId": "90001",
                                "name": "Nhóm Trang 1",
                                "avt": "https://g.zadn.vn/1.jpg",
                                "totalMembers": 12,
                                "topMember": [
                                    { "userId": "3001", "displayName": "Thành viên 1", "avatar": "" }
                                ]
                            }],
                            "hasMoreList": true,
                            "lastGroupId": "90001"
                        })
                    } else {
                        json!({
                            "data": [{
                                "groupId": "90002",
                                "name": "Nhóm Trang 2",
                                "avt": "https://g.zadn.vn/2.jpg",
                                "memberIds": ["3001", "3002", "3003"]
                            }],
                            "hasMoreList": false,
                            "lastGroupId": "90002"
                        })
                    };
                    let b64 = encrypt_noised(&plain, &seed);
                    Json(json!({ "error_code": 0, "isNoised": 1, "data": b64 }))
                }
            }),
        ))
        .await;

        let client = reqwest::Client::new();
        let base = format!("http://{}", fake.addr);
        let (rows, gids, _) = fetch_groups_http(&client, &session, Some(&base))
            .await
            .unwrap();
        assert_eq!(page_hits.load(Ordering::Relaxed), 2);
        assert_eq!(gids, vec![90_001, 90_002]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "90001");
        assert_eq!(rows[0]["name"], "Nhóm Trang 1");
        assert_eq!(rows[0]["member_count"], 12);
        assert_eq!(rows[0]["top_members"][0]["id"], "3001");
        assert_eq!(rows[1]["id"], "90002");
        assert_eq!(rows[1]["member_count"], 3);
    }

    #[tokio::test]
    async fn fake_zalo_fetch_group_info_noised_and_user_profile() {
        let session = test_session();
        let uid = session.uid;

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/group/info",
                    get(move |uri: Uri| async move {
                        let q = parse_uri_query(&uri);
                        let gid = q.get("group_id").unwrap();
                        let pub_key = q.get("publicKey").unwrap();
                        let seed = format!("{uid}{gid}{pub_key}");
                        let plain = json!({
                            "group": {
                                "groupId": gid,
                                "name": "Nhóm Chi Tiết",
                                "totalMembers": 7,
                                "creatorId": "3001"
                            }
                        });
                        let b64 = encrypt_noised(&plain, &seed);
                        Json(json!({ "error_code": 0, "isNoised": 1, "data": b64 }))
                    }),
                )
                .route(
                    "/api/contact/getProfile",
                    get(move |headers: HeaderMap, uri: Uri| async move {
                        let q = parse_uri_query(&uri);
                        assert_eq!(q.get("method").map(String::as_str), Some("getProfile"));
                        assert_eq!(q.get("id").map(String::as_str), Some("778899"));
                        assert_eq!(
                            headers.get("user-agent").and_then(|v| v.to_str().ok()),
                            Some(UA_UX_HTTP)
                        );
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "profile": {
                                    "userId": "778899",
                                    "displayName": "Hồ Sơ Mẫu",
                                    "avatar": "https://a.zadn.vn/778899.jpg",
                                    "sdob": "01/02/1995"
                                }
                            }
                        }))
                    }),
                ),
        )
        .await;

        let client = reqwest::Client::new();
        let base = format!("http://{}", fake.addr);

        let grp = fetch_group_info_http(&client, &session, 88_001, Some(&base))
            .await
            .unwrap();
        assert_eq!(grp["name"], "Nhóm Chi Tiết");
        assert_eq!(grp["totalMembers"], 7);

        let prof = fetch_user_profile_http(&client, &session, 778_899, Some(&base))
            .await
            .unwrap();
        assert_eq!(prof["displayName"], "Hồ Sơ Mẫu");
        assert_eq!(prof["sdob"], "01/02/1995");
    }

    #[test]
    fn oa_profile_to_contact_row_normalizes_oa_payload_and_preserves_meta() {
        let raw = json!({
            "error_code": 0,
            "data": {
                "uid": 998877,
                "dpn": "Ngân Hàng Mẫu",
                "avt": "https://ava.zadn.vn/oa998877.jpg",
                "type": 5,
                "description": "Kênh CSKH chính thức"
            }
        });
        let row = oa_profile_to_contact_row(&raw, None, 998_877_i32, "oa-canon-1")
            .unwrap()
            .unwrap();
        assert_eq!(row["id"], "oa-canon-1");
        assert_eq!(row["name"], "Ngân Hàng Mẫu");
        assert_eq!(row["avatar"], "https://ava.zadn.vn/oa998877.jpg");
        assert_eq!(row["is_oa"], true);
        assert_eq!(row["verified"], true);
        assert_eq!(row["account_kind"], "oa");
        assert_eq!(row["description"], "Kênh CSKH chính thức");

        let bot_raw = json!({
            "data": {
                "usr": "trợ_lý_ai",
                "avt": "https://ava.zadn.vn/bot.jpg",
                "isZaloBot": 1
            }
        });
        let bot_row = oa_profile_to_contact_row(&bot_raw, None, 123_i32, "bot-1")
            .unwrap()
            .unwrap();
        assert_eq!(bot_row["name"], "trợ_lý_ai");
        assert_eq!(bot_row["is_bot"], true);
        assert_eq!(bot_row["is_oa"], true);
        assert_eq!(bot_row["account_kind"], "bot");

        let empty_raw = json!({ "data": { "uid": 111 } });
        assert!(
            oa_profile_to_contact_row(&empty_raw, None, 111_i32, "111")
                .unwrap()
                .is_none()
        );

        let inner = json!({
            "uid": 376_669_503_i64,
            "dpn": "Báo Thanh Niên",
            "avt": "https://ava.zadn.vn/btn.jpg"
        });
        let json_str_raw = json!({
            "error_code": 0,
            "data": serde_json::to_string(&inner).unwrap()
        });
        let json_str_row =
            oa_profile_to_contact_row(&json_str_raw, None, 376_669_503_i32, "376669503")
                .unwrap()
                .unwrap();
        assert_eq!(json_str_row["name"], "Báo Thanh Niên");
        assert_eq!(json_str_row["avatar"], "https://ava.zadn.vn/btn.jpg");
        assert_eq!(json_str_row["is_oa"], true);

        let zcid = "0123456789abcdef0123456789abcdef";
        let encrypted = encrypt_zcid_params(&inner, zcid).unwrap();
        let enc_raw = json!({
            "error_code": 0,
            "data": encrypted
        });
        let enc_row =
            oa_profile_to_contact_row(&enc_raw, Some(zcid), 376_669_503_i32, "376669503")
                .unwrap()
                .unwrap();
        assert_eq!(enc_row["name"], "Báo Thanh Niên");
        assert_eq!(enc_row["avatar"], "https://ava.zadn.vn/btn.jpg");
        assert_eq!(enc_row["is_oa"], true);

        let wrong_zcid = "fedcba9876543210fedcba9876543210";
        assert!(
            oa_profile_to_contact_row(&enc_raw, Some(wrong_zcid), 376_669_503_i32, "376669503")
                .is_err()
        );
    }

    #[test]
    fn disk_cache_roundtrip_and_uid_isolation() {
        let root = crate::test_support::Fixture::new();
        let data = json!({
            "friends": { "rows": [{ "id": "2001", "name": "Bạn Một", "avatar": "" }], "raw": [] },
            "groups": { "rows": [{ "id": "90001", "name": "Nhóm Một", "avatar": "" }], "raw": [] },
        });
        save_contacts_disk_cache(&root.0, 100_000_101_i64, 1_700_000_000_u64, &data);

        let loaded = load_contacts_disk_cache(&root.0, 100_000_101_i64).unwrap();
        assert_eq!(loaded.0, 1_700_000_000_u64);
        assert_eq!(loaded.1["friends"]["rows"][0]["id"], "2001");
        assert_eq!(loaded.1["groups"]["rows"][0]["id"], "90001");

        assert!(load_contacts_disk_cache(&root.0, 200_000_202_i64).is_none());

        std::fs::write(root.0.join(CONTACTS_DISK_CACHE_FILE), b"{not-valid-json").unwrap();
        assert!(load_contacts_disk_cache(&root.0, 100_000_101_i64).is_none());
    }

    #[tokio::test]
    async fn fetch_contacts_fresh_runs_friends_and_groups_concurrently() {
        let mut session = test_session();
        let zcid_for_srv = session.zcid.clone();
        let uid = session.uid;

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/friend/loginfriend",
                    get(move || {
                        let zcid = zcid_for_srv.clone();
                        async move {
                            tokio::time::sleep(Duration::from_millis(120)).await;
                            let friends_payload = json!([
                                { "userId": "2001", "displayName": "Nguyễn Văn A", "avatar": "" }
                            ]);
                            let enc_resp = encrypt_zcid_params(&friends_payload, &zcid).unwrap();
                            Json(json!({ "error_code": 0, "data": enc_resp }))
                        }
                    }),
                )
                .route(
                    "/group/list",
                    get(move |uri: Uri| async move {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        let q = parse_uri_query(&uri);
                        let pub_key = q.get("publicKey").unwrap();
                        let seed = format!("{uid}{pub_key}");
                        let plain = json!({
                            "data": [{ "groupId": "90001", "name": "Nhóm Song Song" }],
                            "hasMoreList": false
                        });
                        let b64 = encrypt_noised(&plain, &seed);
                        Json(json!({ "error_code": 0, "isNoised": 1, "data": b64 }))
                    }),
                ),
        )
        .await;

        let base = format!("http://{}", fake.addr);
        session.friend_host = base.clone();
        session.group_api_host = base;
        session.socket_servers.clear();

        let root = crate::test_support::Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = crate::mobile::MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            None,
        );
        let dev = crate::mobile::session::MobileDeviceIdentity::generate_new().unwrap();
        rt.persist_login_step(
            rt.current_gen(),
            dev,
            &crate::mobile::login::LoginOutcome::Authenticated { session },
            None,
            false,
        )
        .await
        .unwrap();

        let started = Instant::now();
        let res = rt.get_contacts_inner(false, false).await.unwrap();
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(210),
            "expected concurrent fetch <210ms, got {elapsed:?}"
        );
        assert_eq!(res["cached"], false);
        assert_eq!(res["source"], "fresh");
        // Dòng «My Documents» (cloud, send_to_me_id) nay đứng đầu danh bạ như app ⇒ tìm bạn 2001 trong danh sách.
        assert!(
            res["friends"]["rows"].as_array().unwrap().iter().any(|r| r["id"] == "2001"),
            "{res}"
        );
        assert_eq!(res["groups"]["rows"][0]["id"], "90001");

        rt.disable_background();
        tokio::task::yield_now().await;
    }

    #[test]
    fn merge_group_info_socket_fills_missing_name_avatar_desc_and_members() {
        let mut http_grp = json!({
            "groupId": "90001",
            "name": "",
            "currentMems": [
                { "id": "2001", "dName": "Nguyễn Thử" },
                { "id": "2002", "dName": "Bot Thử" }
            ]
        });
        let sock_raw = json!({
            "data": {
                "group": {
                    "name": "Nhóm Kỹ Thuật",
                    "desc": "Trao đổi kỹ thuật",
                    "avt": "https://grp.zadn.vn/90001.jpg",
                    "totalMembers": 12,
                    "admins": ["2001"],
                    "currentMems": [
                        { "id": "2001", "dName": "Nguyễn Thử" },
                        { "id": "2002", "dName": "Bot Thử" }
                    ]
                }
            }
        });
        let sock_obj = extract_group_info_socket_object(&sock_raw);
        assert_eq!(sock_obj["name"], "Nhóm Kỹ Thuật");

        merge_group_info_socket(&mut http_grp, &sock_obj, "90001");
        assert_eq!(http_grp["name"], "Nhóm Kỹ Thuật");
        assert_eq!(http_grp["avt"], "https://grp.zadn.vn/90001.jpg");
        assert_eq!(http_grp["avatar"], "https://grp.zadn.vn/90001.jpg");
        assert_eq!(http_grp["desc"], "Trao đổi kỹ thuật");
        assert_eq!(http_grp["totalMembers"], 12);
        assert_eq!(http_grp["admins"], json!(["2001"]));

        let norm = normalize_group_row("90001", &http_grp);
        assert_eq!(norm["name"], "Nhóm Kỹ Thuật");
        assert_eq!(norm["avatar"], "https://grp.zadn.vn/90001.jpg");
        assert_eq!(norm["member_count"], 12);

        let mut already_named = json!({
            "groupId": "90001",
            "name": "Tên HTTP Hợp Lệ"
        });
        merge_group_info_socket(&mut already_named, &sock_obj, "90001");
        assert_eq!(already_named["name"], "Tên HTTP Hợp Lệ");
        assert_eq!(already_named["desc"], "Trao đổi kỹ thuật");
        assert_eq!(already_named["totalMembers"], 12);
    }

    #[test]
    fn normalize_profile_and_friend_rows_preserve_name_aliases() {
        let row = normalize_profile(
            &json!({
                "userId": "2001",
                "displayName": "Biệt danh",
                "dName": "Dũng Pro",
                "zaloName": "Dũng"
            }),
            "",
        )
        .unwrap();
        assert_eq!(row["name"], "Biệt danh");
        assert_eq!(row["zaloName"], "Dũng");
        assert_eq!(row["dName"], "Dũng Pro");
        assert!(row.get("displayName").is_none());

        let row_ctrl = normalize_profile(
            &json!({
                "userId": "2002",
                "displayName": "Dũng",
                "zaloName": "Dũng\n\u{0000}"
            }),
            "",
        )
        .unwrap();
        assert_eq!(row_ctrl["name"], "Dũng");
        assert!(row_ctrl.get("zaloName").is_none());

        let rows = friend_rows(
            &json!([
                {
                    "userId": "2001",
                    "displayName": "Biệt danh",
                    "dName": "Dũng Pro",
                    "zaloName": "Dũng"
                }
            ]),
            "",
        );
        assert_eq!(rows.len(), 1_usize);
        assert_eq!(rows[0]["name"], "Biệt danh");
        assert_eq!(rows[0]["zaloName"], "Dũng");
        assert_eq!(rows[0]["dName"], "Dũng Pro");
        assert!(rows[0].get("displayName").is_none());

        let grp = normalize_group_row(
            "90001",
            &json!({
                "name": "Nhóm Test",
                "topMember": [
                    {
                        "userId": "2001",
                        "displayName": "Biệt danh",
                        "zaloName": "Dũng"
                    }
                ]
            }),
        );
        let top_members = grp["top_members"].as_array().unwrap();
        assert_eq!(top_members.len(), 1_usize);
        assert_eq!(top_members[0]["name"], "Biệt danh");
        assert_eq!(top_members[0]["zaloName"], "Dũng");
    }

    #[test]
    fn merge_group_row_partial_reply_keeps_complete_member_set() {
        let mc = MobileContacts::new(Arc::new(crate::zalo::contacts::ContactBook::default()));
        mc.cache.lock().unwrap().data = Some(json!({"groups": {"rows": [{
            "id": "g1", "name": "Nhóm", "member_ids": ["1", "2", "3"], "member_count": 3_u64,
            "member_ids_complete": true
        }]}}));
        // Phản hồi chỉ có một topMember: không được để lại 1 ID, member_count=1 kèm cờ complete=true
        mc.merge_group_row(&normalize_group_row("g1", &json!({"name": "Nhóm", "topMember": [{"userId": "2"}]})));
        let row = mc.cached_data().unwrap()["groups"]["rows"][0].clone();
        assert_eq!(row["member_ids"], json!(["1", "2", "3"]));
        assert_eq!(row["member_count"], 3_u64);
        assert_eq!(row["member_ids_complete"], true);
        assert_eq!(row["top_members"].as_array().map(Vec::len), Some(1_usize));

        // Danh sách đầy đủ mới thay cả bộ
        mc.merge_group_row(&normalize_group_row("g1", &json!({"memberIds": ["1", "4"]})));
        let row = mc.cached_data().unwrap()["groups"]["rows"][0].clone();
        assert_eq!(row["member_ids"], json!(["1", "4"]));
        assert_eq!(row["member_count"], 2_u64);
        assert_eq!(row["member_ids_complete"], true);

        // Cache đang thiếu + phản hồi thiếu ⇒ cập nhật, cờ vẫn false
        mc.cache.lock().unwrap().data = Some(json!({"groups": {"rows": [{
            "id": "g2", "member_ids": ["9"], "member_ids_complete": false
        }]}}));
        mc.merge_group_row(&normalize_group_row("g2", &json!({"admins": ["7"]})));
        let row = mc.cached_data().unwrap()["groups"]["rows"][0].clone();
        assert_eq!(row["member_ids"], json!(["7"]));
        assert_eq!(row["member_ids_complete"], false);
    }

    #[test]
    fn normalize_group_row_marks_admins_only_and_partial_member_ids_incomplete() {
        let admins_only = normalize_group_row(
            "90002",
            &json!({
                "name": "Nhóm Admin",
                "admins": ["1001"]
            }),
        );
        assert_eq!(admins_only["member_ids"], json!(["1001"]));
        assert_eq!(admins_only["member_count"], 0_u64);
        assert_eq!(admins_only["member_ids_complete"], false);

        let top_only = normalize_group_row(
            "90003",
            &json!({
                "name": "Nhóm Top",
                "topMember": [{"userId": "1001", "displayName": "An"}]
            }),
        );
        assert_eq!(top_only["member_ids"], json!(["1001"]));
        assert_eq!(top_only["member_ids_complete"], false);

        let full_no_total = normalize_group_row(
            "90004",
            &json!({
                "name": "Nhóm Đủ",
                "memberIds": ["1001", "1002"]
            }),
        );
        assert_eq!(full_no_total["member_count"], 2_u64);
        assert_eq!(full_no_total["member_ids_complete"], true);

        let partial_with_total = normalize_group_row(
            "90005",
            &json!({
                "name": "Nhóm Thiếu",
                "memberIds": ["1001", "1002"],
                "totalMember": 5
            }),
        );
        assert_eq!(partial_with_total["member_count"], 5_u64);
        assert_eq!(partial_with_total["member_ids_complete"], false);

        let full_with_total = normalize_group_row(
            "90006",
            &json!({
                "name": "Nhóm Khớp Tổng",
                "memberIds": ["1001", "1002"],
                "totalMember": 2
            }),
        );
        assert_eq!(full_with_total["member_count"], 2_u64);
        assert_eq!(full_with_total["member_ids_complete"], true);
    }
}
