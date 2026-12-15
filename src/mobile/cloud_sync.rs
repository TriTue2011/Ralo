//! Native iOS 261002 Zalo Cloud, ZFML Family, MsgBackup, MediaSync, Abuse Report, and QRWallet HTTP endpoints.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, OnceLock},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use crate::mobile::{
    constants::*,
    crypto::{extract_zcid_identity, make_signature, md5_hex},
    login::MobileError,
    personal::{
        build_signed_get_request, http_post_encrypted_hosts, resolve_register_hosts,
        unwrap_mobile_envelope,
    },
    session::{MobileDeviceIdentity, MobileSession, SessionBoxToken},
    svc_common::{PacketBuf, resolve_host_list},
};

pub const CMD_SEND_BANK_CARD: i16 = 2125;
pub const SUBCMD_SEND_BANK_CARD: i8 = 2;

const FORM_SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_');
const SESSION_BOX_HEADER_NAME: &str = "znw-ss-name";
const SESSION_BOX_HEADER_VALUE: &str = "znw-ss-value";
const MULTIPART_BOUNDARY: &str = "ZiNgMeMoBiLe";
const CLOUD_VIEWER_KEY_TTL_SECS: f64 = 900.0;
const MAX_HTTP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_BANK_LIST_BYTES: usize = 8 * 1024 * 1024;
const MAX_CLOUD_VIEWER_CACHE_ENTRIES: usize = 64;

// ---------------------------------------------------------------------------
// 1. Host resolution
// ---------------------------------------------------------------------------

/// Resolves ordered Cloud service base URLs (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:58`).
pub fn resolve_zalo_cloud_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(session, &["zcloud"], &[DEFAULT_ZALO_CLOUD_HOST])
}

/// Resolves the Zalo Cloud service base URL (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:58`).
pub fn resolve_zalo_cloud_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_zalo_cloud_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_ZALO_CLOUD_HOST}"
            ))
        })
}

/// Resolves ordered ZFML Family service base URLs (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:68`).
pub fn resolve_zfml_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(
        session,
        &["zcloud_family", "zfamily"],
        &[DEFAULT_ZFML_HOST],
    )
}

/// Resolves the ZFML Family service base URL (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:68`).
pub fn resolve_zfml_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_zfml_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_ZFML_HOST}"
            ))
        })
}

/// Resolves ordered MsgBackup Talk service base URLs (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:29`).
pub fn resolve_bkmsg_talk_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(
        session,
        &["bkmsg_talk_s", "bkmsg"],
        &[DEFAULT_BKMSG_TALK_HOST],
    )
}

/// Resolves the MsgBackup Talk service base URL (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:29`).
pub fn resolve_bkmsg_talk_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_bkmsg_talk_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_BKMSG_TALK_HOST}"
            ))
        })
}

/// Resolves ordered Media API service base URLs (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:56`).
pub fn resolve_media_api_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(
        session,
        &["MEDIA_API", "media_api"],
        &[DEFAULT_MEDIA_API_HOST],
    )
}

/// Resolves the Media API service base URL (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:56`).
pub fn resolve_media_api_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_media_api_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_MEDIA_API_HOST}"
            ))
        })
}

/// Resolves ordered M service base URLs (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:22`).
pub fn resolve_zalo_m_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(session, &["zalo_m"], &[DEFAULT_ZALO_M_HOST])
}

/// Resolves the Zalo M service base URL (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:22`).
pub fn resolve_zalo_m_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_zalo_m_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_ZALO_M_HOST}"
            ))
        })
}

/// Resolves ordered QR Wallet service base URLs (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:65`).
pub fn resolve_qr_wallet_hosts(session: &MobileSession) -> Result<Vec<String>, MobileError> {
    resolve_host_list(session, &["qr_wallet"], &[DEFAULT_QR_WALLET_HOST])
}

/// Resolves the QR Wallet service base URL (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:65`).
pub fn resolve_qr_wallet_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_qr_wallet_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_QR_WALLET_HOST}"
            ))
        })
}

/// Resolves ordered Profile UserPlatform service base URLs (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:71`).
pub fn resolve_profile_user_platform_hosts(
    session: &MobileSession,
) -> Result<Vec<String>, MobileError> {
    resolve_host_list(
        session,
        &["profile_userplatform_api"],
        &[DEFAULT_PROFILE_USER_PLATFORM_HOST],
    )
}

/// Resolves the Profile UserPlatform service base URL (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/d17.java:71`).
pub fn resolve_profile_user_platform_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_profile_user_platform_hosts(session)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {DEFAULT_PROFILE_USER_PLATFORM_HOST}"
            ))
        })
}

// ---------------------------------------------------------------------------
// 2. HTTP transport helpers (signed GET with headers, signed form POST, multipart)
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

fn build_signed_base_params(
    session: &MobileSession,
    extra_params: &BTreeMap<String, String>,
    call_id_ms: i64,
) -> (BTreeMap<String, String>, String) {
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
    (params, sig)
}

fn build_auth_cookie(session: &MobileSession, sig: &str) -> String {
    format!(
        "session_key={}; api_key={}; sig={sig}",
        session.session_key, session.api_key
    )
}

struct SendAttemptError {
    err: MobileError,
    pre_send_connect: bool,
}

