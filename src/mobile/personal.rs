//! Native iOS 261002 personal settings, profile, block/alias, avatar history, and friend request builders/normalizers.

use std::collections::{BTreeMap, HashSet};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};

use crate::mobile::{
    constants::*,
    crypto::{
        DEFAULT_MAX_DECOMPRESS_BYTES, aes_cbc_decrypt, decrypt_zcid_params,
        decrypt_zcid_prefix_cbc_or_ecb, encrypt_zcid_params, extract_zcid_identity,
        gunzip_or_inflate, is_hex, make_signature, param_key_from_zcid,
    },
    login::MobileError,
    session::{MobileDeviceIdentity, MobileSession, SessionBoxToken, normalize_friend_host},
    svc_common::{resolve_host_list, resolve_session_service_hosts},
};

const FORM_SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_');
const SESSION_BOX_HEADER_NAME: &str = "znw-ss-name";
const SESSION_BOX_HEADER_VALUE: &str = "znw-ss-value";
const DEFAULT_SENT_AVATAR_SIZE: i32 = 120;

// ---------------------------------------------------------------------------
// 1. Socket command constants (exact Java/Swift source references)
// ---------------------------------------------------------------------------

pub const CMD_SETTING_APP: i16 = 271;
pub const SUBCMD_SETTING_APP: i8 = 0; // g1v.java:7644-7675

pub const CMD_SETTING_PRIVACY: i16 = 273;
pub const SUBCMD_SETTING_PRIVACY: i8 = 1; // g1v.java:7315-7351

pub const CMD_BLOCK_USER: i16 = 370;
pub const SUBCMD_BLOCK_USER: i8 = 1; // g1v.java:5411-5445, dal.java:125

pub const CMD_UNBLOCK_USER: i16 = 371;
pub const SUBCMD_UNBLOCK_USER: i8 = 1; // g1v.java:5488-5520, BlockContactsView.java:240

pub const CMD_REMOVE_FRIEND: i16 = 366;
pub const SUBCMD_REMOVE_FRIEND: i8 = 1; // g1v.java:6394-6426, ZaloListView.java:1217

pub const CMD_CHANGE_ALIAS: i16 = 1720;
pub const SUBCMD_CHANGE_ALIAS: i8 = 0; // kx.java:35-75, km3.java:185-226

pub const CMD_FRIEND_RECOMMENDS: i16 = 1584;
pub const SUBCMD_FRIEND_RECOMMENDS: i8 = 2; // RequestFriendView.java:527-575, ZolaCrypto.swift:1947-1974

pub const CMD_AVATAR_LIST: i16 = 2032;
pub const SUBCMD_AVATAR_LIST: i8 = 1; // pf5.java:225-396, dxj.java:488-510

pub const CMD_REUSE_AVATAR: i16 = 2033;
pub const SUBCMD_REUSE_AVATAR: i8 = 0; // g1v.java:7796-7847, UpdateUserInfoZView.java:1318-1326

pub const CMD_LAST_ONLINE: i16 = 1971;
pub const SUBCMD_LAST_ONLINE: i8 = 0; // l2v.java:13-19, wfb.java:53-84

pub const CMD_FIND_USER_PHONE: i16 = 613;
pub const SUBCMD_FIND_USER_PHONE: i8 = 2; // g1v.java:8559-8603, i40.java:551-578

pub const CMD_SEND_FRIEND_REQUEST: i16 = 373;
pub const SUBCMD_SEND_FRIEND_REQUEST: i8 = 3; // g1v.java:327-372, ZolaCrypto.swift:2038-2090

pub const CMD_ACCEPT_FRIEND_REQUEST: i16 = 374;
pub const SUBCMD_ACCEPT_FRIEND_REQUEST: i8 = 1; // g1v.java:4505-4550, ZolaCrypto.swift:2093-2123

pub const CMD_REJECT_FRIEND_REQUEST: i16 = 375;
pub const SUBCMD_REJECT_FRIEND_REQUEST: i8 = 2; // g1v.java:4788-4846, ZolaCrypto.swift:2126-2151

pub const CMD_UNDO_FRIEND_REQUEST: i16 = 397;
pub const SUBCMD_UNDO_FRIEND_REQUEST: i8 = 1; // g1v.java:4672-4709, ZolaCrypto.swift:2154-2184

pub const CMD_SENT_FRIEND_REQUESTS: i16 = 396;
pub const SUBCMD_SENT_FRIEND_REQUESTS: i8 = 4; // j0b.java:103-147, ZolaCrypto.swift:1978-2008

// ---------------------------------------------------------------------------
// 2. Setting mapping
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingTarget {
    pub cmd: i16,
    pub sub_cmd: i8,
    pub id: u16,
    pub has_tracking: bool,
}

impl SettingTarget {
    const fn new(cmd: i16, sub_cmd: i8, id: u16, has_tracking: bool) -> Self {
        Self {
            cmd,
            sub_cmd,
            id,
            has_tracking,
        }
    }
}

/// Maps UI / native setting names to `(cmd, sub_cmd, setting_id, has_tracking)`.
pub fn resolve_setting_target(setting_type: &str) -> Option<SettingTarget> {
    match setting_type.trim() {
        "show_online_status" | "recently_online_status" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 27, true))
        }
        "display_seen_status" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 11, true))
        }
        "receive_message" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 1, true))
        }
        "view_birthday" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 7, true))
        }
        "accept_stranger_call" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 25, true))
        }
        "add_friend_via_phone" | "receive_friend_phone" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 17, true))
        }
        "add_friend_via_username" | "receive_friend_uname" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 18, true))
        }
        "add_friend_via_qr" | "receive_friend_qr" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 19, true))
        }
        "add_friend_via_contact" | "receive_friend_ecard" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 20, true))
        }
        "add_friend_via_group" | "receive_friend_group" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 22, true))
        }
        "display_on_recommend_friend" | "display_recommend_friend" => {
            Some(SettingTarget::new(CMD_SETTING_PRIVACY, SUBCMD_SETTING_PRIVACY, 24, true))
        }
        "setting_2FA_status" | "two_factor_authentication" => {
            Some(SettingTarget::new(CMD_SETTING_APP, SUBCMD_SETTING_APP, 43, false))
        }
        "setting_show_stranger_msg_directly" | "show_stranger_msg_directly" => {
            Some(SettingTarget::new(CMD_SETTING_APP, SUBCMD_SETTING_APP, 59, false))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 3. Host resolution
// ---------------------------------------------------------------------------

/// Resolves ordered Setting service base URLs (`d17.SYSTEM_SETTING_S`, `d17.java:35`).
pub fn resolve_setting_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(
        session,
        &["system_setting_s", "setting"],
        &[DEFAULT_SETTING_HOST],
    )
}

/// Resolves the Setting service base URL (`d17.SYSTEM_SETTING_S`, `d17.java:35`).
pub fn resolve_setting_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_setting_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_SETTING_HOST}"
            ))
        })
}

/// Resolves ordered Friend service base URLs (`session.resolved_service_hosts("friend", ...)`).
pub fn resolve_friend_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    let raw = resolve_session_service_hosts(
        session,
        &["friend", "friend_talk_s", "friend_talk"],
        &session.friend_host,
        DEFAULT_FRIEND_HOST,
    )?;
    let mut out = Vec::with_capacity(raw.len());
    for h in raw {
        let norm = normalize_friend_host(&h);
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&norm))
        {
            out.push(norm);
        }
    }
    if out.is_empty() {
        return Err(MobileError::InvalidArgument(format!(
            "Host không hợp lệ hoặc bị chặn: {DEFAULT_FRIEND_HOST}"
        )));
    }
    Ok(out)
}

/// Resolves the Friend service base URL (`session.resolved_service_host("friend", ...)`).
pub fn resolve_friend_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_friend_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_FRIEND_HOST}"
            ))
        })
}

/// Resolves ordered Alias service base URLs (`d17.ALIAS_API`, `d17.java:38`).
pub fn resolve_alias_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(session, &["alias_api_s", "alias"], &[DEFAULT_ALIAS_HOST])
}

/// Resolves the Alias service base URL (`d17.ALIAS_API`, `d17.java:38`).
pub fn resolve_alias_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_alias_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_ALIAS_HOST}"
            ))
        })
}

/// Resolves ordered API-Talk service base URLs (`d17.API_TALK`, `d17.java:18`).
pub fn resolve_api_talk_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(
        session,
        &["api_talk", "api_talk_s"],
        &[DEFAULT_API_TALK_HOST],
    )
}

/// Resolves the API-Talk service base URL (`d17.API_TALK`, `d17.java:18`).
pub fn resolve_api_talk_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_api_talk_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_API_TALK_HOST}"
            ))
        })
}

/// Resolves ordered TAPI service base URLs (`session.resolved_service_hosts("tapi", ...)`).
pub fn resolve_tapi_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_session_service_hosts(
        session,
        &["tapi", "tapi_m_s"],
        &session.tapi_host,
        DEFAULT_TAPI_HOST,
    )
}

/// Resolves the TAPI service base URL (`session.resolved_service_host("tapi", ...)`).
pub fn resolve_tapi_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_tapi_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {}",
                session.tapi_host
            ))
        })
}

/// Resolves ordered Register service base URLs.
pub fn resolve_register_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(
        session,
        &["register_talk_m_s", "register_talk_m", "register"],
        &[DEFAULT_REGISTER_HOST],
    )
}

/// Resolves the Register service base URL.
pub fn resolve_register_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_register_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_REGISTER_HOST}"
            ))
        })
}

// ---------------------------------------------------------------------------
// 4. HTTP Mode 1 & Mode 2 helpers + envelope unwrapping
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

fn join_base_and_path(base_url: &str, path: &str) -> Result<String, MobileError> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() || is_forbidden_web_host(base) {
        return Err(MobileError::InvalidArgument(format!(
            "Base URL không hợp lệ hoặc bị chặn: {base_url}"
        )));
    }
    let clean_path = path.trim().trim_end_matches('?');
    let joined = if clean_path.is_empty() {
        base.to_owned()
    } else if clean_path.starts_with('/') {
        format!("{base}{clean_path}")
    } else {
        format!("{base}/{clean_path}")
    };
    if is_forbidden_web_host(&joined) {
        return Err(MobileError::InvalidArgument(format!(
            "URL bị chặn: {joined}"
        )));
    }
    Ok(joined)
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

fn apply_session_box_headers(
    mut req: reqwest::RequestBuilder,
    session: &MobileSession,
    url_str: &str,
) -> reqwest::RequestBuilder {
    if let Some(tok) = find_session_box_token(session, url_str) {
        if !tok.name.is_empty() && !tok.value.is_empty() {
            req = req
                .header(SESSION_BOX_HEADER_NAME, &tok.name)
                .header(SESSION_BOX_HEADER_VALUE, &tok.value);
        }
    }
    req
}

/// Mode 1 (`UXMutableURLRequest` plaintext signed GET): query + MD5 `sig` + `Cookie` (`ZolaTransport.swift:76-110`).
pub fn build_signed_get_request(
    session: &MobileSession,
    base_url: &str,
    path: &str,
    extra_params: &BTreeMap<String, String>,
    call_id_ms: i64,
) -> Result<(String, String), MobileError> {
    let prefix = join_base_and_path(base_url, path)?;
    let mut params = BTreeMap::new();
    params.insert("client_type".to_owned(), CLIENT_TYPE_IOS.to_string());
    params.insert("client_version".to_owned(), CLIENT_VERSION_IOS.to_string());
    params.insert("api_key".to_owned(), session.api_key.clone());
    params.insert("session_key".to_owned(), session.session_key.clone());
    params.insert("v".to_owned(), API_VERSION_V3.to_owned());
    params.insert("error_code_fallback".to_owned(), "1".to_owned());
    params.insert("call_id".to_owned(), call_id_ms.to_string());
    for (k, v) in extra_params {
        if k != "sig" {
            params.insert(k.clone(), v.clone());
        }
    }
    let sig = make_signature(&params, &session.api_secret);
    params.insert("sig".to_owned(), sig.clone());

    let qs = form_encode_map(&params);
    let sep = if prefix.contains('?') { '&' } else { '?' };
    let full_url = format!("{prefix}{sep}{qs}");
    reqwest::Url::parse(&full_url)
        .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;

    let cookie = format!(
        "session_key={}; api_key={}; sig={sig}",
        session.session_key, session.api_key
    );
    Ok((full_url, cookie))
}

fn http_status_error(method: &str, status: reqwest::StatusCode, path: &str) -> MobileError {
    if crate::mobile::service_map::is_retryable_http_status(status) {
        MobileError::Transport(format!("HTTP {method} {status} on {path}"))
    } else {
        MobileError::Server {
            code: i32::from(status.as_u16()),
            message: format!("HTTP {method} {status} on {path}"),
        }
    }
}

