//! REST API for native iOS 261002 Timeline ("Tường nhà / Nhật ký") operations (`/api/timeline/*`).

use std::{net::IpAddr, sync::Arc, time::Duration};

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde_json::{Value, json};

use super::{App, authenticated, error};
use crate::mobile::{
    constants::*,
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

fn unwrap_socket_data(app: &App, resp: Value) -> Result<Value, MobileError> {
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
                app.zalo.mobile.mark_session_expired(ec, &msg);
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
            if (trimmed.starts_with('{') || trimmed.starts_with('['))
                && !trimmed.is_empty()
            {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    return Ok(parsed);
                }
            }
        }
        if !data.is_null() {
            return Ok(data.clone());
        }
    }
    Ok(resp)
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

    let fetch_fut = async {
        let resp = client
            .get(url)
            .header("User-Agent", UA_UX_HTTP)
            .header("Accept", "image/*,*/*;q=0.8")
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

    let (upstream_mime, data) = match tokio::time::timeout(Duration::from_secs(20), fetch_fut).await
    {
        Ok(Ok(pair)) => pair,
        Ok(Err((st, code))) => return error(st, code),
        Err(_) => return error(StatusCode::GATEWAY_TIMEOUT, "het_gio_tai_anh"),
    };

    let candidate = if matches!(
        upstream_mime.as_str(),
        "" | "application/octet-stream" | "binary/octet-stream"
    ) {
        sniff_image_mime(&data).unwrap_or("")
    } else {
        upstream_mime.as_str()
    };
    let mime: &'static str = match candidate {
        "image/jpeg" | "image/jpg" => "image/jpeg",
        "image/png" => "image/png",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/avif" => "image/avif",
        "image/jxl" => "image/jxl",
        _ => return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong_phai_anh"),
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
