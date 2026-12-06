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

fn require_mobile(app: &App, headers: &HeaderMap) -> Result<MobileSession, Response> {
    if !authenticated(app, headers) {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    app.zalo
        .mobile
        .session_snapshot()
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile"))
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

fn unwrap_socket_data(app: &App, resp: Value) -> Result<Value, MobileError> {
    let zcid = app.zalo.mobile.session_snapshot().map(|s| s.zcid);
    match unwrap_socket_data_with_zcid(resp, zcid.as_deref()) {
        Ok(v) => Ok(v),
        Err(MobileError::SessionExpired { code, message }) => {
            app.zalo.mobile.mark_session_expired(code, &message);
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
        .send_socket_command(cmd, sub_cmd, params)
        .await
        .map_err(mobile_error_response)?;
    unwrap_socket_data(app, raw).map_err(mobile_error_response)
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
    let session = match require_mobile(&app, request.headers()) {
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
            app.zalo.mobile.mark_session_expired(code, &message);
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

async fn transcode_jxl_to_jpeg(jxl_bytes: &[u8]) -> Option<Vec<u8>> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt as _;

    if jxl_bytes.is_empty() {
        return None;
    }
    let mut child = tokio::process::Command::new("ffmpeg")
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
            "image2",
            "-vcodec",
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

    let output = match tokio::time::timeout(Duration::from_secs(5), child.wait_with_output()).await {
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

async fn fetch_single_image(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<(String, Vec<u8>), (StatusCode, &'static str)> {
    let fetch_fut = async {
        let resp = client
            .get(url)
            .header("User-Agent", UA_UX_HTTP)
            .header("Accept", "image/webp,image/jpeg,image/png,image/gif,*/*;q=0.8")
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    (StatusCode::GATEWAY_TIMEOUT, "het_gio_tai_anh")
                } else {
                    (StatusCode::BAD_GATEWAY, "khong_tai_duoc_anh")
                }
            })?;

        let status = resp.status();
        if status.is_redirection() {
            return Err((StatusCode::FORBIDDEN, "chuyen_huong_bi_chan"));
        }
        if !status.is_success() {
            return Err((StatusCode::BAD_GATEWAY, "zalo_tra_loi_anh"));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_TIMELINE_PHOTO_BYTES as u64 {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "anh_qua_lon"));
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
            let chunk = chunk_res.map_err(|_| (StatusCode::BAD_GATEWAY, "loi_doc_anh"))?;
            if buf.len().saturating_add(chunk.len()) > MAX_TIMELINE_PHOTO_BYTES {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "anh_qua_lon"));
            }
            buf.extend_from_slice(&chunk);
        }
        Ok((ctype, buf))
    };

    match tokio::time::timeout(Duration::from_secs(20), fetch_fut).await {
        Ok(res) => res,
        Err(_) => Err((StatusCode::GATEWAY_TIMEOUT, "het_gio_tai_anh")),
    }
}

async fn fetch_browser_compatible_image(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<(&'static str, Vec<u8>), (StatusCode, &'static str)> {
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
        if let Some(jpg) = transcode_jxl_to_jpeg(&data).await {
            return Ok(("image/jpeg", jpg));
        }
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong_ho_tro_anh_jxl"));
    }
    Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong_phai_anh"))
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
        Err((st, code)) => return error(st, code),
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

    #[tokio::test]
    async fn fetch_browser_compatible_image_rewrites_jxl_and_blocks_raw_jxl() {
        let jpeg_bytes = b"\xff\xd8\xff\xe0\x00\x10JFIF".to_vec();
        let webp_bytes = b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec();
        let jxl_bytes = b"\xff\x0a\x00\x01\x02\x03".to_vec();

        let jpg_clone = jpeg_bytes.clone();
        let webp_clone = webp_bytes.clone();
        let jxl_clone1 = jxl_bytes.clone();
        let jxl_clone2 = jxl_bytes.clone();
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

        // 4. Raw JXL with no valid fallback and un-transcodable bytes must fail with 415, never return image/jxl
        let url_only = reqwest::Url::parse(&format!("http://{addr}/only_jxl.jxl")).unwrap();
        let err = fetch_browser_compatible_image(&client, url_only).await.unwrap_err();
        assert_eq!(err, (StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong_ho_tro_anh_jxl"));

        srv_task.abort();
    }
}