/// Executes a Mode 1 plaintext signed GET request across ordered host candidates and unwraps the mobile envelope.
pub async fn http_get_signed_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    base_urls: &[String],
    path: &str,
    extra_params: &BTreeMap<String, String>,
) -> Result<Value, MobileError> {
    let mut last_err: Option<MobileError> = None;
    for candidate in base_urls {
        let (full_url, cookie) =
            build_signed_get_request(session, candidate, path, extra_params, now_ms())?;
        let req = apply_session_box_headers(
            client
                .get(&full_url)
                .header("Accept", "*/*")
                .header("User-Agent", UA_UX_HTTP)
                .header("Cookie", &cookie),
            session,
            &full_url,
        );
        let attempt: Result<Value, MobileError> = async {
            let resp = req.send().await.map_err(|e| {
                let is_timeout = e.is_timeout();
                let clean = e.without_url();
                if is_timeout {
                    MobileError::Timeout(format!("HTTP GET timeout on {path}: {clean}"))
                } else {
                    MobileError::Transport(format!("HTTP GET failed on {path}: {clean}"))
                }
            })?;
            let status = resp.status();
            let bytes = resp.bytes().await.map_err(|e| {
                let is_timeout = e.is_timeout();
                let clean = e.without_url();
                if is_timeout {
                    MobileError::Timeout(format!("HTTP GET body timeout on {path}: {clean}"))
                } else {
                    MobileError::Transport(format!("HTTP GET body read failed on {path}: {clean}"))
                }
            })?;
            if status.as_u16() >= 400 {
                return Err(http_status_error("GET", status, path));
            }
            unwrap_mobile_envelope(&bytes, Some(&session.zcid))
        }
        .await;
        match attempt {
            Ok(v) => return Ok(v),
            Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| MobileError::Transport(format!("HTTP GET failed on {path}"))))
}

/// Executes a Mode 1 plaintext signed GET request and unwraps the mobile envelope.
pub async fn http_get_signed(
    client: &reqwest::Client,
    session: &MobileSession,
    base_url: &str,
    path: &str,
    extra_params: &BTreeMap<String, String>,
) -> Result<Value, MobileError> {
    http_get_signed_hosts(client, session, &[base_url.to_owned()], path, extra_params).await
}

/// Mode 2 (`UXMutableURLRequest` `encryptParams=1` AES-256-CBC `paramKey(zcid)` + `sig`, `ZolaTransport.swift:113-167`).
pub fn build_encrypted_post_request(
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
    base_url: &str,
    path: &str,
    inner_params: &Value,
    call_id_ms: i64,
) -> Result<(String, String, Vec<(&'static str, String)>), MobileError> {
    let full_url = join_base_and_path(base_url, path)?;
    reqwest::Url::parse(&full_url)
        .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;

    let mut inner = match inner_params {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        _ => {
            return Err(MobileError::InvalidArgument(
                "inner_params phải là JSON object".into(),
            ));
        }
    };
    inner
        .entry("api_key".to_owned())
        .or_insert_with(|| json!(session.api_key));
    inner
        .entry("call_id".to_owned())
        .or_insert_with(|| json!(call_id_ms));
    inner
        .entry("v".to_owned())
        .or_insert_with(|| json!(API_VERSION_V3));
    inner
        .entry("error_code_fallback".to_owned())
        .or_insert_with(|| json!("1"));
    inner
        .entry("client_type".to_owned())
        .or_insert_with(|| json!(CLIENT_TYPE_IOS));
    inner
        .entry("client_version".to_owned())
        .or_insert_with(|| json!(CLIENT_VERSION_IOS));
    inner
        .entry("session_key".to_owned())
        .or_insert_with(|| json!(session.session_key));

    let enc_hex = encrypt_zcid_params(&Value::Object(inner), &session.zcid)?;
    let mut outer = BTreeMap::new();
    outer.insert("api_key".to_owned(), session.api_key.clone());
    outer.insert("data".to_owned(), enc_hex);
    outer.insert("encryptParams".to_owned(), "1".to_owned());
    let sig = make_signature(&outer, &session.api_secret);
    outer.insert("sig".to_owned(), sig);

    let body_str = form_encode_map(&outer);
    let ua = device
        .map(|d| user_agent_for_platform(&d.short_model(), &d.os_version()))
        .unwrap_or_else(|| {
            let (_, platform) = extract_zcid_identity(&session.zcid);
            let mut parts = platform.split("_@");
            let short = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_SHORT_MODEL);
            let os = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_IOS_VERSION);
            user_agent_for_platform(short, os)
        });
    let zcid_clean = session
        .zcid
        .strip_prefix("1_")
        .unwrap_or(&session.zcid)
        .to_owned();

    let headers = vec![
        ("accept", "*/*".to_owned()),
        ("user-agent", ua),
        ("zcid", zcid_clean),
        ("session_key", session.session_key.clone()),
        ("cookie", format!("session_key={}", session.session_key)),
        ("v", "v2".to_owned()),
        ("retry", "0".to_owned()),
        (
            "content-type",
            "application/x-www-form-urlencoded".to_owned(),
        ),
    ];

    Ok((full_url, body_str, headers))
}

/// Executes a Mode 2 encrypted POST request across ordered host candidates and unwraps the mobile envelope.
/// Retries next host ONLY on pre-send connect errors (`e.is_connect()`), never after request bytes may have been sent.
pub async fn http_post_encrypted_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
    base_urls: &[String],
    path: &str,
    inner_params: &Value,
) -> Result<Value, MobileError> {
    let mut last_err: Option<MobileError> = None;
    for candidate in base_urls {
        let (full_url, body_str, headers) =
            build_encrypted_post_request(session, device, candidate, path, inner_params, now_ms())?;
        let mut req = client.post(&full_url);
        for (name, val) in headers {
            req = req.header(name, val);
        }
        req = apply_session_box_headers(req, session, &full_url).body(body_str);
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                let pre_send_connect = e.is_connect();
                let is_timeout = e.is_timeout();
                let clean = e.without_url();
                let err = if is_timeout {
                    MobileError::Timeout(format!("HTTP POST timeout on {path}: {clean}"))
                } else {
                    MobileError::Transport(format!("HTTP POST failed on {path}: {clean}"))
                };
                if pre_send_connect {
                    last_err = Some(err);
                    continue;
                }
                return Err(err);
            }
        };
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(|e| {
            let is_timeout = e.is_timeout();
            let clean = e.without_url();
            if is_timeout {
                MobileError::Timeout(format!("HTTP POST body timeout on {path}: {clean}"))
            } else {
                MobileError::Transport(format!("HTTP POST body read failed on {path}: {clean}"))
            }
        })?;
        if status.as_u16() >= 400 {
            return Err(http_status_error("POST", status, path));
        }
        return unwrap_mobile_envelope(&bytes, Some(&session.zcid));
    }
    Err(last_err.unwrap_or_else(|| MobileError::Transport(format!("HTTP POST failed on {path}"))))
}

/// Executes a Mode 2 encrypted POST request and unwraps the mobile envelope.
pub async fn http_post_encrypted(
    client: &reqwest::Client,
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
    base_url: &str,
    path: &str,
    inner_params: &Value,
) -> Result<Value, MobileError> {
    http_post_encrypted_hosts(
        client,
        session,
        device,
        &[base_url.to_owned()],
        path,
        inner_params,
    )
    .await
}

fn parse_error_code_i32(val: &Value) -> Option<i32> {
    match val {
        Value::Number(n) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .or_else(|| n.as_u64().and_then(|v| i32::try_from(v).ok())),
        Value::String(s) => s.trim().parse::<i32>().ok(),
        _ => None,
    }
}

