//! Native iOS 261002 timeline (photo/video) & chat media upload (`upload-config` + raw POST < 2 MiB + 2 MiB chunked multipart).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use crate::mobile::{
    constants::*,
    crypto::{
        DEFAULT_MAX_DECOMPRESS_BYTES, aes_cbc_decrypt, crc32_ieee, decrypt_zcid_params,
        encrypt_zcid_params, gunzip_or_inflate, make_signature, md5_hex, param_key_from_zcid,
    },
    login::MobileError,
    service_map,
    session::{MobileSession, SessionBoxToken},
};

pub const MAX_TIMELINE_PHOTO_BYTES: usize = 15 * 1024 * 1024;
pub const MAX_TIMELINE_VIDEO_BYTES: usize = 100 * 1024 * 1024;
pub const RAW_UPLOAD_THRESHOLD_BYTES: usize = 2 * 1024 * 1024; // 2_097_152
pub const DEFAULT_UPLOAD_CHUNK_BYTES: usize = 2 * 1024 * 1024; // 2_097_152
const FORM_SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_');
const SESSION_BOX_HEADER_NAME: &str = "znw-ss-name";
const SESSION_BOX_HEADER_VALUE: &str = "znw-ss-value";
const CHUNK_BOUNDARY: &str = "ZiNgMeMoBiLe";

static LAST_CLI_FILE_ID: AtomicU64 = AtomicU64::new(0);

fn next_cli_file_id_with(last: &AtomicU64, now_ms: i64) -> i32 {
    let now = now_ms.max(1_i64) as u64;
    let prev = last
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| {
            Some(now.max(old.saturating_add(1_u64)))
        })
        .unwrap();
    let seq = now.max(prev.saturating_add(1_u64));
    // Map strictly monotonic sequence into 1..=i32::MAX (0x7FFF_FFFF) without returning 0 or negative.
    let mapped = ((seq - 1_u64) % (i32::MAX as u64)) + 1_u64;
    mapped as i32
}

pub(crate) fn next_cli_file_id() -> i32 {
    let now_ms = (crate::auth::now() * 1000.0) as i64;
    next_cli_file_id_with(&LAST_CLI_FILE_ID, now_ms)
}

fn should_use_raw_upload(len: usize) -> bool {
    len < RAW_UPLOAD_THRESHOLD_BYTES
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

fn find_session_box_token<'a>(session: &'a MobileSession, url_str: &str) -> Option<&'a SessionBoxToken> {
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