async fn send_and_unwrap_classified(
    req: reqwest::RequestBuilder,
    method: &str,
    path: &str,
    zcid: &str,
) -> Result<Value, SendAttemptError> {
    let mut resp = req.send().await.map_err(|e| {
        let pre_send_connect = e.is_connect();
        let is_timeout = e.is_timeout();
        let clean = e.without_url();
        let err = if is_timeout {
            MobileError::Timeout(format!("HTTP {method} timeout on {path}: {clean}"))
        } else {
            MobileError::Transport(format!("HTTP {method} failed on {path}: {clean}"))
        };
        SendAttemptError {
            err,
            pre_send_connect,
        }
    })?;
    let status = resp.status();
    if let Some(len) = resp.content_length()
        && len > MAX_HTTP_RESPONSE_BYTES as u64
    {
        return Err(SendAttemptError {
            err: MobileError::Transport(format!(
                "HTTP {method} response too large on {path}: {len} bytes"
            )),
            pre_send_connect: false,
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        let is_timeout = e.is_timeout();
        let clean = e.without_url();
        let err = if is_timeout {
            MobileError::Timeout(format!("HTTP {method} body timeout on {path}: {clean}"))
        } else {
            MobileError::Transport(format!("HTTP {method} body read failed on {path}: {clean}"))
        };
        SendAttemptError {
            err,
            pre_send_connect: false,
        }
    })? {
        if bytes.len().saturating_add(chunk.len()) > MAX_HTTP_RESPONSE_BYTES {
            return Err(SendAttemptError {
                err: MobileError::Transport(format!(
                    "HTTP {method} response exceeded {MAX_HTTP_RESPONSE_BYTES} bytes on {path}"
                )),
                pre_send_connect: false,
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    if status.as_u16() >= 400 {
        let err = if crate::mobile::service_map::is_retryable_http_status(status) {
            MobileError::Transport(format!("HTTP {method} {status} on {path}"))
        } else {
            MobileError::Server {
                code: i32::from(status.as_u16()),
                message: format!("HTTP {method} {status} on {path}"),
            }
        };
        return Err(SendAttemptError {
            err,
            pre_send_connect: false,
        });
    }
    unwrap_mobile_envelope(&bytes, Some(zcid)).map_err(|err| SendAttemptError {
        err,
        pre_send_connect: false,
    })
}

/// Executes a Mode 1 plaintext signed GET request across ordered host candidates with custom headers and unwraps the mobile envelope.
pub async fn http_get_signed_with_headers_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    base_urls: &[String],
    path: &str,
    extra_params: &BTreeMap<String, String>,
    extra_headers: &[(&str, &str)],
) -> Result<Value, MobileError> {
    let mut last_err: Option<MobileError> = None;
    for candidate in base_urls {
        let (full_url, cookie) =
            build_signed_get_request(session, candidate, path, extra_params, now_ms())?;
        let mut req = apply_session_box_headers(
            client
                .get(&full_url)
                .header("Accept", "*/*")
                .header("User-Agent", UA_UX_HTTP)
                .header("Cookie", &cookie),
            session,
            &full_url,
        );
        for &(name, val) in extra_headers {
            if !name.trim().is_empty() {
                req = req.header(name, val);
            }
        }
        match send_and_unwrap_classified(req, "GET", path, &session.zcid).await {
            Ok(val) => return Ok(val),
            Err(SendAttemptError { err, .. })
                if crate::mobile::service_map::is_retryable_host_error(&err) =>
            {
                last_err = Some(err);
            }
            Err(SendAttemptError { err, .. }) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| MobileError::Transport(format!("HTTP GET failed on {path}"))))
}

/// Executes a Mode 1 plaintext signed GET request with custom headers and unwraps the mobile envelope.
pub async fn http_get_signed_with_headers(
    client: &reqwest::Client,
    session: &MobileSession,
    base_url: &str,
    path: &str,
    extra_params: &BTreeMap<String, String>,
    extra_headers: &[(&str, &str)],
) -> Result<Value, MobileError> {
    http_get_signed_with_headers_hosts(
        client,
        session,
        &[base_url.to_owned()],
        path,
        extra_params,
        extra_headers,
    )
    .await
}

/// Builds a Mode 11 plaintext signed form POST request (`RequestBase.java:705-787`), returning `(full_url, body_str, cookie)`.
///
/// Reference: `tham-khao/apk-26-11-02/java-dex/sources/com/zing/zalocore/connection/RequestBase.java:705-787`.
pub fn build_signed_form_post_request(
    session: &MobileSession,
    base_url: &str,
    path: &str,
    extra_params: &BTreeMap<String, String>,
    call_id_ms: i64,
) -> Result<(String, String, String), MobileError> {
    let full_url = join_base_and_path(base_url, path)?;
    reqwest::Url::parse(&full_url)
        .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;

    let (params, sig) = build_signed_base_params(session, extra_params, call_id_ms);
    let body_str = form_encode_map(&params);
    let cookie = build_auth_cookie(session, &sig);
    Ok((full_url, body_str, cookie))
}

/// Executes a plaintext signed `application/x-www-form-urlencoded` POST request across ordered host candidates (`RequestBase.java:705-787`).
/// Retries next host ONLY on pre-send connect errors (`e.is_connect()`).
pub async fn http_post_signed_form_with_headers_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    base_urls: &[String],
    path: &str,
    extra_params: &BTreeMap<String, String>,
    extra_headers: &[(&str, &str)],
) -> Result<Value, MobileError> {
    let mut last_err: Option<MobileError> = None;
    for candidate in base_urls {
        let (full_url, body_str, cookie) =
            build_signed_form_post_request(session, candidate, path, extra_params, now_ms())?;
        let mut req = apply_session_box_headers(
            client
                .post(&full_url)
                .header("Accept", "*/*")
                .header("User-Agent", UA_UX_HTTP)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Cookie", &cookie),
            session,
            &full_url,
        );
        for &(name, val) in extra_headers {
            if !name.trim().is_empty() {
                req = req.header(name, val);
            }
        }
        req = req.body(body_str);
        match send_and_unwrap_classified(req, "POST", path, &session.zcid).await {
            Ok(val) => return Ok(val),
            Err(SendAttemptError {
                err,
                pre_send_connect: true,
            }) => {
                last_err = Some(err);
            }
            Err(SendAttemptError { err, .. }) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| MobileError::Transport(format!("HTTP POST failed on {path}"))))
}

/// Executes a plaintext signed `application/x-www-form-urlencoded` POST request with custom headers (`RequestBase.java:705-787`).
///
/// Reference: `tham-khao/apk-26-11-02/java-dex/sources/com/zing/zalocore/connection/RequestBase.java:705-787`.
pub async fn http_post_signed_form_with_headers(
    client: &reqwest::Client,
    session: &MobileSession,
    base_url: &str,
    path: &str,
    extra_params: &BTreeMap<String, String>,
    extra_headers: &[(&str, &str)],
) -> Result<Value, MobileError> {
    http_post_signed_form_with_headers_hosts(
        client,
        session,
        &[base_url.to_owned()],
        path,
        extra_params,
        extra_headers,
    )
    .await
}

/// Binary attachment part for `ZiNgMeMoBiLe` multipart uploads (`v2h.java:22`, `RequestBase.java:1884-1892`).
#[derive(Debug, Clone, Copy)]
pub struct MultipartBinaryPart<'a> {
    pub field_name: &'a str,
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

fn sanitize_header_token(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !matches!(c, '"' | '\\' | '\r' | '\n') && !c.is_control())
        .collect()
}

fn contains_boundary_marker(bytes: &[u8]) -> bool {
    let marker = format!("--{MULTIPART_BOUNDARY}");
    bytes
        .windows(marker.len())
        .any(|w| w == marker.as_bytes())
}

/// Builds a signed `multipart/form-data; boundary=ZiNgMeMoBiLe` body (`RequestBase.java:80-100, 1804-1895`).
///
/// Reference: `tham-khao/apk-26-11-02/java-dex/sources/com/zing/zalocore/connection/RequestBase.java:80-100, 1804-1895`.
pub fn build_signed_multipart_body(
    session: &MobileSession,
    extra_fields: &BTreeMap<String, String>,
    binary_parts: &[MultipartBinaryPart<'_>],
    call_id_ms: i64,
) -> Result<(Vec<u8>, String), MobileError> {
    for (k, v) in extra_fields {
        if k.is_empty() || k.chars().any(|c| matches!(c, '"' | '\\' | '\r' | '\n') || c.is_control()) {
            return Err(MobileError::InvalidArgument(
                "Tên trường multipart không hợp lệ".into(),
            ));
        }
        if contains_boundary_marker(v.as_bytes()) {
            return Err(MobileError::InvalidArgument(
                "Giá trị trường chứa boundary multipart không hợp lệ".into(),
            ));
        }
    }
    for part in binary_parts {
        if contains_boundary_marker(part.bytes) {
            return Err(MobileError::InvalidArgument(
                "Dữ liệu nhị phân chứa boundary multipart không hợp lệ".into(),
            ));
        }
    }

    let (params, sig) = build_signed_base_params(session, extra_fields, call_id_ms);
    let mut body = Vec::new();

    for (k, v) in &params {
        let field = sanitize_header_token(k);
        body.extend_from_slice(b"--");
        body.extend_from_slice(MULTIPART_BOUNDARY.as_bytes());
        body.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
        body.extend_from_slice(field.as_bytes());
        body.extend_from_slice(b"\"\r\n\r\n");
        body.extend_from_slice(v.as_bytes());
        body.extend_from_slice(b"\r\n");
    }

    for (idx, part) in binary_parts.iter().enumerate() {
        let field = sanitize_header_token(part.field_name);
        let filename = sanitize_header_token(part.filename);
        let ctype = sanitize_header_token(part.content_type);
        body.extend_from_slice(b"--");
        body.extend_from_slice(MULTIPART_BOUNDARY.as_bytes());
        body.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
        body.extend_from_slice(field.as_bytes());
        body.extend_from_slice(b"\"; filename=\"");
        body.extend_from_slice(filename.as_bytes());
        body.extend_from_slice(b"\"\r\nContent-Type: ");
        body.extend_from_slice(ctype.as_bytes());
        body.extend_from_slice(b"\r\n\r\n");
        body.extend_from_slice(part.bytes);
        if idx + 1 < binary_parts.len() {
            body.extend_from_slice(b"\r\n");
        }
    }

    if !binary_parts.is_empty() {
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b"--");
    body.extend_from_slice(MULTIPART_BOUNDARY.as_bytes());
    body.extend_from_slice(b"--\r\n");

    Ok((body, sig))
}

/// Executes a signed `multipart/form-data; boundary=ZiNgMeMoBiLe` POST request across ordered host candidates (`RequestBase.java:1804-1895`).
/// Retries next host ONLY on pre-send connect errors (`e.is_connect()`).
pub async fn http_post_signed_multipart_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    base_urls: &[String],
    path: &str,
    extra_fields: &BTreeMap<String, String>,
    binary_parts: &[MultipartBinaryPart<'_>],
) -> Result<Value, MobileError> {
    let mut last_err: Option<MobileError> = None;
    for candidate in base_urls {
        let full_url = join_base_and_path(candidate, path)?;
        reqwest::Url::parse(&full_url)
            .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;

        let (body_bytes, sig) =
            build_signed_multipart_body(session, extra_fields, binary_parts, now_ms())?;
        let cookie = build_auth_cookie(session, &sig);
        let content_type = format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}");

        let req = apply_session_box_headers(
            client
                .post(&full_url)
                .header("Accept", "*/*")
                .header("Content-Type", content_type)
                .header("Cookie", &cookie)
                .header("User-Agent", UA_UX_HTTP),
            session,
            &full_url,
        )
        .body(body_bytes);

        match send_and_unwrap_classified(req, "POST", path, &session.zcid).await {
            Ok(val) => return Ok(val),
            Err(SendAttemptError {
                err,
                pre_send_connect: true,
            }) => {
                last_err = Some(err);
            }
            Err(SendAttemptError { err, .. }) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| MobileError::Transport(format!("HTTP POST failed on {path}"))))
}

/// Executes a signed `multipart/form-data; boundary=ZiNgMeMoBiLe` POST request (`RequestBase.java:1804-1895`).
///
/// Reference: `tham-khao/apk-26-11-02/java-dex/sources/com/zing/zalocore/connection/RequestBase.java:1804-1895`.
pub async fn http_post_signed_multipart(
    client: &reqwest::Client,
    session: &MobileSession,
    base_url: &str,
    path: &str,
    extra_fields: &BTreeMap<String, String>,
    binary_parts: &[MultipartBinaryPart<'_>],
) -> Result<Value, MobileError> {
    http_post_signed_multipart_hosts(
        client,
        session,
        &[base_url.to_owned()],
        path,
        extra_fields,
        binary_parts,
    )
    .await
}

// ---------------------------------------------------------------------------
// 3. Cloud Viewer Key Cache & Auto-Refresh (k4v.java:47-68)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct CachedCloudViewerKey {
    key: String,
    session_key: String,
    zcloud_host: String,
    fetched_at_secs: f64,
}

static CLOUD_VIEWER_CACHE: OnceLock<Mutex<HashMap<i64, CachedCloudViewerKey>>> = OnceLock::new();

fn cloud_viewer_cache() -> &'static Mutex<HashMap<i64, CachedCloudViewerKey>> {
    CLOUD_VIEWER_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn clear_uid_cache(uid: i64) {
    cloud_viewer_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&uid);
}

/// Invalidates the cached `cloud_viewer_key` for a numeric UID string (ignores non-numeric values).
pub fn clear_cloud_viewer_cache_for_uid(uid: &str) {
    if let Ok(parsed) = uid.trim().parse::<i64>() {
        clear_uid_cache(parsed);
    }
}

/// Clears all cached `cloud_viewer_key` entries (intended for unit tests).
pub fn clear_all_cloud_viewer_cache() {
    cloud_viewer_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn extract_cloud_viewer_key(raw: &Value) -> Option<String> {
    let candidates = [
        raw.get("cloud_viewer_key").and_then(Value::as_str),
        raw.pointer("/data/cloud_viewer_key").and_then(Value::as_str),
        raw.get("viewer_key").and_then(Value::as_str),
        raw.as_str(),
    ];
    for candidate in candidates.into_iter().flatten() {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

/// Fetches (or returns cached, 15-min TTL) `cloud_viewer_key` via `GET {zcloud}/cloudmedia/keys/v1/authenticate`.
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/k4v.java:59-65`
/// - `tham-khao/apk-26-11-02/java-dex2/sources/defpackage/erh.java:681-688`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:333`
pub async fn fetch_cloud_viewer_key(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let zcloud_hosts = resolve_zalo_cloud_hosts(session)?;
    let zcloud = zcloud_hosts[0].clone();
    if !force_refresh {
        let now = crate::auth::now();
        let cached = {
            let guard = cloud_viewer_cache()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.get(&session.uid).and_then(|entry| {
                let age = now - entry.fetched_at_secs;
                if !entry.key.is_empty()
                    && entry.session_key == session.session_key
                    && entry.zcloud_host == zcloud
                    && age >= 0.0
                    && age < CLOUD_VIEWER_KEY_TTL_SECS
                {
                    Some(entry.key.clone())
                } else {
                    None
                }
            })
        };
        if let Some(key) = cached {
            return Ok(json!({
                "cloud_viewer_key": key,
                "viewer_key": key,
                "cached": true,
            }));
        }
    }

    let raw = http_get_signed_with_headers_hosts(
        client,
        session,
        &zcloud_hosts,
        "/cloudmedia/keys/v1/authenticate",
        &BTreeMap::new(),
        &[],
    )
    .await?;

    let key = extract_cloud_viewer_key(&raw).ok_or_else(|| {
        MobileError::Transport(
            "Phản hồi cloudmedia/keys/v1/authenticate thiếu cloud_viewer_key".into(),
        )
    })?;

    {
        let now = crate::auth::now();
        let mut guard = cloud_viewer_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, entry| {
            let age = now - entry.fetched_at_secs;
            age >= 0.0 && age < CLOUD_VIEWER_KEY_TTL_SECS
        });
        if guard.len() >= MAX_CLOUD_VIEWER_CACHE_ENTRIES && !guard.contains_key(&session.uid) {
            if let Some(oldest_uid) = guard
                .iter()
                .min_by(|a, b| a.1.fetched_at_secs.total_cmp(&b.1.fetched_at_secs))
                .map(|(k, _)| *k)
            {
                guard.remove(&oldest_uid);
            }
        }
        guard.insert(
            session.uid,
            CachedCloudViewerKey {
                key: key.clone(),
                session_key: session.session_key.clone(),
                zcloud_host: zcloud,
                fetched_at_secs: now,
            },
        );
    }

    Ok(json!({
        "cloud_viewer_key": key,
        "viewer_key": key,
        "cached": false,
    }))
}

async fn fetch_viewer_key_string(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<String, MobileError> {
    let val = fetch_cloud_viewer_key(client, session, force_refresh).await?;
    val.get("cloud_viewer_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            MobileError::Transport("Không trích xuất được cloud_viewer_key".into())
        })
}

/// Calls a Cloud GET endpoint across ordered host candidates with `cloud-viewer-key` header and auto-refreshes once on `-205` / `-204`.
pub async fn call_zcloud_get_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    hosts: &[String],
    path: &str,
    params: &BTreeMap<String, String>,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let key = fetch_viewer_key_string(client, session, force_refresh).await?;
    let res = http_get_signed_with_headers_hosts(
        client,
        session,
        hosts,
        path,
        params,
        &[("cloud-viewer-key", key.as_str())],
    )
    .await;

    match res {
        Err(MobileError::Server {
            code: -205 | -204, ..
        }) => {
            clear_uid_cache(session.uid);
            let fresh_key = fetch_viewer_key_string(client, session, true).await?;
            http_get_signed_with_headers_hosts(
                client,
                session,
                hosts,
                path,
                params,
                &[("cloud-viewer-key", fresh_key.as_str())],
            )
            .await
        }
        other => other,
    }
}

/// Calls a Zalo Cloud GET endpoint with `cloud-viewer-key` header and auto-refreshes once on `-205` / `-204`.
///
/// Reference: `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/k4v.java:47-68`.
pub async fn call_zcloud_get(
    client: &reqwest::Client,
    session: &MobileSession,
    host: &str,
    path: &str,
    params: &BTreeMap<String, String>,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    call_zcloud_get_hosts(
        client,
        session,
        &[host.to_owned()],
        path,
        params,
        force_refresh,
    )
    .await
}

/// Calls a Cloud signed form POST endpoint across ordered host candidates with `cloud-viewer-key` header and auto-refreshes once on `-205` / `-204`.
pub async fn call_zcloud_post_form_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    hosts: &[String],
    path: &str,
    params: &BTreeMap<String, String>,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let key = fetch_viewer_key_string(client, session, force_refresh).await?;
    let res = http_post_signed_form_with_headers_hosts(
        client,
        session,
        hosts,
        path,
        params,
        &[("cloud-viewer-key", key.as_str())],
    )
    .await;

    match res {
        Err(MobileError::Server {
            code: -205 | -204, ..
        }) => {
            clear_uid_cache(session.uid);
            let fresh_key = fetch_viewer_key_string(client, session, true).await?;
            http_post_signed_form_with_headers_hosts(
                client,
                session,
                hosts,
                path,
                params,
                &[("cloud-viewer-key", fresh_key.as_str())],
            )
            .await
        }
        other => other,
    }
}

/// Calls a Zalo Cloud signed form POST endpoint with `cloud-viewer-key` header and auto-refreshes once on `-205` / `-204`.
///
/// Reference: `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/k4v.java:47-68`.
pub async fn call_zcloud_post_form(
    client: &reqwest::Client,
    session: &MobileSession,
    host: &str,
    path: &str,
    params: &BTreeMap<String, String>,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    call_zcloud_post_form_hosts(
        client,
        session,
        &[host.to_owned()],
        path,
        params,
        force_refresh,
    )
    .await
}

fn has_invalid_multipart_header_chars(raw: &str) -> bool {
    raw.chars()
        .any(|c| matches!(c, '"' | '\\' | '\r' | '\n') || c.is_control())
}

/// Builds a single-part `multipart/form-data; boundary=ZiNgMeMoBiLe` body for Mode 9 ZCloud requests.
pub fn build_zcloud_mode9_multipart_body(
    field_name: &str,
    filename: &str,
    content_type: &str,
    payload: &[u8],
) -> Result<Vec<u8>, MobileError> {
    if field_name.is_empty() || has_invalid_multipart_header_chars(field_name) {
        return Err(MobileError::InvalidArgument(
            "Tên trường multipart không hợp lệ".into(),
        ));
    }
    if has_invalid_multipart_header_chars(filename) {
        return Err(MobileError::InvalidArgument(
            "Tên tệp multipart không hợp lệ".into(),
        ));
    }
    if content_type.is_empty() || has_invalid_multipart_header_chars(content_type) {
        return Err(MobileError::InvalidArgument(
            "Content-Type multipart không hợp lệ".into(),
        ));
    }
    if contains_boundary_marker(payload) {
        return Err(MobileError::InvalidArgument(
            "Dữ liệu nhị phân chứa boundary multipart không hợp lệ".into(),
        ));
    }

    let mut body = Vec::with_capacity(128 + payload.len());
    body.extend_from_slice(b"--");
    body.extend_from_slice(MULTIPART_BOUNDARY.as_bytes());
    body.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
    body.extend_from_slice(field_name.as_bytes());
    body.extend_from_slice(b"\"; filename=\"");
    body.extend_from_slice(filename.as_bytes());
    body.extend_from_slice(b"\"\r\nContent-Type: ");
    body.extend_from_slice(content_type.as_bytes());
    body.extend_from_slice(b"\r\n\r\n");
    body.extend_from_slice(payload);
    body.extend_from_slice(b"\r\n--");
    body.extend_from_slice(MULTIPART_BOUNDARY.as_bytes());
    body.extend_from_slice(b"--\r\n");
    Ok(body)
}

async fn send_zcloud_post_mode9_multipart_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    hosts: &[String],
    path: &str,
    extra_query: &BTreeMap<String, String>,
    body_bytes: &[u8],
    viewer_key: &str,
) -> Result<Value, MobileError> {
    let content_type = format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}");
    let mut last_err: Option<MobileError> = None;
    for host in hosts {
        let (full_url, cookie) =
            build_signed_get_request(session, host, path, extra_query, now_ms())?;
        let req = apply_session_box_headers(
            client
                .post(&full_url)
                .header("Accept", "*/*")
                .header("User-Agent", UA_UX_HTTP)
                .header("Content-Type", &content_type)
                .header("Cookie", &cookie)
                .header("cloud-viewer-key", viewer_key),
            session,
            &full_url,
        )
        .body(body_bytes.to_vec());
        match send_and_unwrap_classified(req, "POST", path, &session.zcid).await {
            Ok(val) => return Ok(val),
            Err(SendAttemptError {
                err,
                pre_send_connect: true,
            }) => {
                last_err = Some(err);
            }
            Err(SendAttemptError { err, .. }) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| MobileError::Transport(format!("HTTP POST failed on {path}"))))
}

