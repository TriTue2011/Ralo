//! REST API for native iOS 261002 Timeline ("Tường nhà / Nhật ký") operations (`/api/timeline/*`).

use std::{net::IpAddr, sync::Arc, time::Duration};

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use serde_json::{Value, json};

use super::{App, authenticated, error};
use crate::mobile::{
    SocketCommandResponse,
    constants::*,
    crypto::{
        DEFAULT_MAX_DECOMPRESS_BYTES, aes_cbc_decrypt, decrypt_zcid_params,
        decrypt_zcid_prefix_cbc_or_ecb, gunzip_or_inflate, param_key_from_zcid,
    },
    login::MobileError,
    session::MobileSession,
    timeline::{
        CMD_FEED_COMMENT, CMD_FEED_COMMENT_LIST, CMD_FEED_DELETE, CMD_FEED_DETAIL,
        CMD_FEED_POST_PHOTO, CMD_FEED_POST_TEXT, CMD_FEED_REACTION, CMD_FEED_REACTIONS_LIST,
        CMD_TIMELINE_FEED, DEFAULT_TIMELINE_RECORD, FEED_SOURCE_TIMELINE, PostPrivacy,
        SUBCMD_FEED_COMMENT, SUBCMD_FEED_COMMENT_LIST, SUBCMD_FEED_DELETE, SUBCMD_FEED_DETAIL,
        SUBCMD_FEED_POST_PHOTO, SUBCMD_FEED_POST_TEXT, SUBCMD_FEED_REACTION,
        SUBCMD_FEED_REACTIONS_LIST, SUBCMD_TIMELINE_FEED, TimelineCursor, TypofeedInfo,
        build_comments_list_params, build_create_photo_post_params, build_create_text_post_params,
        build_delete_post_params, build_feed_detail_params, build_post_comment_params,
        build_react_params, build_reactions_list_params, build_timeline_feed_params,
        parse_comment, parse_comments_list, parse_feed_detail, parse_posted_feed_id,
        parse_reactions_list, parse_timeline_feed,
    },
    upload::{MAX_TIMELINE_PHOTO_BYTES, upload_timeline_photo},
};

const ALLOWED_IMAGE_SUFFIXES: &[&str] = &[
    "zadn.vn",
    "zdn.vn",
    "zaloapp.com",
    "zalo.me",
    "zing.vn",
];