fn check_envelope_error_code(obj: &Value) -> Result<(), MobileError> {
    let Some(raw_ec) = obj.get("error_code").or_else(|| obj.get("e")) else {
        return Ok(());
    };
    let Some(ec) = parse_error_code_i32(raw_ec) else {
        return Ok(());
    };
    if ec == 0 {
        return Ok(());
    }
    let msg = obj
        .get("error_message")
        .or_else(|| obj.get("errMessage"))
        .or_else(|| obj.get("message"))
        .or_else(|| obj.get("msg"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Máy chủ trả mã lỗi")
        .to_owned();
    if ec == ERR_SESSION_EXPIRED || ec == ERR_FEMC_INVALID_SESSION {
        return Err(MobileError::SessionExpired {
            code: ec,
            message: msg,
        });
    }
    Err(MobileError::Server {
        code: ec,
        message: msg,
    })
}

fn try_decrypt_data_string(trimmed: &str, zcid: &str) -> Option<Value> {
    if let Ok(v) = decrypt_zcid_params(trimmed, zcid) {
        return Some(v);
    }
    if let Ok(v) = decrypt_zcid_prefix_cbc_or_ecb(trimmed, zcid) {
        return Some(v);
    }
    if let Ok(ct) = STANDARD.decode(trimmed) {
        if let Some(unz) = gunzip_or_inflate(&ct, DEFAULT_MAX_DECOMPRESS_BYTES) {
            if let Ok(v) = serde_json::from_slice::<Value>(&unz) {
                if v.is_object() || v.is_array() {
                    return Some(v);
                }
            }
        }
        if ct.len() >= 16 && ct.len() % 16 == 0 {
            if let Ok(key) = param_key_from_zcid(zcid) {
                if let Ok(pt) = aes_cbc_decrypt(&key, &[0_u8; 16], &ct) {
                    let raw = gunzip_or_inflate(&pt, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or(pt);
                    if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                        if v.is_object() || v.is_array() {
                            return Some(v);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Decompresses gzip/zlib HTTP body, checks outer/inner `error_code` (`102`/`-96` -> `SessionExpired`),
/// and decrypts ZCID-encrypted `data` strings.
pub fn unwrap_mobile_envelope(raw: &[u8], zcid: Option<&str>) -> Result<Value, MobileError> {
    let body = gunzip_or_inflate(raw, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or_else(|| raw.to_vec());
    let resp: Value = serde_json::from_slice(&body)
        .map_err(|e| MobileError::Transport(format!("Phản hồi JSON không hợp lệ: {e}")))?;
    unwrap_socket_value(resp, zcid)
}

/// Unwraps a socket command JSON response (`resp["data"]`, ZCID decryption, nested `error_code`).
pub fn unwrap_socket_value(resp: Value, zcid: Option<&str>) -> Result<Value, MobileError> {
    unwrap_value_depth(resp, zcid, 0)
}

fn unwrap_value_depth(resp: Value, zcid: Option<&str>, depth: u8) -> Result<Value, MobileError> {
    check_envelope_error_code(&resp)?;
    if depth >= 3 {
        return Ok(resp);
    }
    let Some(data) = resp.get("data") else {
        return Ok(resp);
    };
    if data.is_null() {
        return Ok(resp);
    }

    if let Some(s) = data.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Ok(Value::Object(Map::new()));
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                check_envelope_error_code(&parsed)?;
                if (parsed.get("error_code").is_some() || parsed.get("e").is_some())
                    && parsed.get("data").is_some_and(|v| !v.is_null())
                {
                    return unwrap_value_depth(parsed, zcid, depth + 1);
                }
                return Ok(parsed);
            }
        }
        if let Some(z) = zcid.map(str::trim).filter(|z| !z.is_empty()) {
            if let Some(decrypted) = try_decrypt_data_string(trimmed, z) {
                check_envelope_error_code(&decrypted)?;
                if (decrypted.get("error_code").is_some() || decrypted.get("e").is_some())
                    && decrypted.get("data").is_some_and(|v| !v.is_null())
                {
                    return unwrap_value_depth(decrypted, zcid, depth + 1);
                }
                return Ok(decrypted);
            }
        }
        let is_plain_scalar = trimmed.parse::<i64>().is_ok()
            || trimmed.starts_with("http://")
            || trimmed.starts_with("https://")
            || matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "ok" | "true" | "false" | "success"
            );
        if is_plain_scalar {
            return Ok(Value::String(trimmed.to_owned()));
        }
        if zcid.is_some_and(|z| !z.trim().is_empty()) || (is_hex(trimmed) && trimmed.len() >= 32) {
            return Err(MobileError::Crypto(
                "Không giải mã được dữ liệu phiên từ máy chủ".into(),
            ));
        }
        return Ok(Value::String(trimmed.to_owned()));
    }

    check_envelope_error_code(data)?;
    if (data.get("error_code").is_some() || data.get("e").is_some())
        && data.get("data").is_some_and(|v| !v.is_null())
    {
        return unwrap_value_depth(data.clone(), zcid, depth + 1);
    }
    Ok(data.clone())
}

/// Checks an inner `code` field returned inside a response payload (`code != 0` -> `MobileError::Server`).
pub fn check_inner_code(val: &Value) -> Result<(), MobileError> {
    let Some(raw_code) = val.get("code") else {
        return Ok(());
    };
    let code_opt = raw_code
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .or_else(|| raw_code.as_u64().and_then(|u| i32::try_from(u).ok()));
    if let Some(code) = code_opt {
        if code != 0 {
            let message = val
                .get("message")
                .or_else(|| val.get("msg"))
                .and_then(Value::as_str)
                .unwrap_or("Máy chủ trả mã lỗi")
                .to_owned();
            return Err(MobileError::Server { code, message });
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 5. Binary param builders (Little Endian)
// ---------------------------------------------------------------------------

/// `cmd = 273, sub_cmd = 1` (`g1v.java:7315-7351`, `q3`): 8 bytes LE.
pub fn build_update_privacy_setting_params(id: u16, value: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(8);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&value.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out
}

/// `cmd = 271, sub_cmd = 0` (`g1v.java:7644-7675`, `s3`): 4 bytes LE.
pub fn build_update_app_setting_params(id: u16, value: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(4);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&value.to_le_bytes());
    out
}

/// `cmd = 370, sub_cmd = 1` (`g1v.java:5411-5445`, `dal.java:125`): `17 + api_key.len()` bytes LE.
pub fn build_block_user_params(target_uid: i32, api_key: &str, source: i32) -> Vec<u8> {
    let key_bytes = api_key.as_bytes();
    let mut out = Vec::with_capacity(17 + key_bytes.len());
    out.extend_from_slice(&target_uid.to_le_bytes());
    out.extend_from_slice(&(key_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(key_bytes);
    out.extend_from_slice(&source.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out
}

/// `cmd = 371, sub_cmd = 1` (`g1v.java:5488-5520`, `BlockContactsView.java:240`): 13 bytes LE.
pub fn build_unblock_user_params(target_uid: i32, source: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(13);
    out.extend_from_slice(&target_uid.to_le_bytes());
    out.extend_from_slice(&source.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out
}

/// `cmd = 366, sub_cmd = 1` (`g1v.java:6394-6426`, `ZaloListView.java:1217`): 13 bytes LE.
pub fn build_remove_friend_params(friend_uid: i32, source: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(13);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&source.to_le_bytes());
    out.extend_from_slice(&friend_uid.to_le_bytes());
    out
}

/// `cmd = 1720, sub_cmd = 0` (`kx.java:35-75`, `km3.java:185-226`): `17 + alias.len()` bytes LE.
pub fn build_change_alias_params(target_uid: i32, alias: &str, source: i32) -> Vec<u8> {
    let alias_bytes = alias.as_bytes();
    let mut out = Vec::with_capacity(17 + alias_bytes.len());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&target_uid.to_le_bytes());
    out.extend_from_slice(&(alias_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(alias_bytes);
    out.extend_from_slice(&source.to_le_bytes());
    out
}

/// `cmd = 1584, sub_cmd = 2` (`RequestFriendView.java:527-575`, `ZolaCrypto.swift:1947-1974`): 19 bytes LE.
pub fn build_friend_recommends_params(avatar_size: i32, limit: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(19);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&avatar_size.to_le_bytes());
    out.extend_from_slice(&limit.to_le_bytes());
    out
}

/// `cmd = 2032, sub_cmd = 1` (`pf5.java:225-396`, `dxj.java:488-510`): 52 bytes LE.
pub fn build_avatar_list_params(own_uid: i32, page: i32, count: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(52);
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&DEFAULT_DEVICE_TYPE.to_le_bytes());
    out.extend_from_slice(&own_uid.to_le_bytes());
    out.extend_from_slice(&0_i64.to_le_bytes());
    out.extend_from_slice(&0_i64.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&page.max(1).to_le_bytes());
    out.extend_from_slice(&count.max(1).to_le_bytes());
    out.push(0_u8);
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out
}

/// `cmd = 2033, sub_cmd = 0` (`g1v.java:7796-7847`, `UpdateUserInfoZView.java:1318-1326`): 24 bytes LE.
pub fn build_reuse_avatar_params(photo_id: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&photo_id.to_le_bytes());
    out.push(1_u8);
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out
}

/// `cmd = 1971, sub_cmd = 0` (`l2v.java:13-19`, `wfb.java:53-84`): 5 bytes LE.
pub fn build_last_online_params(target_uid: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.push(1_u8);
    out.extend_from_slice(&target_uid.to_le_bytes());
    out
}

/// `cmd = 613, sub_cmd = 2` (`g1v.java:8559-8603`, `i40.java:551-578`): `12 + phone.len() + iso_country.len()` bytes LE.
/// Note: `iso_country` is written as raw UTF-8 bytes WITHOUT length prefix (`g1v.java:8585`).
pub fn build_find_user_phone_params(phone: &str, iso_country: &str) -> Vec<u8> {
    let phone_bytes = phone.as_bytes();
    let iso_bytes = iso_country.as_bytes();
    let mut out = Vec::with_capacity(12 + phone_bytes.len() + iso_bytes.len());
    out.extend_from_slice(&(phone_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(phone_bytes);
    out.extend_from_slice(iso_bytes);
    out.extend_from_slice(&DEFAULT_DEVICE_TYPE.to_le_bytes());
    out.extend_from_slice(&1_i32.to_le_bytes());
    out
}

/// `cmd = 373, sub_cmd = 3` (`g1v.java:327-372`, `ZolaCrypto.swift:2038-2090`): `24 + message.len()` bytes LE.
pub fn build_send_friend_request_params(to_uid: i32, message: &str, source: i32) -> Vec<u8> {
    let msg_bytes = message.as_bytes();
    let mut out = Vec::with_capacity(24 + msg_bytes.len());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&to_uid.to_le_bytes());
    out.extend_from_slice(&source.to_le_bytes());
    out.extend_from_slice(&(msg_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(msg_bytes);
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.push(1_u8); // tlvCount = 1
    out.push(1_u8); // tag 1 = isBlockViewFeed
    out.push(0_u8); // value = false
    out
}

/// `cmd = 374, sub_cmd = 1` (`g1v.java:4505-4550`, `ZolaCrypto.swift:2093-2123`): 14 bytes LE.
pub fn build_accept_friend_request_params(from_uid: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(14);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&from_uid.to_le_bytes());
    out.push(0_u8); // tlvCount = 0
    out
}

/// `cmd = 375, sub_cmd = 2` (`g1v.java:4788-4846`, `ZolaCrypto.swift:2126-2151`): 15 bytes LE.
pub fn build_reject_friend_request_params(from_uid: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(15);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&from_uid.to_le_bytes());
    out
}

/// `cmd = 397, sub_cmd = 1` (`g1v.java:4672-4709`, `ZolaCrypto.swift:2154-2184`): 17 bytes LE.
pub fn build_undo_friend_request_params(to_uid: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(17);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&1_i32.to_le_bytes());
    out.extend_from_slice(&to_uid.to_le_bytes());
    out
}

/// `cmd = 396, sub_cmd = 4` (`j0b.java:103-147`, `ZolaCrypto.swift:1978-2008`): 22 bytes LE.
pub fn build_sent_friend_requests_params(page: i32, count: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(22);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&page.max(1).to_le_bytes());
    out.extend_from_slice(&count.max(1).to_le_bytes());
    out.extend_from_slice(&DEFAULT_SENT_AVATAR_SIZE.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.push(2_u8); // requestType = 2
    out
}

// ---------------------------------------------------------------------------
// 6. Response normalizers
// ---------------------------------------------------------------------------

fn val_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => i64::from(*b),
        _ => 0,
    }
}

fn val_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|i| i != 0),
        Some(Value::String(s)) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn first_non_empty(obj: &Map<String, Value>, keys: &[&str]) -> String {
    for &k in keys {
        let s = val_str(obj.get(k));
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

fn first_uid_string(obj: &Map<String, Value>, fallback_uid: i64) -> String {
    for k in ["userId", "uid", "user_id", "id", "friendId", "toUid", "toid", "fid"] {
        let raw = val_str(obj.get(k));
        if !raw.is_empty() && raw != "0" {
            return raw;
        }
    }
    if fallback_uid > 0 {
        fallback_uid.to_string()
    } else {
        String::new()
    }
}

fn normalize_setting_scalar(v: &Value) -> Value {
    match v {
        Value::Bool(b) => json!(i32::from(*b)),
        Value::Number(n) => Value::Number(n.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if let Ok(i) = trimmed.parse::<i64>() {
                json!(i)
            } else if trimmed.eq_ignore_ascii_case("true") {
                json!(1)
            } else if trimmed.eq_ignore_ascii_case("false") {
                json!(0)
            } else {
                Value::String(trimmed.to_owned())
            }
        }
        other => other.clone(),
    }
}

fn canonical_setting_key(k: &str) -> &str {
    match k {
        "recently_online_status" => "show_online_status",
        "receive_friend_phone" => "add_friend_via_phone",
        "receive_friend_uname" => "add_friend_via_username",
        "receive_friend_qr" => "add_friend_via_qr",
        "receive_friend_ecard" => "add_friend_via_contact",
        "receive_friend_group" => "add_friend_via_group",
        "display_recommend_friend" => "display_on_recommend_friend",
        "two_factor_authentication" => "setting_2FA_status",
        "show_stranger_msg_directly" => "setting_show_stranger_msg_directly",
        other => other,
    }
}

fn collect_settings_map(val: &Value, out: &mut Map<String, Value>, depth: u8) {
    if depth >= 3 {
        return;
    }
    let Some(obj) = val.as_object() else {
        return;
    };
    for (k, v) in obj {
        if matches!(k.as_str(), "setting" | "settings" | "privacy" | "app" | "data")
            && v.is_object()
        {
            collect_settings_map(v, out, depth + 1);
            continue;
        }
        // Android /api/setting/getAll returns each setting entry as {"id": N, "value": V} (at10.java:2179-2187).
        let scalar = if let Some(entry_obj) = v.as_object() {
            let Some(inner_val) = entry_obj.get("value").filter(|iv| !iv.is_object() && !iv.is_array()) else {
                continue;
            };
            inner_val
        } else if v.is_array() {
            continue;
        } else {
            v
        };
        let canon = canonical_setting_key(k);
        let normalized_val = normalize_setting_scalar(scalar);
        if canon == k || !out.contains_key(canon) {
            out.insert(canon.to_owned(), normalized_val);
        }
    }
}

/// Normalizes `/api/setting/me` responses into canonical privacy/app setting keys expected by the UI.
pub fn normalize_settings(raw: &Value) -> Value {
    let mut out = Map::new();
    collect_settings_map(raw, &mut out, 0);
    Value::Object(out)
}

/// Normalizes a user profile object from mobile HTTP or socket responses.
pub fn normalize_profile_obj(raw: &Value, fallback_uid: i64) -> Value {
    let source = raw.get("profile").filter(|v| v.is_object()).unwrap_or(raw);
    let mut obj = source.as_object().cloned().unwrap_or_default();

    let uid = first_uid_string(&obj, fallback_uid);
    let zalo_name = first_non_empty(&obj, &["zaloName", "zalo_name", "uname", "username"]);
    let display_name = first_non_empty(
        &obj,
        &[
            "displayName",
            "display_name",
            "dName",
            "dpn",
            "zaloName",
            "zalo_name",
            "uname",
            "username",
            "name",
        ],
    );
    let username = first_non_empty(&obj, &["username", "uname", "zaloName", "zalo_name"]);
    let avatar = first_non_empty(
        &obj,
        &["avatar", "avt", "avatarUrl", "avatar_url", "fullAvt"],
    );
    let full_avt = first_non_empty(&obj, &["fullAvt", "avatar", "avt", "avatarUrl"]);
    let cover = first_non_empty(
        &obj,
        &["cover", "bgavatar", "bgavatarurl", "coverUrl", "cover_url", "bgCover"],
    );
    let status = first_non_empty(&obj, &["status", "stt", "bio"]);
    let phone = first_non_empty(
        &obj,
        &[
            "phoneNumber",
            "phonenumber",
            "phone",
            "mobile",
            "last_mobile",
            "contactPhoneNumber",
            "e64PhoneNumber",
        ],
    );
    let global_id = first_non_empty(&obj, &["globalId", "global_id"]);
    let sdob = first_non_empty(&obj, &["sdob", "birthday"]);
    let gender = obj
        .get("gender")
        .or_else(|| obj.get("ged"))
        .map(|v| val_i64(Some(v)))
        .unwrap_or(0);

    if !uid.is_empty() {
        obj.insert("userId".to_owned(), json!(uid));
        obj.insert("uid".to_owned(), obj["userId"].clone());
    }
    if !display_name.is_empty() {
        obj.insert("displayName".to_owned(), json!(display_name));
    }
    if !zalo_name.is_empty() {
        obj.insert("zaloName".to_owned(), json!(zalo_name));
    }
    if !username.is_empty() {
        obj.insert("username".to_owned(), json!(username));
    }
    if !avatar.is_empty() {
        obj.insert("avatar".to_owned(), json!(avatar));
    }
    if !full_avt.is_empty() {
        obj.insert("fullAvt".to_owned(), json!(full_avt));
    }
    if !cover.is_empty() {
        obj.insert("cover".to_owned(), json!(cover));
    }
    if !status.is_empty() {
        obj.insert("status".to_owned(), json!(status));
    }
    if !phone.is_empty() {
        obj.insert("phoneNumber".to_owned(), json!(phone));
    }
    if !global_id.is_empty() {
        obj.insert("globalId".to_owned(), json!(global_id));
    }
    if !sdob.is_empty() {
        obj.insert("sdob".to_owned(), json!(sdob));
    }
    obj.insert("gender".to_owned(), json!(gender));

    Value::Object(obj)
}

/// Normalizes `/api/social/profile/me-v2` into `{"profile": ...}`.
pub fn normalize_my_profile(raw: &Value, own_uid: i64) -> Value {
    let profile = normalize_profile_obj(raw, own_uid);
    json!({ "profile": profile })
}

/// Normalizes blocked user list with client-side pagination fallback when server returns full list.
pub fn normalize_block_list(raw: &Value, page: usize, count: usize) -> Value {
    let explicit_has_more = raw
        .get("hasMore")
        .or_else(|| raw.get("has_more"))
        .or_else(|| raw.get("isMore"))
        .is_some_and(|v| val_bool(Some(v)));
    let server_paginated = raw.is_object()
        && (raw.get("hasMore").is_some()
            || raw.get("has_more").is_some()
            || raw.get("isMore").is_some()
            || raw.get("page").is_some());

    let raw_arr = if let Some(arr) = raw.as_array() {
        Some(arr.as_slice())
    } else {
        ["profiles", "blockIds", "blocked_members", "items", "list", "users", "data"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array).map(Vec::as_slice))
    };

    let mut all_profiles = Vec::new();
    if let Some(arr) = raw_arr {
        for item in arr {
            if item.is_object() {
                all_profiles.push(normalize_profile_obj(item, 0));
            } else {
                let uid = val_i64(Some(item));
                if uid > 0 {
                    all_profiles.push(normalize_profile_obj(&Value::Object(Map::new()), uid));
                }
            }
        }
    }

    let total = raw
        .get("total")
        .map(|v| val_i64(Some(v)).max(0) as usize)
        .unwrap_or(all_profiles.len())
        .max(all_profiles.len());

    let (profiles, has_more) = if count > 0 && (!server_paginated || all_profiles.len() > count) {
        let p = page.max(1);
        let start = (p - 1).saturating_mul(count);
        if start >= all_profiles.len() {
            (Vec::new(), false)
        } else {
            let end = (start + count).min(all_profiles.len());
            let slice = all_profiles[start..end].to_vec();
            let more = explicit_has_more || end < all_profiles.len();
            (slice, more)
        }
    } else {
        (all_profiles, explicit_has_more)
    };

    json!({
        "profiles": profiles,
        "hasMore": has_more,
        "total": total,
    })
}

/// Normalizes `/api/alias/list/v2` responses into `{"items": [{"userId", "alias", ...}], "hasMore": bool}`.
pub fn normalize_alias_list(raw: &Value) -> Value {
    let has_more = raw
        .get("hasMore")
        .or_else(|| raw.get("has_more"))
        .or_else(|| raw.get("isMore"))
        .or_else(|| raw.get("loadMore"))
        .is_some_and(|v| val_bool(Some(v)));

    let mut items = Vec::new();
    let arr_opt = if let Some(arr) = raw.as_array() {
        Some(arr.as_slice())
    } else {
        ["items", "list", "aliases", "data"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array).map(Vec::as_slice))
    };

    if let Some(arr) = arr_opt {
        for entry in arr {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let uid = first_uid_string(obj, 0);
            let alias = first_non_empty(obj, &["alias", "aliasName", "name"]);
            if uid.is_empty() && alias.is_empty() {
                continue;
            }
            let mut normalized = obj.clone();
            if !uid.is_empty() {
                normalized.insert("userId".to_owned(), json!(uid));
                normalized.insert("uid".to_owned(), normalized["userId"].clone());
            }
            normalized.insert("alias".to_owned(), json!(alias));
            items.push(Value::Object(normalized));
        }
    } else if let Some(map) = raw.as_object() {
        for (k, v) in map {
            if k.trim().parse::<i64>().ok().is_some_and(|n| n > 0) {
                let mut entry = match v {
                    Value::Object(o) => o.clone(),
                    Value::String(s) => {
                        let mut m = Map::new();
                        m.insert("alias".to_owned(), json!(s.trim()));
                        m
                    }
                    _ => continue,
                };
                let uid = first_uid_string(&entry, k.trim().parse::<i64>().unwrap_or(0));
                let alias = first_non_empty(&entry, &["alias", "aliasName", "name"]);
                entry.insert("userId".to_owned(), json!(uid));
                entry.insert("uid".to_owned(), json!(uid));
                entry.insert("alias".to_owned(), json!(alias));
                items.push(Value::Object(entry));
            }
        }
    }

    json!({
        "items": items,
        "hasMore": has_more,
        "total": items.len(),
    })
}

fn push_recommend_entry(
    raw_entry: &Value,
    default_type: i64,
    seen_uids: &mut HashSet<String>,
    out: &mut Vec<Value>,
) {
    let Some(obj) = raw_entry.as_object() else {
        return;
    };
    let mut info_val = obj
        .get("dataInfo")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(obj.clone()));
    if let Some(info_map) = info_val.as_object_mut() {
        for k in ["recommType", "isFriendRequest", "message", "msg", "recommTime", "recommSrcText"]
        {
            if !info_map.contains_key(k) {
                if let Some(v) = obj.get(k) {
                    info_map.insert(k.to_owned(), v.clone());
                }
            }
        }
    }
    let mut normalized_info = normalize_profile_obj(&info_val, 0);
    let uid = val_str(normalized_info.get("userId"));
    if uid.is_empty() || !seen_uids.insert(uid) {
        return;
    }
    if let Some(n_map) = normalized_info.as_object_mut() {
        if !n_map.contains_key("recommInfo") {
            let msg = first_non_empty(obj, &["message", "msg", "customText"]);
            let src = obj.get("reqSrc").or_else(|| obj.get("src")).or_else(|| obj.get("srcType")).map(|v| val_i64(Some(v))).unwrap_or(0);
            let ts = obj.get("time").or_else(|| obj.get("recommTime")).map(|v| val_i64(Some(v))).unwrap_or(0);
            if !msg.is_empty() || src != 0 || ts > 0 {
                n_map.insert("recommInfo".to_owned(), json!({ "message": msg, "source": src, "time": ts }));
            }
        }
    }
    let recomm_type = obj
        .get("recommType")
        .or_else(|| obj.get("recommInfo").and_then(|r| r.get("recommType")))
        .or_else(|| normalized_info.get("recommType"))
        .map(|v| val_i64(Some(v)))
        .filter(|&t| t > 0)
        .unwrap_or(default_type);

    out.push(json!({
        "dataInfo": normalized_info,
        "recommType": recomm_type,
    }));
}

fn extract_recommend_slice<'a>(raw: &'a Value, key: &str) -> Option<&'a [Value]> {
    let entry = raw.get(key)?;
    if let Some(arr) = entry.as_array() {
        return Some(arr.as_slice());
    }
    if let Some(obj) = entry.as_object() {
        for inner_key in ["list", "discoverItems", "items", "data"] {
            if let Some(arr) = obj.get(inner_key).and_then(Value::as_array) {
                return Some(arr.as_slice());
            }
        }
    }
    None
}

/// Normalizes `cmd = 1584/2` (`requestList.list`/`suggestList.list`) and HTTP `recommendsv2/list` (`recommItems`).
pub fn normalize_friend_recommends(raw: &Value) -> Value {
    let mut recomm_items = Vec::new();
    let mut seen_uids = HashSet::new();

    if let Some(arr) = raw.as_array() {
        for item in arr {
            push_recommend_entry(item, 1, &mut seen_uids, &mut recomm_items);
        }
        return json!({ "recommItems": recomm_items, "total": recomm_items.len() });
    }

    for key in ["requestList", "request_list", "receivedList"] {
        if let Some(arr) = extract_recommend_slice(raw, key) {
            for item in arr {
                push_recommend_entry(item, 2, &mut seen_uids, &mut recomm_items);
            }
        }
    }
    for key in ["recommItems", "suggestList", "suggest_list", "discoverList"] {
        if let Some(arr) = extract_recommend_slice(raw, key) {
            for item in arr {
                push_recommend_entry(item, 1, &mut seen_uids, &mut recomm_items);
            }
        }
    }
    if recomm_items.is_empty() {
        for key in ["items", "list", "data"] {
            if let Some(arr) = extract_recommend_slice(raw, key) {
                for item in arr {
                    push_recommend_entry(item, 1, &mut seen_uids, &mut recomm_items);
                }
            }
        }
    }

    json!({
        "recommItems": recomm_items,
        "total": recomm_items.len(),
    })
}

/// Normalizes `cmd = 2032/1` (`header`, `layoutList[].content[]`) and `/api/social/avatar-list` responses into `{"items": [{"photoId", "avatar", "photoUrl", ...}]}`.
pub fn normalize_avatar_list(raw: &Value) -> Value {
    let header = raw.get("header").and_then(Value::as_object);
    let has_more = raw
        .get("hasMore")
        .or_else(|| raw.get("has_more"))
        .or_else(|| raw.get("isMore"))
        .or_else(|| header.and_then(|h| h.get("hasMore").or_else(|| h.get("has_more"))))
        .is_some_and(|v| val_bool(Some(v)));
    let last_photo_id = raw
        .get("lastPhotoId")
        .or_else(|| header.and_then(|h| h.get("lastPhotoId")))
        .map(|v| val_i64(Some(v)))
        .filter(|&id| id > 0);

    let mut collected: Vec<&Value> = Vec::new();
    if let Some(arr) = raw.as_array() {
        collected.extend(arr.iter());
    } else if let Some(layout_list) = raw.get("layoutList").and_then(Value::as_array) {
        for section in layout_list {
            if let Some(content) = section.get("content").and_then(Value::as_array) {
                collected.extend(content.iter());
            }
        }
    } else {
        let arr_opt = ["items", "list", "avatars", "photos", "photoList"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array).map(Vec::as_slice))
            .or_else(|| {
                raw.get("album")
                    .and_then(|a| a.get("photos").or_else(|| a.get("items")))
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
            })
            .or_else(|| raw.get("data").and_then(Value::as_array).map(Vec::as_slice));
        if let Some(arr) = arr_opt {
            collected.extend(arr.iter());
        }
    }

    let mut items = Vec::new();
    for entry in collected {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let photo_id = first_non_empty(obj, &["photoId", "photo_id", "photoid", "id"]);
        let url = first_non_empty(
            obj,
            &[
                "avatar",
                "photoUrl",
                "photo_url",
                "srcUrl",
                "url",
                "thumbUrl",
                "thumb",
                "origin",
                "normalUrl",
                "hdUrl",
                "src",
            ],
        );
        let thumb = first_non_empty(obj, &["thumbUrl", "thumb", "avatar", "srcUrl", "photoUrl", "url"]);
        if photo_id.is_empty() && url.is_empty() {
            continue;
        }
        let mut normalized = obj.clone();
        if !photo_id.is_empty() {
            normalized.insert("photoId".to_owned(), json!(photo_id));
        }
        if !url.is_empty() {
            normalized.insert("avatar".to_owned(), json!(url));
            normalized.insert("photoUrl".to_owned(), json!(url));
            normalized.insert("url".to_owned(), json!(url));
        }
        if !thumb.is_empty() {
            normalized.insert("thumb".to_owned(), json!(thumb));
        }
        items.push(Value::Object(normalized));
    }

    let mut out = json!({
        "items": items,
        "hasMore": has_more,
        "total": items.len(),
    });
    if let Some(lpid) = last_photo_id {
        out["lastPhotoId"] = json!(lpid);
    }
    out
}

/// Normalizes `cmd = 1971/0` (`timestamp`, `settingOnlineStatus`) and `/api/social/profile/lastOnline`.
pub fn normalize_last_online(raw: &Value) -> Value {
    let mut obj = raw.as_object().cloned().unwrap_or_default();
    let raw_ts = ["lastOnline", "last_online", "timestamp", "ts", "time"]
        .iter()
        .find_map(|k| obj.get(*k).map(|v| val_i64(Some(v))).filter(|&n| n > 0))
        .unwrap_or(0);
    let show_online_opt = obj
        .get("settings")
        .and_then(|s| s.get("show_online_status"))
        .map(|v| val_i64(Some(v)))
        .or_else(|| {
            ["settingOnlineStatus", "setting_online_status", "show_online_status", "settings", "setting"]
                .iter()
                .find_map(|k| obj.get(*k).filter(|v| !v.is_object()).map(|v| val_i64(Some(v))))
        });
    let show_online = show_online_opt.unwrap_or(1);
    let visible = show_online != 0;
    // zxa.java:1081-1084 suppresses timestamp when settingOnlineStatus == 0.
    let ts = if visible { raw_ts } else { 0 };

    obj.insert("lastOnline".to_owned(), json!(ts));
    obj.insert("lastActionTime".to_owned(), json!(ts));
    obj.insert("timestamp".to_owned(), json!(ts));
    obj.insert("settingOnlineStatus".to_owned(), json!(show_online));
    obj.insert("settings".to_owned(), json!({ "show_online_status": visible }));
    Value::Object(obj)
}

/// Normalizes `cmd = 613/2` / `api/friend/profile/get` phone lookup responses.
pub fn normalize_phone_lookup(raw: &Value) -> Value {
    normalize_profile_obj(raw, 0)
}

/// Extracts `(uid, raw_profile_value)` entries from a `cmd = 394/1` batch profile response.
fn batch_entry_uid(obj: &Map<String, Value>, fallback: i64) -> i64 {
    let parse_pos = |s: String| s.parse::<i64>().ok().filter(|&n| n > 0);
    obj.get("profile")
        .and_then(Value::as_object)
        .and_then(|nested| parse_pos(first_uid_string(nested, 0)))
        .or_else(|| parse_pos(first_uid_string(obj, fallback)))
        .unwrap_or(0)
}

pub fn extract_batch_profile_entries(raw: &Value, requested_uids: &[i64]) -> Vec<(i64, Value)> {
    let mut out = Vec::new();
    let arr_opt = raw.as_array().or_else(|| {
        ["data", "profiles", "members", "items", "list", "users"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array))
    });
    if let Some(arr) = arr_opt {
        let use_positional_fallback = arr.len() == requested_uids.len();
        for (idx, item) in arr.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let fallback = if use_positional_fallback {
                requested_uids.get(idx).copied().unwrap_or(0)
            } else {
                0
            };
            let uid_i64 = batch_entry_uid(obj, fallback);
            if uid_i64 > 0 {
                out.push((uid_i64, item.clone()));
            }
        }
        return out;
    }
    let map_opt = ["changed_profiles", "profiles", "data"]
        .iter()
        .find_map(|k| raw.get(*k).and_then(Value::as_object))
        .or_else(|| raw.as_object());
    if let Some(map) = map_opt {
        for (k, v) in map {
            let Some(obj) = v.as_object() else {
                continue;
            };
            let clean_k = k.trim().strip_suffix("_0").unwrap_or(k.trim());
            let Some(fallback) = clean_k.parse::<i64>().ok().filter(|&n| n > 0) else {
                continue;
            };
            let parsed_uid = batch_entry_uid(obj, fallback);
            let uid_i64 = if parsed_uid > 0 { parsed_uid } else { fallback };
            out.push((uid_i64, v.clone()));
        }
        if out.is_empty() {
            let uid_i64 = batch_entry_uid(map, 0);
            if uid_i64 > 0 {
                out.push((uid_i64, Value::Object(map.clone())));
            }
        }
    }
    out
}