/// Calls a Cloud Mode 9 multipart POST endpoint across ordered host candidates with `cloud-viewer-key` and auto-refreshes once on `-205` / `-204`.
pub async fn call_zcloud_post_mode9_multipart_hosts(
    client: &reqwest::Client,
    session: &MobileSession,
    hosts: &[String],
    path: &str,
    extra_query: &BTreeMap<String, String>,
    field_name: &str,
    filename: &str,
    content_type: &str,
    payload: &[u8],
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let body_bytes =
        build_zcloud_mode9_multipart_body(field_name, filename, content_type, payload)?;
    let key = fetch_viewer_key_string(client, session, force_refresh).await?;
    let res = send_zcloud_post_mode9_multipart_hosts(
        client,
        session,
        hosts,
        path,
        extra_query,
        &body_bytes,
        key.as_str(),
    )
    .await;

    match res {
        Err(MobileError::Server {
            code: -205 | -204, ..
        }) => {
            clear_uid_cache(session.uid);
            let fresh_key = fetch_viewer_key_string(client, session, true).await?;
            send_zcloud_post_mode9_multipart_hosts(
                client,
                session,
                hosts,
                path,
                extra_query,
                &body_bytes,
                fresh_key.as_str(),
            )
            .await
        }
        other => other,
    }
}

/// Calls a Zalo Cloud Mode 9 multipart POST endpoint with `cloud-viewer-key` and auto-refreshes once on `-205` / `-204`.
pub async fn call_zcloud_post_mode9_multipart(
    client: &reqwest::Client,
    session: &MobileSession,
    host: &str,
    path: &str,
    extra_query: &BTreeMap<String, String>,
    field_name: &str,
    filename: &str,
    content_type: &str,
    payload: &[u8],
    force_refresh: bool,
) -> Result<Value, MobileError> {
    call_zcloud_post_mode9_multipart_hosts(
        client,
        session,
        &[host.to_owned()],
        path,
        extra_query,
        field_name,
        filename,
        content_type,
        payload,
        force_refresh,
    )
    .await
}

// ---------------------------------------------------------------------------
// 4. Endpoint builders & executors
// ---------------------------------------------------------------------------

/// Fetches Zalo Cloud info (`GET {zcloud}/zalocloud/cloudinfo/v4/info`).
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/bkv.java:1976-1984`
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/q2v.java:26-29`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:331`
pub async fn get_cloud_info(
    client: &reqwest::Client,
    session: &MobileSession,
    trigger_source: &str,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    let mut params = BTreeMap::new();
    params.insert("trigger_source".to_owned(), trigger_source.to_owned());
    call_zcloud_get_hosts(
        client,
        session,
        &hosts,
        "/zalocloud/cloudinfo/v4/info",
        &params,
        force_refresh,
    )
    .await
}

/// Builds query params for `{zcloud}/cloudmedia/downloadurls/v1` (`list_noise_ids` = Base64(csv)).
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/v2v.java:55-59`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/uk20.java:189-191`
pub fn build_cloud_download_urls_params(noise_ids: &[String]) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    let csv = noise_ids.join(",");
    params.insert(
        "list_noise_ids".to_owned(),
        STANDARD.encode(csv.as_bytes()),
    );
    params
}

/// Fetches Zalo Cloud download URLs (`GET {zcloud}/cloudmedia/downloadurls/v1`).
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/v2v.java:55-59`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/uk20.java:189-191`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:333`
pub async fn get_cloud_download_urls(
    client: &reqwest::Client,
    session: &MobileSession,
    noise_ids: &[String],
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    let params = build_cloud_download_urls_params(noise_ids);
    call_zcloud_get_hosts(
        client,
        session,
        &hosts,
        "/cloudmedia/downloadurls/v1",
        &params,
        force_refresh,
    )
    .await
}

/// Fetches Zalo Cloud Family profile (`GET {zfml}/zfamily/family-profile/v1/family`, uses `cloud-viewer-key`).
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/bkv.java:923-931`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:339`
pub async fn get_family_profile(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zfml_hosts(session)?;
    call_zcloud_get_hosts(
        client,
        session,
        &hosts,
        "/zfamily/family-profile/v1/family",
        &BTreeMap::new(),
        force_refresh,
    )
    .await
}

/// Resets Zalo Cloud media queue (`POST {zcloud}/cloudmedia/queue/mb/v1/reset`).
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex4/sources/com/zing/zalo/zalocloud/info/a.java:225-228`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:333`
pub async fn reset_cloud_queue(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    call_zcloud_post_form_hosts(
        client,
        session,
        &hosts,
        "/cloudmedia/queue/mb/v1/reset",
        &BTreeMap::new(),
        force_refresh,
    )
    .await
}