fn json_i64(val: Option<&Value>) -> i64 {
    match val {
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

fn decrypt_upload_data_string(raw: &str, zcid: &str) -> Option<Value> {
    if raw.is_empty() || zcid.is_empty() {
        return None;
    }
    if let Ok(val) = decrypt_zcid_params(raw, zcid) {
        return Some(val);
    }
    if let Ok(ct) = STANDARD.decode(raw) {
        if let Some(unz) = gunzip_or_inflate(&ct, DEFAULT_MAX_DECOMPRESS_BYTES) {
            if let Ok(val) = serde_json::from_slice::<Value>(&unz) {
                return Some(val);
            }
        }
        if ct.len() >= 16 && ct.len() % 16 == 0 {
            if let Ok(key) = param_key_from_zcid(zcid) {
                if let Ok(pt) = aes_cbc_decrypt(&key, &[0_u8; 16], &ct) {
                    if let Ok(val) = serde_json::from_slice::<Value>(&pt) {
                        return Some(val);
                    }
                    let txt = String::from_utf8_lossy(&pt).trim().to_owned();
                    if txt.starts_with("https://") {
                        return Some(json!({ "url": txt }));
                    }
                }
            }
        }
    }
    None
}

fn unwrap_upload_envelope(raw: &[u8], zcid: &str) -> Value {
    let body = gunzip_or_inflate(raw, DEFAULT_MAX_DECOMPRESS_BYTES).unwrap_or_else(|| raw.to_vec());
    let Ok(mut env) = serde_json::from_slice::<Value>(&body) else {
        let plain = String::from_utf8_lossy(&body).trim().to_owned();
        if !plain.is_empty() {
            if let Some(dec) = decrypt_upload_data_string(&plain, zcid) {
                return json!({ "error_code": 0, "data": dec });
            }
            if plain.starts_with("https://") {
                return json!({ "error_code": 0, "data": { "url": plain } });
            }
        }
        return Value::Object(Default::default());
    };

    if let Some(data_str) = env.get("data").and_then(Value::as_str).map(str::trim).map(str::to_owned) {
        let replacement = if data_str.starts_with("https://") {
            Some(json!({ "url": data_str }))
        } else if let Some(dec) = decrypt_upload_data_string(&data_str, zcid) {
            Some(dec)
        } else if data_str.starts_with('{') {
            serde_json::from_str::<Value>(&data_str).ok()
        } else {
            None
        };
        if let Some(rep) = replacement {
            if let Some(map) = env.as_object_mut() {
                map.insert("data".into(), rep);
            }
        }
    }
    env
}

fn check_session_expired(env: &Value, stage: &str) -> Result<(), MobileError> {
    let top_ec = env.get("error_code").map(|v| json_i64(Some(v)) as i32);
    let inner_ec = env
        .get("data")
        .and_then(|d| d.get("error_code"))
        .map(|v| json_i64(Some(v)) as i32);
    for code in [top_ec, inner_ec].into_iter().flatten() {
        if code == ERR_SESSION_EXPIRED || code == ERR_FEMC_INVALID_SESSION {
            return Err(MobileError::SessionExpired {
                code,
                message: format!("Phiên upload hết hạn tại {stage} (error_code={code})"),
            });
        }
    }
    Ok(())
}

fn normalize_upload_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if !trimmed.is_empty() && !trimmed.contains("://") {
        format!("https://{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

fn is_allowed_upload_url(raw: &str, allow_local_http: bool) -> bool {
    if is_forbidden_web_host(raw) {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    if allow_local_http {
        return matches!(url.scheme(), "http" | "https");
    }
    if url.scheme() != "https" {
        return false;
    }
    let Ok(valid) = crate::net_guard::validate_url_with(
        raw,
        "upload_url_qua_dai",
        "upload_url_khong_hop_le",
        "upload_url_bi_chan",
    ) else {
        return false;
    };
    valid
        .host_str()
        .is_some_and(|h| !crate::net_guard::is_lan_or_loopback_host(h))
}

fn extract_pre_upload_urls(env: &Value, allow_local_http: bool) -> Vec<String> {
    let mut urls = Vec::new();
    let candidates = [
        env.get("data").and_then(|d| d.get("listUrls")),
        env.get("listUrls"),
        env.get("data").and_then(|d| d.get("urls")),
        env.get("data")
            .and_then(|d| d.get("data"))
            .and_then(|d| d.get("listUrls")),
    ];
    for cand in candidates.into_iter().flatten() {
        if let Some(arr) = cand.as_array() {
            for item in arr {
                if let Some(s) = item.as_str() {
                    let u = normalize_upload_url(s);
                    if is_allowed_upload_url(&u, allow_local_http) {
                        urls.push(u);
                    }
                } else if let Some(obj) = item.as_object() {
                    for k in ["url", "host", "uploadUrl"] {
                        if let Some(s) = obj.get(k).and_then(Value::as_str) {
                            let u = normalize_upload_url(s);
                            if is_allowed_upload_url(&u, allow_local_http) {
                                urls.push(u);
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    if urls.is_empty() {
        if let Some(data_obj) = env.get("data").and_then(Value::as_object) {
            for k in ["url", "uploadUrl", "host"] {
                if let Some(s) = data_obj.get(k).and_then(Value::as_str) {
                    let u = normalize_upload_url(s);
                    if is_allowed_upload_url(&u, allow_local_http) {
                        urls.push(u);
                    }
                }
            }
        }
    }
    urls
}

fn extract_uploaded_photo_id(env: &Value) -> Option<i64> {
    let data = env.get("data").unwrap_or(env);
    let nested = data.get("data");
    for source in [Some(data), nested, Some(env)].into_iter().flatten() {
        for key in ["sFileId", "photo_id"] {
            let val = json_i64(source.get(key));
            if val > 0 {
                return Some(val);
            }
        }
    }
    None
}

/// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/c3a.java:63-64, prr.java:117-121
pub fn extract_uploaded_video_id(env: &Value) -> Option<String> {
    let data = env.get("data").unwrap_or(env);
    let nested = data.get("data");
    for source in [Some(data), nested, Some(env)].into_iter().flatten() {
        for key in ["media_id", "videoId", "video_id", "sFileId"] {
            if let Some(val) = source.get(key) {
                match val {
                    Value::String(s) => {
                        let t = s.trim();
                        if !t.is_empty() && t != "0" {
                            return Some(t.to_owned());
                        }
                    }
                    Value::Number(n) => {
                        if let Some(id) = n
                            .as_i64()
                            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
                        {
                            if id > 0 {
                                return Some(id.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    None
}

fn resolve_chunk_size(pre_upload: &Value) -> usize {
    let sources = [Some(pre_upload), pre_upload.get("data")];
    for src in sources.into_iter().flatten() {
        for key in ["chunkSize", "chunk_size", "uploadChunkSize", "upload_chunk_size"] {
            let val = json_i64(src.get(key));
            if val > 0 {
                return (val as usize).clamp(256 * 1024, 8 * 1024 * 1024);
            }
        }
    }
    DEFAULT_UPLOAD_CHUNK_BYTES
}

/// Loại tệp media khi tải lên cuộc trò chuyện Mobile (`tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:3015-3025`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatUploadKind {
    Photo,
    File,
    Voice,
    Video,
}

/// Kết quả tải tệp media chat lên máy chủ Zalo
/// (`tham-khao/zolakit/Sources/ZolaKit/ZolaZCA.swift:1594-1686`,
/// `tham-khao/zolakit/Sources/ZolaKit/ZolaNativeMediaUpload.swift:5-112`).
#[derive(Debug, Clone)]
pub struct UploadedChatMedia {
    pub url: String,
    pub thumb_url: String,
    pub m4a_url: String,
    pub raw: Value,
}

fn has_path_extension(segment: &str) -> bool {
    segment
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
}

/// Bổ sung `/{file_name}` cho URL voice trên CDN `*.dlmd.me` hoặc `voice-*.zadn.vn`
/// khi đoạn đường dẫn cuối chưa có phần mở rộng
/// (`tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:2766-2799`).
pub fn normalize_voice_url(url: &str, file_name: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(mut parsed) = reqwest::Url::parse(trimmed) else {
        return trimmed.to_owned();
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let is_voice_cdn = host == "dlmd.me"
        || host.ends_with(".dlmd.me")
        || (host.starts_with("voice-") && (host == "zadn.vn" || host.ends_with(".zadn.vn")));
    if !is_voice_cdn {
        return trimmed.to_owned();
    }
    let current_path = parsed.path().to_owned();
    let base_path = current_path.trim_end_matches('/');
    let last_segment = base_path.rsplit('/').next().unwrap_or("");
    if has_path_extension(last_segment) {
        return trimmed.to_owned();
    }
    let raw_leaf = file_name
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    let sanitized_leaf: String = raw_leaf
        .chars()
        .filter(|&c| c != '/' && c != '?' && c != '#')
        .collect();
    let final_leaf = if sanitized_leaf.is_empty() {
        "voice.aac".to_owned()
    } else if !has_path_extension(&sanitized_leaf) {
        format!("{sanitized_leaf}.aac")
    } else {
        sanitized_leaf
    };
    let new_path = format!("{base_path}/{final_leaf}");
    parsed.set_path(&new_path);
    parsed.to_string()
}

fn is_video_asset_url(url: &str) -> bool {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    [".mp4", ".mov", ".m4v", ".webm", ".mkv", ".3gp"]
        .iter()
        .any(|ext| path.ends_with(ext))
}

fn pick_upload_url_where<F>(
    env: &Value,
    keys: &[&str],
    allow_local_http: bool,
    pred: F,
) -> Option<String>
where
    F: Fn(&str) -> bool,
{
    let data = env.get("data").unwrap_or(env);
    let nested = data.get("data");
    for key in keys {
        for source in [Some(data), nested, Some(env)].into_iter().flatten() {
            if let Some(raw) = source.get(*key).and_then(Value::as_str) {
                let normalized = normalize_upload_url(raw);
                if is_allowed_upload_url(&normalized, allow_local_http) && pred(&normalized) {
                    return Some(normalized);
                }
            }
        }
    }
    None
}

fn pick_upload_url(env: &Value, keys: &[&str], allow_local_http: bool) -> Option<String> {
    pick_upload_url_where(env, keys, allow_local_http, |_| true)
}

fn extract_uploaded_chat_media(
    env: &Value,
    kind: ChatUploadKind,
    allow_local_http: bool,
) -> Option<UploadedChatMedia> {
    match kind {
        // `tham-khao/zolakit/Sources/ZolaKit/ZolaZCA.swift:1594-1612`
        ChatUploadKind::Photo => {
            let url = pick_upload_url(
                env,
                &["hdUrl", "org", "normalUrl", "fileUrl", "url", "hd", "href"],
                allow_local_http,
            )?;
            let thumb_url = pick_upload_url(
                env,
                &["thumbUrl", "thumb", "smallUrl"],
                allow_local_http,
            )
            .unwrap_or_else(|| url.clone());
            Some(UploadedChatMedia {
                url,
                thumb_url,
                m4a_url: String::new(),
                raw: env.clone(),
            })
        }
        // `tham-khao/zolakit/Sources/ZolaKit/ZolaZCA.swift:1680-1686`
        ChatUploadKind::File => {
            let url = pick_upload_url(
                env,
                &["fileUrl", "normalUrl", "url", "org", "hdUrl", "hd", "href"],
                allow_local_http,
            )?;
            Some(UploadedChatMedia {
                url,
                thumb_url: String::new(),
                m4a_url: String::new(),
                raw: env.clone(),
            })
        }
        // `tham-khao/zolakit/Sources/ZolaKit/ZolaNativeMediaUpload.swift:89-112`
        ChatUploadKind::Voice => {
            let raw_url = pick_upload_url(
                env,
                &["normalUrl", "aac", "org", "fileUrl", "url", "m4aUrl", "m4a"],
                allow_local_http,
            )?;
            let url = normalize_voice_url(&raw_url, "voice.aac");
            let m4a_url = pick_upload_url(
                env,
                &["m4aUrl", "m4a", "aac", "normalUrl", "fileUrl", "url"],
                allow_local_http,
            )
            .map(|u| normalize_voice_url(&u, "voice.aac"))
            .unwrap_or_else(|| url.clone());
            Some(UploadedChatMedia {
                url,
                thumb_url: String::new(),
                m4a_url,
                raw: env.clone(),
            })
        }
        ChatUploadKind::Video => {
            let url = pick_upload_url(
                env,
                &["normalUrl", "fileUrl", "url", "hdUrl", "org", "hd", "href"],
                allow_local_http,
            )?;
            let thumb_url = pick_upload_url_where(
                env,
                &["thumbUrl", "thumb", "smallUrl"],
                allow_local_http,
                |u| !is_video_asset_url(u) && u != url.as_str(),
            )
            .unwrap_or_default();
            Some(UploadedChatMedia {
                url,
                thumb_url,
                m4a_url: String::new(),
                raw: env.clone(),
            })
        }
    }
}

fn ensure_session_not_expired(session: &MobileSession) -> Result<(), MobileError> {
    if session.is_expired() {
        return Err(MobileError::SessionExpired {
            code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
            message: session
                .expired_reason
                .clone()
                .unwrap_or_else(|| "Phiên Điện thoại đã hết hạn".into()),
        });
    }
    Ok(())
}

struct NativeUploadParams<'a> {
    data: &'a [u8],
    file_name: &'a str,
    upload_feature: u8,
    dest_id: i32,
    dest_type: u8,
    width: u32,
    height: u32,
    upload_config_override: Option<&'a str>,
    missing_urls_msg: &'a str,
    missing_result_msg: &'a str,
    exhausted_msg: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UploadTargets {
    list_urls: Vec<String>,
    chunk_size: Option<usize>,
}

impl UploadTargets {
    fn effective_chunk_size(&self, default_bytes: usize) -> usize {
        self.chunk_size
            .map(|s| s.clamp(256 * 1024, 8 * 1024 * 1024))
            .unwrap_or(default_bytes)
    }
}

/// Every upload queries `upload-config` fresh for that file (`cli_file_id`, `fileName`, `fileSize`)
/// and uploads to the returned `listUrls` without caching.
async fn native_http_upload<T, F>(
    client: &reqwest::Client,
    session: &MobileSession,
    params: NativeUploadParams<'_>,
    extract: F,
    runtime: Option<(&crate::mobile::MobileRuntime, u64)>,
) -> Result<T, MobileError>
where
    F: Fn(&Value, bool) -> Option<T>,
{
    #[cfg(test)]
    let default_upload_configs: &[&str] = &[];
    #[cfg(not(test))]
    let default_upload_configs: &[&str] = &[DEFAULT_UPLOAD_CONFIG_URL];
    native_http_upload_inner(
        client,
        session,
        params,
        default_upload_configs,
        runtime,
        extract,
    )
    .await
}

async fn fetch_upload_config_targets(
    client: &reqwest::Client,
    session: &MobileSession,
    params: &NativeUploadParams<'_>,
    cli_file_id: i32,
    config_candidates: &[String],
    allow_local_http: bool,
) -> Result<UploadTargets, MobileError> {
    let mut last_cfg_err: Option<MobileError> = None;
    for config_base in config_candidates {
        let sep = if config_base.contains('?') { '&' } else { '?' };
        let config_url = format!(
            "{config_base}{sep}clientType={}&clientVersion={}&uploadFeature={}&numOfFiles=0&subCmd=10&key={cli_file_id}&httpVer=1&destId={}&destType={}&fileSize={}&cliFileId={cli_file_id}&fileName={}&width={}&height={}",
            CLIENT_TYPE_IOS,
            CLIENT_VERSION_IOS,
            params.upload_feature,
            params.dest_id,
            params.dest_type,
            params.data.len(),
            form_encode(params.file_name),
            params.width,
            params.height,
        );

        let req_cfg = apply_session_box_headers(
            client
                .get(&config_url)
                .header("Accept", "*/*")
                .header("User-Agent", UA_UX_HTTP)
                .header("session_key", &session.session_key),
            session,
            &config_url,
        );
        let cfg_resp = match req_cfg.send().await {
            Ok(resp) => resp,
            Err(e) => {
                let is_timeout = e.is_timeout();
                let clean = e.without_url();
                last_cfg_err = Some(if is_timeout {
                    MobileError::Timeout(format!("upload-config timeout: {clean}"))
                } else {
                    MobileError::Transport(format!("upload-config request failed: {clean}"))
                });
                continue;
            }
        };
        let cfg_status = cfg_resp.status().as_u16();
        let cfg_raw = match cfg_resp.bytes().await {
            Ok(raw) => raw,
            Err(e) => {
                last_cfg_err = Some(MobileError::Transport(format!(
                    "upload-config read failed: {}",
                    e.without_url()
                )));
                continue;
            }
        };
        let cfg_env = unwrap_upload_envelope(&cfg_raw, &session.zcid);
        check_session_expired(&cfg_env, "upload-config")?;

        let cfg_code = if let Some(ec) = cfg_env.get("error_code") {
            json_i64(Some(ec)) as i32
        } else if (200..300).contains(&cfg_status) {
            0
        } else {
            cfg_status as i32
        };
        if cfg_code != 0 {
            if cfg_env.get("error_code").is_some() {
                let msg = cfg_env
                    .get("error_message")
                    .or_else(|| cfg_env.get("errMessage"))
                    .and_then(Value::as_str)
                    .unwrap_or("upload-config failed");
                return Err(MobileError::Server {
                    code: cfg_code,
                    message: msg.to_owned(),
                });
            }
            last_cfg_err = Some(MobileError::Transport(format!(
                "upload-config HTTP {cfg_status}"
            )));
            continue;
        }

        let list_urls = extract_pre_upload_urls(&cfg_env, allow_local_http);
        if list_urls.is_empty() {
            last_cfg_err = Some(MobileError::Transport(params.missing_urls_msg.into()));
            continue;
        }
        let chunk_size = Some(resolve_chunk_size(&cfg_env));
        return Ok(UploadTargets {
            list_urls,
            chunk_size,
        });
    }
    Err(last_cfg_err.unwrap_or_else(|| MobileError::Transport(params.missing_urls_msg.into())))
}

async fn execute_upload_to_targets<T, F>(
    client: &reqwest::Client,
    session: &MobileSession,
    params: &NativeUploadParams<'_>,
    cli_file_id: i32,
    list_urls: &[String],
    chunk_size: usize,
    allow_local_http: bool,
    extract: &F,
) -> Result<T, MobileError>
where
    F: Fn(&Value, bool) -> Option<T>,
{
    let file_crc = crc32_ieee(params.data);
    let stripped_zcid = session.zcid.strip_prefix("1_").unwrap_or(&session.zcid);
    let mut last_err: Option<MobileError> = None;
    let effective_chunk_size = chunk_size.clamp(256 * 1024, 8 * 1024 * 1024);

    for host in list_urls {
        if should_use_raw_upload(params.data.len()) {
            let mut req = client
                .post(host)
                .header("Content-Type", "raw")
                .header("Connection", "close")
                .header("session_key", &session.session_key)
                .header("v", "v2")
                .header("User-Agent", UA_UX_HTTP)
                .header("x-md-hv", format!("f=1; v={file_crc}"));
            if !stripped_zcid.is_empty() {
                req = req.header("zcid", stripped_zcid);
            }
            req = apply_session_box_headers(req, session, host);
            match req.body(params.data.to_vec()).send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    match resp.bytes().await {
                        Ok(raw) => {
                            let env = unwrap_upload_envelope(&raw, &session.zcid);
                            check_session_expired(&env, "upload/raw")?;
                            let ec = env
                                .get("error_code")
                                .or_else(|| env.get("data").and_then(|d| d.get("error_code")))
                                .map(|v| json_i64(Some(v)) as i32)
                                .unwrap_or(if (200..300).contains(&status) { 0 } else { status as i32 });
                            if ec == 0 && (200..300).contains(&status) {
                                if let Some(result) = extract(&env, allow_local_http) {
                                    return Ok(result);
                                }
                            }
                            let msg = env
                                .get("error_message")
                                .or_else(|| env.get("errMessage"))
                                .and_then(Value::as_str)
                                .unwrap_or(params.missing_result_msg);
                            last_err = Some(MobileError::Server {
                                code: if ec != 0 { ec } else { -1 },
                                message: msg.to_owned(),
                            });
                        }
                        Err(e) => {
                            last_err = Some(MobileError::Transport(format!(
                                "upload/raw read failed: {}",
                                e.without_url()
                            )));
                        }
                    }
                }
                Err(e) => {
                    let is_timeout = e.is_timeout();
                    let clean = e.without_url();
                    last_err = Some(if is_timeout {
                        MobileError::Timeout(format!("upload/raw timeout: {clean}"))
                    } else {
                        MobileError::Transport(format!("upload/raw request failed: {clean}"))
                    });
                }
            }
            continue;
        }

        // Chunked 2 MiB multipart upload (for files >= 2_097_152 bytes)
        let total_chunks = params.data.chunks(effective_chunk_size).len();
        let mut finished: Option<T> = None;
        let mut chunk_err: Option<MobileError> = None;

        for (idx, chunk) in params.data.chunks(effective_chunk_size).enumerate() {
            let chunk_id = idx + 1;
            let chunk_crc = crc32_ieee(chunk);
            let inner = json!({
                "api_key": session.api_key,
                "session_key": session.session_key,
                "client_type": CLIENT_TYPE_IOS,
                "client_version": CLIENT_VERSION_IOS,
                "client_file_id": cli_file_id,
                "total_chunk": total_chunks,
                "chunk_id": chunk_id,
                "crc": chunk_crc,
            });
            let enc_hex = encrypt_zcid_params(&inner, &session.zcid)?;
            let mut outer = BTreeMap::new();
            outer.insert("api_key".into(), session.api_key.clone());
            outer.insert("data".into(), enc_hex);
            outer.insert("encryptParams".into(), "1".into());
            let sig = make_signature(&outer, &session.api_secret);
            outer.insert("sig".into(), sig);
            let qs = form_encode_map(&outer);
            let sep = if host.contains('?') { '&' } else { '?' };
            let full_url = format!("{host}{sep}{qs}");

            let mut mp_body = Vec::with_capacity(chunk.len() + 256);
            mp_body.extend_from_slice(format!("--{CHUNK_BOUNDARY}\r\n").as_bytes());
            let safe_name: String = params
                .file_name
                .chars()
                .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n') && !c.is_control())
                .collect();
            let safe_name = if safe_name.trim().is_empty() {
                "file"
            } else {
                safe_name.trim()
            };
            mp_body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"file\"; filename=\"{safe_name}\"\r\n"
                )
                .as_bytes(),
            );
            mp_body.extend_from_slice(b"Content-Type: application/octet-stream\r\n");
            mp_body.extend_from_slice(format!("Content-Length: {}\r\n\r\n", chunk.len()).as_bytes());
            mp_body.extend_from_slice(chunk);
            mp_body.extend_from_slice(format!("\r\n--{CHUNK_BOUNDARY}--\r\n").as_bytes());

            let mut req = client
                .post(&full_url)
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={CHUNK_BOUNDARY}"),
                )
                .header("ApiVer", "2")
                .header("session_key", &session.session_key)
                .header("v", "v2")
                .header("User-Agent", UA_UX_HTTP)
                .header("x-md-hv", format!("f=1; v={file_crc}"));
            if !stripped_zcid.is_empty() {
                req = req.header("zcid", stripped_zcid);
            }
            req = apply_session_box_headers(req, session, &full_url);

            match req.body(mp_body).send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let raw = match resp.bytes().await {
                        Ok(b) => b,
                        Err(e) => {
                            chunk_err = Some(MobileError::Transport(format!(
                                "upload/chunk read failed: {}",
                                e.without_url()
                            )));
                            break;
                        }
                    };
                    let env = unwrap_upload_envelope(&raw, &session.zcid);
                    check_session_expired(&env, "upload/chunk")?;
                    let ec = env
                        .get("error_code")
                        .or_else(|| env.get("data").and_then(|d| d.get("error_code")))
                        .map(|v| json_i64(Some(v)) as i32)
                        .unwrap_or(if (200..300).contains(&status) { 0 } else { status as i32 });
                    if ec != 0 || !(200..300).contains(&status) {
                        let msg = env
                            .get("error_message")
                            .or_else(|| env.get("errMessage"))
                            .and_then(Value::as_str)
                            .unwrap_or("Chunk upload failed");
                        chunk_err = Some(MobileError::Server {
                            code: if ec != 0 { ec } else { status as i32 },
                            message: msg.to_owned(),
                        });
                        break;
                    }
                    if let Some(result) = extract(&env, allow_local_http) {
                        finished = Some(result);
                        break;
                    }
                }
                Err(e) => {
                    let is_timeout = e.is_timeout();
                    let clean = e.without_url();
                    chunk_err = Some(if is_timeout {
                        MobileError::Timeout(format!("upload/chunk timeout: {clean}"))
                    } else {
                        MobileError::Transport(format!("upload/chunk request failed: {clean}"))
                    });
                    break;
                }
            }
        }

        if let Some(result) = finished {
            return Ok(result);
        }
        if let Some(err) = chunk_err {
            last_err = Some(err);
        }
    }

    Err(last_err.unwrap_or_else(|| MobileError::Transport(params.exhausted_msg.into())))
}

async fn resolve_config_candidates_for_fetch(
    session: &MobileSession,
    default_upload_configs: &[&str],
    runtime: Option<(&crate::mobile::MobileRuntime, u64)>,
) -> Result<(Option<MobileSession>, Vec<String>, bool), MobileError> {
    let refreshed = match runtime {
        Some((rt, session_gen)) => Some(rt.ensure_service_map_ready(session_gen, session.clone()).await?),
        None => None,
    };
    let active_session = refreshed.as_ref().unwrap_or(session);
    ensure_session_not_expired(active_session)?;
    let raw_candidates = service_map::resolve_upload_config_candidates_with_defaults(
        active_session,
        default_upload_configs,
    );
    let allow_local_http =
        cfg!(test) && raw_candidates.iter().any(|u| u.starts_with("http://"));
    let mut config_candidates: Vec<String> = raw_candidates
        .into_iter()
        .filter(|u| !is_forbidden_web_host(u) && is_allowed_upload_url(u, allow_local_http))
        .collect();
    if cfg!(test)
        && allow_local_http
        && config_candidates
            .iter()
            .any(|u| service_map::is_loopback_http_url(u))
    {
        config_candidates
            .retain(|u| !u.starts_with("https://") || service_map::is_loopback_http_url(u));
    }
    Ok((refreshed, config_candidates, allow_local_http))
}

async fn native_http_upload_with_defaults<T, F>(
    client: &reqwest::Client,
    session: &MobileSession,
    params: NativeUploadParams<'_>,
    default_upload_configs: &[&str],
    extract: F,
) -> Result<T, MobileError>
where
    F: Fn(&Value, bool) -> Option<T>,
{
    native_http_upload_inner(
        client,
        session,
        params,
        default_upload_configs,
        None,
        extract,
    )
    .await
}

async fn native_http_upload_inner<T, F>(
    client: &reqwest::Client,
    session: &MobileSession,
    params: NativeUploadParams<'_>,
    default_upload_configs: &[&str],
    runtime: Option<(&crate::mobile::MobileRuntime, u64)>,
    extract: F,
) -> Result<T, MobileError>
where
    F: Fn(&Value, bool) -> Option<T>,
{
    ensure_session_not_expired(session)?;

    let cli_file_id = next_cli_file_id();

    let trimmed_override = params
        .upload_config_override
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(u) = trimmed_override {
        if is_forbidden_web_host(u) {
            return Err(MobileError::SafetyGate(
                "Chặn host Zalo Web cho upload_config".into(),
            ));
        }
        if !is_allowed_upload_url(u, true) {
            return Err(MobileError::SafetyGate(
                "URL upload_config không hợp lệ hoặc bị chặn".into(),
            ));
        }
        let cfg = fetch_upload_config_targets(
            client,
            session,
            &params,
            cli_file_id,
            &[u.to_owned()],
            true,
        )
        .await?;
        return execute_upload_to_targets(
            client,
            session,
            &params,
            cli_file_id,
            &cfg.list_urls,
            cfg.effective_chunk_size(DEFAULT_UPLOAD_CHUNK_BYTES),
            true,
            &extract,
        )
        .await;
    }

    let (refreshed, config_candidates, fetch_allow_local_http) =
        resolve_config_candidates_for_fetch(session, default_upload_configs, runtime).await?;
    if config_candidates.is_empty() {
        return Err(MobileError::SafetyGate(
            "URL upload_config không hợp lệ hoặc bị chặn".into(),
        ));
    }
    let active_session = refreshed.as_ref().unwrap_or(session);
    let targets = fetch_upload_config_targets(
        client,
        active_session,
        &params,
        cli_file_id,
        &config_candidates,
        fetch_allow_local_http,
    )
    .await?;
    execute_upload_to_targets(
        client,
        active_session,
        &params,
        cli_file_id,
        &targets.list_urls,
        targets.effective_chunk_size(DEFAULT_UPLOAD_CHUNK_BYTES),
        fetch_allow_local_http,
        &extract,
    )
    .await
}

pub async fn upload_timeline_photo(
    client: &reqwest::Client,
    session: &MobileSession,
    photo_bytes: &[u8],
    width: u32,
    height: u32,
    upload_config_override: Option<&str>,
    runtime: Option<(&crate::mobile::MobileRuntime, u64)>,
) -> Result<i64, MobileError> {
    if photo_bytes.is_empty() {
        return Err(MobileError::InvalidArgument("Ảnh tải lên đang trống".into()));
    }
    if photo_bytes.len() > MAX_TIMELINE_PHOTO_BYTES {
        return Err(MobileError::InvalidArgument(
            "Ảnh vượt quá giới hạn 15 MiB".into(),
        ));
    }
    match crate::zalo::image_size::format(photo_bytes) {
        Some("jpg" | "png" | "webp") => {}
        _ => {
            return Err(MobileError::InvalidArgument(
                "Định dạng ảnh không hợp lệ (chỉ hỗ trợ JPG, PNG, WebP)".into(),
            ));
        }
    }
    ensure_session_not_expired(session)?;

    let file_name = format!("{}.jpg", md5_hex(photo_bytes));
    native_http_upload(
        client,
        session,
        NativeUploadParams {
            data: photo_bytes,
            file_name: &file_name,
            upload_feature: 1,
            dest_id: 0,
            dest_type: 0,
            width,
            height,
            upload_config_override,
            missing_urls_msg: "Máy chủ không trả về danh sách URL tải ảnh (listUrls rỗng)",
            missing_result_msg: "Máy chủ chưa trả mã ảnh sau khi tải lên",
            exhausted_msg: "Không tải được ảnh lên máy chủ",
        },
        |env, _| extract_uploaded_photo_id(env),
        runtime,
    )
    .await
}

/// Tải video Nhật ký lên qua Pure-HTTP Native iOS (`uploadFeature = 3`, trả `media_id` / `videoId`)
/// (`tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:3021-3024`,
/// `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/c3a.java:63-64`).
pub async fn upload_timeline_video(
    client: &reqwest::Client,
    session: &MobileSession,
    video_bytes: &[u8],
    ext: &str,
    width: u32,
    height: u32,
    upload_config_override: Option<&str>,
    runtime: Option<(&crate::mobile::MobileRuntime, u64)>,
) -> Result<String, MobileError> {
    if video_bytes.is_empty() {
        return Err(MobileError::InvalidArgument("Video tải lên đang trống".into()));
    }
    if video_bytes.len() > MAX_TIMELINE_VIDEO_BYTES {
        return Err(MobileError::InvalidArgument(
            "Video vượt quá giới hạn 100 MiB".into(),
        ));
    }
    let clean_ext = match ext.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
        "" | "mp4" => "mp4",
        "mov" => "mov",
        "webm" => "webm",
        _ => {
            return Err(MobileError::InvalidArgument(
                "Định dạng video không hợp lệ (chỉ hỗ trợ mp4, mov, webm)".into(),
            ));
        }
    };
    ensure_session_not_expired(session)?;

    let file_name = format!("{}.{}", md5_hex(video_bytes), clean_ext);
    native_http_upload(
        client,
        session,
        NativeUploadParams {
            data: video_bytes,
            file_name: &file_name,
            upload_feature: 3,
            dest_id: 0,
            dest_type: 0,
            width,
            height,
            upload_config_override,
            missing_urls_msg: "Máy chủ không trả về danh sách URL tải lên (listUrls rỗng)",
            missing_result_msg: "Máy chủ chưa trả mã video sau khi tải lên",
            exhausted_msg: "Không tải được tệp lên máy chủ",
        },
        |env, _| extract_uploaded_video_id(env),
        runtime,
    )
    .await
}

/// Tải ảnh, tệp hoặc thoại chat lên qua Pure-HTTP Native iOS
/// (`tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:2992-3451`).
pub async fn upload_chat_media(
    client: &reqwest::Client,
    session: &MobileSession,
    data: &[u8],
    file_name: &str,
    dest_id: i64,
    is_group: bool,
    kind: ChatUploadKind,
    width: u32,
    height: u32,
    upload_config_override: Option<&str>,
    runtime: Option<(&crate::mobile::MobileRuntime, u64)>,
) -> Result<UploadedChatMedia, MobileError> {
    if data.is_empty() {
        return Err(MobileError::InvalidArgument("Tệp tải lên đang trống".into()));
    }
    ensure_session_not_expired(session)?;
    if session.session_key.trim().is_empty() {
        return Err(MobileError::InvalidArgument("session_key đang trống".into()));
    }

    // `tham-khao/zolakit/Sources/ZolaKit/ZolaClient.swift:3013-3025`
    let upload_feature: u8 = match kind {
        ChatUploadKind::Photo if is_group => 4,
        ChatUploadKind::Photo => 0,
        ChatUploadKind::File | ChatUploadKind::Voice | ChatUploadKind::Video => 2,
    };
    let dest_type: u8 = if is_group { 6 } else { 3 };
    let dest_id32 = dest_id as i32;

    let trimmed_name = file_name.trim();
    let canonical_name = if trimmed_name.is_empty() {
        let default_ext = match kind {
            ChatUploadKind::Photo => crate::zalo::image_size::format(data).unwrap_or("jpg"),
            ChatUploadKind::Voice => "aac",
            ChatUploadKind::File => "dat",
            ChatUploadKind::Video => "mp4",
        };
        format!("{}.{default_ext}", md5_hex(data))
    } else {
        trimmed_name.to_owned()
    };

    native_http_upload(
        client,
        session,
        NativeUploadParams {
            data,
            file_name: &canonical_name,
            upload_feature,
            dest_id: dest_id32,
            dest_type,
            width,
            height,
            upload_config_override,
            missing_urls_msg: "Máy chủ không trả về đường dẫn tải lên (listUrls rỗng)",
            missing_result_msg: "Máy chủ chưa trả URL tệp sau khi tải lên",
            exhausted_msg: "Không tải được tệp lên máy chủ iOS Native",
        },
        |env, allow_local_http| extract_uploaded_chat_media(env, kind, allow_local_http),
        runtime,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use axum::{
        Json, Router,
        body::Bytes,
        extract::State,
        http::{HeaderMap, Uri},
        routing::{get, post},
    };
    use tokio::net::TcpListener;

    #[derive(Default)]
    struct MockUploadState {
        mode: String,
        base_url: String,
        config_query: BTreeMap<String, String>,
        raw_headers: BTreeMap<String, String>,
        raw_len: usize,
        config_hits: usize,
        upload_hits: usize,
        custom_list_urls: Option<Vec<String>>,
    }

    async fn spawn_mock_upload_server(
        mode: &str,
    ) -> (String, Arc<Mutex<MockUploadState>>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(Mutex::new(MockUploadState {
            mode: mode.to_owned(),
            ..Default::default()
        }));

        async fn handle_config(
            State(st): State<Arc<Mutex<MockUploadState>>>,
            uri: Uri,
        ) -> Json<Value> {
            let q: BTreeMap<String, String> = uri
                .query()
                .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let (mode, base_url, custom_list_urls) = {
                let mut g = st.lock().unwrap();
                g.config_hits += 1;
                g.config_query = q;
                (g.mode.clone(), g.base_url.clone(), g.custom_list_urls.clone())
            };
            if mode == "expired_102" {
                return Json(json!({ "error_code": 102, "error_message": "Session expired" }));
            }
            let list_urls = custom_list_urls.unwrap_or_else(|| vec![format!("{base_url}/upload")]);
            Json(json!({
                "error_code": 0,
                "data": {
                    "listUrls": list_urls
                }
            }))
        }

        async fn handle_upload(
            State(st): State<Arc<Mutex<MockUploadState>>>,
            headers: HeaderMap,
            body: Bytes,
        ) -> Json<Value> {
            let mode = {
                let mut g = st.lock().unwrap();
                g.upload_hits += 1;
                g.raw_len = body.len();
                for (k, v) in &headers {
                    if let Ok(vs) = v.to_str() {
                        g.raw_headers.insert(k.as_str().to_ascii_lowercase(), vs.to_owned());
                    }
                }
                g.mode.clone()
            };
            if mode == "photo_id_fallback" {
                Json(json!({ "error_code": 0, "data": { "photo_id": 42_000_007_i64 } }))
            } else if mode == "video_media_id" {
                Json(json!({ "error_code": 0, "data": { "media_id": "vid_media_9876" } }))
            } else {
                Json(json!({ "error_code": 0, "data": { "sFileId": "50000000001", "photo_id": 7 } }))
            }
        }

        let app = Router::new()
            .route("/upload-config", get(handle_config))
            .route("/upload", post(handle_upload))
            .with_state(Arc::clone(&state));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        state.lock().unwrap().base_url = base_url.clone();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (base_url, state, handle)
    }

    fn test_session() -> MobileSession {
        let mut session = MobileSession {
            uid: 100_000_101,
            session_key: "sk_test_123".into(),
            crypt_key: vec![0x11; 16],
            zcid: "1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: "Test".into(),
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
            feed_reactions_json: None,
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

    #[tokio::test]
    async fn raw_upload_sends_exact_params_headers_and_parses_sfileid() {
        let (base_url, st, server) = spawn_mock_upload_server("sfileid").await;
        let client = reqwest::Client::new();
        let session = test_session();
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
        let cfg_url = format!("{base_url}/upload-config");

        let pid = upload_timeline_photo(&client, &session, jpeg, 720, 720, Some(&cfg_url), None)
            .await
            .unwrap();
        assert_eq!(pid, 50_000_000_001);

        let g = st.lock().unwrap();
        assert_eq!(g.config_query.get("clientType").map(String::as_str), Some("2"));
        assert_eq!(g.config_query.get("clientVersion").map(String::as_str), Some("261002802"));
        assert_eq!(g.config_query.get("uploadFeature").map(String::as_str), Some("1"));
        assert_eq!(g.config_query.get("subCmd").map(String::as_str), Some("10"));
        assert_eq!(g.config_query.get("destId").map(String::as_str), Some("0"));
        assert_eq!(g.config_query.get("destType").map(String::as_str), Some("0"));
        assert_eq!(g.config_query.get("width").map(String::as_str), Some("720"));
        assert_eq!(g.config_query.get("height").map(String::as_str), Some("720"));
        assert!(g.config_query.get("fileName").is_some_and(|n| n.ends_with(".jpg")));

        assert_eq!(g.raw_len, jpeg.len());
        assert_eq!(g.raw_headers.get("content-type").map(String::as_str), Some("raw"));
        assert_eq!(g.raw_headers.get("v").map(String::as_str), Some("v2"));
        assert_eq!(g.raw_headers.get("session_key").map(String::as_str), Some("sk_test_123"));
        assert_eq!(g.raw_headers.get("znw-ss-name").map(String::as_str), Some("sb_name"));
        assert_eq!(g.raw_headers.get("znw-ss-value").map(String::as_str), Some("sb_val"));
        let expected_crc = format!("f=1; v={}", crc32_ieee(jpeg));
        assert_eq!(g.raw_headers.get("x-md-hv"), Some(&expected_crc));
        server.abort();
    }

    #[tokio::test]
    async fn upload_handles_photo_id_fallback_and_102_expiry() {
        let (base_url, _st, server) = spawn_mock_upload_server("photo_id_fallback").await;
        let client = reqwest::Client::new();
        let session = test_session();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        let cfg_url = format!("{base_url}/upload-config");
        let pid = upload_timeline_photo(&client, &session, png, 100, 100, Some(&cfg_url), None)
            .await
            .unwrap();
        assert_eq!(pid, 42_000_007);
        server.abort();

        let (base_url2, _st2, server2) = spawn_mock_upload_server("expired_102").await;
        let cfg_url2 = format!("{base_url2}/upload-config");
        let err = upload_timeline_photo(&client, &session, png, 100, 100, Some(&cfg_url2), None)
            .await
            .unwrap_err();
        assert!(matches!(err, MobileError::SessionExpired { code: 102, .. }));
        server2.abort();
    }

    #[derive(Default)]
    struct ChatMockState {
        base_url: String,
        config_queries: Vec<BTreeMap<String, String>>,
        raw_headers: Vec<BTreeMap<String, String>>,
        raw_lens: Vec<usize>,
        next_response: Option<Value>,
    }

    async fn spawn_fake_zalo_chat_upload(
        response_payload: Value,
    ) -> (
        crate::test_support::FakeZalo,
        Arc<Mutex<ChatMockState>>,
        String,
    ) {
        let state = Arc::new(Mutex::new(ChatMockState {
            next_response: Some(response_payload),
            ..Default::default()
        }));

        async fn handle_config(
            State(st): State<Arc<Mutex<ChatMockState>>>,
            uri: Uri,
        ) -> Json<Value> {
            let q: BTreeMap<String, String> = uri
                .query()
                .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let base_url = {
                let mut g = st.lock().unwrap();
                g.config_queries.push(q);
                g.base_url.clone()
            };
            Json(json!({
                "error_code": 0,
                "data": {
                    "listUrls": [format!("{base_url}/upload")]
                }
            }))
        }

        async fn handle_upload(
            State(st): State<Arc<Mutex<ChatMockState>>>,
            headers: HeaderMap,
            body: Bytes,
        ) -> Json<Value> {
            let payload = {
                let mut g = st.lock().unwrap();
                g.raw_lens.push(body.len());
                let mut hmap = BTreeMap::new();
                for (k, v) in &headers {
                    if let Ok(vs) = v.to_str() {
                        hmap.insert(k.as_str().to_ascii_lowercase(), vs.to_owned());
                    }
                }
                g.raw_headers.push(hmap);
                g.next_response.clone().unwrap_or_else(|| json!({}))
            };
            Json(payload)
        }

        let app = Router::new()
            .route("/upload-config", get(handle_config))
            .route("/upload", post(handle_upload))
            .with_state(Arc::clone(&state));
        let fake = crate::test_support::FakeZalo::spawn(app).await;
        let base_url = format!("http://{}", fake.addr);
        state.lock().unwrap().base_url = base_url.clone();
        let cfg_url = format!("{base_url}/upload-config");
        (fake, state, cfg_url)
    }

    #[tokio::test]
    async fn chat_media_photo_1to1_and_group_features_and_urls() {
        let (_fake1, st1, cfg_url1) = spawn_fake_zalo_chat_upload(json!({
            "error_code": 0,
            "data": {
                "hdUrl": "https://photo-1.zdn.vn/hd.jpg",
                "normalUrl": "https://photo-1.zdn.vn/normal.jpg",
                "thumbUrl": "https://photo-1.zdn.vn/thumb.jpg"
            }
        }))
        .await;
        let client = reqwest::Client::new();
        let session = test_session();
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";

        let up1 = upload_chat_media(
            &client,
            &session,
            jpeg,
            "photo.jpg",
            123_456,
            false,
            ChatUploadKind::Photo,
            800,
            600,
            Some(&cfg_url1),
            None,
        )
        .await
        .unwrap();
        assert_eq!(up1.url, "https://photo-1.zdn.vn/hd.jpg");
        assert_eq!(up1.thumb_url, "https://photo-1.zdn.vn/thumb.jpg");
        assert_eq!(up1.m4a_url, "");
        {
            let g = st1.lock().unwrap();
            let q = &g.config_queries[0];
            assert_eq!(q.get("uploadFeature").map(String::as_str), Some("0"));
            assert_eq!(q.get("destType").map(String::as_str), Some("3"));
            assert_eq!(q.get("destId").map(String::as_str), Some("123456"));
            assert_eq!(q.get("width").map(String::as_str), Some("800"));
            assert_eq!(q.get("height").map(String::as_str), Some("600"));
            assert_eq!(q.get("fileName").map(String::as_str), Some("photo.jpg"));
            assert_eq!(g.raw_lens[0], jpeg.len());
            assert_eq!(
                g.raw_headers[0].get("content-type").map(String::as_str),
                Some("raw")
            );
        }

        let (_fake2, st2, cfg_url2) = spawn_fake_zalo_chat_upload(json!({
            "error_code": 0,
            "data": {
                "org": "https://photo-2.zdn.vn/org.png",
                "smallUrl": "https://photo-2.zdn.vn/small.png"
            }
        }))
        .await;
        let up2 = upload_chat_media(
            &client,
            &session,
            jpeg,
            "group.png",
            987_654,
            true,
            ChatUploadKind::Photo,
            1024,
            768,
            Some(&cfg_url2),
            None,
        )
        .await
        .unwrap();
        assert_eq!(up2.url, "https://photo-2.zdn.vn/org.png");
        assert_eq!(up2.thumb_url, "https://photo-2.zdn.vn/small.png");
        {
            let g = st2.lock().unwrap();
            let q = &g.config_queries[0];
            assert_eq!(q.get("uploadFeature").map(String::as_str), Some("4"));
            assert_eq!(q.get("destType").map(String::as_str), Some("6"));
            assert_eq!(q.get("destId").map(String::as_str), Some("987654"));
        }
    }

    #[tokio::test]
    async fn chat_media_file_and_voice_features_and_url_extraction() {
        let (_fake1, st1, cfg_url1) = spawn_fake_zalo_chat_upload(json!({
            "error_code": 0,
            "data": {
                "fileUrl": "https://f24-zpc.zdn.vn/doc/report.pdf",
                "normalUrl": "https://f24-zpc.zdn.vn/doc/fallback.pdf"
            }
        }))
        .await;
        let client = reqwest::Client::new();
        let session = test_session();
        let doc = b"%PDF-1.4 mock document bytes";

        let file_up = upload_chat_media(
            &client,
            &session,
            doc,
            "report.pdf",
            555_001,
            false,
            ChatUploadKind::File,
            0,
            0,
            Some(&cfg_url1),
            None,
        )
        .await
        .unwrap();
        assert_eq!(file_up.url, "https://f24-zpc.zdn.vn/doc/report.pdf");
        assert_eq!(file_up.thumb_url, "");
        assert_eq!(file_up.m4a_url, "");
        {
            let g = st1.lock().unwrap();
            let q = &g.config_queries[0];
            assert_eq!(q.get("uploadFeature").map(String::as_str), Some("2"));
            assert_eq!(q.get("destType").map(String::as_str), Some("3"));
            assert_eq!(q.get("destId").map(String::as_str), Some("555001"));
            assert_eq!(g.raw_lens[0], doc.len());
        }

        let (_fake2, st2, cfg_url2) = spawn_fake_zalo_chat_upload(json!({
            "error_code": 0,
            "data": {
                "normalUrl": "https://voice-1.zadn.vn/abc123?t=1",
                "m4aUrl": "https://f1.dlmd.me/xyz789"
            }
        }))
        .await;
        let aac = b"\xff\xf1\x50\x80\x02\x00\xfc\x01\x02\x03";
        let voice_up = upload_chat_media(
            &client,
            &session,
            aac,
            "note.aac",
            777_002,
            true,
            ChatUploadKind::Voice,
            0,
            0,
            Some(&cfg_url2),
            None,
        )
        .await
        .unwrap();
        assert_eq!(voice_up.url, "https://voice-1.zadn.vn/abc123/voice.aac?t=1");
        assert_eq!(voice_up.m4a_url, "https://f1.dlmd.me/xyz789/voice.aac");
        assert_eq!(voice_up.thumb_url, "");
        {
            let g = st2.lock().unwrap();
            let q = &g.config_queries[0];
            assert_eq!(q.get("uploadFeature").map(String::as_str), Some("2"));
            assert_eq!(q.get("destType").map(String::as_str), Some("6"));
            assert_eq!(q.get("destId").map(String::as_str), Some("777002"));
            assert_eq!(g.raw_lens[0], aac.len());
            let expected_crc = format!("f=1; v={}", crc32_ieee(aac));
            assert_eq!(g.raw_headers[0].get("x-md-hv"), Some(&expected_crc));
        }
    }

    #[test]
    fn normalize_voice_url_handles_cdn_hosts_and_existing_extensions() {
        assert_eq!(
            normalize_voice_url("https://voice-1.zadn.vn/abc123", "voice.aac"),
            "https://voice-1.zadn.vn/abc123/voice.aac"
        );
        assert_eq!(
            normalize_voice_url("https://voice-99.zadn.vn/path/item?sig=1#frag", "voice.aac"),
            "https://voice-99.zadn.vn/path/item/voice.aac?sig=1#frag"
        );
        assert_eq!(
            normalize_voice_url("https://f1.dlmd.me/abc123", "voice.aac"),
            "https://f1.dlmd.me/abc123/voice.aac"
        );
        assert_eq!(
            normalize_voice_url("https://f1.dlmd.me/abc123/already.aac", "voice.aac"),
            "https://f1.dlmd.me/abc123/already.aac"
        );
        assert_eq!(
            normalize_voice_url("https://voice-1.zadn.vn/abc123/already.m4a?k=v", "voice.aac"),
            "https://voice-1.zadn.vn/abc123/already.m4a?k=v"
        );
        assert_eq!(
            normalize_voice_url("https://voice.talk.zing.vn/abc123", "voice.aac"),
            "https://voice.talk.zing.vn/abc123"
        );
    }

    #[tokio::test]
    async fn video_upload_sends_feature_3_and_parses_media_id() {
        let (base_url, st, server) = spawn_mock_upload_server("video_media_id").await;
        let client = reqwest::Client::new();
        let session = test_session();
        let fake_mp4 = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        let cfg_url = format!("{base_url}/upload-config");

        let media_id = upload_timeline_video(&client, &session, fake_mp4, "mp4", 720, 1280, Some(&cfg_url), None)
            .await
            .unwrap();
        assert_eq!(media_id, "vid_media_9876");

        let g = st.lock().unwrap();
        assert_eq!(g.config_query.get("uploadFeature").map(String::as_str), Some("3"));
        assert_eq!(g.config_query.get("subCmd").map(String::as_str), Some("10"));
        assert_eq!(g.config_query.get("destId").map(String::as_str), Some("0"));
        assert_eq!(g.config_query.get("destType").map(String::as_str), Some("0"));
        assert!(g.config_query.get("fileName").is_some_and(|n| n.ends_with(".mp4")));
        assert_eq!(g.raw_len, fake_mp4.len());
        server.abort();
    }

    #[tokio::test]
    async fn chat_media_video_feature_2_dest_types_and_thumb_filtering() {
        let (_fake1, st1, cfg_url1) = spawn_fake_zalo_chat_upload(json!({
            "error_code": 0,
            "data": {
                "normalUrl": "https://video-1.zdn.vn/clip.mp4",
                "thumbUrl": "https://video-1.zdn.vn/clip.mp4?token=1#frag"
            }
        }))
        .await;
        let client = reqwest::Client::new();
        let session = test_session();
        let fake_mp4 = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";

        let vid1 = upload_chat_media(
            &client,
            &session,
            fake_mp4,
            "",
            111_222,
            false,
            ChatUploadKind::Video,
            720,
            1280,
            Some(&cfg_url1),
            None,
        )
        .await
        .unwrap();
        assert_eq!(vid1.url, "https://video-1.zdn.vn/clip.mp4");
        assert_eq!(vid1.thumb_url, "");
        assert_eq!(vid1.m4a_url, "");
        {
            let g = st1.lock().unwrap();
            let q = &g.config_queries[0];
            assert_eq!(q.get("uploadFeature").map(String::as_str), Some("2"));
            assert_eq!(q.get("destType").map(String::as_str), Some("3"));
            assert_eq!(q.get("destId").map(String::as_str), Some("111222"));
            assert!(q.get("fileName").is_some_and(|n| n.ends_with(".mp4")));
        }

        let (_fake2, st2, cfg_url2) = spawn_fake_zalo_chat_upload(json!({
            "error_code": 0,
            "data": {
                "fileUrl": "https://video-2.zdn.vn/group.mp4",
                "thumbUrl": "https://video-2.zdn.vn/poster.jpg"
            }
        }))
        .await;
        let vid2 = upload_chat_media(
            &client,
            &session,
            fake_mp4,
            "clip.mp4",
            333_444,
            true,
            ChatUploadKind::Video,
            1280,
            720,
            Some(&cfg_url2),
            None,
        )
        .await
        .unwrap();
        assert_eq!(vid2.url, "https://video-2.zdn.vn/group.mp4");
        assert_eq!(vid2.thumb_url, "https://video-2.zdn.vn/poster.jpg");
        {
            let g = st2.lock().unwrap();
            let q = &g.config_queries[0];
            assert_eq!(q.get("uploadFeature").map(String::as_str), Some("2"));
            assert_eq!(q.get("destType").map(String::as_str), Some("6"));
            assert_eq!(q.get("destId").map(String::as_str), Some("333444"));
            assert_eq!(q.get("fileName").map(String::as_str), Some("clip.mp4"));
        }

        let same_url = extract_uploaded_chat_media(
            &json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://video-3.zdn.vn/stream/abc",
                    "thumbUrl": "https://video-3.zdn.vn/stream/abc"
                }
            }),
            ChatUploadKind::Video,
            false,
        )
        .unwrap();
        assert_eq!(same_url.url, "https://video-3.zdn.vn/stream/abc");
        assert_eq!(same_url.thumb_url, "");
    }

    #[tokio::test]
    async fn upload_uses_service_map_table_before_default() {
        let (table_base, table_st, table_srv) = spawn_mock_upload_server("sfileid").await;
        let (default_base, default_st, default_srv) =
            spawn_mock_upload_server("photo_id_fallback").await;
        let table_cfg_url = format!("{table_base}/upload-config");
        let default_cfg_url = format!("{default_base}/upload-config");

        let mut session = test_session();
        session
            .service_host_lists
            .insert("upload_config".into(), vec![table_cfg_url]);

        let client = reqwest::Client::new();
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
        let pid = native_http_upload_with_defaults(
            &client,
            &session,
            NativeUploadParams {
                data: jpeg,
                file_name: "table.jpg",
                upload_feature: 1,
                dest_id: 0,
                dest_type: 0,
                width: 720,
                height: 720,
                upload_config_override: None,
                missing_urls_msg: "missing urls",
                missing_result_msg: "missing result",
                exhausted_msg: "exhausted",
            },
            &[&default_cfg_url],
            |env, _| extract_uploaded_photo_id(env),
        )
        .await
        .unwrap();

        assert_eq!(pid, 50_000_000_001);
        assert_eq!(table_st.lock().unwrap().config_hits, 1);
        assert_eq!(default_st.lock().unwrap().config_hits, 0);
        table_srv.abort();
        default_srv.abort();
    }

    #[tokio::test]
    async fn upload_failover_when_first_host_resolves_to_sinkhole() {
        use std::{
            collections::HashMap,
            net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
        };
        use reqwest::dns::{Addrs, Name, Resolve, Resolving};

        struct TestSinkholeDns {
            records: HashMap<String, Vec<SocketAddr>>,
        }

        impl Resolve for TestSinkholeDns {
            fn resolve(&self, name: Name) -> Resolving {
                let host = name.as_str().to_ascii_lowercase();
                let addrs = self.records.get(&host).cloned().unwrap_or_default();
                Box::pin(async move {
                    let valid = service_map::filter_non_sinkhole_addrs(&host, addrs)?;
                    Ok(Box::new(valid.into_iter()) as Addrs)
                })
            }
        }

        let (base_url, st, server) = spawn_mock_upload_server("sfileid").await;
        let port = reqwest::Url::parse(&base_url).unwrap().port().unwrap();

        let mut records = HashMap::new();
        records.insert(
            "blocked.zing.vn".to_owned(),
            vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port),
                SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port),
            ],
        );
        records.insert(
            "a-photo-stal-30.zdn.vn".to_owned(),
            vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)],
        );

        let client = reqwest::Client::builder()
            .dns_resolver(Arc::new(TestSinkholeDns { records }))
            .build()
            .unwrap();
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";

        // (a) Failover across upload_config host candidates when first host resolves to sinkhole
        let mut session_a = test_session();
        session_a.service_host_lists.insert(
            "upload_config".into(),
            vec![
                format!("http://blocked.zing.vn:{port}/upload-config"),
                format!("http://a-photo-stal-30.zdn.vn:{port}/upload-config"),
            ],
        );
        let pid_a = native_http_upload_with_defaults(
            &client,
            &session_a,
            NativeUploadParams {
                data: jpeg,
                file_name: "a.jpg",
                upload_feature: 1,
                dest_id: 0,
                dest_type: 0,
                width: 720,
                height: 720,
                upload_config_override: None,
                missing_urls_msg: "missing urls",
                missing_result_msg: "missing result",
                exhausted_msg: "exhausted",
            },
            &["http://127.0.0.1:1/unreachable-default"],
            |env, _| extract_uploaded_photo_id(env),
        )
        .await
        .unwrap();
        assert_eq!(pid_a, 50_000_000_001);
        assert_eq!(st.lock().unwrap().config_hits, 1);
        assert_eq!(st.lock().unwrap().upload_hits, 1);

        // (b) Failover across listUrls returned by upload-config when first upload host is sinkholed
        st.lock().unwrap().custom_list_urls = Some(vec![
            format!("http://blocked.zing.vn:{port}/upload"),
            format!("http://a-photo-stal-30.zdn.vn:{port}/upload"),
        ]);
        let mut session_b = test_session();
        session_b.service_host_lists.insert(
            "upload_config".into(),
            vec![format!("http://a-photo-stal-30.zdn.vn:{port}/upload-config")],
        );
        let pid_b = native_http_upload_with_defaults(
            &client,
            &session_b,
            NativeUploadParams {
                data: jpeg,
                file_name: "b.jpg",
                upload_feature: 1,
                dest_id: 0,
                dest_type: 0,
                width: 720,
                height: 720,
                upload_config_override: None,
                missing_urls_msg: "missing urls",
                missing_result_msg: "missing result",
                exhausted_msg: "exhausted",
            },
            &["http://127.0.0.1:1/unreachable-default"],
            |env, _| extract_uploaded_photo_id(env),
        )
        .await
        .unwrap();
        assert_eq!(pid_b, 50_000_000_001);
        assert_eq!(st.lock().unwrap().config_hits, 2);
        assert_eq!(st.lock().unwrap().upload_hits, 2);
        server.abort();
    }

    #[tokio::test]
    async fn upload_falls_back_to_default_when_service_table_empty() {
        let empty_session = test_session();
        assert_eq!(
            service_map::resolve_upload_config_candidates(&empty_session),
            vec![DEFAULT_UPLOAD_CONFIG_URL.to_owned()]
        );

        let (default_base, default_st, default_srv) =
            spawn_mock_upload_server("photo_id_fallback").await;
        let default_cfg_url = format!("{default_base}/upload-config");
        let client = reqwest::Client::new();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

        let pid = native_http_upload_with_defaults(
            &client,
            &empty_session,
            NativeUploadParams {
                data: png,
                file_name: "fallback.png",
                upload_feature: 1,
                dest_id: 0,
                dest_type: 0,
                width: 100,
                height: 100,
                upload_config_override: None,
                missing_urls_msg: "missing urls",
                missing_result_msg: "missing result",
                exhausted_msg: "exhausted",
            },
            &[&default_cfg_url],
            |env, _| extract_uploaded_photo_id(env),
        )
        .await
        .unwrap();

        assert_eq!(pid, 42_000_007);
        assert_eq!(default_st.lock().unwrap().config_hits, 1);
        assert_eq!(default_st.lock().unwrap().upload_hits, 1);
        default_srv.abort();
    }

    #[tokio::test]
    async fn upload_session_expired_during_service_map_sync_skips_config_get_and_post() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use axum::http::StatusCode;
        use crate::mobile::{
            MobileRuntime,
            session::{MobileDeviceIdentity, MobileSessionStore, MobileStateFile},
        };
        use crate::test_support::Fixture;

        struct ExpirySyncState {
            settings_hits: AtomicUsize,
            config_hits: AtomicUsize,
            upload_hits: AtomicUsize,
        }

        async fn handle_settings(State(st): State<Arc<ExpirySyncState>>) -> Json<Value> {
            st.settings_hits.fetch_add(1, Ordering::Relaxed);
            Json(json!({
                "error_code": ERR_SESSION_EXPIRED,
                "error_message": "session expired during service map sync"
            }))
        }

        async fn handle_config(State(st): State<Arc<ExpirySyncState>>) -> StatusCode {
            st.config_hits.fetch_add(1, Ordering::Relaxed);
            StatusCode::INTERNAL_SERVER_ERROR
        }

        async fn handle_stale_upload(State(st): State<Arc<ExpirySyncState>>) -> Json<Value> {
            st.upload_hits.fetch_add(1, Ordering::Relaxed);
            Json(json!({ "error_code": 0, "data": { "sFileId": "50000000099" } }))
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let st = Arc::new(ExpirySyncState {
            settings_hits: AtomicUsize::new(0),
            config_hits: AtomicUsize::new(0),
            upload_hits: AtomicUsize::new(0),
        });
        let app = Router::new()
            .route("/api/settings/getListZaloSettings", post(handle_settings))
            .route("/upload-config", get(handle_config))
            .route("/stale-upload", post(handle_stale_upload))
            .with_state(Arc::clone(&st));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let mut sess = test_session();
        sess.zcid = dev.zcid.clone();
        sess.service_map_synced_at_ms = 0;
        sess.service_hosts
            .insert("register_talk_m_s".into(), format!("http://127.0.0.1:{port}"));
        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev),
                session: Some(sess),
                updated_at_ms: now_ms,
            })
            .unwrap();

        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            Arc::new(crate::events::EventHub::default()),
            None,
        );

        let client = reqwest::Client::new();
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
        let cfg_url = format!("http://127.0.0.1:{port}/upload-config");
        let (session_gen, loaded_session) = rt.session_with_gen().unwrap();
        let params = NativeUploadParams {
            data: jpeg,
            file_name: "test.jpg",
            upload_feature: 1,
            dest_id: 0,
            dest_type: 0,
            width: 720,
            height: 720,
            upload_config_override: None,
            missing_urls_msg: "missing urls",
            missing_result_msg: "missing result",
            exhausted_msg: "exhausted",
        };

        let err = native_http_upload_inner(
            &client,
            &loaded_session,
            params,
            &[cfg_url.as_str()],
            Some((&rt, session_gen)),
            |env, _| extract_uploaded_photo_id(env),
        )
        .await
        .unwrap_err();

        assert!(matches!(
            err,
            MobileError::SessionExpired {
                code: ERR_SESSION_EXPIRED,
                ..
            }
        ));
        assert!(rt.session_with_gen().unwrap().1.is_expired());
        assert_eq!(st.settings_hits.load(Ordering::Relaxed), 1);
        assert_eq!(st.config_hits.load(Ordering::Relaxed), 0);
        assert_eq!(st.upload_hits.load(Ordering::Relaxed), 0);

        drop(rt);
        server.abort();
    }

    #[tokio::test]
    async fn upload_aborts_before_config_and_post_when_session_logs_out_during_service_map_sync() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use axum::http::StatusCode;
        use tokio::sync::Notify;
        use crate::mobile::{
            MobileRuntime,
            session::{MobileDeviceIdentity, MobileSessionStore, MobileStateFile},
        };
        use crate::test_support::Fixture;

        struct LogoutSyncState {
            bin_hex: String,
            entered: Arc<Notify>,
            release: Arc<Notify>,
            service_map_hits: AtomicUsize,
            config_hits: AtomicUsize,
            upload_hits: AtomicUsize,
        }

        async fn handle_service_map(State(st): State<Arc<LogoutSyncState>>) -> String {
            st.service_map_hits.fetch_add(1, Ordering::Relaxed);
            st.entered.notify_one();
            st.release.notified().await;
            st.bin_hex.clone()
        }

        async fn handle_config(State(st): State<Arc<LogoutSyncState>>) -> StatusCode {
            st.config_hits.fetch_add(1, Ordering::Relaxed);
            StatusCode::INTERNAL_SERVER_ERROR
        }

        async fn handle_stale_upload(State(st): State<Arc<LogoutSyncState>>) -> Json<Value> {
            st.upload_hits.fetch_add(1, Ordering::Relaxed);
            Json(json!({ "error_code": 0, "data": { "sFileId": "50000000099" } }))
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let bin_payload = json!({
            "upload_config": [format!("http://127.0.0.1:{port}/upload-config")]
        });
        let st = Arc::new(LogoutSyncState {
            bin_hex: service_map::encrypt_service_map_bin(&bin_payload),
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            service_map_hits: AtomicUsize::new(0),
            config_hits: AtomicUsize::new(0),
            upload_hits: AtomicUsize::new(0),
        });
        let app = Router::new()
            .route("/service_map_all.bin", get(handle_service_map))
            .route("/upload-config", get(handle_config))
            .route("/stale-upload", post(handle_stale_upload))
            .with_state(Arc::clone(&st));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let mut sess = test_session();
        sess.zcid = dev.zcid.clone();
        sess.service_map_synced_at_ms = 0;
        sess.service_hosts.insert(
            "upload_config".into(),
            format!("http://127.0.0.1:{port}/upload-config"),
        );
        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev),
                session: Some(sess),
                updated_at_ms: now_ms,
            })
            .unwrap();

        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            Arc::new(crate::events::EventHub::default()),
            None,
        );
        rt.set_service_map_mirrors_for_test(vec![format!(
            "http://127.0.0.1:{port}/service_map_all.bin"
        )]);

        let client = reqwest::Client::new();
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
        let (session_gen, loaded_session) = rt.session_with_gen().unwrap();

        let upload_fut = upload_timeline_photo(
            &client,
            &loaded_session,
            jpeg,
            720,
            720,
            None,
            Some((&rt, session_gen)),
        );
        let logout_fut = async {
            entered.notified().await;
            rt.logout().await.unwrap();
            release.notify_one();
        };

        let (res, ()) = tokio::join!(upload_fut, logout_fut);
        assert!(matches!(res, Err(MobileError::SafetyGate(_))));
        assert!(rt.session_with_gen().is_none());
        assert_eq!(st.service_map_hits.load(Ordering::Relaxed), 1);
        assert_eq!(st.config_hits.load(Ordering::Relaxed), 0);
        assert_eq!(st.upload_hits.load(Ordering::Relaxed), 0);

        drop(rt);
        server.abort();
    }

    #[tokio::test]
    async fn upload_moi_lan_hoi_config_moi_va_tra_url_khac_nhau() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use crate::mobile::{
            MobileRuntime,
            session::{MobileDeviceIdentity, MobileSessionStore, MobileStateFile},
        };
        use crate::test_support::Fixture;

        struct FreshUploadState {
            port: u16,
            bin_hex: String,
            config_hits: AtomicUsize,
            good_upload_hits: AtomicUsize,
            upload_paths: Mutex<Vec<String>>,
        }

        async fn handle_service_map(State(st): State<Arc<FreshUploadState>>) -> String {
            st.bin_hex.clone()
        }

        async fn handle_config(
            State(st): State<Arc<FreshUploadState>>,
            uri: Uri,
        ) -> Json<Value> {
            let seq = st.config_hits.fetch_add(1, Ordering::Relaxed) + 1;
            let q: BTreeMap<String, String> = uri
                .query()
                .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let cli_file_id = q.get("cliFileId").cloned().unwrap_or_default();
            let file_name = q.get("fileName").cloned().unwrap_or_default();
            assert!(!cli_file_id.is_empty());
            assert!(!file_name.is_empty());
            let token = format!("seq{seq}_{cli_file_id}_{}", file_name.replace('.', "_"));
            let port = st.port;
            Json(json!({
                "error_code": 0,
                "data": {
                    "listUrls": [format!("http://127.0.0.1:{port}/u/{token}")],
                    "ttl": 3600
                }
            }))
        }

        async fn handle_upload(
            State(st): State<Arc<FreshUploadState>>,
            axum::extract::Path(token): axum::extract::Path<String>,
        ) -> Json<Value> {
            st.good_upload_hits.fetch_add(1, Ordering::Relaxed);
            st.upload_paths.lock().unwrap().push(format!("/u/{token}"));
            let port = st.port;
            Json(json!({
                "error_code": 0,
                "data": {
                    "normalUrl": format!("http://127.0.0.1:{port}/cdn/{token}.jpg"),
                    "thumbUrl": format!("http://127.0.0.1:{port}/cdn/{token}_thumb.jpg")
                }
            }))
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let bin_payload = json!({
            "upload_config": [format!("http://127.0.0.1:{port}/upload-config")]
        });
        let st = Arc::new(FreshUploadState {
            port,
            bin_hex: service_map::encrypt_service_map_bin(&bin_payload),
            config_hits: AtomicUsize::new(0),
            good_upload_hits: AtomicUsize::new(0),
            upload_paths: Mutex::new(Vec::new()),
        });
        let app = Router::new()
            .route("/service_map_all.bin", get(handle_service_map))
            .route("/upload-config", get(handle_config))
            .route("/u/{token}", post(handle_upload))
            .with_state(Arc::clone(&st));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let mut sess = test_session();
        sess.zcid = dev.zcid.clone();
        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev),
                session: Some(sess),
                updated_at_ms: now_ms,
            })
            .unwrap();

        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            Arc::new(crate::events::EventHub::default()),
            None,
        );
        rt.set_service_map_mirrors_for_test(vec![format!(
            "http://127.0.0.1:{port}/service_map_all.bin"
        )]);

        let client = reqwest::Client::new();
        let jpeg1 = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\x01";
        let jpeg2 = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\x02";

        let (gen1, sess1) = rt.session_with_gen().unwrap();
        let out1 = upload_chat_media(
            &client,
            &sess1,
            jpeg1,
            "anh_xanh.jpg",
            200_001,
            false,
            ChatUploadKind::Photo,
            720,
            720,
            None,
            Some((&rt, gen1)),
        )
        .await
        .unwrap();

        let (gen2, sess2) = rt.session_with_gen().unwrap();
        let out2 = upload_chat_media(
            &client,
            &sess2,
            jpeg2,
            "anh_do.jpg",
            200_001,
            false,
            ChatUploadKind::Photo,
            720,
            720,
            None,
            Some((&rt, gen2)),
        )
        .await
        .unwrap();

        assert_eq!(st.config_hits.load(Ordering::Relaxed), 2);
        assert_eq!(st.good_upload_hits.load(Ordering::Relaxed), 2);
        let paths = st.upload_paths.lock().unwrap().clone();
        assert_eq!(paths.len(), 2);
        assert_ne!(paths[0], paths[1]);
        assert!(paths[0].contains("anh_xanh_jpg"));
        assert!(paths[1].contains("anh_do_jpg"));
        assert_ne!(out1.url, out2.url);
        assert_ne!(out1.thumb_url, out2.thumb_url);
        assert!(out1.url.contains("anh_xanh_jpg"));
        assert!(out2.url.contains("anh_do_jpg"));

        drop(rt);
        server.abort();
    }

    #[tokio::test]
    async fn upload_moi_lan_config_loi_lan_hai_tra_loi_khong_dung_lai_dich_cu() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use crate::mobile::{
            MobileRuntime,
            session::{MobileDeviceIdentity, MobileSessionStore, MobileStateFile},
        };
        use crate::test_support::Fixture;

        struct ConfigFailState {
            port: u16,
            bin_hex: String,
            fail_config: AtomicBool,
            config_hits: AtomicUsize,
            good_upload_hits: AtomicUsize,
        }

        async fn handle_service_map(State(st): State<Arc<ConfigFailState>>) -> String {
            st.bin_hex.clone()
        }

        async fn handle_config(
            State(st): State<Arc<ConfigFailState>>,
            uri: Uri,
        ) -> Json<Value> {
            let seq = st.config_hits.fetch_add(1, Ordering::Relaxed) + 1;
            if st.fail_config.load(Ordering::Relaxed) {
                return Json(json!({
                    "error_code": 502,
                    "error_message": "config unavailable"
                }));
            }
            let q: BTreeMap<String, String> = uri
                .query()
                .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let cli_file_id = q.get("cliFileId").cloned().unwrap_or_default();
            let file_name = q.get("fileName").cloned().unwrap_or_default();
            let token = format!("seq{seq}_{cli_file_id}_{}", file_name.replace('.', "_"));
            let port = st.port;
            Json(json!({
                "error_code": 0,
                "data": {
                    "listUrls": [format!("http://127.0.0.1:{port}/u/{token}")],
                    "ttl": 3600
                }
            }))
        }

        async fn handle_upload(
            State(st): State<Arc<ConfigFailState>>,
            axum::extract::Path(token): axum::extract::Path<String>,
        ) -> Json<Value> {
            st.good_upload_hits.fetch_add(1, Ordering::Relaxed);
            let port = st.port;
            Json(json!({
                "error_code": 0,
                "data": {
                    "normalUrl": format!("http://127.0.0.1:{port}/cdn/{token}.jpg"),
                    "thumbUrl": format!("http://127.0.0.1:{port}/cdn/{token}_thumb.jpg")
                }
            }))
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let bin_payload = json!({
            "upload_config": [format!("http://127.0.0.1:{port}/upload-config")]
        });
        let st = Arc::new(ConfigFailState {
            port,
            bin_hex: service_map::encrypt_service_map_bin(&bin_payload),
            fail_config: AtomicBool::new(false),
            config_hits: AtomicUsize::new(0),
            good_upload_hits: AtomicUsize::new(0),
        });
        let app = Router::new()
            .route("/service_map_all.bin", get(handle_service_map))
            .route("/upload-config", get(handle_config))
            .route("/u/{token}", post(handle_upload))
            .with_state(Arc::clone(&st));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let root = Fixture::new();
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let mut sess = test_session();
        sess.zcid = dev.zcid.clone();
        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev),
                session: Some(sess),
                updated_at_ms: now_ms,
            })
            .unwrap();

        let rt = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            Arc::new(crate::events::EventHub::default()),
            None,
        );
        rt.set_service_map_mirrors_for_test(vec![format!(
            "http://127.0.0.1:{port}/service_map_all.bin"
        )]);

        let client = reqwest::Client::new();
        let jpeg1 = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\x01";
        let jpeg2 = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\x02";

        let (gen1, sess1) = rt.session_with_gen().unwrap();
        let _out1 = upload_chat_media(
            &client,
            &sess1,
            jpeg1,
            "anh_xanh.jpg",
            200_001,
            false,
            ChatUploadKind::Photo,
            720,
            720,
            None,
            Some((&rt, gen1)),
        )
        .await
        .unwrap();
        assert_eq!(st.config_hits.load(Ordering::Relaxed), 1);
        assert_eq!(st.good_upload_hits.load(Ordering::Relaxed), 1);

        st.fail_config.store(true, Ordering::Relaxed);
        let (gen2, sess2) = rt.session_with_gen().unwrap();
        let err = upload_chat_media(
            &client,
            &sess2,
            jpeg2,
            "anh_do.jpg",
            200_001,
            false,
            ChatUploadKind::Photo,
            720,
            720,
            None,
            Some((&rt, gen2)),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, MobileError::Server { code: 502, .. }));
        assert_eq!(st.config_hits.load(Ordering::Relaxed), 2);
        assert_eq!(st.good_upload_hits.load(Ordering::Relaxed), 1);

        drop(rt);
        server.abort();
    }

    #[test]
    fn cli_file_id_is_monotonic_distinct_under_concurrency_and_wraparound() {
        use std::collections::HashSet;

        let counter = Arc::new(AtomicU64::new(0));
        let fixed_now_ms = 1_700_000_000_000_i64;
        let mut handles = Vec::with_capacity(8);
        for _ in 0..8 {
            let c = Arc::clone(&counter);
            handles.push(std::thread::spawn(move || {
                let mut ids = Vec::with_capacity(1000);
                for _ in 0..1000 {
                    ids.push(next_cli_file_id_with(&c, fixed_now_ms));
                }
                ids
            }));
        }

        let mut seen = HashSet::with_capacity(8000);
        for h in handles {
            for id in h.join().unwrap() {
                assert!(id > 0, "cli_file_id must be positive, got {id}");
                assert!(seen.insert(id), "duplicate cli_file_id under concurrency: {id}");
            }
        }
        assert_eq!(seen.len(), 8000);

        // Clock rollback (now_ms moves backward) still produces strictly distinct positive IDs.
        let before_rollback = next_cli_file_id_with(&counter, fixed_now_ms);
        let after_rollback_1 = next_cli_file_id_with(&counter, fixed_now_ms - 60_000);
        let after_rollback_2 = next_cli_file_id_with(&counter, 0);
        let after_rollback_3 = next_cli_file_id_with(&counter, -12_345);
        assert!(before_rollback > 0 && seen.insert(before_rollback));
        assert!(after_rollback_1 > 0 && seen.insert(after_rollback_1));
        assert!(after_rollback_2 > 0 && seen.insert(after_rollback_2));
        assert!(after_rollback_3 > 0 && seen.insert(after_rollback_3));

        // Boundary wraparound across i32::MAX (2_147_483_647 -> 1 -> 2, never 0, never negative).
        let wrap_counter = AtomicU64::new(0);
        let at_max = next_cli_file_id_with(&wrap_counter, i32::MAX as i64);
        let wrapped_1 = next_cli_file_id_with(&wrap_counter, i32::MAX as i64);
        let wrapped_2 = next_cli_file_id_with(&wrap_counter, i32::MAX as i64);
        assert_eq!(at_max, i32::MAX);
        assert_eq!(wrapped_1, 1);
        assert_eq!(wrapped_2, 2);
    }

    #[tokio::test]
    async fn concurrent_uploads_emit_pairwise_distinct_cli_file_ids() {
        use std::collections::HashSet;
        use tokio::task::JoinSet;

        #[derive(Default)]
        struct ConcurrentMockState {
            base_url: String,
            cli_key_pairs: Vec<(String, String)>,
        }

        async fn handle_config(
            State(st): State<Arc<Mutex<ConcurrentMockState>>>,
            uri: Uri,
        ) -> Json<Value> {
            let q: BTreeMap<String, String> = uri
                .query()
                .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let cli_file_id = q.get("cliFileId").cloned().unwrap_or_default();
            let key = q.get("key").cloned().unwrap_or_default();
            let base_url = {
                let mut g = st.lock().unwrap();
                g.cli_key_pairs.push((cli_file_id, key));
                g.base_url.clone()
            };
            Json(json!({
                "error_code": 0,
                "data": {
                    "listUrls": [format!("{base_url}/upload")]
                }
            }))
        }

        async fn handle_upload(_body: Bytes) -> Json<Value> {
            Json(json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://photo-1.zdn.vn/concurrent.jpg",
                    "thumbUrl": "https://photo-1.zdn.vn/concurrent_thumb.jpg"
                }
            }))
        }

        let state = Arc::new(Mutex::new(ConcurrentMockState::default()));
        let app = Router::new()
            .route("/upload-config", get(handle_config))
            .route("/upload", post(handle_upload))
            .with_state(Arc::clone(&state));
        let fake = crate::test_support::FakeZalo::spawn(app).await;
        let base_url = format!("http://{}", fake.addr);
        state.lock().unwrap().base_url = base_url.clone();
        let cfg_url = format!("{base_url}/upload-config");

        let client = reqwest::Client::new();
        let session = test_session();
        let jpeg: &'static [u8] =
            b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";

        let mut set = JoinSet::new();
        for i in 0..16 {
            let c = client.clone();
            let s = session.clone();
            let u = cfg_url.clone();
            set.spawn(async move {
                let name = format!("concurrent_{i}.jpg");
                upload_chat_media(
                    &c,
                    &s,
                    jpeg,
                    &name,
                    123_456,
                    false,
                    ChatUploadKind::Photo,
                    720,
                    720,
                    Some(&u),
                    None,
                )
                .await
            });
        }

        let mut ok_count = 0usize;
        while let Some(joined) = set.join_next().await {
            let uploaded = joined.unwrap().unwrap();
            assert_eq!(uploaded.url, "https://photo-1.zdn.vn/concurrent.jpg");
            ok_count += 1;
        }
        assert_eq!(ok_count, 16);

        let pairs = state.lock().unwrap().cli_key_pairs.clone();
        assert_eq!(pairs.len(), 16);
        let mut distinct = HashSet::with_capacity(16);
        for (cli_file_id, key) in pairs {
            assert_eq!(cli_file_id, key);
            let parsed = cli_file_id
                .parse::<i32>()
                .expect("cliFileId must parse as i32");
            assert!(parsed > 0, "cliFileId must be positive, got {parsed}");
            assert!(
                distinct.insert(parsed),
                "duplicate cliFileId observed: {parsed}"
            );
        }
        assert_eq!(distinct.len(), 16);
    }

    #[tokio::test]
    async fn raw_upload_threshold_boundary_2097151_raw_and_2097152_chunked() {
        assert_eq!(RAW_UPLOAD_THRESHOLD_BYTES, 2_097_152);
        assert!(should_use_raw_upload(2_097_151));
        assert!(!should_use_raw_upload(2_097_152));

        #[derive(Default)]
        struct BoundaryMockState {
            base_url: String,
            headers: Vec<BTreeMap<String, String>>,
            body_lens: Vec<usize>,
        }

        async fn handle_config(State(st): State<Arc<Mutex<BoundaryMockState>>>) -> Json<Value> {
            let base_url = st.lock().unwrap().base_url.clone();
            Json(json!({
                "error_code": 0,
                "data": {
                    "listUrls": [format!("{base_url}/upload")]
                }
            }))
        }

        async fn handle_upload(
            State(st): State<Arc<Mutex<BoundaryMockState>>>,
            request: axum::extract::Request,
        ) -> Json<Value> {
            let mut hmap = BTreeMap::new();
            for (k, v) in request.headers() {
                if let Ok(vs) = v.to_str() {
                    hmap.insert(k.as_str().to_ascii_lowercase(), vs.to_owned());
                }
            }
            let body = axum::body::to_bytes(request.into_body(), 4 * 1024 * 1024)
                .await
                .unwrap();
            {
                let mut g = st.lock().unwrap();
                g.headers.push(hmap);
                g.body_lens.push(body.len());
            }
            Json(json!({
                "error_code": 0,
                "data": {
                    "fileUrl": "https://f24-zpc.zdn.vn/doc/boundary.bin"
                }
            }))
        }

        let state = Arc::new(Mutex::new(BoundaryMockState::default()));
        let app = Router::new()
            .route("/upload-config", get(handle_config))
            .route("/upload", post(handle_upload))
            .with_state(Arc::clone(&state));
        let fake = crate::test_support::FakeZalo::spawn(app).await;
        let base_url = format!("http://{}", fake.addr);
        state.lock().unwrap().base_url = base_url.clone();
        let cfg_url = format!("{base_url}/upload-config");

        let client = reqwest::Client::new();
        let session = test_session();

        let raw_payload = vec![0xAB_u8; 2_097_151];
        let raw_res = upload_chat_media(
            &client,
            &session,
            &raw_payload,
            "raw.bin",
            123_456,
            false,
            ChatUploadKind::File,
            0,
            0,
            Some(&cfg_url),
            None,
        )
        .await
        .unwrap();
        assert_eq!(raw_res.url, "https://f24-zpc.zdn.vn/doc/boundary.bin");

        let chunked_payload = vec![0xCD_u8; 2_097_152];
        let chunked_res = upload_chat_media(
            &client,
            &session,
            &chunked_payload,
            "chunked.bin",
            123_456,
            false,
            ChatUploadKind::File,
            0,
            0,
            Some(&cfg_url),
            None,
        )
        .await
        .unwrap();
        assert_eq!(chunked_res.url, "https://f24-zpc.zdn.vn/doc/boundary.bin");

        let g = state.lock().unwrap();
        assert_eq!(g.headers.len(), 2);
        assert_eq!(g.body_lens.len(), 2);

        // 2_097_151 bytes: raw POST
        assert_eq!(
            g.headers[0].get("content-type").map(String::as_str),
            Some("raw")
        );
        assert_eq!(g.body_lens[0], 2_097_151);

        // 2_097_152 bytes: chunked multipart POST
        assert!(
            g.headers[1]
                .get("content-type")
                .is_some_and(|ct| ct.starts_with("multipart/form-data; boundary=ZiNgMeMoBiLe"))
        );
        assert_eq!(
            g.headers[1].get("apiver").map(String::as_str),
            Some("2")
        );
        assert!(g.body_lens[1] > 2_097_152);
    }
}