/// Normalizes `get_user_info` batches into `{"changed_profiles": {...}, "unchanged_profiles": {}, "phonebook_version": 0}`.
pub fn normalize_user_info_map(entries: Vec<(String, Value)>) -> Value {
    let mut changed = Map::new();
    for (uid_raw, raw_profile) in entries {
        let trimmed_uid = uid_raw.trim();
        let fallback_uid = trimmed_uid.parse::<i64>().unwrap_or(0);
        let profile = normalize_profile_obj(&raw_profile, fallback_uid);
        let key = if !trimmed_uid.is_empty() {
            trimmed_uid.to_owned()
        } else {
            val_str(profile.get("userId"))
        };
        if !key.is_empty() {
            changed.insert(key, profile);
        }
    }
    json!({
        "changed_profiles": Value::Object(changed),
        "unchanged_profiles": {},
        "phonebook_version": 0,
    })
}

fn normalize_sent_request_entry(raw_entry: &Value, fallback_uid: i64) -> Option<Value> {
    let obj = raw_entry.as_object()?;
    let mut base = normalize_profile_obj(raw_entry, fallback_uid)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let uid = val_str(base.get("userId"));
    if uid.is_empty() {
        return None;
    }
    let freq_info = obj.get("fReqInfo").and_then(Value::as_object);
    let direct_msg = first_non_empty(obj, &["message", "msg", "friendRequestMsg"]);
    let message = if !direct_msg.is_empty() {
        direct_msg
    } else {
        freq_info
            .map(|f| first_non_empty(f, &["message", "msg"]))
            .unwrap_or_default()
    };
    let raw_time = [
        obj.get("time"),
        obj.get("ts"),
        obj.get("createdTime"),
        obj.get("recommTime"),
        freq_info.and_then(|f| f.get("time")),
    ]
    .into_iter()
    .flatten()
    .map(|v| val_i64(Some(v)))
    .find(|&t| t > 0)
    .unwrap_or(0);
    // Android ne1.java:134-142 sends Unix seconds; convert < 1e12 to ms.
    let time = if raw_time > 0 && raw_time < 1_000_000_000_000 {
        raw_time.saturating_mul(1000)
    } else {
        raw_time
    };
    let src = obj
        .get("srcReq")
        .or_else(|| obj.get("src"))
        .or_else(|| freq_info.and_then(|f| f.get("src")))
        .map(|v| val_i64(Some(v)))
        .unwrap_or(0);

    if !message.is_empty() {
        base.insert("message".to_owned(), json!(message));
    }
    if time > 0 {
        base.insert("time".to_owned(), json!(time));
    }
    if freq_info.is_none() {
        base.insert(
            "fReqInfo".to_owned(),
            json!({ "message": message, "src": src, "time": time }),
        );
    }
    Some(Value::Object(base))
}