/// Builds query params for `{zcloud}/cloudmedia/queue/mb/verify`.
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/bkv.java:689-695`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/z6s.java:4-35`
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/v0t.java:135-151`
pub fn build_verify_cloud_media_params(
    load_type: &str,
    last_noise_id: Option<&str>,
    list_noise_ids: &[String],
    tracking_source: &str,
) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    params.insert("load_type".to_owned(), load_type.to_owned());
    let encoded_last = last_noise_id
        .filter(|s| !s.is_empty())
        .map(|s| STANDARD.encode(s.as_bytes()))
        .unwrap_or_default();
    params.insert("last_noise_id".to_owned(), encoded_last);
    let encoded_list = if list_noise_ids.is_empty() {
        String::new()
    } else {
        STANDARD.encode(list_noise_ids.join(",").as_bytes())
    };
    params.insert("list_noise_ids".to_owned(), encoded_list);
    params.insert("tracking_source".to_owned(), tracking_source.to_owned());
    params
}

/// Verifies Zalo Cloud media queue (`GET {zcloud}/cloudmedia/queue/mb/verify`).
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/bkv.java:689-695`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/z6s.java:4-35`
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/v0t.java:135-151`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:333`
pub async fn verify_cloud_media(
    client: &reqwest::Client,
    session: &MobileSession,
    load_type: &str,
    last_noise_id: Option<&str>,
    list_noise_ids: &[String],
    tracking_source: &str,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    let params =
        build_verify_cloud_media_params(load_type, last_noise_id, list_noise_ids, tracking_source);
    call_zcloud_get_hosts(
        client,
        session,
        &hosts,
        "/cloudmedia/queue/mb/verify",
        &params,
        force_refresh,
    )
    .await
}

/// Fetches message backup metadata (`GET {bkmsg_talk_s}/api/msgbackup/info`),
/// normalizing `error_code == 1001` (no backup stored on server) to `has_backup: false`.
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/e81.java:23-25`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/w61.java:7-45`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:236`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/jtm.java:204-217`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/rup.java:229-253`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/yz0.java:39-50`
pub async fn get_backup_msg_info_with_device(
    client: &reqwest::Client,
    session: &MobileSession,
    device_type: Option<u8>,
) -> Result<Value, MobileError> {
    let dev = match device_type {
        Some(d @ (1 | 2)) => i32::from(d),
        Some(other) => {
            return Err(MobileError::InvalidArgument(format!(
                "device_type khong hop le: {other} (chi nhan 1 hoac 2)"
            )));
        }
        None => DEFAULT_DEVICE_TYPE,
    };
    let hosts = resolve_bkmsg_talk_hosts(session)?;
    let mut params = BTreeMap::new();
    params.insert("device_type".to_owned(), dev.to_string());
    match http_get_signed_with_headers_hosts(client, session, &hosts, "/api/msgbackup/info", &params, &[]).await {
        Ok(mut val) => {
            if let Value::Object(ref mut map) = val {
                map.insert("has_backup".to_owned(), Value::Bool(true));
                map.insert("hasBackup".to_owned(), Value::Bool(true));
            }
            Ok(val)
        }
        Err(MobileError::Server { code: 1001, .. }) => Ok(json!({
            "has_backup": false,
            "hasBackup": false,
            "backup": Value::Null,
            "error_code": 1001,
            "message": "Chưa có bản sao lưu tin nhắn trên máy chủ",
        })),
        Err(e) => Err(e),
    }
}

/// Fetches message backup metadata using the default iOS `device_type` (`DEFAULT_DEVICE_TYPE`).
pub async fn get_backup_msg_info(
    client: &reqwest::Client,
    session: &MobileSession,
) -> Result<Value, MobileError> {
    get_backup_msg_info_with_device(client, session, None).await
}

/// Submits sync media actions (`POST {MEDIA_API}/syncationmedia/v1/api/submitaction`) via `ZiNgMeMoBiLe` multipart.
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/wsp.java:245-276`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/v2h.java:38-46`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:314`
pub async fn submit_sync_media_actions(
    client: &reqwest::Client,
    session: &MobileSession,
    sync_list: &[Value],
) -> Result<Value, MobileError> {
    let hosts = resolve_media_api_hosts(session)?;
    let json_bytes = serde_json::to_vec(sync_list)
        .map_err(|e| MobileError::Crypto(format!("json serialize sync_list failed: {e}")))?;
    let part = MultipartBinaryPart {
        field_name: "listAction",
        filename: "fileName",
        content_type: "application/json",
        bytes: &json_bytes,
    };
    http_post_signed_multipart_hosts(
        client,
        session,
        &hosts,
        "/syncationmedia/v1/api/submitaction",
        &BTreeMap::new(),
        &[part],
    )
    .await
}

/// Builds an empty `imgMsgBin` binary payload (`photoCount=0_u16 + msgCount=0_u16`, `i40.java:201-228`).
///
/// Reference: `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/i40.java:201-228`.
pub fn build_empty_report_img_msg_bin() -> [u8; 4] {
    [0, 0, 0, 0]
}

/// Submits an abuse report (`POST {zalo_m}/api/community/abuse/reportv2`) via `ZiNgMeMoBiLe` multipart.
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/i40.java:200-253`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:316`
pub async fn send_report(
    client: &reqwest::Client,
    session: &MobileSession,
    uid_to: &str,
    object_id: &str,
    reason: i64,
    content: &str,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_m_hosts(session)?;
    let mut fields = BTreeMap::new();
    fields.insert("uidto".to_owned(), uid_to.to_owned());
    fields.insert("objectid".to_owned(), object_id.to_owned());
    fields.insert("reason".to_owned(), reason.to_string());
    fields.insert("message".to_owned(), String::new());
    fields.insert("content".to_owned(), content.to_owned());
    fields.insert("sourceAction".to_owned(), "0".to_owned());

    let bin = build_empty_report_img_msg_bin();
    let part = MultipartBinaryPart {
        field_name: "imgMsgBin",
        filename: "filename",
        content_type: "application/octet-stream",
        bytes: &bin,
    };
    http_post_signed_multipart_hosts(
        client,
        session,
        &hosts,
        "/api/community/abuse/reportv2",
        &fields,
        &[part],
    )
    .await
}

/// Fetches Zalo Cloud settings (`GET {zcloud}/cloudmedia/info/v1/cloud-settings`).
///
/// References: `kav.java:649`, `ulv.java:212-218`, `fis.java:509-529`.
pub async fn get_cloud_settings(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    call_zcloud_get_hosts(
        client,
        session,
        &hosts,
        "/cloudmedia/info/v1/cloud-settings",
        &BTreeMap::new(),
        force_refresh,
    )
    .await
}

/// Fetches My Cloud storage usage (`GET {zcloud}/cloudmedia/info/v1/usage-mycloud`).
///
/// References: `yqt.java:751`, `bkv.java:1113-1118`.
pub async fn get_usage_my_cloud(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    call_zcloud_get_hosts(
        client,
        session,
        &hosts,
        "/cloudmedia/info/v1/usage-mycloud",
        &BTreeMap::new(),
        force_refresh,
    )
    .await
}

/// Fetches ZCloud storage usage (`GET {zcloud}/cloudmedia/info/v2/usage-zcloud`).
///
/// References: `fr1.java:668`, `bkv.java:340-356`.
pub async fn get_usage_z_cloud(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    call_zcloud_get_hosts(
        client,
        session,
        &hosts,
        "/cloudmedia/info/v2/usage-zcloud",
        &BTreeMap::new(),
        force_refresh,
    )
    .await
}

/// Fetches ZCloud Family storage usage derived from `get_usage_z_cloud`.
pub async fn get_family_usage(
    client: &reqwest::Client,
    session: &MobileSession,
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let raw = get_usage_z_cloud(client, session, force_refresh).await?;
    let data = raw.get("data").unwrap_or(&raw);
    let family = data.get("family").cloned().unwrap_or_else(|| json!([]));
    Ok(json!({
        "family": family,
        "plan": data.get("plan").cloned().unwrap_or(Value::Null),
        "quota": data.get("quota").cloned().unwrap_or(Value::Null),
        "usage": data.get("usage").cloned().unwrap_or(Value::Null),
        "service_usage": data.get("service_usage").cloned().unwrap_or(Value::Null),
        "raw": raw,
    }))
}

/// Submits extended cloud media metadata (`POST {zcloud}/cloudmedia/queue/mb/submitMediaExtInfo`, Mode 9 multipart).
///
/// References: `pwm.java:322,439-453`, `fis.java:421-452`.
pub async fn submit_cloud_media_ext_info(
    client: &reqwest::Client,
    session: &MobileSession,
    info: &[Value],
    force_refresh: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_zalo_cloud_hosts(session)?;
    let payload = serde_json::to_vec(&json!({ "info": info }))
        .map_err(|e| MobileError::Crypto(format!("json serialize submitMediaExtInfo failed: {e}")))?;
    call_zcloud_post_mode9_multipart_hosts(
        client,
        session,
        &hosts,
        "/cloudmedia/queue/mb/submitMediaExtInfo",
        &BTreeMap::new(),
        "data",
        "",
        "application/json",
        &payload,
        force_refresh,
    )
    .await
}

/// Creates a QR Wallet bank card entry (`POST {qr_wallet}/banking/api/zinstant/create-bank-card`) using Mode 2 encrypted POST.
///
/// References:
/// - `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/lnp.java:92-96`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/qph.java:98-130`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/r3e.java:347`
pub async fn create_bank_account(
    client: &reqwest::Client,
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
    bin: &str,
    num: &str,
) -> Result<Value, MobileError> {
    let hosts = resolve_qr_wallet_hosts(session)?;
    http_post_encrypted_hosts(
        client,
        session,
        device,
        &hosts,
        "/banking/api/zinstant/create-bank-card",
        &json!({ "bin": bin, "num": num }),
    )
    .await
}

fn is_loopback_base(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]"))
}

fn validate_bank_list_url(raw_url: &str, allow_local_http: bool) -> Result<String, MobileError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || is_forbidden_web_host(trimmed) {
        return Err(MobileError::InvalidArgument(
            "bank_list_url không hợp lệ hoặc bị chặn".into(),
        ));
    }
    let url = crate::net_guard::validate_url_with(
        trimmed,
        "bank_list_url_qua_dai",
        "bank_list_url_khong_hop_le",
        "bank_list_url_bi_chan",
    )
    .map_err(|msg| MobileError::InvalidArgument(msg.to_owned()))?;
    if allow_local_http && is_loopback_base(trimmed) {
        return Ok(url.to_string());
    }
    if url.scheme() != "https" {
        return Err(MobileError::InvalidArgument(
            "bank_list_url phải sử dụng HTTPS".into(),
        ));
    }
    let host = url
        .host_str()
        .unwrap_or("")
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let blocked = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        crate::net_guard::is_private_or_loopback_ip(ip)
    } else {
        crate::net_guard::is_lan_or_loopback_host(&host)
            || host.ends_with(".internal")
            || !host.contains('.')
    };
    if blocked {
        return Err(MobileError::InvalidArgument(
            "bank_list_url_bi_chan".into(),
        ));
    }
    Ok(url.to_string())
}

fn resolve_json_object<'a>(val: &'a Value) -> Option<std::borrow::Cow<'a, Value>> {
    match val {
        Value::Object(_) => Some(std::borrow::Cow::Borrowed(val)),
        Value::String(s) => {
            let parsed = serde_json::from_str::<Value>(s.trim()).ok()?;
            parsed.is_object().then_some(std::borrow::Cow::Owned(parsed))
        }
        _ => None,
    }
}

fn extract_bank_card_obj(card_val: &Value) -> Option<(String, Option<String>)> {
    let resolved = resolve_json_object(card_val)?;
    let card = resolved.as_object()?;
    let bank_list = card
        .get("bank_list")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let checksum = card
        .get("bank_list_checksum")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some((bank_list.to_owned(), checksum))
}

fn extract_bank_card_from_qr(qr_val: &Value) -> Option<(String, Option<String>)> {
    let resolved = resolve_json_object(qr_val)?;
    let card_val = resolved.as_object()?.get("bank_card")?;
    extract_bank_card_obj(card_val)
}

