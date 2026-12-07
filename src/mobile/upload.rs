//! Native iOS 261002 timeline photo upload (`upload-config` + raw POST < 2 MiB + 2 MiB chunked multipart).

use std::collections::BTreeMap;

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
    session::{MobileSession, SessionBoxToken},
};

pub const MAX_TIMELINE_PHOTO_BYTES: usize = 15 * 1024 * 1024;
pub const RAW_UPLOAD_THRESHOLD_BYTES: usize = 2 * 1024 * 1024 - 1; // 2_097_151
pub const DEFAULT_UPLOAD_CHUNK_BYTES: usize = 2 * 1024 * 1024; // 2_097_152
const FORM_SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_');
const SESSION_BOX_HEADER_NAME: &str = "znw-ss-name";
const SESSION_BOX_HEADER_VALUE: &str = "znw-ss-value";
const CHUNK_BOUNDARY: &str = "ZiNgMeMoBiLe";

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

pub async fn upload_timeline_photo(
    client: &reqwest::Client,
    session: &MobileSession,
    photo_bytes: &[u8],
    width: u32,
    height: u32,
    upload_config_override: Option<&str>,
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
    if session.is_expired() {
        return Err(MobileError::SessionExpired {
            code: session.expired_code.unwrap_or(ERR_SESSION_EXPIRED),
            message: session
                .expired_reason
                .clone()
                .unwrap_or_else(|| "Phiên Zalo đã hết hạn".into()),
        });
    }

    let now_ms = (crate::auth::now() * 1000.0) as i64;
    let raw_id = (now_ms & 0x7FFF_FFFF) as i32;
    let cli_file_id = if raw_id > 0 { raw_id } else { 1_000_001 };
    let file_name = format!("{}.jpg", md5_hex(photo_bytes));

    let allow_local_http = upload_config_override.is_some();
    let config_base = upload_config_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| session.resolved_service_host("upload_config", DEFAULT_UPLOAD_CONFIG_URL));
    if is_forbidden_web_host(&config_base) {
        return Err(MobileError::SafetyGate(
            "Chặn host Zalo Web cho upload_config".into(),
        ));
    }
    if !is_allowed_upload_url(&config_base, allow_local_http) {
        return Err(MobileError::SafetyGate(
            "URL upload_config không hợp lệ hoặc bị chặn".into(),
        ));
    }

    let sep = if config_base.contains('?') { '&' } else { '?' };
    let config_url = format!(
        "{config_base}{sep}clientType={}&clientVersion={}&uploadFeature=1&numOfFiles=0&subCmd=10&key={cli_file_id}&httpVer=1&destId=0&destType=0&fileSize={}&cliFileId={cli_file_id}&fileName={}&width={width}&height={height}",
        CLIENT_TYPE_IOS,
        CLIENT_VERSION_IOS,
        photo_bytes.len(),
        form_encode(&file_name),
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
    let cfg_resp = req_cfg.send().await.map_err(|e| {
        if e.is_timeout() {
            MobileError::Timeout(format!("upload-config timeout: {e}"))
        } else {
            MobileError::Transport(format!("upload-config request failed: {e}"))
        }
    })?;
    let cfg_status = cfg_resp.status().as_u16();
    let cfg_raw = cfg_resp
        .bytes()
        .await
        .map_err(|e| MobileError::Transport(format!("upload-config read failed: {e}")))?;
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

    let list_urls = extract_pre_upload_urls(&cfg_env, allow_local_http);
    if list_urls.is_empty() {
        return Err(MobileError::Transport(
            "Máy chủ Zalo không trả về danh sách URL tải ảnh (listUrls rỗng)".into(),
        ));
    }

    let file_crc = crc32_ieee(photo_bytes);
    let stripped_zcid = session.zcid.strip_prefix("1_").unwrap_or(&session.zcid);
    let mut last_err: Option<MobileError> = None;

    for host in list_urls {
        if photo_bytes.len() < RAW_UPLOAD_THRESHOLD_BYTES {
            let mut req = client
                .post(&host)
                .header("Content-Type", "raw")
                .header("Connection", "close")
                .header("session_key", &session.session_key)
                .header("v", "v2")
                .header("User-Agent", UA_UX_HTTP)
                .header("x-md-hv", format!("f=1; v={file_crc}"));
            if !stripped_zcid.is_empty() {
                req = req.header("zcid", stripped_zcid);
            }
            req = apply_session_box_headers(req, session, &host);
            match req.body(photo_bytes.to_vec()).send().await {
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
                                if let Some(pid) = extract_uploaded_photo_id(&env) {
                                    return Ok(pid);
                                }
                            }
                            let msg = env
                                .get("error_message")
                                .or_else(|| env.get("errMessage"))
                                .and_then(Value::as_str)
                                .unwrap_or("Zalo chưa trả mã ảnh sau khi tải lên");
                            last_err = Some(MobileError::Server {
                                code: if ec != 0 { ec } else { -1 },
                                message: msg.to_owned(),
                            });
                        }
                        Err(e) => {
                            last_err = Some(MobileError::Transport(format!("upload/raw read failed: {e}")));
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(if e.is_timeout() {
                        MobileError::Timeout(format!("upload/raw timeout: {e}"))
                    } else {
                        MobileError::Transport(format!("upload/raw request failed: {e}"))
                    });
                }
            }
            continue;
        }

        // Chunked 2 MiB multipart upload (for files >= 2_097_152 bytes)
        let chunk_size = resolve_chunk_size(&cfg_env);
        let total_chunks = photo_bytes.chunks(chunk_size).len();
        let mut finished_id: Option<i64> = None;
        let mut chunk_err: Option<MobileError> = None;

        for (idx, chunk) in photo_bytes.chunks(chunk_size).enumerate() {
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
            mp_body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\n")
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
                                "upload/chunk read failed: {e}"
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
                    if let Some(pid) = extract_uploaded_photo_id(&env) {
                        finished_id = Some(pid);
                        break;
                    }
                }
                Err(e) => {
                    chunk_err = Some(if e.is_timeout() {
                        MobileError::Timeout(format!("upload/chunk timeout: {e}"))
                    } else {
                        MobileError::Transport(format!("upload/chunk request failed: {e}"))
                    });
                    break;
                }
            }
        }

        if let Some(pid) = finished_id {
            return Ok(pid);
        }
        if let Some(err) = chunk_err {
            last_err = Some(err);
        }
    }

    Err(last_err.unwrap_or_else(|| MobileError::Transport("Không tải được ảnh lên máy chủ Zalo".into())))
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
            let (mode, base_url) = {
                let mut g = st.lock().unwrap();
                g.config_query = q;
                (g.mode.clone(), g.base_url.clone())
            };
            if mode == "expired_102" {
                return Json(json!({ "error_code": 102, "error_message": "Session expired" }));
            }
            Json(json!({
                "error_code": 0,
                "data": {
                    "listUrls": [format!("{base_url}/upload")]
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

    #[tokio::test]
    async fn raw_upload_sends_exact_params_headers_and_parses_sfileid() {
        let (base_url, st, server) = spawn_mock_upload_server("sfileid").await;
        let client = reqwest::Client::new();
        let session = test_session();
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
        let cfg_url = format!("{base_url}/upload-config");

        let pid = upload_timeline_photo(&client, &session, jpeg, 720, 720, Some(&cfg_url))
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
        let pid = upload_timeline_photo(&client, &session, png, 100, 100, Some(&cfg_url))
            .await
            .unwrap();
        assert_eq!(pid, 42_000_007);
        server.abort();

        let (base_url2, _st2, server2) = spawn_mock_upload_server("expired_102").await;
        let cfg_url2 = format!("{base_url2}/upload-config");
        let err = upload_timeline_photo(&client, &session, png, 100, 100, Some(&cfg_url2))
            .await
            .unwrap_err();
        assert!(matches!(err, MobileError::SessionExpired { code: 102, .. }));
        server2.abort();
    }
}