/// Normalizes `cmd = 396/4` and `/api/friend/requested/list` responses into `{"requests": [...], "hasMore": bool, "total": N}`.
pub fn normalize_sent_friend_requests(raw: &Value) -> Value {
    let has_more = raw
        .get("hasMore")
        .or_else(|| raw.get("has_more"))
        .or_else(|| raw.get("isMore"))
        .is_some_and(|v| val_bool(Some(v)));
    let mut requests = Vec::new();
    let mut seen_uids = HashSet::new();

    let arr_opt = if let Some(arr) = raw.as_array() {
        Some(arr.as_slice())
    } else {
        ["sentList", "requestList", "requests", "items", "list", "data"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array).map(Vec::as_slice))
    };

    if let Some(arr) = arr_opt {
        for item in arr {
            if let Some(norm) = normalize_sent_request_entry(item, 0) {
                let uid = val_str(norm.get("userId"));
                if seen_uids.insert(uid) {
                    requests.push(norm);
                }
            }
        }
    } else if let Some(map) = raw.as_object() {
        // Fallback: `/api/friend/requested/list` keyed by numeric UID string
        let target_map = map
            .get("data")
            .and_then(Value::as_object)
            .unwrap_or(map);
        for (k, v) in target_map {
            let Ok(parsed_uid) = k.trim().parse::<i64>() else {
                continue;
            };
            if parsed_uid <= 0 {
                continue;
            }
            if let Some(norm) = normalize_sent_request_entry(v, parsed_uid) {
                let uid = val_str(norm.get("userId"));
                if seen_uids.insert(uid) {
                    requests.push(norm);
                }
            }
        }
    }

    json!({
        "requests": requests,
        "hasMore": has_more,
        "total": requests.len(),
    })
}