/// Extracts `(bank_list_url, optional_checksum)` from `getListZaloSettings` responses.
pub fn extract_bank_list_config(raw: &Value) -> Option<(String, Option<String>)> {
    const QR_POINTERS: &[&str] = &[
        "/settings/features@qr",
        "/data/settings/features@qr",
        "/features@qr",
        "/data/features@qr",
        "/settings/features/qr",
        "/data/settings/features/qr",
        "/features/qr",
        "/data/features/qr",
        "/settings/qr",
        "/data/settings/qr",
        "/qr",
        "/data/qr",
    ];
    for ptr in QR_POINTERS {
        if let Some(cfg) = raw.pointer(ptr).and_then(extract_bank_card_from_qr) {
            return Some(cfg);
        }
    }
    const BANK_CARD_POINTERS: &[&str] = &["/bank_card", "/data/bank_card"];
    for ptr in BANK_CARD_POINTERS {
        if let Some(cfg) = raw.pointer(ptr).and_then(extract_bank_card_obj) {
            return Some(cfg);
        }
    }
    None
}

fn should_allow_local_bank_list(is_test: bool, hosts: &[String]) -> bool {
    is_test && !hosts.is_empty() && hosts.iter().all(|h| is_loopback_base(h))
}

/// Fetches supported bank list via `/api/settings/getListZaloSettings` (`features@qr.bank_card`) + verified JSON download
/// (`vfl.java:236-246`, `ucd.java:5,7-48,74-84`, `mhl.java:1633-1645`, `tek.java:31-36`, `j020.java:17-41`, `k020.java:15-51`, `v8n.java:57-92`).
pub async fn get_list_bank(
    client: &reqwest::Client,
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
) -> Result<Value, MobileError> {
    get_list_bank_inner(client, session, device, cfg!(test)).await
}