fn require_mobile_with_gen(app: &App, headers: &HeaderMap) -> Result<(u64, MobileSession), Response> {
    if !authenticated(app, headers) {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    app.zalo
        .mobile
        .session_with_gen()
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile"))
}

fn require_mobile(app: &App, headers: &HeaderMap) -> Result<MobileSession, Response> {
    require_mobile_with_gen(app, headers).map(|(_, session)| session)
}

fn mobile_error_response(err: MobileError) -> Response {
    let status = err.status_code();
    let code = err.code();
    (
        status,
        Json(json!({
            "error": err.to_string(),
            "code": code,
        })),
    )
        .into_response()
}

fn parse_feed_id(raw: &str) -> Result<i64, Response> {
    let id = raw
        .trim()
        .parse::<i64>()
        .map_err(|_| error(StatusCode::BAD_REQUEST, "ma_bai_viet_khong_hop_le"))?;
    if id <= 0 {
        return Err(error(StatusCode::BAD_REQUEST, "ma_bai_viet_khong_hop_le"));
    }
    Ok(id)
}

fn query_value(uri: &Uri, key: &str) -> Option<String> {
    let q = uri.query()?;
    let parsed = reqwest::Url::parse(&format!("http://local.invalid/?{q}")).ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn query_i64(uri: &Uri, key: &str) -> i64 {
    query_value(uri, key)
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(0)
}

fn query_i32(uri: &Uri, key: &str) -> i32 {
    query_value(uri, key)
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    (crate::auth::now() * 1000.0) as i64
}

fn unwrap_socket_data_with_zcid(resp: Value, zcid: Option<&str>) -> Result<Value, MobileError> {
    if let Some(ec_val) = resp.get("error_code").or_else(|| resp.get("e")) {
        let ec = ec_val
            .as_i64()
            .or_else(|| ec_val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            .unwrap_or(0) as i32;
        if ec != 0 {
            let msg = resp
                .get("error_message")
                .or_else(|| resp.get("errMessage"))
                .and_then(Value::as_str)
                .unwrap_or("Zalo trả mã lỗi")
                .to_owned();
            if ec == ERR_SESSION_EXPIRED || ec == ERR_FEMC_INVALID_SESSION {
                return Err(MobileError::SessionExpired {
                    code: ec,
                    message: msg,
                });
            }
            return Err(MobileError::Server {
                code: ec,
                message: msg,
            });
        }
    }

    if let Some(data) = resp.get("data") {
        if let Some(s) = data.as_str() {
            let trimmed = s.trim();
            if (trimmed.starts_with('{') || trimmed.starts_with('[')) && !trimmed.is_empty() {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    return Ok(parsed);
                }
            }
            if !trimmed.is_empty() {
                if let Some(z) = zcid.map(str::trim).filter(|z| !z.is_empty()) {
                    if let Ok(v) = decrypt_zcid_params(trimmed, z) {
                        return Ok(v);
                    }
                    if let Ok(v) = decrypt_zcid_prefix_cbc_or_ecb(trimmed, z) {
                        return Ok(v);
                    }
                    if let Ok(ct) = STANDARD.decode(trimmed) {
                        if let Some(unz) = gunzip_or_inflate(&ct, DEFAULT_MAX_DECOMPRESS_BYTES) {
                            if let Ok(v) = serde_json::from_slice::<Value>(&unz) {
                                if v.is_object() || v.is_array() {
                                    return Ok(v);
                                }
                            }
                        }
                        if ct.len() >= 16 && ct.len() % 16 == 0 {
                            if let Ok(key) = param_key_from_zcid(z) {
                                if let Ok(pt) = aes_cbc_decrypt(&key, &[0_u8; 16], &ct) {
                                    let raw = gunzip_or_inflate(&pt, DEFAULT_MAX_DECOMPRESS_BYTES)
                                        .unwrap_or(pt);
                                    if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
                                        if v.is_object() || v.is_array() {
                                            return Ok(v);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if trimmed.parse::<i64>().is_err()
                    && !matches!(
                        trimmed.to_ascii_lowercase().as_str(),
                        "ok" | "true" | "false" | "success"
                    )
                {
                    return Err(MobileError::Crypto(
                        "Không giải mã được dữ liệu ZCID từ máy chủ Zalo".into(),
                    ));
                }
            }
        }
        if !data.is_null() {
            return Ok(data.clone());
        }
    }
    Ok(resp)
}

async fn unwrap_socket_data_for_gen(
    app: &App,
    resp: SocketCommandResponse,
) -> Result<Value, MobileError> {
    let zcid = (!resp.zcid.is_empty()).then_some(resp.zcid.as_str());
    match unwrap_socket_data_with_zcid(resp.value, zcid) {
        Ok(v) => Ok(v),
        Err(MobileError::SessionExpired { code, message }) => {
            app.zalo
                .mobile
                .mark_session_expired_for_gen(resp.session_gen, code, &message)
                .await;
            Err(MobileError::SessionExpired { code, message })
        }
        Err(e) => Err(e),
    }
}

async fn socket_json(
    app: &App,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, Response> {
    let raw = app
        .zalo
        .mobile
        .send_socket_command_with_meta(cmd, sub_cmd, params)
        .await
        .map_err(mobile_error_response)?;
    unwrap_socket_data_for_gen(app, raw)
        .await
        .map_err(mobile_error_response)
}

pub(super) async fn feed(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let page = query_i32(&uri, "page");
    let last_feed_id = query_i64(&uri, "last_feed_id");
    let max_feed_id = query_i64(&uri, "max_feed_id");
    let feed_version = query_i64(&uri, "feed_version");
    let record = {
        let r = query_i32(&uri, "record");
        if r > 0 {
            r.clamp(1, 50)
        } else {
            DEFAULT_TIMELINE_RECORD
        }
    };

    let cursor = if page > 0 || last_feed_id > 0 || max_feed_id > 0 || feed_version > 0 {
        Some(TimelineCursor {
            page,
            last_feed_id,
            max_feed_id,
            feed_version,
        })
    } else {
        None
    };

    let params = build_timeline_feed_params(cursor.as_ref(), record, DEFAULT_DEVICE_TYPE);
    let data = match socket_json(&app, CMD_TIMELINE_FEED, SUBCMD_TIMELINE_FEED, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    Json(parse_timeline_feed(&data, cursor.as_ref())).into_response()
}

pub(super) async fn post_detail(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(fid_str): Path<String>,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let fid = match parse_feed_id(&fid_str) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let params = build_feed_detail_params(fid);
    let data = match socket_json(&app, CMD_FEED_DETAIL, SUBCMD_FEED_DETAIL, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    match parse_feed_detail(&data) {
        Some(post) => Json(post).into_response(),
        None => error(StatusCode::NOT_FOUND, "khong_tim_thay_bai_viet"),
    }
}

pub(super) async fn comments(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(fid_str): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let fid = match parse_feed_id(&fid_str) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let last_cid = query_i64(&uri, "last_cid")
        .max(query_i64(&uri, "cursor"))
        .max(0);
    let limit = {
        let l = query_i32(&uri, "limit");
        if l > 0 { l.clamp(1, 100) } else { 20 }
    };
    let params = build_comments_list_params(fid, last_cid, limit, DEFAULT_DEVICE_TYPE);
    let data = match socket_json(&app, CMD_FEED_COMMENT_LIST, SUBCMD_FEED_COMMENT_LIST, params).await
    {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    Json(parse_comments_list(&data)).into_response()
}

pub(super) async fn reactions(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(fid_str): Path<String>,
    uri: Uri,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let fid = match parse_feed_id(&fid_str) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let last_uid = query_i64(&uri, "last_uid").max(0);
    let limit = {
        let l = query_i32(&uri, "limit");
        if l > 0 { l.clamp(1, 100) } else { 100 }
    };
    let params = build_reactions_list_params(fid, limit, last_uid);
    let data =
        match socket_json(&app, CMD_FEED_REACTIONS_LIST, SUBCMD_FEED_REACTIONS_LIST, params).await
        {
            Ok(d) => d,
            Err(resp) => return resp,
        };
    Json(parse_reactions_list(&data)).into_response()
}

pub(super) async fn react(
    State(app): State<Arc<App>>,
    Path(fid_str): Path<String>,
    request: Request,
) -> Response {
    if let Err(resp) = require_mobile(&app, request.headers()) {
        return resp;
    }
    let fid = match parse_feed_id(&fid_str) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };

    let current_id = body
        .get("current_reaction_id")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0) as i32;

    let (new_reaction_id, current_reaction_id) =
        if let Some(new_id) = body.get("new_reaction_id").and_then(Value::as_i64) {
            if new_id < 0 {
                return error(StatusCode::BAD_REQUEST, "new_reaction_id_khong_hop_le");
            }
            (new_id as i32, current_id)
        } else if let Some(like) = body.get("like").and_then(Value::as_bool) {
            if like {
                (1, current_id)
            } else {
                (0, if current_id > 0 { current_id } else { 1 })
            }
        } else {
            return error(StatusCode::BAD_REQUEST, "thieu_new_reaction_id_hoac_like");
        };

    let params = build_react_params(
        fid,
        new_reaction_id,
        current_reaction_id,
        FEED_SOURCE_TIMELINE,
    );
    if let Err(resp) = socket_json(&app, CMD_FEED_REACTION, SUBCMD_FEED_REACTION, params).await {
        return resp;
    }
    Json(json!({
        "ok": true,
        "feed_id": fid,
        "new_reaction_id": new_reaction_id,
        "current_reaction_id": current_reaction_id,
    }))
    .into_response()
}

pub(super) async fn post_comment(
    State(app): State<Arc<App>>,
    Path(fid_str): Path<String>,
    request: Request,
) -> Response {
    if let Err(resp) = require_mobile(&app, request.headers()) {
        return resp;
    }
    let fid = match parse_feed_id(&fid_str) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let text = body.get("text").and_then(Value::as_str).unwrap_or("");
    let reply_to_uid = body
        .get("reply_to_uid")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);
    let reply_to_cid = body
        .get("reply_to_cid")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);

    let params = match build_post_comment_params(
        fid,
        text,
        now_ms(),
        reply_to_uid,
        reply_to_cid,
        FEED_SOURCE_TIMELINE as i32,
    ) {
        Ok(p) => p,
        Err(err) => return mobile_error_response(err),
    };
    let data = match socket_json(&app, CMD_FEED_COMMENT, SUBCMD_FEED_COMMENT, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let comment = parse_comment(&data);
    Json(json!({
        "ok": true,
        "feed_id": fid,
        "comment": comment,
        "data": data,
    }))
    .into_response()
}

pub(super) async fn create_post(State(app): State<Arc<App>>, request: Request) -> Response {
    if let Err(resp) = require_mobile(&app, request.headers()) {
        return resp;
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let text = body.get("text").and_then(Value::as_str).unwrap_or("");
    let privacy = PostPrivacy::from_json_or_default(body.get("privacy"));
    let typofeed = match body.get("typofeed") {
        Some(v) if !v.is_null() => match serde_json::from_value::<TypofeedInfo>(v.clone()) {
            Ok(tf) => Some(tf),
            Err(_) => return error(StatusCode::BAD_REQUEST, "typofeed_khong_hop_le"),
        },
        _ => None,
    };

    let params = match build_create_text_post_params(
        text,
        privacy,
        typofeed.as_ref(),
        now_ms(),
        DEFAULT_DEVICE_TYPE,
    ) {
        Ok(p) => p,
        Err(err) => return mobile_error_response(err),
    };
    let data = match socket_json(&app, CMD_FEED_POST_TEXT, SUBCMD_FEED_POST_TEXT, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let feed_id = parse_posted_feed_id(&data);
    Json(json!({
        "ok": true,
        "feed_id": feed_id,
        "privacy": privacy,
        "data": data,
    }))
    .into_response()
}

pub(super) async fn create_photo_post(State(app): State<Arc<App>>, request: Request) -> Response {
    let (session_gen, session) = match require_mobile_with_gen(&app, request.headers()) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let att = match super::attachment::read(request).await {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let Some(part) = att.files.get("file") else {
        return error(StatusCode::BAD_REQUEST, "thieu_file_anh");
    };
    let caption = att
        .fields
        .get("caption")
        .map(String::as_str)
        .unwrap_or("");
    let privacy = PostPrivacy::from_str_or_default(att.fields.get("privacy").map(String::as_str));

    let (measured_w, measured_h) = crate::zalo::image_size::image_size(&part.data);
    let width = if measured_w > 0 { measured_w } else { 720 };
    let height = if measured_h > 0 { measured_h } else { 720 };

    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(err) => return mobile_error_response(err),
    };
    let photo_id = match upload_timeline_photo(&client, &session, &part.data, width, height, None).await {
        Ok(id) => id,
        Err(MobileError::SessionExpired { code, message }) => {
            app.zalo
                .mobile
                .mark_session_expired_for_gen(session_gen, code, &message)
                .await;
            return mobile_error_response(MobileError::SessionExpired { code, message });
        }
        Err(err) => return mobile_error_response(err),
    };

    let params = match build_create_photo_post_params(
        photo_id,
        caption,
        privacy,
        width as i32,
        height as i32,
        now_ms(),
        DEFAULT_DEVICE_TYPE,
    ) {
        Ok(p) => p,
        Err(err) => return mobile_error_response(err),
    };
    let data = match socket_json(&app, CMD_FEED_POST_PHOTO, SUBCMD_FEED_POST_PHOTO, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let feed_id = parse_posted_feed_id(&data);
    Json(json!({
        "ok": true,
        "feed_id": feed_id,
        "photo_id": photo_id,
        "privacy": privacy,
        "width": width,
        "height": height,
        "data": data,
    }))
    .into_response()
}

pub(super) async fn delete_post(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(fid_str): Path<String>,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let fid = match parse_feed_id(&fid_str) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let params = build_delete_post_params(fid);
    if let Err(resp) = socket_json(&app, CMD_FEED_DELETE, SUBCMD_FEED_DELETE, params).await {
        return resp;
    }
    Json(json!({
        "ok": true,
        "feed_id": fid,
    }))
    .into_response()
}

pub(super) async fn notifications(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    Json(app.zalo.mobile.notifications_snapshot()).into_response()
}

pub(super) fn validate_zalo_image_url(raw: &str) -> Result<reqwest::Url, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(());
    }
    let url = reqwest::Url::parse(trimmed).map_err(|_| ())?;
    if url.scheme() != "https" || url.port_or_known_default() != Some(443) {
        return Err(());
    }
    if !url.username().is_empty() || url.password().is_some() || url.port() == Some(0) {
        return Err(());
    }
    let host = url.host_str().ok_or(())?.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host == "localhost" || host.ends_with(".localhost") {
        return Err(());
    }
    let bare = host.trim_matches(['[', ']']);
    if bare.parse::<IpAddr>().is_ok() {
        return Err(());
    }
    let allowed = ALLOWED_IMAGE_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")));
    if !allowed {
        return Err(());
    }
    Ok(url)
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    match crate::zalo::image_size::format(bytes) {
        Some("jpg") => Some("image/jpeg"),
        Some("png") => Some("image/png"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => {
            if bytes.starts_with(b"\xff\x0a")
                || bytes.starts_with(b"\x00\x00\x00\x0cJXL ")
            {
                Some("image/jxl")
            } else {
                None
            }
        }
    }
}

fn jxl_fallback_urls(url: &reqwest::Url) -> Vec<reqwest::Url> {
    let path = url.path();
    if path.len() > 4 && path.as_bytes()[path.len() - 4..].eq_ignore_ascii_case(b".jxl") {
        let stem = &path[..path.len() - 4];
        let mut out = Vec::with_capacity(2);
        for ext in [".jpg", ".webp"] {
            let mut cloned = url.clone();
            cloned.set_path(&format!("{stem}{ext}"));
            out.push(cloned);
        }
        return out;
    }

    let has_jxl_format = url
        .query_pairs()
        .any(|(k, v)| k.eq_ignore_ascii_case("format") && v.eq_ignore_ascii_case("jxl"));
    if has_jxl_format {
        let mut out = Vec::with_capacity(2);
        for fmt in ["jpg", "webp"] {
            let mut cloned = url.clone();
            let pairs: Vec<(String, String)> = cloned
                .query_pairs()
                .map(|(k, v)| {
                    if k.eq_ignore_ascii_case("format") && v.eq_ignore_ascii_case("jxl") {
                        (k.into_owned(), fmt.to_owned())
                    } else {
                        (k.into_owned(), v.into_owned())
                    }
                })
                .collect();
            cloned.query_pairs_mut().clear().extend_pairs(pairs);
            out.push(cloned);
        }
        return out;
    }

    Vec::new()
}

fn resolve_browser_image_mime(upstream_mime: &str, data: &[u8]) -> Option<&'static str> {
    if let Some(sniffed) = sniff_image_mime(data) {
        if sniffed == "image/jxl" {
            return None;
        }
        return Some(sniffed);
    }
    match upstream_mime {
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/png" => Some("image/png"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        "image/avif" => Some("image/avif"),
        _ => None,
    }
}

struct TempFilePairGuard {
    input: std::path::PathBuf,
    output: std::path::PathBuf,
}

impl Drop for TempFilePairGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.input);
        let _ = std::fs::remove_file(&self.output);
    }
}

static JXL_TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn open_private_new(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt as _;

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path)
}

fn create_jxl_temp_pair(jxl_bytes: &[u8]) -> std::io::Result<TempFilePairGuard> {
    use std::io::Write as _;

    let dir = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..8 {
        let seq = JXL_TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let in_path = dir.join(format!("zalo_jxl_{pid}_{seq}.jxl"));
        let out_path = dir.join(format!("zalo_jxl_{pid}_{seq}.jpg"));

        let mut in_file = match open_private_new(&in_path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = in_file.write_all(jxl_bytes).and_then(|()| in_file.flush()) {
            drop(in_file);
            let _ = std::fs::remove_file(&in_path);
            return Err(e);
        }
        drop(in_file);

        match open_private_new(&out_path) {
            Ok(out_file) => {
                drop(out_file);
                return Ok(TempFilePairGuard {
                    input: in_path,
                    output: out_path,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(&in_path);
                continue;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&in_path);
                return Err(e);
            }
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "exhausted unique temp file attempts",
    ))
}

async fn transcode_jxl_via_sips_bin(
    sips_bin: &std::ffi::OsStr,
    jxl_bytes: &[u8],
) -> Option<Vec<u8>> {
    use std::process::Stdio;

    if jxl_bytes.is_empty() {
        return None;
    }
    let bytes = jxl_bytes.to_vec();
    let guard = tokio::task::spawn_blocking(move || create_jxl_temp_pair(&bytes))
        .await
        .ok()?
        .ok()?;

    let mut child = tokio::process::Command::new(sips_bin)
        .args(["-s", "format", "jpeg"])
        .arg(&guard.input)
        .arg("--out")
        .arg(&guard.output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;

    let status = match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
        Ok(Ok(st)) => st,
        _ => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return None;
        }
    };
    if !status.success() {
        return None;
    }

    let out_path = guard.output.clone();
    let out = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
        let meta = std::fs::metadata(&out_path).ok()?;
        if meta.len() > MAX_TIMELINE_PHOTO_BYTES as u64 {
            return None;
        }
        std::fs::read(&out_path).ok()
    })
    .await
    .ok()??;
    drop(guard);

    if out.len() > MAX_TIMELINE_PHOTO_BYTES || sniff_image_mime(&out) != Some("image/jpeg") {
        return None;
    }
    Some(out)
}

async fn transcode_jxl_via_ffmpeg_bin(
    ffmpeg_bin: &std::ffi::OsStr,
    jxl_bytes: &[u8],
) -> Option<Vec<u8>> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt as _;

    if jxl_bytes.is_empty() {
        return None;
    }
    let mut child = tokio::process::Command::new(ffmpeg_bin)
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "jpegxl_pipe",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-c:v",
            "mjpeg",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;

    let mut stdin = child.stdin.take()?;
    let input = jxl_bytes.to_vec();
    let writer = tokio::spawn(async move {
        let _ = stdin.write_all(&input).await;
        let _ = stdin.shutdown().await;
        drop(stdin);
    });

    let output = match tokio::time::timeout(Duration::from_secs(5), child.wait_with_output()).await
    {
        Ok(Ok(out)) => out,
        _ => {
            writer.abort();
            return None;
        }
    };
    let _ = writer.await;

    if !output.status.success() {
        return None;
    }
    if output.stdout.len() > MAX_TIMELINE_PHOTO_BYTES {
        return None;
    }
    if sniff_image_mime(&output.stdout) != Some("image/jpeg") {
        return None;
    }
    Some(output.stdout)
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_major_version(raw: &str) -> Option<u32> {
    let first = raw.trim().split('.').next()?;
    let major: u32 = first.parse().ok()?;
    (major > 0).then_some(major)
}

async fn detect_macos_major_version() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        static MACOS_MAJOR: tokio::sync::OnceCell<Option<u32>> =
            tokio::sync::OnceCell::const_new();
        *MACOS_MAJOR
            .get_or_init(|| async {
                use std::process::Stdio;
                let child = tokio::process::Command::new("/usr/bin/sw_vers")
                    .arg("-productVersion")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .ok()?;
                let out = tokio::time::timeout(
                    Duration::from_secs(2),
                    child.wait_with_output(),
                )
                .await
                .ok()?
                .ok()?;
                if !out.status.success() {
                    return None;
                }
                parse_macos_major_version(&String::from_utf8_lossy(&out.stdout))
            })
            .await
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

async fn ffmpeg_supports_libjxl(ffmpeg_bin: &std::ffi::OsStr) -> bool {
    use std::process::Stdio;
    let Ok(child) = tokio::process::Command::new(ffmpeg_bin)
        .args(["-hide_banner", "-decoders"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    else {
        return false;
    };
    let Ok(Ok(out)) = tokio::time::timeout(
        Duration::from_secs(3),
        child.wait_with_output(),
    )
    .await
    else {
        return false;
    };
    out.status.success() && String::from_utf8_lossy(&out.stdout).contains("libjxl")
}

#[derive(Debug, Clone)]
struct JxlDecoderEnv {
    macos_major: Option<u32>,
    sips_bin: Option<std::path::PathBuf>,
    ffmpeg_bin: std::ffi::OsString,
    ffmpeg_has_libjxl: bool,
}

impl JxlDecoderEnv {
    async fn detect() -> Self {
        let macos_major = detect_macos_major_version().await;
        #[cfg(target_os = "macos")]
        let sips_bin = Some(std::path::PathBuf::from("/usr/bin/sips"));
        #[cfg(not(target_os = "macos"))]
        let sips_bin = None;
        let ffmpeg_bin = crate::calls::video::ffmpeg_bin();
        let ffmpeg_has_libjxl = ffmpeg_supports_libjxl(&ffmpeg_bin).await;
        Self {
            macos_major,
            sips_bin,
            ffmpeg_bin,
            ffmpeg_has_libjxl,
        }
    }

    fn sips_jxl_supported(&self) -> bool {
        self.macos_major.is_some_and(|v| v >= 14)
            && self.sips_bin.as_deref().is_some_and(std::path::Path::is_file)
    }

    /// Host reports at least one JXL decoder binary (macOS 14+ `sips` or
    /// `ffmpeg` listing `libjxl` in `-decoders`). Listing a decoder does not
    /// guarantee runtime transcoding of every JXL bitstream succeeds.
    fn has_listed_decoder(&self) -> bool {
        self.sips_jxl_supported() || self.ffmpeg_has_libjxl
    }

    /// Runtime probe proving the listed decoder actually transcodes a reference
    /// JXL sample into valid JPEG bytes.
    #[cfg(test)]
    async fn can_decode_jxl_sample(&self, sample_jxl: &[u8]) -> bool {
        if !self.has_listed_decoder() {
            return false;
        }
        transcode_jxl_to_jpeg_with_env(self, sample_jxl)
            .await
            .is_ok_and(|jpg| sniff_image_mime(&jpg) == Some("image/jpeg"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum JxlTranscodeError {
    DecoderUnavailable { macos_major: Option<u32> },
    DecodeFailed,
}

async fn transcode_jxl_to_jpeg_with_env(
    env: &JxlDecoderEnv,
    jxl_bytes: &[u8],
) -> Result<Vec<u8>, JxlTranscodeError> {
    if jxl_bytes.is_empty() {
        return Err(JxlTranscodeError::DecodeFailed);
    }
    if !env.has_listed_decoder() {
        return Err(JxlTranscodeError::DecoderUnavailable {
            macos_major: env.macos_major,
        });
    }
    let mut attempted = false;
    if env.sips_jxl_supported() {
        if let Some(ref sips) = env.sips_bin {
            attempted = true;
            if let Some(jpg) = transcode_jxl_via_sips_bin(sips.as_os_str(), jxl_bytes).await {
                return Ok(jpg);
            }
        }
    }
    if env.ffmpeg_has_libjxl {
        attempted = true;
        if let Some(jpg) = transcode_jxl_via_ffmpeg_bin(&env.ffmpeg_bin, jxl_bytes).await {
            return Ok(jpg);
        }
    }
    if attempted {
        Err(JxlTranscodeError::DecodeFailed)
    } else {
        Err(JxlTranscodeError::DecoderUnavailable {
            macos_major: env.macos_major,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TimelineImageError {
    status: StatusCode,
    error: &'static str,
    code: Option<&'static str>,
    detail: Option<&'static str>,
}

impl TimelineImageError {
    const fn simple(status: StatusCode, error: &'static str) -> Self {
        Self {
            status,
            error,
            code: None,
            detail: None,
        }
    }

    fn into_response(self) -> Response {
        if let (Some(code), Some(detail)) = (self.code, self.detail) {
            (
                self.status,
                Json(json!({
                    "error": self.error,
                    "code": code,
                    "detail": detail,
                })),
            )
                .into_response()
        } else {
            error(self.status, self.error)
        }
    }
}

async fn fetch_single_image(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<(String, Vec<u8>), TimelineImageError> {
    let fetch_fut = async {
        let resp = client
            .get(url)
            .header("User-Agent", UA_UX_HTTP)
            .header("Accept", "image/webp,image/jpeg,image/png,image/gif,*/*;q=0.8")
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    TimelineImageError::simple(StatusCode::GATEWAY_TIMEOUT, "het_gio_tai_anh")
                } else {
                    TimelineImageError::simple(StatusCode::BAD_GATEWAY, "khong_tai_duoc_anh")
                }
            })?;

        let status = resp.status();
        if status.is_redirection() {
            return Err(TimelineImageError::simple(
                StatusCode::FORBIDDEN,
                "chuyen_huong_bi_chan",
            ));
        }
        if !status.is_success() {
            return Err(TimelineImageError::simple(
                StatusCode::BAD_GATEWAY,
                "zalo_tra_loi_anh",
            ));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_TIMELINE_PHOTO_BYTES as u64 {
                return Err(TimelineImageError::simple(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "anh_qua_lon",
                ));
            }
        }
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|_| {
                TimelineImageError::simple(StatusCode::BAD_GATEWAY, "loi_doc_anh")
            })?;
            if buf.len().saturating_add(chunk.len()) > MAX_TIMELINE_PHOTO_BYTES {
                return Err(TimelineImageError::simple(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "anh_qua_lon",
                ));
            }
            buf.extend_from_slice(&chunk);
        }
        Ok((ctype, buf))
    };

    match tokio::time::timeout(Duration::from_secs(20), fetch_fut).await {
        Ok(res) => res,
        Err(_) => Err(TimelineImageError::simple(
            StatusCode::GATEWAY_TIMEOUT,
            "het_gio_tai_anh",
        )),
    }
}

async fn fetch_browser_compatible_image_with_env(
    client: &reqwest::Client,
    url: reqwest::Url,
    env_override: Option<&JxlDecoderEnv>,
) -> Result<(&'static str, Vec<u8>), TimelineImageError> {
    let fallbacks = jxl_fallback_urls(&url);
    for fb_url in fallbacks {
        if let Ok((fb_mime, fb_data)) = fetch_single_image(client, fb_url).await {
            if let Some(mime) = resolve_browser_image_mime(&fb_mime, &fb_data) {
                return Ok((mime, fb_data));
            }
        }
    }

    let (upstream_mime, data) = fetch_single_image(client, url).await?;
    if let Some(mime) = resolve_browser_image_mime(&upstream_mime, &data) {
        return Ok((mime, data));
    }
    if upstream_mime == "image/jxl" || sniff_image_mime(&data) == Some("image/jxl") {
        let detected;
        let env = match env_override {
            Some(env) => env,
            None => {
                detected = JxlDecoderEnv::detect().await;
                &detected
            }
        };
        return match transcode_jxl_to_jpeg_with_env(env, &data).await {
            Ok(jpg) => Ok(("image/jpeg", jpg)),
            Err(JxlTranscodeError::DecoderUnavailable { macos_major: Some(v) }) if v < 14 => {
                Err(TimelineImageError {
                    status: StatusCode::NOT_IMPLEMENTED,
                    error: "jxl_can_macos_14_tro_len",
                    code: Some("jxl_requires_macos_14"),
                    detail: Some(
                        "Ảnh JPEG XL (.jxl) không có bản dự phòng JPG/WebP không được hỗ trợ trên macOS dưới 14 (cần macOS 14+ hoặc FFmpeg có libjxl qua FFMPEG_BIN).",
                    ),
                })
            }
            Err(JxlTranscodeError::DecoderUnavailable { .. }) => Err(TimelineImageError {
                status: StatusCode::NOT_IMPLEMENTED,
                error: "thieu_bo_giai_ma_jxl",
                code: Some("jxl_decoder_unavailable"),
                detail: Some(
                    "Máy chủ thiếu bộ giải mã JPEG XL (.jxl); cần macOS 14+ (sips) hoặc FFmpeg biên dịch kèm libjxl (FFMPEG_BIN).",
                ),
            }),
            Err(JxlTranscodeError::DecodeFailed) => Err(TimelineImageError {
                status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
                error: "khong_ho_tro_anh_jxl",
                code: Some("jxl_decode_failed"),
                detail: Some("Không giải mã được dữ liệu ảnh JPEG XL từ máy chủ nguồn."),
            }),
        };
    }
    Err(TimelineImageError::simple(
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "khong_phai_anh",
    ))
}

async fn fetch_browser_compatible_image(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<(&'static str, Vec<u8>), TimelineImageError> {
    fetch_browser_compatible_image_with_env(client, url, None).await
}

pub(super) async fn image(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let raw_url = query_value(&uri, "url").unwrap_or_default();
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_url");
    }
    let url = match validate_zalo_image_url(trimmed) {
        Ok(u) => u,
        Err(()) => return error(StatusCode::FORBIDDEN, "dia_chi_khong_thuoc_ten_mien_zalo"),
    };
    if app.zalo.mobile.session_snapshot().is_none() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
    }

    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(err) => return mobile_error_response(err),
    };

    let (mime, data) = match fetch_browser_compatible_image(&client, url).await {
        Ok(pair) => pair,
        Err(err) => return err.into_response(),
    };

    let mut out_headers = HeaderMap::new();
    out_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    out_headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("inline"));
    out_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    out_headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    out_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    (StatusCode::OK, out_headers, Bytes::from(data)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tokio::net::TcpListener;

    use crate::mobile::{
        crypto::{aes_cbc_encrypt, encrypt_zcid_params, gzip_compress},
        session::MobileDeviceIdentity,
    };

    #[test]
    fn unwrap_socket_data_decrypts_zcid_and_rejects_corrupt_strings() {
        let dev = MobileDeviceIdentity::generate_new().unwrap();
        let zcid = &dev.zcid;
        let feed_arr = json!([{"fid": 101, "caption": "hello"}]);

        // 1. Plain JSON array string
        let plain = unwrap_socket_data_with_zcid(
            json!({"error_code": 0, "data": r#"[{"fid":101}]"#}),
            Some(zcid),
        )
        .unwrap();
        assert_eq!(plain, json!([{"fid": 101}]));

        // 2. ZCID-encrypted hex string
        let enc_hex = encrypt_zcid_params(&feed_arr, zcid).unwrap();
        let dec_hex = unwrap_socket_data_with_zcid(
            json!({"error_code": 0, "data": enc_hex}),
            Some(zcid),
        )
        .unwrap();
        assert_eq!(dec_hex, feed_arr);

        // 3. Base64 gzipped JSON string
        let gz = gzip_compress(&serde_json::to_vec(&feed_arr).unwrap()).unwrap();
        let b64_gz = STANDARD.encode(&gz);
        let dec_gz = unwrap_socket_data_with_zcid(
            json!({"error_code": 0, "data": b64_gz}),
            Some(zcid),
        )
        .unwrap();
        assert_eq!(dec_gz, feed_arr);

        // 4. Base64 ZCID AES-CBC encrypted JSON string
        let key = param_key_from_zcid(zcid).unwrap();
        let ct = aes_cbc_encrypt(&key, &[0_u8; 16], &gz).unwrap();
        let b64_ct = STANDARD.encode(&ct);
        let dec_b64_ct = unwrap_socket_data_with_zcid(
            json!({"error_code": 0, "data": b64_ct}),
            Some(zcid),
        )
        .unwrap();
        assert_eq!(dec_b64_ct, feed_arr);

        // 5. Numeric string still allowed
        let num_res = unwrap_socket_data_with_zcid(
            json!({"error_code": 0, "data": "123456789"}),
            Some(zcid),
        )
        .unwrap();
        assert_eq!(num_res, json!("123456789"));

        // 6. Corrupt / undecodable non-numeric string must return Crypto error, not Ok
        let err = unwrap_socket_data_with_zcid(
            json!({"error_code": 0, "data": "not_valid_ciphertext_payload"}),
            Some(zcid),
        )
        .unwrap_err();
        assert!(matches!(err, MobileError::Crypto(_)));

        let err_no_zcid = unwrap_socket_data_with_zcid(
            json!({"error_code": 0, "data": "deadbeefdeadbeef"}),
            None,
        )
        .unwrap_err();
        assert!(matches!(err_no_zcid, MobileError::Crypto(_)));

        // 7. Server and SessionExpired error codes
        let exp = unwrap_socket_data_with_zcid(
            json!({"error_code": ERR_SESSION_EXPIRED, "error_message": "expired"}),
            Some(zcid),
        )
        .unwrap_err();
        assert!(matches!(exp, MobileError::SessionExpired { code: ERR_SESSION_EXPIRED, .. }));
    }

    #[test]
    fn jxl_fallback_urls_and_mime_guard_work() {
        let u1 = reqwest::Url::parse("https://p.zadn.vn/dir/photo.JXL?w=1080&q=80").unwrap();
        let fbs1 = jxl_fallback_urls(&u1);
        assert_eq!(fbs1.len(), 2);
        assert_eq!(fbs1[0].as_str(), "https://p.zadn.vn/dir/photo.jpg?w=1080&q=80");
        assert_eq!(fbs1[1].as_str(), "https://p.zadn.vn/dir/photo.webp?w=1080&q=80");

        let u2 = reqwest::Url::parse("https://p.zadn.vn/img?id=1&format=JXL&w=720").unwrap();
        let fbs2 = jxl_fallback_urls(&u2);
        assert_eq!(fbs2.len(), 2);
        assert_eq!(fbs2[0].as_str(), "https://p.zadn.vn/img?id=1&format=jpg&w=720");
        assert_eq!(fbs2[1].as_str(), "https://p.zadn.vn/img?id=1&format=webp&w=720");

        let u3 = reqwest::Url::parse("https://p.zadn.vn/photo.png?w=100").unwrap();
        assert!(jxl_fallback_urls(&u3).is_empty());

        // Magic JXL bytes rejected even if Content-Type claims image/jpeg
        assert_eq!(resolve_browser_image_mime("image/jpeg", b"\xff\x0a\x00\x00"), None);
        assert_eq!(
            resolve_browser_image_mime("image/jpeg", b"\x00\x00\x00\x0cJXL \x0d\x0a"),
            None
        );
        assert_eq!(
            resolve_browser_image_mime("application/octet-stream", b"\xff\xd8\xff\xe0\x00"),
            Some("image/jpeg")
        );
        assert_eq!(resolve_browser_image_mime("image/avif", b"avif-stub"), Some("image/avif"));
    }

    const VALID_1X1_JXL_B64: &str = "/woIELASCAgQAFwASxLFgkWAHL0xqnCBCV0qDp901Te/5QM=";

    #[tokio::test]
    async fn fetch_browser_compatible_image_rewrites_jxl_and_blocks_raw_jxl() {
        let jpeg_bytes = b"\xff\xd8\xff\xe0\x00\x10JFIF".to_vec();
        let webp_bytes = b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec();
        let jxl_bytes = b"\xff\x0a\x00\x01\x02\x03".to_vec();
        let valid_jxl_bytes = STANDARD.decode(VALID_1X1_JXL_B64).unwrap();
        assert_eq!(valid_jxl_bytes.len(), 35);
        assert!(valid_jxl_bytes.starts_with(b"\xff\x0a\x08\x10"));

        let jpg_clone = jpeg_bytes.clone();
        let webp_clone = webp_bytes.clone();
        let jxl_clone1 = jxl_bytes.clone();
        let jxl_clone2 = jxl_bytes.clone();
        let valid_jxl_clone = valid_jxl_bytes.clone();
        let jpg_query_clone = jpeg_bytes.clone();
        let jxl_query_clone = jxl_bytes.clone();

        let app = Router::new()
            .route(
                "/a.jpg",
                get(move |headers: HeaderMap| {
                    let body = jpg_clone.clone();
                    async move {
                        let accept = headers
                            .get(header::ACCEPT)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        assert!(accept.contains("image/webp"));
                        assert!(!accept.contains("image/jxl"));
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jpeg")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/a.jxl",
                get(move || {
                    let body = jxl_clone1.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jxl")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/b.webp",
                get(move || {
                    let body = webp_clone.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/webp")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/only_jxl.jxl",
                get(move || {
                    let body = jxl_clone2.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jxl")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/only_valid_jxl.jxl",
                get(move || {
                    let body = valid_jxl_clone.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jxl")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/q",
                get(move |uri: Uri| {
                    let jpg_body = jpg_query_clone.clone();
                    let jxl_body = jxl_query_clone.clone();
                    async move {
                        match query_value(&uri, "format").as_deref() {
                            Some("jpg") => (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "image/jpeg")],
                                Bytes::from(jpg_body),
                            )
                                .into_response(),
                            _ => (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "image/jxl")],
                                Bytes::from(jxl_body),
                            )
                                .into_response(),
                        }
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        // 1. .jxl -> .jpg fallback
        let url_a = reqwest::Url::parse(&format!("http://{addr}/a.jxl?w=1080")).unwrap();
        let (mime_a, data_a) = fetch_browser_compatible_image(&client, url_a).await.unwrap();
        assert_eq!(mime_a, "image/jpeg");
        assert_eq!(data_a, jpeg_bytes);

        // 2. .jxl -> .jpg 404 -> .webp fallback
        let url_b = reqwest::Url::parse(&format!("http://{addr}/b.jxl")).unwrap();
        let (mime_b, data_b) = fetch_browser_compatible_image(&client, url_b).await.unwrap();
        assert_eq!(mime_b, "image/webp");
        assert_eq!(data_b, webp_bytes);

        // 3. ?format=jxl -> ?format=jpg fallback
        let url_q = reqwest::Url::parse(&format!("http://{addr}/q?format=jxl&w=500")).unwrap();
        let (mime_q, data_q) = fetch_browser_compatible_image(&client, url_q).await.unwrap();
        assert_eq!(mime_q, "image/jpeg");
        assert_eq!(data_q, jpeg_bytes);

        let env = JxlDecoderEnv::detect().await;
        let url_only = reqwest::Url::parse(&format!("http://{addr}/only_jxl.jxl")).unwrap();
        let url_valid = reqwest::Url::parse(&format!("http://{addr}/only_valid_jxl.jxl")).unwrap();

        if env.has_listed_decoder() {
            // 4. Raw JXL with no valid fallback and un-transcodable bytes must fail with 415, never return image/jxl
            let err = fetch_browser_compatible_image(&client, url_only)
                .await
                .unwrap_err();
            assert_eq!(err.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
            assert_eq!(err.error, "khong_ho_tro_anh_jxl");
            assert_eq!(err.code, Some("jxl_decode_failed"));

            // 5. Only assert JPEG transcode success when the host decoder is proven to
            //    decode the reference sample at runtime; if the decoder is merely listed
            //    (e.g. ffmpeg advertises libjxl but cannot decode this fixture), 415
            //    `jxl_decode_failed` is the expected safe outcome (never raw image/jxl).
            if env.can_decode_jxl_sample(&valid_jxl_bytes).await {
                let (mime_valid, jpg) = fetch_browser_compatible_image(&client, url_valid)
                    .await
                    .unwrap();
                assert_eq!(mime_valid, "image/jpeg");
                assert_eq!(sniff_image_mime(&jpg), Some("image/jpeg"));
            } else {
                let err = fetch_browser_compatible_image(&client, url_valid)
                    .await
                    .unwrap_err();
                assert_eq!(err.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
                assert_eq!(err.error, "khong_ho_tro_anh_jxl");
                assert_eq!(err.code, Some("jxl_decode_failed"));
            }
        } else {
            let expected_code = if env.macos_major.is_some_and(|v| v < 14) {
                Some("jxl_requires_macos_14")
            } else {
                Some("jxl_decoder_unavailable")
            };
            for url in [url_only, url_valid] {
                let err = fetch_browser_compatible_image(&client, url)
                    .await
                    .unwrap_err();
                assert_eq!(err.status, StatusCode::NOT_IMPLEMENTED);
                assert_eq!(err.code, expected_code);
                assert!(
                    err.detail.is_some_and(|d| d.contains("macOS 14")),
                    "unexpected detail: {:?}",
                    err.detail
                );
            }
        }

        srv_task.abort();
    }

    #[test]
    fn parse_macos_major_version_handles_release_strings() {
        assert_eq!(parse_macos_major_version("12.7.6"), Some(12));
        assert_eq!(parse_macos_major_version("13.6.9\n"), Some(13));
        assert_eq!(parse_macos_major_version("14.5"), Some(14));
        assert_eq!(parse_macos_major_version("15.0.1"), Some(15));
        assert_eq!(parse_macos_major_version(""), None);
        assert_eq!(parse_macos_major_version("0.1"), None);
        assert_eq!(parse_macos_major_version("invalid"), None);
    }

    #[tokio::test]
    async fn jxl_policy_returns_explicit_501_when_macos_below_14_or_decoder_missing() {
        let jpeg_bytes = b"\xff\xd8\xff\xe0\x00\x10JFIF".to_vec();
        let bad_jxl_bytes = b"\xff\x0a\x00\x01\x02\x03".to_vec();
        let valid_jxl_bytes = STANDARD.decode(VALID_1X1_JXL_B64).unwrap();
        assert_eq!(valid_jxl_bytes.len(), 35);

        let jpg_clone = jpeg_bytes.clone();
        let bad_jxl_clone = bad_jxl_bytes.clone();
        let valid_jxl_clone = valid_jxl_bytes.clone();

        let app = Router::new()
            .route(
                "/only_valid_jxl.jxl",
                get(move || {
                    let body = valid_jxl_clone.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jxl")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/fallback.jxl",
                get(move || {
                    let body = bad_jxl_clone.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jxl")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/fallback.jpg",
                get(move || {
                    let body = jpg_clone.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jpeg")],
                            Bytes::from(body),
                        )
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        let valid_url =
            reqwest::Url::parse(&format!("http://{addr}/only_valid_jxl.jxl")).unwrap();
        let fallback_url =
            reqwest::Url::parse(&format!("http://{addr}/fallback.jxl")).unwrap();

        let env_macos12 = JxlDecoderEnv {
            macos_major: Some(12),
            sips_bin: None,
            ffmpeg_bin: std::ffi::OsString::from("ffmpeg"),
            ffmpeg_has_libjxl: false,
        };
        let err12 = fetch_browser_compatible_image_with_env(
            &client,
            valid_url.clone(),
            Some(&env_macos12),
        )
        .await
        .unwrap_err();
        assert_eq!(err12.status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(err12.error, "jxl_can_macos_14_tro_len");
        assert_eq!(err12.code, Some("jxl_requires_macos_14"));
        let resp12 = err12.into_response();
        assert_eq!(resp12.status(), StatusCode::NOT_IMPLEMENTED);
        let body12 = axum::body::to_bytes(resp12.into_body(), 64 * 1024)
            .await
            .unwrap();
        let json12: Value = serde_json::from_slice(&body12).unwrap();
        assert_eq!(json12["error"], "jxl_can_macos_14_tro_len");
        assert_eq!(json12["code"], "jxl_requires_macos_14");
        assert!(json12["detail"].as_str().is_some_and(|s| s.contains("macOS 14")));

        let env_macos13 = JxlDecoderEnv {
            macos_major: Some(13),
            sips_bin: None,
            ffmpeg_bin: std::ffi::OsString::from("ffmpeg"),
            ffmpeg_has_libjxl: false,
        };
        let err13 = fetch_browser_compatible_image_with_env(
            &client,
            valid_url.clone(),
            Some(&env_macos13),
        )
        .await
        .unwrap_err();
        assert_eq!(err13.status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(err13.error, "jxl_can_macos_14_tro_len");
        assert_eq!(err13.code, Some("jxl_requires_macos_14"));

        let env_non_macos = JxlDecoderEnv {
            macos_major: None,
            sips_bin: None,
            ffmpeg_bin: std::ffi::OsString::from("ffmpeg"),
            ffmpeg_has_libjxl: false,
        };
        let err_non_macos = fetch_browser_compatible_image_with_env(
            &client,
            valid_url,
            Some(&env_non_macos),
        )
        .await
        .unwrap_err();
        assert_eq!(err_non_macos.status, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(err_non_macos.error, "thieu_bo_giai_ma_jxl");
        assert_eq!(err_non_macos.code, Some("jxl_decoder_unavailable"));

        let (fb_mime, fb_data) = fetch_browser_compatible_image_with_env(
            &client,
            fallback_url,
            Some(&env_macos12),
        )
        .await
        .unwrap();
        assert_eq!(fb_mime, "image/jpeg");
        assert_eq!(fb_data, jpeg_bytes);

        srv_task.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn jxl_policy_uses_sips_only_on_macos_14_plus_and_allows_libjxl_ffmpeg() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = crate::test_support::Fixture::new();
        let dir = std::fs::canonicalize(&root.0).unwrap();
        let valid_jxl = STANDARD.decode(VALID_1X1_JXL_B64).unwrap();
        assert_eq!(valid_jxl.len(), 35);

        let expected_jpg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\xff\xd9".to_vec();
        let jpg_src = dir.join("sample.jpg");
        std::fs::write(&jpg_src, &expected_jpg).unwrap();

        let write_exec = |path: &std::path::Path, script: &str| {
            std::fs::write(path, script).unwrap();
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        };

        let marker = dir.join("sips_invoked.marker");
        let sips_ok = dir.join("sips_ok.sh");
        write_exec(
            &sips_ok,
            &format!(
                "#!/bin/sh\nset -eu\ntouch \"{}\"\ncp \"{}\" \"$6\"\n",
                marker.display(),
                jpg_src.display(),
            ),
        );

        let sips_fail = dir.join("sips_fail.sh");
        write_exec(&sips_fail, "#!/bin/sh\nexit 1\n");

        let ffmpeg_ok = dir.join("ffmpeg_ok.sh");
        write_exec(
            &ffmpeg_ok,
            &format!(
                "#!/bin/sh\nset -eu\ncat >/dev/null\ncat \"{}\"\n",
                jpg_src.display(),
            ),
        );

        let ffmpeg_fail = dir.join("ffmpeg_fail.sh");
        write_exec(&ffmpeg_fail, "#!/bin/sh\ncat >/dev/null\nexit 1\n");

        // Case 1: macOS 12 never invokes sips even if sips_bin is present
        let env12 = JxlDecoderEnv {
            macos_major: Some(12),
            sips_bin: Some(sips_ok.clone()),
            ffmpeg_bin: std::ffi::OsString::from("ffmpeg"),
            ffmpeg_has_libjxl: false,
        };
        assert!(!env12.has_listed_decoder());
        assert!(!env12.can_decode_jxl_sample(&valid_jxl).await);
        let res12 = transcode_jxl_to_jpeg_with_env(&env12, &valid_jxl).await;
        assert_eq!(
            res12,
            Err(JxlTranscodeError::DecoderUnavailable {
                macos_major: Some(12),
            })
        );
        assert!(!marker.exists(), "sips must not be invoked on macOS < 14");

        // Case 2: macOS 13 with FFmpeg libjxl succeeds via ffmpeg_ok without invoking sips
        let env13_ffmpeg = JxlDecoderEnv {
            macos_major: Some(13),
            sips_bin: Some(sips_ok.clone()),
            ffmpeg_bin: ffmpeg_ok.into_os_string(),
            ffmpeg_has_libjxl: true,
        };
        assert!(env13_ffmpeg.has_listed_decoder());
        assert!(env13_ffmpeg.can_decode_jxl_sample(&valid_jxl).await);
        let res13 = transcode_jxl_to_jpeg_with_env(&env13_ffmpeg, &valid_jxl).await;
        assert_eq!(res13.as_deref(), Ok(expected_jpg.as_slice()));
        assert!(!marker.exists(), "sips must not be invoked on macOS 13");

        // Case 3: macOS 14 invokes sips and succeeds with the 35-byte JXL fixture
        let env14 = JxlDecoderEnv {
            macos_major: Some(14),
            sips_bin: Some(sips_ok),
            ffmpeg_bin: std::ffi::OsString::from("ffmpeg"),
            ffmpeg_has_libjxl: false,
        };
        let res14 = transcode_jxl_to_jpeg_with_env(&env14, &valid_jxl).await;
        assert_eq!(res14.as_deref(), Ok(expected_jpg.as_slice()));
        assert!(marker.exists(), "sips should be invoked on macOS 14+");

        // Case 4: macOS 14 when sips fails on corrupt JXL returns DecodeFailed -> 415
        let corrupt_jxl = b"\xff\x0a\x00\x01\x02\x03".to_vec();
        let env14_fail = JxlDecoderEnv {
            macos_major: Some(14),
            sips_bin: Some(sips_fail),
            ffmpeg_bin: std::ffi::OsString::from("ffmpeg"),
            ffmpeg_has_libjxl: false,
        };
        let res_fail = transcode_jxl_to_jpeg_with_env(&env14_fail, &corrupt_jxl).await;
        assert_eq!(res_fail, Err(JxlTranscodeError::DecodeFailed));

        let corrupt_clone = corrupt_jxl.clone();
        let valid_clone = valid_jxl.clone();
        let app = Router::new()
            .route(
                "/corrupt.jxl",
                get(move || {
                    let body = corrupt_clone.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jxl")],
                            Bytes::from(body),
                        )
                    }
                }),
            )
            .route(
                "/valid.jxl",
                get(move || {
                    let body = valid_clone.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "image/jxl")],
                            Bytes::from(body),
                        )
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let corrupt_url = reqwest::Url::parse(&format!("http://{addr}/corrupt.jxl")).unwrap();
        let err_fail = fetch_browser_compatible_image_with_env(
            &client,
            corrupt_url,
            Some(&env14_fail),
        )
        .await
        .unwrap_err();
        assert_eq!(err_fail.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(err_fail.error, "khong_ho_tro_anh_jxl");
        assert_eq!(err_fail.code, Some("jxl_decode_failed"));
        let resp_fail = err_fail.into_response();
        assert_eq!(resp_fail.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        let body_fail = axum::body::to_bytes(resp_fail.into_body(), 64 * 1024)
            .await
            .unwrap();
        let json_fail: Value = serde_json::from_slice(&body_fail).unwrap();
        assert_eq!(json_fail["error"], "khong_ho_tro_anh_jxl");
        assert_eq!(json_fail["code"], "jxl_decode_failed");

        // Case 5: Listed decoder whose runtime decode fails returns 415 jxl_decode_failed,
        // while a proven decoder transcodes /valid.jxl to image/jpeg
        let env_ffmpeg_fail = JxlDecoderEnv {
            macos_major: None,
            sips_bin: None,
            ffmpeg_bin: ffmpeg_fail.into_os_string(),
            ffmpeg_has_libjxl: true,
        };
        assert!(env_ffmpeg_fail.has_listed_decoder());
        assert!(!env_ffmpeg_fail.can_decode_jxl_sample(&valid_jxl).await);

        let valid_url = reqwest::Url::parse(&format!("http://{addr}/valid.jxl")).unwrap();
        let (ok_mime, ok_bytes) = fetch_browser_compatible_image_with_env(
            &client,
            valid_url.clone(),
            Some(&env13_ffmpeg),
        )
        .await
        .unwrap();
        assert_eq!(ok_mime, "image/jpeg");
        assert_eq!(ok_bytes, expected_jpg);

        let err_listed_only = fetch_browser_compatible_image_with_env(
            &client,
            valid_url,
            Some(&env_ffmpeg_fail),
        )
        .await
        .unwrap_err();
        assert_eq!(err_listed_only.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(err_listed_only.error, "khong_ho_tro_anh_jxl");
        assert_eq!(err_listed_only.code, Some("jxl_decode_failed"));

        srv_task.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transcode_jxl_wrappers_validate_jpeg_and_clean_temp_files() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = crate::test_support::Fixture::new();
        let dir = std::fs::canonicalize(&root.0).unwrap();
        let valid_jxl = STANDARD.decode(VALID_1X1_JXL_B64).unwrap();
        assert_eq!(valid_jxl.len(), 35);

        let expected_jpg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\xff\xd9".to_vec();
        let jpg_src = dir.join("sample.jpg");
        let bad_src = dir.join("bad.bin");
        std::fs::write(&jpg_src, &expected_jpg).unwrap();
        std::fs::write(&bad_src, b"NOT_A_JPEG").unwrap();

        let write_exec = |path: &std::path::Path, script: &str| {
            std::fs::write(path, script).unwrap();
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        };

        let sips_in_ok = dir.join("sips_in_ok.bin");
        let sips_paths_ok = dir.join("sips_paths_ok.txt");
        let sips_ok = dir.join("sips_ok.sh");
        write_exec(
            &sips_ok,
            &format!(
                "#!/bin/sh\nset -eu\n[ \"$1\" = \"-s\" ] && [ \"$2\" = \"format\" ] && [ \"$3\" = \"jpeg\" ] && [ \"$5\" = \"--out\" ]\ncp \"$4\" \"{}\"\nprintf '%s\\n%s\\n' \"$4\" \"$6\" > \"{}\"\ncp \"{}\" \"$6\"\n",
                sips_in_ok.display(),
                sips_paths_ok.display(),
                jpg_src.display(),
            ),
        );

        let out_sips = transcode_jxl_via_sips_bin(sips_ok.as_os_str(), &valid_jxl).await;
        assert_eq!(out_sips.as_deref(), Some(expected_jpg.as_slice()));
        assert_eq!(std::fs::read(&sips_in_ok).unwrap(), valid_jxl);
        let paths_ok = std::fs::read_to_string(&sips_paths_ok).unwrap();
        let path_lines_ok: Vec<&str> = paths_ok.lines().collect();
        assert_eq!(path_lines_ok.len(), 2);
        for p in path_lines_ok {
            assert!(!std::path::Path::new(p).exists(), "temp file leaked: {p}");
        }

        let sips_paths_bad = dir.join("sips_paths_bad.txt");
        let sips_bad = dir.join("sips_bad.sh");
        write_exec(
            &sips_bad,
            &format!(
                "#!/bin/sh\nset -eu\nprintf '%s\\n%s\\n' \"$4\" \"$6\" > \"{}\"\ncp \"{}\" \"$6\"\n",
                sips_paths_bad.display(),
                bad_src.display(),
            ),
        );

        let bad_sips = transcode_jxl_via_sips_bin(sips_bad.as_os_str(), &valid_jxl).await;
        assert!(bad_sips.is_none());
        let paths_bad = std::fs::read_to_string(&sips_paths_bad).unwrap();
        let path_lines_bad: Vec<&str> = paths_bad.lines().collect();
        assert_eq!(path_lines_bad.len(), 2);
        for p in path_lines_bad {
            assert!(!std::path::Path::new(p).exists(), "temp file leaked: {p}");
        }

        let ffmpeg_in_ok = dir.join("ffmpeg_in_ok.bin");
        let ffmpeg_ok = dir.join("ffmpeg_ok.sh");
        write_exec(
            &ffmpeg_ok,
            &format!(
                "#!/bin/sh\nset -eu\ncat > \"{}\"\ncat \"{}\"\n",
                ffmpeg_in_ok.display(),
                jpg_src.display(),
            ),
        );

        let out_ffmpeg = transcode_jxl_via_ffmpeg_bin(ffmpeg_ok.as_os_str(), &valid_jxl).await;
        assert_eq!(out_ffmpeg.as_deref(), Some(expected_jpg.as_slice()));
        assert_eq!(std::fs::read(&ffmpeg_in_ok).unwrap(), valid_jxl);

        let ffmpeg_bad = dir.join("ffmpeg_bad.sh");
        write_exec(
            &ffmpeg_bad,
            &format!(
                "#!/bin/sh\nset -eu\ncat >/dev/null\ncat \"{}\"\n",
                bad_src.display(),
            ),
        );

        let bad_ffmpeg = transcode_jxl_via_ffmpeg_bin(ffmpeg_bad.as_os_str(), &valid_jxl).await;
        assert!(bad_ffmpeg.is_none());
    }

    #[tokio::test]
    async fn unwrap_socket_data_for_gen_does_not_expire_new_session_b_from_stale_a() {
        use std::collections::BTreeMap;
        use std::sync::Mutex;

        use super::super::{
            account_qr::AccountQr,
            account_registry::AccountRegistry,
            privacy,
            zalo_login::AccountRuntime,
        };
        use crate::mobile::session::{MobileSessionStore, MobileStateFile};

        let root = crate::test_support::Fixture::new();
        let dev_b = MobileDeviceIdentity::generate_new().unwrap();
        let sess_b = MobileSession {
            uid: 200_000_002,
            session_key: "sk_session_b".into(),
            crypt_key: vec![0x33_u8; 16],
            zcid: dev_b.zcid.clone(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: "Session B".into(),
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
        MobileSessionStore::new(&root.0)
            .save(&MobileStateFile {
                device: Some(dev_b),
                session: Some(sess_b),
                updated_at_ms: 1_700_000_000_000,
            })
            .unwrap();

        let config = Arc::new(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let auth = Arc::new(Mutex::new(crate::auth::Auth::load(&config)));
        let endpoints = crate::zalo::http::ZaloEndpoints::default()
            .with_proxy_store(config.data_dir.join("proxy.json"));
        let media_slot = Arc::new(tokio::sync::Semaphore::new(1));
        let events = Arc::new(crate::events::EventHub::default());
        let zalo = Arc::new(AccountRuntime::load(
            &config,
            &config.data_dir,
            None,
            endpoints.clone(),
            None,
            media_slot,
            events,
            Arc::new(crate::ai::AiStore::new(&config.data_dir, config.port, config.ingress)),
        ));
        let metadata = crate::accounts::Accounts::open(&config.data_dir, None);
        let accounts = Arc::new(Mutex::new(AccountRegistry {
            metadata,
            root: Arc::clone(&zalo),
            additional: BTreeMap::new(),
        }));
        let devices = Arc::clone(&zalo.devices);
        let qr = Arc::new(AccountQr::new(endpoints));
        let privacy = Arc::new(Mutex::new(privacy::Gate::default()));
        let proxy = Arc::new(crate::proxy::ProxyStore::new(&config.data_dir));
        let ai = Arc::new(crate::ai::AiStore::new(&config.data_dir, config.port, config.ingress));
        let app = Arc::new(App {
            config,
            auth,
            zalo,
            devices,
            accounts,
            qr,
            privacy,
            proxy,
            ai,
            ingress_prefix: None,
        });

        let (gen_b, snap_b) = app.zalo.mobile.session_with_gen().unwrap();
        assert!(gen_b >= 1);
        assert_eq!(snap_b.uid, 200_000_002);
        assert_eq!(app.zalo.mobile.status().expired_code, None);

        // Stale response from superseded session A must not expire current session B
        let stale_resp_a = SocketCommandResponse {
            session_gen: gen_b - 1,
            zcid: "1_00000000000000000000000000000000".into(),
            value: json!({"error_code": ERR_SESSION_EXPIRED, "error_message": "stale session A"}),
        };
        let err_a = unwrap_socket_data_for_gen(&app, stale_resp_a)
            .await
            .unwrap_err();
        assert!(matches!(
            err_a,
            MobileError::SessionExpired {
                code: ERR_SESSION_EXPIRED,
                ..
            }
        ));

        let (gen_after_stale, snap_after_stale) = app.zalo.mobile.session_with_gen().unwrap();
        assert_eq!(gen_after_stale, gen_b);
        assert_eq!(snap_after_stale.uid, 200_000_002);
        assert_eq!(snap_after_stale.expired_code, None);
        assert_eq!(app.zalo.mobile.status().expired_code, None);

        // Response matching current session B generation DOES mark session B expired
        let resp_b = SocketCommandResponse {
            session_gen: gen_b,
            zcid: snap_b.zcid.clone(),
            value: json!({"error_code": ERR_SESSION_EXPIRED, "error_message": "session B expired"}),
        };
        let err_b = unwrap_socket_data_for_gen(&app, resp_b).await.unwrap_err();
        assert!(matches!(
            err_b,
            MobileError::SessionExpired {
                code: ERR_SESSION_EXPIRED,
                ..
            }
        ));
        assert_eq!(
            app.zalo.mobile.status().expired_code,
            Some(ERR_SESSION_EXPIRED)
        );
    }
}