// ---------------------------------------------------------------------------
// 7. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    fn hex_lower(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }

    fn test_session(zcid: &str) -> MobileSession {
        let mut service_hosts = BTreeMap::new();
        service_hosts.insert("system_setting_s".into(), "https://custom-setting.zaloapp.com/".into());
        service_hosts.insert("alias_api_s".into(), "https://custom-alias.zaloapp.com".into());
        service_hosts.insert("api_talk".into(), "https://custom-talk.zaloapp.com".into());
        service_hosts.insert("register_talk_m_s".into(), "https://custom-reg.zaloapp.com".into());

        let mut session_box_tokens = BTreeMap::new();
        session_box_tokens.insert(
            "setting.api.zaloapp.com".into(),
            SessionBoxToken {
                name: "zpw_ss".into(),
                value: "tok_val_1".into(),
                domain: "setting.api.zaloapp.com".into(),
                expires_at_ms: 9_999_999_999_999,
            },
        );

        MobileSession {
            uid: 100_000_101,
            feed_reactions_json: None,
            session_key: "p-5E.100000101.a1.TEST_SK".into(),
            crypt_key: vec![0x11_u8; 16],
            zcid: zcid.to_owned(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: "Tester".into(),
            avatar_url: String::new(),
            femc_host: DEFAULT_FEMC_HOST.into(),
            mfetch_host: DEFAULT_MFETCH_HOST.into(),
            group_api_host: DEFAULT_GROUP_API_HOST.into(),
            tapi_host: DEFAULT_TAPI_HOST.into(),
            friend_host: DEFAULT_FRIEND_HOST.into(),
            failover_url: DEFAULT_FAILOVER_HOST.into(),
            failover_url_e2ee: DEFAULT_FAILOVER_URL_E2EE.into(),
            send_to_me_id: DEFAULT_SEND_TO_ME_ID,
            group_ids: Vec::new(),
            session_box_tokens,
            service_hosts,
            service_host_lists: BTreeMap::new(),
            service_map_synced_at_ms: 0,
            socket_servers: Vec::new(),
            key_set_id: None,
            key_set_value: None,
            aes_public_id: None,
            aes_private_id: None,
            access_token: None,
            login_phone: None,
            expired_code: None,
            expired_reason: None,
        }
    }

    #[test]
    fn setting_target_mapping_matches_spec() {
        assert_eq!(
            resolve_setting_target("show_online_status"),
            Some(SettingTarget {
                cmd: 273,
                sub_cmd: 1,
                id: 27,
                has_tracking: true
            })
        );
        assert_eq!(
            resolve_setting_target("recently_online_status"),
            resolve_setting_target("show_online_status")
        );
        assert_eq!(
            resolve_setting_target("display_seen_status").map(|t| (t.cmd, t.sub_cmd, t.id, t.has_tracking)),
            Some((273, 1, 11, true))
        );
        assert_eq!(
            resolve_setting_target("receive_message").map(|t| t.id),
            Some(1)
        );
        assert_eq!(
            resolve_setting_target("view_birthday").map(|t| t.id),
            Some(7)
        );
        assert_eq!(
            resolve_setting_target("accept_stranger_call").map(|t| t.id),
            Some(25)
        );
        assert_eq!(
            resolve_setting_target("add_friend_via_phone").map(|t| t.id),
            Some(17)
        );
        assert_eq!(
            resolve_setting_target("receive_friend_phone").map(|t| t.id),
            Some(17)
        );
        assert_eq!(
            resolve_setting_target("receive_friend_uname").map(|t| t.id),
            Some(18)
        );
        assert_eq!(
            resolve_setting_target("add_friend_via_qr").map(|t| t.id),
            Some(19)
        );
        assert_eq!(
            resolve_setting_target("receive_friend_ecard").map(|t| t.id),
            Some(20)
        );
        assert_eq!(
            resolve_setting_target("add_friend_via_group").map(|t| t.id),
            Some(22)
        );
        assert_eq!(
            resolve_setting_target("display_on_recommend_friend").map(|t| t.id),
            Some(24)
        );
        assert_eq!(
            resolve_setting_target("setting_2FA_status"),
            Some(SettingTarget {
                cmd: 271,
                sub_cmd: 0,
                id: 43,
                has_tracking: false
            })
        );
        assert_eq!(
            resolve_setting_target("two_factor_authentication"),
            resolve_setting_target("setting_2FA_status")
        );
        assert_eq!(
            resolve_setting_target("setting_show_stranger_msg_directly"),
            Some(SettingTarget {
                cmd: 271,
                sub_cmd: 0,
                id: 59,
                has_tracking: false
            })
        );
        assert_eq!(resolve_setting_target("unknown_setting"), None);
    }

    #[test]
    fn host_resolution_and_forbidden_host_rejection() {
        let mut s = test_session("1_ABCDEF");
        assert_eq!(
            resolve_setting_host(&s).unwrap(),
            "https://custom-setting.zaloapp.com"
        );
        assert_eq!(
            resolve_alias_host(&s).unwrap(),
            "https://custom-alias.zaloapp.com"
        );
        assert_eq!(
            resolve_api_talk_host(&s).unwrap(),
            "https://custom-talk.zaloapp.com"
        );
        assert_eq!(
            resolve_register_host(&s).unwrap(),
            "https://custom-reg.zaloapp.com"
        );
        assert_eq!(resolve_friend_host(&s).unwrap(), DEFAULT_FRIEND_HOST);
        assert_eq!(resolve_tapi_host(&s).unwrap(), DEFAULT_TAPI_HOST);

        // Forbidden web hosts in service_hosts are skipped in favor of defaults
        s.service_hosts
            .insert("system_setting_s".into(), "https://s1-wpa.chat.zalo.me".into());
        s.service_hosts
            .insert("setting".into(), "https://wpa.chat.zalo.me".into());
        assert_eq!(resolve_setting_host(&s).unwrap(), DEFAULT_SETTING_HOST);

        // Forbidden fallback field returns Err(InvalidArgument)
        s.tapi_host = "https://s1-wpa.chat.zalo.me".into();
        assert!(matches!(
            resolve_tapi_host(&s),
            Err(MobileError::InvalidArgument(_))
        ));
    }

    #[test]
    fn all_16_binary_builders_exact_bytes() {
        // 1. 273/1 privacy setting (8B)
        let b1 = build_update_privacy_setting_params(27, 1);
        assert_eq!(b1.len(), 8);
        assert_eq!(hex_lower(&b1), "1b00010000000000");

        // 2. 271/0 app setting (4B)
        let b2 = build_update_app_setting_params(59, 1);
        assert_eq!(b2.len(), 4);
        assert_eq!(hex_lower(&b2), "3b000100");

        // 3. 370/1 block user (17 + api_key.len())
        let b3 = build_block_user_params(123_456, "ak", 4);
        assert_eq!(b3.len(), 19);
        assert_eq!(&b3[0..4], &123_456_i32.to_le_bytes());
        assert_eq!(&b3[4..8], &2_i32.to_le_bytes());
        assert_eq!(&b3[8..10], b"ak");
        assert_eq!(&b3[10..14], &4_i32.to_le_bytes());
        assert_eq!(b3[14], CLIENT_TYPE_IOS);
        assert_eq!(&b3[15..19], &CLIENT_VERSION_IOS.to_le_bytes());

        // 4. 371/1 unblock user (13B)
        let b4 = build_unblock_user_params(123_456, 2);
        assert_eq!(b4.len(), 13);
        assert_eq!(&b4[0..4], &123_456_i32.to_le_bytes());
        assert_eq!(&b4[4..8], &2_i32.to_le_bytes());
        assert_eq!(b4[8], CLIENT_TYPE_IOS);
        assert_eq!(&b4[9..13], &CLIENT_VERSION_IOS.to_le_bytes());

        // 5. 366/1 remove friend (13B)
        let b5 = build_remove_friend_params(654_321, 30);
        assert_eq!(b5.len(), 13);
        assert_eq!(b5[0], CLIENT_TYPE_IOS);
        assert_eq!(&b5[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b5[5..9], &30_i32.to_le_bytes());
        assert_eq!(&b5[9..13], &654_321_i32.to_le_bytes());

        // 6. 1720/0 change alias (17 + alias.len())
        let b6 = build_change_alias_params(777, "Ban", 1);
        assert_eq!(b6.len(), 20);
        assert_eq!(b6[0], CLIENT_TYPE_IOS);
        assert_eq!(&b6[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b6[5..9], &777_i32.to_le_bytes());
        assert_eq!(&b6[9..13], &3_i32.to_le_bytes());
        assert_eq!(&b6[13..16], b"Ban");
        assert_eq!(&b6[16..20], &1_i32.to_le_bytes());

        // 7. 1584/2 friend recommends (19B)
        let b7 = build_friend_recommends_params(120, 10);
        assert_eq!(b7.len(), 19);
        assert_eq!(
            hex_lower(&b7),
            "0232968e0f000000000000780000000a000000"
        );

        // 8. 2032/1 avatar list (52B)
        let b8 = build_avatar_list_params(100_000_101, 1, 20);
        assert_eq!(b8.len(), 52);
        assert_eq!(&b8[0..2], &0_i16.to_le_bytes());
        assert_eq!(b8[2], CLIENT_TYPE_IOS);
        assert_eq!(&b8[3..7], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b8[7..9], &0_i16.to_le_bytes());
        assert_eq!(&b8[9..13], &DEFAULT_DEVICE_TYPE.to_le_bytes());
        assert_eq!(&b8[13..17], &100_000_101_i32.to_le_bytes());
        assert_eq!(&b8[17..37], &[0_u8; 20]);
        assert_eq!(&b8[37..41], &1_i32.to_le_bytes());
        assert_eq!(&b8[41..45], &20_i32.to_le_bytes());
        assert_eq!(&b8[45..52], &[0_u8; 7]);

        // 9. 2033/0 reuse avatar (24B)
        let b9 = build_reuse_avatar_params(999_888_777_666);
        assert_eq!(b9.len(), 24);
        assert_eq!(&b9[0..2], &0_i16.to_le_bytes());
        assert_eq!(b9[2], CLIENT_TYPE_IOS);
        assert_eq!(&b9[3..7], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b9[7..9], &0_i16.to_le_bytes());
        assert_eq!(&b9[9..17], &999_888_777_666_i64.to_le_bytes());
        assert_eq!(b9[17], 1_u8);
        assert_eq!(&b9[18..24], &[0_u8; 6]);

        // 10. 1971/0 last online (5B)
        let b10 = build_last_online_params(55_666);
        assert_eq!(b10.len(), 5);
        assert_eq!(b10[0], 1_u8);
        assert_eq!(&b10[1..5], &55_666_i32.to_le_bytes());

        // 11. 613/2 find user by phone (12 + phone.len() + iso.len(), raw iso bytes without len prefix)
        let b11 = build_find_user_phone_params("84901234567", "VN");
        assert_eq!(b11.len(), 12 + 11 + 2);
        assert_eq!(&b11[0..4], &11_i32.to_le_bytes());
        assert_eq!(&b11[4..15], b"84901234567");
        assert_eq!(&b11[15..17], b"VN");
        assert_eq!(&b11[17..21], &DEFAULT_DEVICE_TYPE.to_le_bytes());
        assert_eq!(&b11[21..25], &1_i32.to_le_bytes());

        // 12. 373/3 send friend request (24 + msg.len())
        let b12 = build_send_friend_request_params(202, "Chao", -1);
        assert_eq!(b12.len(), 28);
        assert_eq!(b12[0], CLIENT_TYPE_IOS);
        assert_eq!(&b12[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b12[5..9], &202_i32.to_le_bytes());
        assert_eq!(&b12[9..13], &(-1_i32).to_le_bytes());
        assert_eq!(&b12[13..17], &4_i32.to_le_bytes());
        assert_eq!(&b12[17..21], b"Chao");
        assert_eq!(&b12[21..25], &0_i32.to_le_bytes());
        assert_eq!(&b12[25..28], &[1_u8, 1_u8, 0_u8]);

        // 13. 374/1 accept friend request (14B)
        let b13 = build_accept_friend_request_params(303);
        assert_eq!(b13.len(), 14);
        assert_eq!(b13[0], CLIENT_TYPE_IOS);
        assert_eq!(&b13[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b13[5..9], &0_i32.to_le_bytes());
        assert_eq!(&b13[9..13], &303_i32.to_le_bytes());
        assert_eq!(b13[13], 0_u8);

        // 14. 375/2 reject friend request (15B)
        let b14 = build_reject_friend_request_params(404);
        assert_eq!(b14.len(), 15);
        assert_eq!(b14[0], CLIENT_TYPE_IOS);
        assert_eq!(&b14[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b14[5..11], &[0_u8; 6]);
        assert_eq!(&b14[11..15], &404_i32.to_le_bytes());

        // 15. 397/1 undo friend request (17B)
        let b15 = build_undo_friend_request_params(505);
        assert_eq!(b15.len(), 17);
        assert_eq!(b15[0], CLIENT_TYPE_IOS);
        assert_eq!(&b15[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b15[5..9], &0_i32.to_le_bytes());
        assert_eq!(&b15[9..13], &1_i32.to_le_bytes());
        assert_eq!(&b15[13..17], &505_i32.to_le_bytes());

        // 16. 396/4 sent friend requests (22B)
        let b16 = build_sent_friend_requests_params(2, 50);
        assert_eq!(b16.len(), 22);
        assert_eq!(b16[0], CLIENT_TYPE_IOS);
        assert_eq!(&b16[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b16[5..9], &2_i32.to_le_bytes());
        assert_eq!(&b16[9..13], &50_i32.to_le_bytes());
        assert_eq!(&b16[13..17], &DEFAULT_SENT_AVATAR_SIZE.to_le_bytes());
        assert_eq!(&b16[17..21], &0_i32.to_le_bytes());
        assert_eq!(b16[21], 2_u8);
    }

    #[test]
    fn http_mode1_get_and_mode2_post_builders_verify_sig_and_encryption() {
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let sess = test_session(&dev.zcid);

        // Mode 1 GET
        let mut extra = BTreeMap::new();
        extra.insert("page".into(), "1".into());
        extra.insert("count".into(), "20".into());
        let (url_str, cookie) = build_signed_get_request(
            &sess,
            DEFAULT_SETTING_HOST,
            "/api/setting/me?",
            &extra,
            1_700_000_000_123,
        )
        .unwrap();

        let parsed = reqwest::Url::parse(&url_str).unwrap();
        assert_eq!(parsed.path(), "/api/setting/me");
        let qmap: BTreeMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(qmap.get("page").map(String::as_str), Some("1"));
        assert_eq!(qmap.get("count").map(String::as_str), Some("20"));
        assert_eq!(qmap.get("call_id").map(String::as_str), Some("1700000000123"));
        assert_eq!(qmap.get("v").map(String::as_str), Some(API_VERSION_V3));
        let expected_sig = make_signature(&qmap, &sess.api_secret);
        assert_eq!(qmap.get("sig").map(String::as_str), Some(expected_sig.as_str()));
        assert!(cookie.contains(&format!("sig={expected_sig}")));
        assert!(cookie.contains(&format!("session_key={}", sess.session_key)));

        // Mode 2 POST
        let (post_url, body, headers) = build_encrypted_post_request(
            &sess,
            Some(&dev),
            DEFAULT_FRIEND_HOST,
            "/api/friend/block",
            &json!({ "fid": "201", "imei": dev.idfa }),
            1_700_000_000_456,
        )
        .unwrap();
        assert_eq!(post_url, "https://friend.api.zaloapp.com/api/friend/block");
        let form_url = reqwest::Url::parse(&format!("http://local.invalid/?{body}")).unwrap();
        let fmap: BTreeMap<String, String> = form_url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(fmap.get("encryptParams").map(String::as_str), Some("1"));
        assert_eq!(
            fmap.get("sig").map(String::as_str),
            Some(make_signature(&fmap, &sess.api_secret).as_str())
        );
        let enc_data = fmap.get("data").unwrap();
        let dec = decrypt_zcid_params(enc_data, &sess.zcid).unwrap();
        assert_eq!(dec["fid"], "201");
        assert_eq!(dec["call_id"], 1_700_000_000_456_i64);
        assert_eq!(dec["session_key"], sess.session_key);
        assert_eq!(dec["client_type"], CLIENT_TYPE_IOS);

        let hmap: BTreeMap<&str, String> = headers.into_iter().collect();
        assert_eq!(hmap.get("v").map(String::as_str), Some("v2"));
        assert_eq!(hmap.get("retry").map(String::as_str), Some("0"));
        assert_eq!(
            hmap.get("zcid").map(String::as_str),
            Some(sess.zcid.strip_prefix("1_").unwrap_or(&sess.zcid))
        );
        assert!(hmap.get("user-agent").unwrap().starts_with("Zalo/261002"));
    }

    #[test]
    fn unwrap_mobile_envelope_handles_gzip_zcid_nested_errors_and_expiry() {
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let zcid = dev.zcid.as_str();

        // 1. Plain + encrypted zcid
        let inner_hex = encrypt_zcid_params(&json!({ "show_online_status": 1 }), zcid).unwrap();
        let env_plain = serde_json::to_vec(&json!({
            "error_code": 0,
            "data": inner_hex,
        }))
        .unwrap();
        let out = unwrap_mobile_envelope(&env_plain, Some(zcid)).unwrap();
        assert_eq!(out["show_online_status"], 1);

        // 2. Gzipped envelope
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&env_plain).unwrap();
        let gzipped = gz.finish().unwrap();
        let out_gz = unwrap_mobile_envelope(&gzipped, Some(zcid)).unwrap();
        assert_eq!(out_gz["show_online_status"], 1);

        // 3. Nested error_code inside encrypted zcid
        let nested_err_hex = encrypt_zcid_params(
            &json!({ "error_code": 216, "error_message": "Not found" }),
            zcid,
        )
        .unwrap();
        let env_nested_err = serde_json::to_vec(&json!({
            "error_code": 0,
            "data": nested_err_hex,
        }))
        .unwrap();
        let err = unwrap_mobile_envelope(&env_nested_err, Some(zcid)).unwrap_err();
        assert_eq!(
            err,
            MobileError::Server {
                code: 216,
                message: "Not found".into(),
            }
        );

        // 4. 102 and -96 session expired
        let exp_102 = serde_json::to_vec(&json!({
            "error_code": 102,
            "error_message": "Session expired",
        }))
        .unwrap();
        assert!(matches!(
            unwrap_mobile_envelope(&exp_102, Some(zcid)),
            Err(MobileError::SessionExpired { code: 102, .. })
        ));

        let exp_neg96_hex = encrypt_zcid_params(
            &json!({ "e": -96, "errMessage": "Invalid session" }),
            zcid,
        )
        .unwrap();
        let exp_neg96 = serde_json::to_vec(&json!({
            "error_code": 0,
            "data": exp_neg96_hex,
        }))
        .unwrap();
        assert!(matches!(
            unwrap_mobile_envelope(&exp_neg96, Some(zcid)),
            Err(MobileError::SessionExpired { code: -96, .. })
        ));

        // 5. check_inner_code
        assert!(check_inner_code(&json!({ "code": 0 })).is_ok());
        assert!(matches!(
            check_inner_code(&json!({ "code": 400, "message": "bad" })),
            Err(MobileError::Server { code: 400, .. })
        ));
    }

    #[test]
    fn normalizers_produce_expected_ui_contracts() {
        // normalize_settings (including nested {"id": N, "value": V} from Android getAll)
        let settings = normalize_settings(&json!({
            "privacy": {
                "recently_online_status": { "id": 27, "value": 1 },
                "display_seen_status": { "id": 11, "value": 1 },
                "receive_friend_phone": { "id": 17, "value": 1 },
                "receive_friend_uname": { "id": 18, "value": 0 },
                "receive_friend_qr": { "id": 19, "value": 1 },
                "receive_friend_ecard": { "id": 20, "value": 0 },
                "receive_friend_group": { "id": 22, "value": 1 },
                "display_recommend_friend": { "id": 24, "value": 1 },
                "view_birthday": { "id": 7, "value": 2 },
                "receive_message": { "id": 1, "value": 1 },
                "accept_stranger_call": { "id": 25, "value": 3 }
            },
            "settings": {
                "two_factor_authentication": { "id": 43, "value": 0 },
                "show_stranger_msg_directly": { "id": 59, "value": 1 }
            }
        }));
        assert_eq!(settings["show_online_status"], 1);
        assert_eq!(settings["display_seen_status"], 1);
        assert_eq!(settings["add_friend_via_phone"], 1);
        assert_eq!(settings["add_friend_via_username"], 0);
        assert_eq!(settings["add_friend_via_qr"], 1);
        assert_eq!(settings["add_friend_via_contact"], 0);
        assert_eq!(settings["add_friend_via_group"], 1);
        assert_eq!(settings["display_on_recommend_friend"], 1);
        assert_eq!(settings["setting_2FA_status"], 0);
        assert_eq!(settings["setting_show_stranger_msg_directly"], 1);
        assert_eq!(settings["view_birthday"], 2);
        assert!(settings.get("recently_online_status").is_none());

        // normalize_block_list with pagination
        let blocks = normalize_block_list(
            &json!([
                { "uid": 201, "dpn": "A" },
                { "uid": 202, "dpn": "B" },
                { "uid": 203, "dpn": "C" }
            ]),
            1,
            2,
        );
        assert_eq!(blocks["profiles"].as_array().unwrap().len(), 2);
        assert_eq!(blocks["profiles"][0]["userId"], "201");
        assert_eq!(blocks["profiles"][0]["displayName"], "A");
        assert_eq!(blocks["hasMore"], true);
        assert_eq!(blocks["total"], 3);

        // normalize_alias_list
        let aliases = normalize_alias_list(&json!({
            "items": [{ "uid": 202, "alias": "Biet Danh A" }],
            "hasMore": false
        }));
        assert_eq!(aliases["items"][0]["userId"], "202");
        assert_eq!(aliases["items"][0]["alias"], "Biet Danh A");
        assert_eq!(aliases["hasMore"], false);
        let aliases_load_more_true = normalize_alias_list(&json!({
            "items": [{ "uid": 202, "alias": "Biet Danh A" }],
            "loadMore": true
        }));
        assert_eq!(aliases_load_more_true["hasMore"], true);
        let aliases_load_more_one = normalize_alias_list(&json!({
            "items": [{ "uid": 202, "alias": "Biet Danh A" }],
            "loadMore": 1
        }));
        assert_eq!(aliases_load_more_one["hasMore"], true);
        let aliases_load_more_false = normalize_alias_list(&json!({
            "items": [{ "uid": 202, "alias": "Biet Danh A" }],
            "loadMore": false
        }));
        assert_eq!(aliases_load_more_false["hasMore"], false);

        // extract_batch_profile_entries
        let batch_arr = extract_batch_profile_entries(
            &json!([{ "uid": 101, "dpn": "User 101" }]),
            &[101],
        );
        assert_eq!(batch_arr.len(), 1);
        assert_eq!(batch_arr[0].0, 101);
        assert_eq!(batch_arr[0].1["dpn"], "User 101");

        let batch_reordered_nested = extract_batch_profile_entries(
            &json!([
                { "profile": { "uid": 203, "dpn": "B" } },
                { "profile": { "uid": 202, "dpn": "A" } }
            ]),
            &[202, 203],
        );
        assert_eq!(batch_reordered_nested.len(), 2);
        assert_eq!(batch_reordered_nested[0].0, 203);
        assert_eq!(batch_reordered_nested[0].1["profile"]["dpn"], "B");
        assert_eq!(batch_reordered_nested[1].0, 202);
        assert_eq!(batch_reordered_nested[1].1["profile"]["dpn"], "A");

        let batch_members = extract_batch_profile_entries(
            &json!({ "members": [{ "uid": 202, "dpn": "Member 202" }] }),
            &[202],
        );
        assert_eq!(batch_members.len(), 1);
        assert_eq!(batch_members[0].0, 202);
        assert_eq!(batch_members[0].1["dpn"], "Member 202");

        let batch_outer_fallback = extract_batch_profile_entries(
            &json!([{ "uid": 204, "profile": { "dpn": "D" } }]),
            &[999],
        );
        assert_eq!(batch_outer_fallback.len(), 1);
        assert_eq!(batch_outer_fallback[0].0, 204);

        let batch_changed = extract_batch_profile_entries(
            &json!({
                "changed_profiles": {
                    "202_0": { "dpn": "User 202" }
                }
            }),
            &[202],
        );
        assert_eq!(batch_changed.len(), 1);
        assert_eq!(batch_changed[0].0, 202);
        assert_eq!(batch_changed[0].1["dpn"], "User 202");

        let batch_flat = extract_batch_profile_entries(
            &json!({ "uid": 303, "dpn": "User 303", "business_account": { "id": 999 } }),
            &[303],
        );
        assert_eq!(batch_flat.len(), 1);
        assert_eq!(batch_flat[0].0, 303);
        assert_eq!(batch_flat[0].1["dpn"], "User 303");

        assert!(extract_batch_profile_entries(&json!({}), &[]).is_empty());
        assert!(
            extract_batch_profile_entries(
                &json!({ "error_code": 0, "error_message": "ok" }),
                &[]
            )
            .is_empty()
        );

        // normalize_friend_recommends (cmd 1584 requestList.list + suggestList.list)
        let recomms = normalize_friend_recommends(&json!({
            "requestList": { "id": 1, "list": [{ "uid": 301, "dpn": "Requester", "msg": "Ket ban" }] },
            "suggestList": {
                "id": 2,
                "list": [
                    { "uid": 301, "dpn": "Dup" },
                    { "uid": 302, "dpn": "Suggest" }
                ]
            }
        }));
        let r_items = recomms["recommItems"].as_array().unwrap();
        assert_eq!(r_items.len(), 2);
        assert_eq!(r_items[0]["dataInfo"]["userId"], "301");
        assert_eq!(r_items[0]["dataInfo"]["recommInfo"]["message"], "Ket ban");
        assert_eq!(r_items[0]["recommType"], 2);
        assert_eq!(r_items[1]["dataInfo"]["userId"], "302");
        assert_eq!(r_items[1]["recommType"], 1);

        // normalize_my_profile
        let my_prof = normalize_my_profile(
            &json!({ "dpn": "Me", "avt": "https://img/me.png", "uname": "me_user" }),
            100,
        );
        assert_eq!(my_prof["profile"]["userId"], "100");
        assert_eq!(my_prof["profile"]["displayName"], "Me");
        assert_eq!(my_prof["profile"]["avatar"], "https://img/me.png");
        assert_eq!(my_prof["profile"]["username"], "me_user");

        // normalize_avatar_list (cmd 2032/1 layoutList[].content[] + header)
        let avatars = normalize_avatar_list(&json!({
            "header": { "hasMore": 1, "lastPhotoId": 222 },
            "layoutList": [{
                "content": [
                    { "photoId": 111, "thumbUrl": "https://img/1.png", "srcUrl": "https://img/1_full.png" },
                    { "id": "222", "photoUrl": "https://img/2.png" }
                ]
            }]
        }));
        assert_eq!(avatars["hasMore"], true);
        assert_eq!(avatars["lastPhotoId"], 222);
        assert_eq!(avatars["items"][0]["photoId"], "111");
        assert_eq!(avatars["items"][0]["avatar"], "https://img/1_full.png");
        assert_eq!(avatars["items"][0]["thumb"], "https://img/1.png");
        assert_eq!(avatars["items"][1]["photoId"], "222");
        assert_eq!(avatars["items"][1]["photoUrl"], "https://img/2.png");

        // normalize_last_online
        let lo = normalize_last_online(&json!({
            "timestamp": 1_700_000_000_000_i64,
            "settingOnlineStatus": 1
        }));
        assert_eq!(lo["lastOnline"], 1_700_000_000_000_i64);
        assert_eq!(lo["settings"]["show_online_status"], true);
        let lo_hidden = normalize_last_online(&json!({
            "timestamp": 1_700_000_000_000_i64,
            "settingOnlineStatus": 0
        }));
        assert_eq!(lo_hidden["lastOnline"], 0);
        assert_eq!(lo_hidden["settings"]["show_online_status"], false);

        // normalize_phone_lookup
        let pl = normalize_phone_lookup(&json!({
            "profile": {
                "uid": 404,
                "dpn": "Found User",
                "avt": "https://img/404.png"
            }
        }));
        assert_eq!(pl["userId"], "404");
        assert_eq!(pl["displayName"], "Found User");
        assert_eq!(pl["avatar"], "https://img/404.png");

        // normalize_user_info_map
        let umap = normalize_user_info_map(vec![(
            "505".into(),
            json!({ "dpn": "User 505", "avt": "https://img/505.png" }),
        )]);
        assert_eq!(umap["changed_profiles"]["505"]["userId"], "505");
        assert_eq!(umap["changed_profiles"]["505"]["displayName"], "User 505");

        // normalize_sent_friend_requests (unix seconds -> ms, fReqInfo, hasMore)
        let sent = normalize_sent_friend_requests(&json!({
            "hasMore": 0,
            "data": [{
                "userId": "606",
                "displayName": "Sent User",
                "msg": "Hi",
                "srcReq": 40,
                "time": 1_700_000_123
            }]
        }));
        assert_eq!(sent["hasMore"], false);
        assert_eq!(sent["requests"][0]["userId"], "606");
        assert_eq!(sent["requests"][0]["displayName"], "Sent User");
        assert_eq!(sent["requests"][0]["message"], "Hi");
        assert_eq!(sent["requests"][0]["time"], 1_700_000_123_000_i64);
        assert_eq!(sent["requests"][0]["fReqInfo"]["time"], 1_700_000_123_000_i64);
    }

    #[test]
    fn build_encrypted_post_request_derives_ipad_ua_from_zcid_when_device_is_none() {
        let mut dev = MobileDeviceIdentity::generate_new().unwrap();
        assert!(
            dev.apply_profile(crate::mobile::session::DeviceProfile::Ipad, 1_700_000_000_000_i64)
                .unwrap()
        );
        let sess = test_session(&dev.zcid);
        let (_url, _body, headers) = build_encrypted_post_request(
            &sess,
            None,
            DEFAULT_FRIEND_HOST,
            "/api/friend/block",
            &json!({ "fid": "201" }),
            1_700_000_000_456_i64,
        )
        .unwrap();
        let hmap: BTreeMap<&str, String> = headers.into_iter().collect();
        assert_eq!(
            hmap.get("user-agent").map(String::as_str),
            Some("Zalo/261002 (iPad; iOS 26.3.1; Scale/2.00)")
        );
    }

    #[tokio::test]
    async fn http_post_encrypted_maps_http_429_to_server_error() {
        use axum::{Router, http::StatusCode, routing::post};

        let fake = crate::test_support::FakeZalo::spawn(Router::new().route(
            "/api/friend/block",
            post(|| async { StatusCode::TOO_MANY_REQUESTS }),
        ))
        .await;
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let sess = test_session(&dev.zcid);
        let client = reqwest::Client::new();
        let base_url = format!("http://{}", fake.addr);

        let err = http_post_encrypted(
            &client,
            &sess,
            Some(&dev),
            &base_url,
            "/api/friend/block",
            &json!({ "fid": "201" }),
        )
        .await
        .unwrap_err();

        assert_eq!(err.code(), Some(429));
        assert!(matches!(err, MobileError::Server { code: 429, .. }));
    }

    #[test]
    fn resolve_tapi_hosts_includes_final_default_and_isolates_services() {
        let mut sess = test_session("1_ABCDEF");
        sess.tapi_host = "https://custom-tapi.zaloapp.com".into();
        assert_eq!(
            resolve_tapi_hosts(&sess).unwrap(),
            vec![
                "https://custom-tapi.zaloapp.com".to_owned(),
                DEFAULT_TAPI_HOST.to_owned(),
            ]
        );

        sess.service_host_lists.insert(
            "tapi".into(),
            vec![
                "https://shared.edge.zaloapp.com".into(),
                "https://tapi2.zaloapp.com".into(),
            ],
        );
        sess.service_host_lists.insert(
            "friend".into(),
            vec![
                "https://shared.edge.zaloapp.com".into(),
                "https://friend2.zaloapp.com".into(),
            ],
        );
        let hosts = resolve_tapi_hosts(&sess).unwrap();
        assert_eq!(
            hosts,
            vec![
                "https://shared.edge.zaloapp.com".to_owned(),
                "https://tapi2.zaloapp.com".to_owned(),
                "https://custom-tapi.zaloapp.com".to_owned(),
                DEFAULT_TAPI_HOST.to_owned(),
            ]
        );
        assert!(!hosts.iter().any(|h| h.contains("friend2.zaloapp.com")));
    }

    #[test]
    fn resolve_tapi_and_friend_hosts_keep_mobile_default_when_session_host_is_web_and_table_has_mobile_host() {
        // 1. TAPI: web tapi_host + mobile table host -> keeps DEFAULT_TAPI_HOST at the end
        let mut s_tapi = test_session("1_ABCDEF");
        s_tapi.tapi_host = "https://s1-wpa.chat.zalo.me".into();
        s_tapi
            .service_hosts
            .insert("tapi".into(), "https://custom-tapi.zaloapp.com".into());
        assert_eq!(
            resolve_tapi_hosts(&s_tapi).unwrap(),
            vec![
                "https://custom-tapi.zaloapp.com".to_owned(),
                DEFAULT_TAPI_HOST.to_owned(),
            ]
        );

        // TAPI: web tapi_host + empty/web-only table -> Err(InvalidArgument)
        let mut s_tapi_web = test_session("1_ABCDEF");
        s_tapi_web.tapi_host = "https://s1-wpa.chat.zalo.me".into();
        assert!(matches!(
            resolve_tapi_hosts(&s_tapi_web),
            Err(MobileError::InvalidArgument(_))
        ));
        s_tapi_web
            .service_hosts
            .insert("tapi".into(), "https://wpa.chat.zalo.me".into());
        assert!(matches!(
            resolve_tapi_hosts(&s_tapi_web),
            Err(MobileError::InvalidArgument(_))
        ));

        // 2. Friend: web friend_host + mobile table host -> keeps DEFAULT_FRIEND_HOST at the end
        let mut s_friend = test_session("1_ABCDEF");
        s_friend.friend_host = "https://s1-wpa.chat.zalo.me".into();
        s_friend
            .service_hosts
            .insert("friend".into(), "https://custom-friend.zaloapp.com".into());
        assert_eq!(
            resolve_friend_hosts(&s_friend).unwrap(),
            vec![
                "https://custom-friend.zaloapp.com".to_owned(),
                DEFAULT_FRIEND_HOST.to_owned(),
            ]
        );

        // Friend: web friend_host + empty/web-only table -> Err(InvalidArgument)
        let mut s_friend_web = test_session("1_ABCDEF");
        s_friend_web.friend_host = "https://s1-wpa.chat.zalo.me".into();
        assert!(matches!(
            resolve_friend_hosts(&s_friend_web),
            Err(MobileError::InvalidArgument(_))
        ));
        s_friend_web
            .service_hosts
            .insert("friend".into(), "https://wpa.chat.zalo.me".into());
        assert!(matches!(
            resolve_friend_hosts(&s_friend_web),
            Err(MobileError::InvalidArgument(_))
        ));
    }

    #[tokio::test]
    async fn http_post_encrypted_hosts_retries_only_on_pre_send_connect_not_5xx_or_body_error() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use axum::{Json, Router, http::StatusCode, routing::post};
        use tokio::{
            io::{AsyncReadExt as _, AsyncWriteExt as _},
            net::TcpListener,
        };

        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let sess = test_session(&dev.zcid);
        let client = reqwest::Client::new();

        let secondary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits_srv = secondary_hits.clone();
        let secondary_app = Router::new().route(
            "/api/friend/block",
            post(move || {
                let hits = secondary_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "error_code": 0, "data": { "ok": true } }))
                }
            }),
        );
        let secondary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secondary_addr = secondary_listener.local_addr().unwrap();
        let secondary_handle = tokio::spawn(async move {
            axum::serve(secondary_listener, secondary_app).await.unwrap();
        });

        // 1. Closed port -> pre-send connect error fails over to secondary
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let ok_res = http_post_encrypted_hosts(
            &client,
            &sess,
            Some(&dev),
            &[
                format!("http://{closed_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "/api/friend/block",
            &json!({ "fid": "201" }),
        )
        .await
        .unwrap();
        assert_eq!(ok_res["ok"], true);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

        // 2. HTTP 502 -> Err, no failover to secondary
        secondary_hits.store(0, Ordering::SeqCst);
        let primary_502_hits = Arc::new(AtomicUsize::new(0));
        let primary_502_hits_srv = primary_502_hits.clone();
        let primary_502_app = Router::new().route(
            "/api/friend/block",
            post(move || {
                let hits = primary_502_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    StatusCode::BAD_GATEWAY
                }
            }),
        );
        let primary_502_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_502_addr = primary_502_listener.local_addr().unwrap();
        let primary_502_handle = tokio::spawn(async move {
            axum::serve(primary_502_listener, primary_502_app)
                .await
                .unwrap();
        });

        let err_502 = http_post_encrypted_hosts(
            &client,
            &sess,
            Some(&dev),
            &[
                format!("http://{primary_502_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "/api/friend/block",
            &json!({ "fid": "201" }),
        )
        .await;
        assert!(matches!(err_502, Err(MobileError::Transport(_))));
        assert_eq!(primary_502_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 0);

        // 3. HTTP 200 truncated body -> Err, no failover to secondary
        secondary_hits.store(0, Ordering::SeqCst);
        let primary_body_hits = Arc::new(AtomicUsize::new(0));
        let primary_body_hits_srv = primary_body_hits.clone();
        let primary_body_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_body_addr = primary_body_listener.local_addr().unwrap();
        let primary_body_handle = tokio::spawn(async move {
            if let Ok((mut sock, _)) = primary_body_listener.accept().await {
                let mut buf = Vec::new();
                let mut tmp = [0_u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut expected_total: Option<usize> = None;
                loop {
                    let n = match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let end = pos + 4;
                        header_end = Some(end);
                        let headers = String::from_utf8_lossy(&buf[..end]);
                        let content_len = headers
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        expected_total = Some(end + content_len);
                    }
                    if let Some(total) = expected_total
                        && buf.len() >= total
                    {
                        break;
                    }
                }
                primary_body_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"partial\":")
                    .await;
                let _ = sock.flush().await;
            }
        });

        let err_body = http_post_encrypted_hosts(
            &client,
            &sess,
            Some(&dev),
            &[
                format!("http://{primary_body_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "/api/friend/block",
            &json!({ "fid": "201" }),
        )
        .await;
        assert!(err_body.is_err());
        assert_eq!(primary_body_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 0);

        primary_502_handle.abort();
        primary_body_handle.abort();
        secondary_handle.abort();
    }

    #[tokio::test]
    async fn http_get_signed_hosts_retries_on_5xx_and_isolates_service_hosts() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use axum::{Json, Router, http::StatusCode, routing::get};
        use tokio::net::TcpListener;

        let primary_hits = Arc::new(AtomicUsize::new(0));
        let primary_hits_srv = primary_hits.clone();
        let primary_app = Router::new().route(
            "/api/tapi/ping",
            get(move || {
                let hits = primary_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    StatusCode::BAD_GATEWAY
                }
            }),
        );
        let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_addr = primary_listener.local_addr().unwrap();
        let primary_handle = tokio::spawn(async move {
            axum::serve(primary_listener, primary_app).await.unwrap();
        });

        let tapi_hits = Arc::new(AtomicUsize::new(0));
        let tapi_hits_srv = tapi_hits.clone();
        let tapi_app = Router::new().route(
            "/api/tapi/ping",
            get(move || {
                let hits = tapi_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "error_code": 0, "data": { "service": "tapi" } }))
                }
            }),
        );
        let tapi_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tapi_addr = tapi_listener.local_addr().unwrap();
        let tapi_handle = tokio::spawn(async move {
            axum::serve(tapi_listener, tapi_app).await.unwrap();
        });

        let friend_hits = Arc::new(AtomicUsize::new(0));
        let friend_hits_srv = friend_hits.clone();
        let friend_app = Router::new().route(
            "/api/tapi/ping",
            get(move || {
                let hits = friend_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "error_code": 0, "data": { "service": "friend" } }))
                }
            }),
        );
        let friend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let friend_addr = friend_listener.local_addr().unwrap();
        let friend_handle = tokio::spawn(async move {
            axum::serve(friend_listener, friend_app).await.unwrap();
        });

        let mut sess = test_session("1_ABCDEF");
        sess.service_host_lists.insert(
            "tapi".into(),
            vec![
                format!("http://{primary_addr}"),
                format!("http://{tapi_addr}"),
            ],
        );
        sess.service_host_lists.insert(
            "friend".into(),
            vec![
                format!("http://{primary_addr}"),
                format!("http://{friend_addr}"),
            ],
        );

        let hosts = resolve_tapi_hosts(&sess).unwrap();
        assert_eq!(
            hosts,
            vec![
                format!("http://{primary_addr}"),
                format!("http://{tapi_addr}"),
            ]
        );

        let client = reqwest::Client::new();
        let res = http_get_signed_hosts(&client, &sess, &hosts, "/api/tapi/ping", &BTreeMap::new())
            .await
            .unwrap();
        assert_eq!(res["service"], "tapi");
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(tapi_hits.load(Ordering::SeqCst), 1);
        assert_eq!(friend_hits.load(Ordering::SeqCst), 0);

        primary_handle.abort();
        tapi_handle.abort();
        friend_handle.abort();
    }
}