async fn get_list_bank_inner(
    client: &reqwest::Client,
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
    is_test: bool,
) -> Result<Value, MobileError> {
    let hosts = resolve_register_hosts(session)?;
    let allow_local = should_allow_local_bank_list(is_test, &hosts);
    let (zcid_imei, zcid_model) = extract_zcid_identity(&session.zcid);
    let imei = device
        .map(|d| d.idfa.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or(zcid_imei);
    let model = device
        .map(|d| d.platform_model.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or(zcid_model);
    let cfg = http_post_encrypted_hosts(
        client,
        session,
        device,
        &hosts,
        "/api/settings/getListZaloSettings",
        &json!({
            "listKeyLv0": "[\"features@qr\"]",
            "language": "vi",
            "user_language": "vi",
            "type": DEFAULT_DEVICE_TYPE,
            "imei": imei,
            "model": model,
            "zcid": session.zcid,
            "encryptParams": true,
        }),
    )
    .await?;

    let (bank_url, checksum_opt) = extract_bank_list_config(&cfg).ok_or_else(|| {
        MobileError::Transport(
            "Phản hồi getListZaloSettings thiếu features@qr.bank_card.bank_list".into(),
        )
    })?;
    let expected_checksum = checksum_opt
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            MobileError::Transport(
                "Phản hồi getListZaloSettings thiếu features@qr.bank_card.bank_list_checksum"
                    .into(),
            )
        })?;
    let valid_url = validate_bank_list_url(&bank_url, allow_local)?;

    let use_local_test_client = allow_local && is_loopback_base(&valid_url);
    let fetch_client_owned;
    let fetch_client: &reqwest::Client = if use_local_test_client {
        client
    } else {
        fetch_client_owned = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(15))
            .dns_resolver(std::sync::Arc::new(crate::net_guard::McpSafeDns {
                block_loopback: true,
                block_private: true,
            }))
            .build()
            .map_err(|e| MobileError::Transport(format!("HTTP client bank_list lỗi: {e}")))?;
        &fetch_client_owned
    };

    let mut resp = fetch_client
        .get(&valid_url)
        .header("Accept", "application/json")
        .header("User-Agent", UA_UX_HTTP)
        .send()
        .await
        .map_err(|e| {
            let is_timeout = e.is_timeout();
            let clean = e.without_url();
            if is_timeout {
                MobileError::Timeout(format!("HTTP GET timeout on bank_list: {clean}"))
            } else {
                MobileError::Transport(format!("HTTP GET failed on bank_list: {clean}"))
            }
        })?;
    let status = resp.status();
    if status.as_u16() >= 400 {
        return Err(MobileError::Transport(format!(
            "HTTP GET {status} on bank_list"
        )));
    }
    if let Some(len) = resp.content_length()
        && len > MAX_BANK_LIST_BYTES as u64
    {
        return Err(MobileError::Transport(format!(
            "HTTP GET bank_list response too large: {len} bytes"
        )));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        let is_timeout = e.is_timeout();
        let clean = e.without_url();
        if is_timeout {
            MobileError::Timeout(format!("HTTP GET bank_list body timeout: {clean}"))
        } else {
            MobileError::Transport(format!("HTTP GET bank_list body read failed: {clean}"))
        }
    })? {
        if bytes.len().saturating_add(chunk.len()) > MAX_BANK_LIST_BYTES {
            return Err(MobileError::Transport(format!(
                "HTTP GET bank_list response exceeded {MAX_BANK_LIST_BYTES} bytes"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }

    if !md5_hex(&bytes).eq_ignore_ascii_case(&expected_checksum) {
        return Err(MobileError::Transport(
            "Checksum danh sách ngân hàng không khớp".into(),
        ));
    }

    let parsed: Value = serde_json::from_slice(&bytes).map_err(|e| {
        MobileError::Transport(format!("JSON danh sách ngân hàng không hợp lệ: {e}"))
    })?;
    if !parsed.is_array() {
        return Err(MobileError::Transport(
            "JSON danh sách ngân hàng phải là mảng".into(),
        ));
    }
    Ok(json!({
        "banks": parsed,
        "bank_list_url": valid_url,
        "checksum": expected_checksum,
    }))
}

/// Builds `cmd=2125, subCmd=2` send bank card socket payload (`java-bad-dex1:g1v.java:9256-9299`, `java-bad-dex5:s8n.java:25-82`).
pub fn build_send_bank_card_params(
    cli_msg_id: i64,
    bin: &str,
    num: &str,
    user_name: &str,
    is_group: bool,
    target_id: i32,
    sent_source: i32,
) -> Result<Vec<u8>, MobileError> {
    let sent_json = json!({ "sent_source": sent_source }).to_string();
    let meta = if is_group {
        format!(
            r##"{{"s":2,"o":"group_{target_id}","p":"|0|||||","pars_v":0,"opt_2001":0,"a":0}}"##
        )
    } else {
        r##"{"s":2,"p":"|0|||||","pars_v":0,"opt_2001":0,"a":0}"##.to_owned()
    };

    let mut buf = PacketBuf::with_capacity(
        32 + bin.len() + num.len() + user_name.len() + sent_json.len() + meta.len(),
    );
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i64(cli_msg_id)
        .write_str_i32(bin)?
        .write_str_i32(num)?
        .write_str_i32(user_name)?
        .write_str_i32(&sent_json)?
        .write_u8(0)
        .write_str_i32(&meta)?;
    Ok(buf.into_vec())
}

// ---------------------------------------------------------------------------
// 5. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Json, Router,
        extract::{Query, State},
        http::{HeaderMap, StatusCode},
        routing::{get, post},
    };
    use tokio::net::TcpListener;

    use super::*;

    fn sample_session(uid: i64, zcid: &str) -> MobileSession {
        MobileSession {
            uid,
            feed_reactions_json: None,
            session_key: "sk_cloud_test".into(),
            crypt_key: vec![0x22; 16],
            zcid: zcid.to_owned(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: "Cloud User".into(),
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
            upload_target_cache: BTreeMap::new(),
            socket_servers: vec![],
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
    fn host_resolvers_defaults_overrides_and_forbidden_rejection() {
        let mut sess = sample_session(100_000_101, "1_ABCDEF");

        // 1. Default fallbacks
        assert_eq!(resolve_zalo_cloud_host(&sess).unwrap(), DEFAULT_ZALO_CLOUD_HOST);
        assert_eq!(resolve_zfml_host(&sess).unwrap(), DEFAULT_ZFML_HOST);
        assert_eq!(resolve_bkmsg_talk_host(&sess).unwrap(), DEFAULT_BKMSG_TALK_HOST);
        assert_eq!(resolve_media_api_host(&sess).unwrap(), DEFAULT_MEDIA_API_HOST);
        assert_eq!(resolve_zalo_m_host(&sess).unwrap(), DEFAULT_ZALO_M_HOST);
        assert_eq!(resolve_qr_wallet_host(&sess).unwrap(), DEFAULT_QR_WALLET_HOST);
        assert_eq!(
            resolve_profile_user_platform_host(&sess).unwrap(),
            DEFAULT_PROFILE_USER_PLATFORM_HOST
        );

        // 2. Service host overrides (including secondary key fallback & trailing slash trim)
        sess.service_hosts
            .insert("zcloud".into(), "https://zcloud-custom.zalo.me/".into());
        sess.service_hosts
            .insert("zfamily".into(), "https://zfml-secondary.zalo.me".into());
        sess.service_hosts
            .insert("bkmsg".into(), "https://bkmsg-secondary.zaloapp.com/".into());
        sess.service_hosts
            .insert("media_api".into(), "https://media-secondary.zaloapp.com".into());
        sess.service_hosts
            .insert("zalo_m".into(), "https://zalom-custom.zaloapp.com".into());
        sess.service_hosts
            .insert("qr_wallet".into(), "https://qr-custom.zalo.me".into());
        sess.service_hosts.insert(
            "profile_userplatform_api".into(),
            "https://profile-up-custom.zaloapp.com/".into(),
        );

        assert_eq!(resolve_zalo_cloud_host(&sess).unwrap(), "https://zcloud-custom.zalo.me");
        assert_eq!(resolve_zfml_host(&sess).unwrap(), "https://zfml-secondary.zalo.me");
        assert_eq!(
            resolve_bkmsg_talk_host(&sess).unwrap(),
            "https://bkmsg-secondary.zaloapp.com"
        );
        assert_eq!(
            resolve_media_api_host(&sess).unwrap(),
            "https://media-secondary.zaloapp.com"
        );
        assert_eq!(resolve_zalo_m_host(&sess).unwrap(), "https://zalom-custom.zaloapp.com");
        assert_eq!(resolve_qr_wallet_host(&sess).unwrap(), "https://qr-custom.zalo.me");
        assert_eq!(
            resolve_profile_user_platform_host(&sess).unwrap(),
            "https://profile-up-custom.zaloapp.com"
        );

        // Primary keys take precedence over secondary keys
        sess.service_hosts
            .insert("zcloud_family".into(), "https://zfml-primary.zalo.me".into());
        sess.service_hosts
            .insert("bkmsg_talk_s".into(), "https://bkmsg-primary.zaloapp.com".into());
        sess.service_hosts
            .insert("MEDIA_API".into(), "https://media-primary.zaloapp.com".into());
        assert_eq!(resolve_zfml_host(&sess).unwrap(), "https://zfml-primary.zalo.me");
        assert_eq!(
            resolve_bkmsg_talk_host(&sess).unwrap(),
            "https://bkmsg-primary.zaloapp.com"
        );
        assert_eq!(
            resolve_media_api_host(&sess).unwrap(),
            "https://media-primary.zaloapp.com"
        );

        // 3. Forbidden *-wpa.chat.zalo.me overrides are rejected in favor of safe defaults
        for key in [
            "zcloud",
            "zcloud_family",
            "zfamily",
            "bkmsg_talk_s",
            "bkmsg",
            "MEDIA_API",
            "media_api",
            "zalo_m",
            "qr_wallet",
            "profile_userplatform_api",
        ] {
            sess.service_hosts
                .insert(key.into(), "https://s1-wpa.chat.zalo.me".into());
        }
        assert_eq!(resolve_zalo_cloud_host(&sess).unwrap(), DEFAULT_ZALO_CLOUD_HOST);
        assert_eq!(resolve_zfml_host(&sess).unwrap(), DEFAULT_ZFML_HOST);
        assert_eq!(resolve_bkmsg_talk_host(&sess).unwrap(), DEFAULT_BKMSG_TALK_HOST);
        assert_eq!(resolve_media_api_host(&sess).unwrap(), DEFAULT_MEDIA_API_HOST);
        assert_eq!(resolve_zalo_m_host(&sess).unwrap(), DEFAULT_ZALO_M_HOST);
        assert_eq!(resolve_qr_wallet_host(&sess).unwrap(), DEFAULT_QR_WALLET_HOST);
        assert_eq!(
            resolve_profile_user_platform_host(&sess).unwrap(),
            DEFAULT_PROFILE_USER_PLATFORM_HOST
        );

        // Direct forbidden base URL returns Err(InvalidArgument)
        assert!(matches!(
            build_signed_form_post_request(
                &sess,
                "https://s1-wpa.chat.zalo.me",
                "/test",
                &BTreeMap::new(),
                1_700_000_000_000,
            ),
            Err(MobileError::InvalidArgument(_))
        ));
    }

    #[test]
    fn cloud_download_urls_and_verify_cloud_media_params() {
        let ids = vec!["n1".to_owned(), "n2".to_owned(), "n3".to_owned()];
        let dl_params = build_cloud_download_urls_params(&ids);
        assert_eq!(
            dl_params.get("list_noise_ids").map(String::as_str),
            Some(STANDARD.encode(b"n1,n2,n3").as_str())
        );

        let empty_dl = build_cloud_download_urls_params(&[]);
        assert_eq!(empty_dl.get("list_noise_ids").map(String::as_str), Some(""));

        let verify_params =
            build_verify_cloud_media_params("1", Some("last_99"), &ids, "42");
        assert_eq!(verify_params.get("load_type").map(String::as_str), Some("1"));
        assert_eq!(
            verify_params.get("last_noise_id").map(String::as_str),
            Some(STANDARD.encode(b"last_99").as_str())
        );
        assert_eq!(
            verify_params.get("list_noise_ids").map(String::as_str),
            Some(STANDARD.encode(b"n1,n2,n3").as_str())
        );
        assert_eq!(
            verify_params.get("tracking_source").map(String::as_str),
            Some("42")
        );

        let verify_empty = build_verify_cloud_media_params("0", None, &[], "7");
        assert_eq!(verify_empty.get("last_noise_id").map(String::as_str), Some(""));
        assert_eq!(verify_empty.get("list_noise_ids").map(String::as_str), Some(""));
    }

    #[test]
    fn signed_form_post_request_verifies_sig_and_cookie() {
        let sess = sample_session(100_000_101, "1_ABCDEF");
        let mut extra = BTreeMap::new();
        extra.insert("foo".into(), "bar baz".into());
        extra.insert("sig".into(), "should_be_ignored".into());

        let (url, body, cookie) = build_signed_form_post_request(
            &sess,
            DEFAULT_ZALO_CLOUD_HOST,
            "/cloudmedia/queue/mb/v1/reset",
            &extra,
            1_700_000_000_789,
        )
        .unwrap();

        assert_eq!(url, "https://zcld.chat.zalo.me/cloudmedia/queue/mb/v1/reset");
        let parsed = reqwest::Url::parse(&format!("http://local.invalid/?{body}")).unwrap();
        let form_map: BTreeMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        assert_eq!(form_map.get("foo").map(String::as_str), Some("bar baz"));
        assert_eq!(
            form_map.get("call_id").map(String::as_str),
            Some("1700000000789")
        );
        assert_eq!(
            form_map.get("v").map(String::as_str),
            Some(API_VERSION_V3)
        );
        assert_eq!(
            form_map.get("error_code_fallback").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            form_map.get("client_type").map(String::as_str),
            Some("2")
        );
        assert_eq!(
            form_map.get("client_version").map(String::as_str),
            Some("261002802")
        );

        let expected_sig = make_signature(&form_map, &sess.api_secret);
        assert_eq!(
            form_map.get("sig").map(String::as_str),
            Some(expected_sig.as_str())
        );
        assert_eq!(
            cookie,
            format!(
                "session_key={}; api_key={}; sig={expected_sig}",
                sess.session_key, sess.api_key
            )
        );
    }

    #[test]
    fn signed_multipart_body_boundary_fields_and_binary_payload() {
        let sess = sample_session(100_000_101, "1_ABCDEF");
        let mut fields = BTreeMap::new();
        fields.insert("uidto".into(), "200001".into());
        fields.insert("reason".into(), "3".into());
        fields.insert("sourceAction".into(), "0".into());

        let bin = build_empty_report_img_msg_bin();
        assert_eq!(bin, [0_u8, 0_u8, 0_u8, 0_u8]);

        let part = MultipartBinaryPart {
            field_name: "imgMsgBin",
            filename: "filename",
            content_type: "application/octet-stream",
            bytes: &bin,
        };
        let (body, sig) =
            build_signed_multipart_body(&sess, &fields, &[part], 1_700_000_111_222).unwrap();

        let mut expected_sig_params = fields.clone();
        expected_sig_params.insert("api_key".into(), sess.api_key.clone());
        expected_sig_params.insert("session_key".into(), sess.session_key.clone());
        expected_sig_params.insert("client_type".into(), CLIENT_TYPE_IOS.to_string());
        expected_sig_params.insert("client_version".into(), CLIENT_VERSION_IOS.to_string());
        expected_sig_params.insert("v".into(), API_VERSION_V3.to_owned());
        expected_sig_params.insert("error_code_fallback".into(), "1".to_owned());
        expected_sig_params.insert("call_id".into(), "1700000111222".to_owned());
        assert_eq!(sig, make_signature(&expected_sig_params, &sess.api_secret));

        let body_lossy = String::from_utf8_lossy(&body);
        assert!(body_lossy.starts_with("--ZiNgMeMoBiLe\r\n"));
        assert!(body_lossy.contains("Content-Disposition: form-data; name=\"uidto\"\r\n\r\n200001\r\n"));
        assert!(body_lossy.contains("Content-Disposition: form-data; name=\"reason\"\r\n\r\n3\r\n"));
        assert!(body_lossy.contains(&format!(
            "Content-Disposition: form-data; name=\"sig\"\r\n\r\n{sig}\r\n"
        )));
        let bin_header = b"--ZiNgMeMoBiLe\r\nContent-Disposition: form-data; name=\"imgMsgBin\"; filename=\"filename\"\r\nContent-Type: application/octet-stream\r\n\r\n\x00\x00\x00\x00\r\n--ZiNgMeMoBiLe--\r\n";
        assert!(body.ends_with(bin_header));

        let mut bad_fields = fields;
        bad_fields.insert("content".into(), "evil\r\n--ZiNgMeMoBiLe\r\nX".into());
        assert!(build_signed_multipart_body(&sess, &bad_fields, &[part], 1_700_000_111_222).is_err());
    }

    #[tokio::test]
    async fn viewer_key_cache_invalidation_and_auto_refresh_on_205_and_204() {
        #[derive(Clone)]
        struct MockState {
            auth_calls: Arc<AtomicUsize>,
            info_calls: Arc<AtomicUsize>,
            reset_calls: Arc<AtomicUsize>,
        }

        async fn handle_auth(State(st): State<MockState>) -> Json<Value> {
            let n = st.auth_calls.fetch_add(1, Ordering::SeqCst) + 1;
            Json(json!({
                "error_code": 0,
                "data": { "cloud_viewer_key": format!("cvk_{n}") }
            }))
        }

        async fn handle_info(State(st): State<MockState>, headers: HeaderMap) -> Json<Value> {
            let n = st.info_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let got = headers
                .get("cloud-viewer-key")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if n == 1 {
                assert_eq!(got, "cvk_1");
                return Json(json!({ "error_code": -205, "error_message": "viewer key expired" }));
            }
            Json(json!({ "error_code": 0, "data": { "used_key": got } }))
        }

        async fn handle_reset(State(st): State<MockState>, headers: HeaderMap) -> Json<Value> {
            let n = st.reset_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let got = headers
                .get("cloud-viewer-key")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if n == 1 {
                assert_eq!(got, "cvk_2");
                return Json(json!({ "error_code": -204, "error_message": "viewer key invalid" }));
            }
            Json(json!({ "error_code": 0, "data": { "reset_with_key": got } }))
        }

        let st = MockState {
            auth_calls: Arc::new(AtomicUsize::new(0)),
            info_calls: Arc::new(AtomicUsize::new(0)),
            reset_calls: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route("/cloudmedia/keys/v1/authenticate", get(handle_auth))
            .route("/zalocloud/cloudinfo/v4/info", get(handle_info))
            .route("/cloudmedia/queue/mb/v1/reset", post(handle_reset))
            .with_state(st.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let uid = 990_001_123_i64;
        clear_cloud_viewer_cache_for_uid("not_a_number");
        clear_cloud_viewer_cache_for_uid(&uid.to_string());

        let mut sess = sample_session(uid, "");
        sess.service_hosts
            .insert("zcloud".into(), format!("http://{addr}"));
        let client = reqwest::Client::new();

        // First fetch hits authenticate -> cvk_1, cached=false
        let k1 = fetch_cloud_viewer_key(&client, &sess, false).await.unwrap();
        assert_eq!(k1["cloud_viewer_key"], "cvk_1");
        assert_eq!(k1["cached"], false);

        // Second fetch hits cache -> cvk_1, cached=true
        let k1_cached = fetch_cloud_viewer_key(&client, &sess, false).await.unwrap();
        assert_eq!(k1_cached["cloud_viewer_key"], "cvk_1");
        assert_eq!(k1_cached["cached"], true);
        assert_eq!(st.auth_calls.load(Ordering::SeqCst), 1);

        // GET returns -205 on cvk_1 -> invalidates cache, refreshes to cvk_2, retries once
        let info = get_cloud_info(&client, &sess, "manual", false).await.unwrap();
        assert_eq!(info["used_key"], "cvk_2");
        assert_eq!(st.auth_calls.load(Ordering::SeqCst), 2);
        assert_eq!(st.info_calls.load(Ordering::SeqCst), 2);

        // POST returns -204 on cvk_2 -> invalidates cache, refreshes to cvk_3, retries once
        let reset = reset_cloud_queue(&client, &sess, false).await.unwrap();
        assert_eq!(reset["reset_with_key"], "cvk_3");
        assert_eq!(st.auth_calls.load(Ordering::SeqCst), 3);
        assert_eq!(st.reset_calls.load(Ordering::SeqCst), 2);

        // Clearing by UID forces re-authentication on next fetch
        clear_cloud_viewer_cache_for_uid(&uid.to_string());
        let k4 = fetch_cloud_viewer_key(&client, &sess, false).await.unwrap();
        assert_eq!(k4["cloud_viewer_key"], "cvk_4");
        assert_eq!(k4["cached"], false);

        // Clearing all cache entries also forces re-authentication
        clear_all_cloud_viewer_cache();
        let k5 = fetch_cloud_viewer_key(&client, &sess, false).await.unwrap();
        assert_eq!(k5["cloud_viewer_key"], "cvk_5");
        assert_eq!(k5["cached"], false);

        handle.abort();
    }

    #[tokio::test]
    async fn backup_msg_info_handles_1001_and_device_type() {
        #[derive(Clone)]
        struct BackupMockState {
            seen_device_types: Arc<Mutex<Vec<String>>>,
        }

        async fn handle_backup_info(
            State(st): State<BackupMockState>,
            Query(q): Query<BTreeMap<String, String>>,
        ) -> Json<Value> {
            let dev = q.get("device_type").cloned().unwrap_or_default();
            st.seen_device_types.lock().unwrap().push(dev.clone());
            if dev == "1" {
                Json(json!({
                    "error_code": 1001,
                    "error_message": "Item not found"
                }))
            } else {
                Json(json!({
                    "error_code": 0,
                    "data": {
                        "lastBackupTime": 1_700_000_000_i64,
                        "server_time": 1_700_000_123_i64
                    }
                }))
            }
        }

        let st = BackupMockState {
            seen_device_types: Arc::new(Mutex::new(Vec::new())),
        };
        let app = Router::new()
            .route("/api/msgbackup/info", get(handle_backup_info))
            .with_state(st.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let mut sess = sample_session(990_002_345_i64, "");
        sess.service_hosts
            .insert("bkmsg_talk_s".into(), format!("http://{addr}"));
        let client = reqwest::Client::new();

        // Default device_type=2 returns backup fields + has_backup/hasBackup = true
        let ok_val = get_backup_msg_info(&client, &sess).await.unwrap();
        assert_eq!(ok_val["has_backup"], true);
        assert_eq!(ok_val["hasBackup"], true);
        assert_eq!(ok_val["lastBackupTime"], 1_700_000_000_i64);
        assert_eq!(ok_val["server_time"], 1_700_000_123_i64);

        // device_type=1 returning 1001 normalizes to Ok(has_backup: false)
        let none_val = get_backup_msg_info_with_device(&client, &sess, Some(1))
            .await
            .unwrap();
        assert_eq!(none_val["has_backup"], false);
        assert_eq!(none_val["hasBackup"], false);
        assert!(none_val["backup"].is_null());
        assert_eq!(none_val["error_code"], 1001);
        assert_eq!(
            none_val["message"],
            "Chưa có bản sao lưu tin nhắn trên máy chủ"
        );

        // Invalid device_type fails validation before HTTP
        assert!(matches!(
            get_backup_msg_info_with_device(&client, &sess, Some(3)).await,
            Err(MobileError::InvalidArgument(_))
        ));

        assert_eq!(
            *st.seen_device_types.lock().unwrap(),
            vec!["2".to_owned(), "1".to_owned()]
        );

        handle.abort();
    }

    #[test]
    fn mode9_multipart_body_and_validation() {
        let payload = br#"{"info":[{"id":"m1"}]}"#;
        let body = build_zcloud_mode9_multipart_body("data", "", "application/json", payload)
            .unwrap();
        let expected = b"--ZiNgMeMoBiLe\r\nContent-Disposition: form-data; name=\"data\"; filename=\"\"\r\nContent-Type: application/json\r\n\r\n{\"info\":[{\"id\":\"m1\"}]}\r\n--ZiNgMeMoBiLe--\r\n";
        assert_eq!(body.as_slice(), expected);

        assert!(build_zcloud_mode9_multipart_body("", "", "application/json", payload).is_err());
        assert!(build_zcloud_mode9_multipart_body("bad\"name", "", "application/json", payload).is_err());
        assert!(build_zcloud_mode9_multipart_body("data", "bad\r\n", "application/json", payload).is_err());
        assert!(build_zcloud_mode9_multipart_body("data", "", "", payload).is_err());
        assert!(build_zcloud_mode9_multipart_body("data", "", "application/json\nX:1", payload).is_err());
        assert!(
            build_zcloud_mode9_multipart_body(
                "data",
                "",
                "application/json",
                b"prefix--ZiNgMeMoBiLesuffix",
            )
            .is_err()
        );
    }

    #[test]
    fn extract_bank_list_config_and_validate_url_ssrf_checks() {
        assert_eq!(
            extract_bank_list_config(&json!({
                "qr": { "bank_card": { "bank_list": " https://cdn.zalo.me/b.json ", "bank_list_checksum": " abc " } }
            })),
            Some(("https://cdn.zalo.me/b.json".to_owned(), Some("abc".to_owned())))
        );
        assert_eq!(
            extract_bank_list_config(&json!({
                "data": { "settings": { "qr": { "bank_card": { "bank_list": "https://cdn.zalo.me/b2.json" } } } }
            })),
            Some(("https://cdn.zalo.me/b2.json".to_owned(), None))
        );
        assert_eq!(
            extract_bank_list_config(&json!({ "bank_card": { "bank_list": "   " } })),
            None
        );
        assert_eq!(
            extract_bank_list_config(&json!({
                "settings": {
                    "features@qr": {
                        "bank_card": {
                            "bank_list": " https://cdn.zalo.me/apk_banks.json ",
                            "bank_list_checksum": " deadbeef "
                        }
                    }
                }
            })),
            Some((
                "https://cdn.zalo.me/apk_banks.json".to_owned(),
                Some("deadbeef".to_owned())
            ))
        );
        assert_eq!(
            extract_bank_list_config(&json!({
                "data": {
                    "settings": {
                        "features@qr": {
                            "bank_card": { "bank_list": "https://cdn.zalo.me/apk_no_csum.json" }
                        }
                    }
                }
            })),
            Some(("https://cdn.zalo.me/apk_no_csum.json".to_owned(), None))
        );
        assert_eq!(
            extract_bank_list_config(&json!({
                "settings": {
                    "features@qr": r#"{"bank_card":{"bank_list":"https://cdn.zalo.me/str_qr.json","bank_list_checksum":"csum1"}}"#
                }
            })),
            Some((
                "https://cdn.zalo.me/str_qr.json".to_owned(),
                Some("csum1".to_owned())
            ))
        );
        assert_eq!(
            extract_bank_list_config(&json!({
                "settings": {
                    "features": {
                        "qr": {
                            "bank_card": { "bank_list": "https://cdn.zalo.me/unfolded.json" }
                        }
                    }
                }
            })),
            Some(("https://cdn.zalo.me/unfolded.json".to_owned(), None))
        );
        assert_eq!(
            extract_bank_list_config(&json!({
                "settings": { "features@qr": { "bank_card": { "bank_list_checksum": "only_csum" } } }
            })),
            None
        );
        assert_eq!(
            extract_bank_list_config(&json!({
                "settings": { "features@qr": "not-json" }
            })),
            None
        );

        assert!(validate_bank_list_url("https://cdn.zaloapp.com/banks.json", false).is_ok());
        assert!(validate_bank_list_url("http://cdn.zaloapp.com/banks.json", false).is_err());
        assert!(validate_bank_list_url("https://127.0.0.1/banks.json", false).is_err());
        assert!(validate_bank_list_url("https://192.168.1.10/banks.json", false).is_err());
        assert!(validate_bank_list_url("https://169.254.169.254/latest", false).is_err());
        assert!(validate_bank_list_url("https://metadata.google.internal/x", false).is_err());
        assert!(validate_bank_list_url("https://s1-wpa.chat.zalo.me/b.json", false).is_err());
        assert!(validate_bank_list_url("http://127.0.0.1:8080/banks.json", false).is_err());
        assert!(validate_bank_list_url("http://127.0.0.1:8080/banks.json", true).is_ok());
        assert!(validate_bank_list_url("https://10.0.0.1/banks.json", true).is_err());
        assert!(validate_bank_list_url("https://100.64.0.1/banks.json", false).is_err());
        assert!(validate_bank_list_url("https://vault/banks.json", false).is_err());
        assert!(validate_bank_list_url("https://service.internal/banks.json", false).is_err());
    }

    #[test]
    fn send_bank_card_params_exact_le_layout() {
        let dm = build_send_bank_card_params(
            1_700_000_000_123,
            "970415",
            "123456789",
            "NGUYEN VAN A",
            false,
            201,
            2,
        )
        .unwrap();
        let mut exp_dm = Vec::new();
        exp_dm.push(CLIENT_TYPE_IOS);
        exp_dm.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        exp_dm.extend_from_slice(&1_700_000_000_123_i64.to_le_bytes());
        for s in [
            "970415",
            "123456789",
            "NGUYEN VAN A",
            r#"{"sent_source":2}"#,
        ] {
            exp_dm.extend_from_slice(&(s.len() as i32).to_le_bytes());
            exp_dm.extend_from_slice(s.as_bytes());
        }
        exp_dm.push(0_u8);
        let dm_meta = r##"{"s":2,"p":"|0|||||","pars_v":0,"opt_2001":0,"a":0}"##;
        exp_dm.extend_from_slice(&(dm_meta.len() as i32).to_le_bytes());
        exp_dm.extend_from_slice(dm_meta.as_bytes());
        assert_eq!(dm, exp_dm);

        let grp = build_send_bank_card_params(
            1_700_000_000_456,
            "970415",
            "123456789",
            "NGUYEN VAN A",
            true,
            999,
            2,
        )
        .unwrap();
        let grp_meta = r##"{"s":2,"o":"group_999","p":"|0|||||","pars_v":0,"opt_2001":0,"a":0}"##;
        assert!(grp.ends_with(grp_meta.as_bytes()));
    }

    #[test]
    fn resolve_service_hosts_isolated_per_key_with_final_default() {
        let mut sess = sample_session(100_000_101, "1_ABCDEF");
        sess.service_host_lists.insert(
            "zcloud".into(),
            vec![
                "https://shared.edge.zaloapp.com".into(),
                "https://zcloud2.zaloapp.com".into(),
            ],
        );
        sess.service_host_lists.insert(
            "zalo_m".into(),
            vec![
                "https://shared.edge.zaloapp.com".into(),
                "https://zalom2.zaloapp.com".into(),
            ],
        );

        assert_eq!(
            resolve_zalo_cloud_hosts(&sess).unwrap(),
            vec![
                "https://shared.edge.zaloapp.com".to_owned(),
                "https://zcloud2.zaloapp.com".to_owned(),
                DEFAULT_ZALO_CLOUD_HOST.to_owned(),
            ]
        );
        assert_eq!(
            resolve_zalo_m_hosts(&sess).unwrap(),
            vec![
                "https://shared.edge.zaloapp.com".to_owned(),
                "https://zalom2.zaloapp.com".to_owned(),
                DEFAULT_ZALO_M_HOST.to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn send_report_does_not_retry_next_host_after_response_body_read_error() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let primary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits = Arc::new(AtomicUsize::new(0));

        let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_addr = primary_listener.local_addr().unwrap();
        let primary_hits_srv = primary_hits.clone();
        let primary_handle = tokio::spawn(async move {
            if let Ok((mut sock, _)) = primary_listener.accept().await {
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
                primary_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"partial\":")
                    .await;
                let _ = sock.flush().await;
            }
        });

        let secondary_hits_srv = secondary_hits.clone();
        let app = Router::new().route(
            "/api/community/abuse/reportv2",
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
            axum::serve(secondary_listener, app).await.unwrap();
        });

        let mut sess = sample_session(990_003_111_i64, "");
        sess.service_host_lists.insert(
            "zalo_m".into(),
            vec![
                format!("http://{primary_addr}"),
                format!("http://{secondary_addr}"),
            ],
        );
        let client = reqwest::Client::new();
        let res = send_report(&client, &sess, "200001", "obj_1", 3, "spam").await;
        assert!(res.is_err());
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 0);

        primary_handle.abort();
        secondary_handle.abort();
    }

    #[tokio::test]
    async fn send_report_does_not_retry_next_host_on_http_5xx() {
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits = Arc::new(AtomicUsize::new(0));

        let primary_hits_srv = primary_hits.clone();
        let primary_app = Router::new().route(
            "/api/community/abuse/reportv2",
            post(move || {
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

        let secondary_hits_srv = secondary_hits.clone();
        let secondary_app = Router::new().route(
            "/api/community/abuse/reportv2",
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
            axum::serve(secondary_listener, secondary_app)
                .await
                .unwrap();
        });

        let mut sess = sample_session(990_003_155_i64, "");
        sess.service_host_lists.insert(
            "zalo_m".into(),
            vec![
                format!("http://{primary_addr}"),
                format!("http://{secondary_addr}"),
            ],
        );
        let client = reqwest::Client::new();
        let res = send_report(&client, &sess, "200001", "obj_1", 3, "spam").await;
        assert!(matches!(res, Err(MobileError::Transport(_))));
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 0);

        primary_handle.abort();
        secondary_handle.abort();
    }

    #[tokio::test]
    async fn send_report_retries_next_host_when_primary_fails_before_send_connect() {
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let secondary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits_srv = secondary_hits.clone();
        let app = Router::new().route(
            "/api/community/abuse/reportv2",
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
            axum::serve(secondary_listener, app).await.unwrap();
        });

        let mut sess = sample_session(990_003_222_i64, "");
        sess.service_host_lists.insert(
            "zalo_m".into(),
            vec![
                format!("http://{closed_addr}"),
                format!("http://{secondary_addr}"),
            ],
        );
        let client = reqwest::Client::new();
        let res = send_report(&client, &sess, "200001", "obj_1", 3, "spam").await;
        assert!(res.is_ok(), "expected fallback to succeed: {res:?}");
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

        secondary_handle.abort();
    }

    #[tokio::test]
    async fn send_report_retries_next_host_on_dns_sinkhole() {
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};

        use reqwest::dns::{Addrs, Name, Resolve, Resolving};

        struct TestSinkholeDns {
            records: HashMap<String, Vec<SocketAddr>>,
        }

        impl Resolve for TestSinkholeDns {
            fn resolve(&self, name: Name) -> Resolving {
                let host = name.as_str().to_ascii_lowercase();
                let addrs = self.records.get(&host).cloned().unwrap_or_default();
                Box::pin(async move {
                    let valid = crate::mobile::service_map::filter_non_sinkhole_addrs(&host, addrs)?;
                    Ok(Box::new(valid.into_iter()) as Addrs)
                })
            }
        }

        let secondary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits_srv = secondary_hits.clone();
        let app = Router::new().route(
            "/api/community/abuse/reportv2",
            post(move || {
                let hits = secondary_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "error_code": 0, "data": { "ok": true } }))
                }
            }),
        );
        let secondary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secondary_port = secondary_listener.local_addr().unwrap().port();
        let secondary_handle = tokio::spawn(async move {
            axum::serve(secondary_listener, app).await.unwrap();
        });

        let mut records = HashMap::new();
        records.insert(
            "primary-sinkhole.invalid".to_owned(),
            vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), secondary_port)],
        );
        records.insert(
            "localhost".to_owned(),
            vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), secondary_port)],
        );

        let client = reqwest::Client::builder()
            .no_proxy()
            .dns_resolver(Arc::new(TestSinkholeDns { records }))
            .build()
            .unwrap();

        let mut sess = sample_session(990_003_288_i64, "");
        sess.service_host_lists.insert(
            "zalo_m".into(),
            vec![
                format!("http://primary-sinkhole.invalid:{secondary_port}"),
                format!("http://localhost:{secondary_port}"),
            ],
        );

        let res = send_report(&client, &sess, "200001", "obj_1", 3, "spam").await;
        assert!(res.is_ok(), "expected sinkhole failover to succeed: {res:?}");
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

        secondary_handle.abort();
    }

    #[tokio::test]
    async fn http_post_signed_form_with_headers_hosts_retries_pre_send_connect_only() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let client = reqwest::Client::new();
        let sess = sample_session(990_003_333_i64, "");

        let secondary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits_srv = secondary_hits.clone();
        let secondary_app = Router::new().route(
            "/cloudmedia/queue/mb/v1/reset",
            post(move || {
                let hits = secondary_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({ "error_code": 0, "data": { "reset": true } }))
                }
            }),
        );
        let secondary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secondary_addr = secondary_listener.local_addr().unwrap();
        let secondary_handle = tokio::spawn(async move {
            axum::serve(secondary_listener, secondary_app)
                .await
                .unwrap();
        });

        // 1. Closed primary port -> pre-send connect error fails over to secondary
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let ok_res = http_post_signed_form_with_headers_hosts(
            &client,
            &sess,
            &[
                format!("http://{closed_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "/cloudmedia/queue/mb/v1/reset",
            &BTreeMap::new(),
            &[],
        )
        .await
        .unwrap();
        assert_eq!(ok_res["reset"], true);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

        // 2. Primary HTTP 502 -> Err, no failover
        secondary_hits.store(0, Ordering::SeqCst);
        let primary_502_hits = Arc::new(AtomicUsize::new(0));
        let primary_502_hits_srv = primary_502_hits.clone();
        let primary_502_app = Router::new().route(
            "/cloudmedia/queue/mb/v1/reset",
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

        let err_502 = http_post_signed_form_with_headers_hosts(
            &client,
            &sess,
            &[
                format!("http://{primary_502_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "/cloudmedia/queue/mb/v1/reset",
            &BTreeMap::new(),
            &[],
        )
        .await;
        assert!(matches!(err_502, Err(MobileError::Transport(_))));
        assert_eq!(primary_502_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 0);

        // 3. Primary HTTP 200 truncated body -> Err, no failover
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

        let err_body = http_post_signed_form_with_headers_hosts(
            &client,
            &sess,
            &[
                format!("http://{primary_body_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "/cloudmedia/queue/mb/v1/reset",
            &BTreeMap::new(),
            &[],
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
    async fn get_backup_msg_info_retries_next_host_on_5xx_for_read_only_get() {
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits = Arc::new(AtomicUsize::new(0));

        let primary_hits_srv = primary_hits.clone();
        let primary_app = Router::new().route(
            "/api/msgbackup/info",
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

        let secondary_hits_srv = secondary_hits.clone();
        let secondary_app = Router::new().route(
            "/api/msgbackup/info",
            get(move || {
                let hits = secondary_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "error_code": 0,
                        "data": { "lastBackupTime": 1_700_000_000_i64 }
                    }))
                }
            }),
        );
        let secondary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secondary_addr = secondary_listener.local_addr().unwrap();
        let secondary_handle = tokio::spawn(async move {
            axum::serve(secondary_listener, secondary_app)
                .await
                .unwrap();
        });

        let mut sess = sample_session(990_003_444_i64, "");
        sess.service_host_lists.insert(
            "bkmsg_talk_s".into(),
            vec![
                format!("http://{primary_addr}"),
                format!("http://{secondary_addr}"),
            ],
        );

        let client = reqwest::Client::new();
        let res = get_backup_msg_info(&client, &sess).await.unwrap();
        assert_eq!(res["has_backup"], true);
        assert_eq!(res["lastBackupTime"], 1_700_000_000_i64);
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

        primary_handle.abort();
        secondary_handle.abort();
    }

    #[test]
    fn should_allow_local_bank_list_enforces_test_only_and_all_loopback() {
        assert!(!should_allow_local_bank_list(
            false,
            &["http://127.0.0.1:8080".into()],
        ));
        assert!(!should_allow_local_bank_list(true, &[]));
        assert!(!should_allow_local_bank_list(
            true,
            &[
                "http://127.0.0.1:8080".into(),
                "http://public.invalid".into(),
            ],
        ));
        assert!(!should_allow_local_bank_list(
            true,
            &["https://register.zalo.me".into()],
        ));
        assert!(should_allow_local_bank_list(
            true,
            &["http://127.0.0.1:8080".into()],
        ));
        assert!(should_allow_local_bank_list(
            true,
            &[
                "http://127.0.0.1:8080".into(),
                "http://localhost:9090".into(),
            ],
        ));
    }

    #[tokio::test]
    async fn get_list_bank_rejects_loopback_url_in_prod_mode_and_mixed_hosts() {
        const BANK_BODY: &str = r##"[{"bin":"970436","shortName":"Vietcombank"}]"##;
        let expected_checksum = md5_hex(BANK_BODY.as_bytes());
        let bank_hits = Arc::new(AtomicUsize::new(0));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let bank_url = format!("http://{addr}/cdn/banks");
        let bank_hits_srv = bank_hits.clone();
        let app = Router::new()
            .route(
                "/api/settings/getListZaloSettings",
                post(move || {
                    let bank_url = bank_url.clone();
                    let checksum = expected_checksum.clone();
                    async move {
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list": bank_url,
                                            "bank_list_checksum": checksum,
                                        }
                                    }
                                }
                            }
                        }))
                    }
                }),
            )
            .route(
                "/cdn/banks",
                get(move || {
                    let hits = bank_hits_srv.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        BANK_BODY
                    }
                }),
            );
        let server_handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::new();
        let mut sess = sample_session(100_000_101, "1_ABCDEF0123456789ABCDEF0123456789");
        sess.service_host_lists
            .insert("register_talk_m_s".into(), vec![format!("http://{addr}")]);

        let prod_res = get_list_bank_inner(&client, &sess, None, false).await;
        assert!(
            matches!(prod_res, Err(MobileError::InvalidArgument(_))),
            "expected prod mode to reject loopback bank_list_url: {prod_res:?}"
        );
        assert_eq!(bank_hits.load(Ordering::SeqCst), 0);

        let mut mixed_sess =
            sample_session(100_000_101, "1_ABCDEF0123456789ABCDEF0123456789");
        mixed_sess.service_host_lists.insert(
            "register_talk_m_s".into(),
            vec![format!("http://{addr}"), "http://public.invalid".into()],
        );
        let mixed_res = get_list_bank_inner(&client, &mixed_sess, None, true).await;
        assert!(
            matches!(mixed_res, Err(MobileError::InvalidArgument(_))),
            "expected mixed hosts to reject loopback bank_list_url: {mixed_res:?}"
        );
        assert_eq!(bank_hits.load(Ordering::SeqCst), 0);

        let ok_res = get_list_bank_inner(&client, &sess, None, true).await;
        assert!(
            ok_res.is_ok(),
            "expected pure loopback in test mode to succeed: {ok_res:?}"
        );
        assert_eq!(bank_hits.load(Ordering::SeqCst), 1);
        let body = ok_res.unwrap();
        assert_eq!(body["banks"][0]["bin"], "970436");

        server_handle.abort();
    }
}
