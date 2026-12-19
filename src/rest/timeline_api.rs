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
        CMD_FEED_NEARBY_PLACES, CMD_FEED_POST_ALBUM, CMD_FEED_POST_PHOTO, CMD_FEED_POST_TEXT,
        CMD_FEED_POST_VIDEO, CMD_FEED_REACTION, CMD_FEED_REACTIONS_LIST, CMD_FEED_UNREACT,
        CMD_LINK_PREVIEW, CMD_MUSIC_CATALOG, CMD_MUSIC_INFO, CMD_MUSIC_SEARCH, CMD_STICKER_CATES,
        CMD_STICKER_ITEMS, CMD_TIMELINE_FEED, CMD_TYPO_CATALOG, DEFAULT_TIMELINE_RECORD,
        FEED_SOURCE_TIMELINE, FeedReactionsConfig, MAX_PRIVACY_IDS, PostExtras, PostPrivacy,
        PostSong, SUBCMD_FEED_COMMENT, SUBCMD_FEED_COMMENT_LIST, SUBCMD_FEED_DELETE,
        SUBCMD_FEED_DETAIL, SUBCMD_FEED_NEARBY_PLACES, SUBCMD_FEED_POST_ALBUM,
        SUBCMD_FEED_POST_PHOTO, SUBCMD_FEED_POST_TEXT, SUBCMD_FEED_POST_VIDEO,
        SUBCMD_FEED_REACTION, SUBCMD_FEED_REACTIONS_LIST, SUBCMD_FEED_UNREACT,
        SUBCMD_LINK_PREVIEW, SUBCMD_MUSIC_CATALOG, SUBCMD_MUSIC_INFO, SUBCMD_MUSIC_SEARCH,
        SUBCMD_STICKER_CATES, SUBCMD_STICKER_ITEMS, SUBCMD_TIMELINE_FEED, SUBCMD_TYPO_CATALOG,
        TYPO_CATALOG_GROUP_FEED, TimelineCursor, TimelinePlace, TypofeedInfo,
        build_comments_list_params, build_create_album_post_params,
        build_create_photo_post_with_extras, build_create_text_post_with_extras,
        build_create_video_post_params, build_delete_post_params, build_feed_detail_params,
        build_link_preview_params, build_music_catalog_params, build_music_info_params,
        build_music_search_params, build_nearby_places_params, build_post_comment_params,
        build_react_params_with_context, build_reactions_list_params, build_sticker_cates_params,
        build_sticker_items_params, build_timeline_feed_params, build_unreact_params,
        default_android_feed_reactions, parse_comment, parse_comments_list, parse_feed_detail,
        parse_feed_reactions_config, parse_link_preview, parse_music_songs,
        parse_nearby_places_response, parse_posted_feed_id, parse_reactions_list,
        parse_sticker_cates, parse_sticker_items, parse_timeline_feed, validate_privacy,
    },
    upload::{
        MAX_TIMELINE_PHOTO_BYTES, MAX_TIMELINE_VIDEO_BYTES, upload_timeline_photo,
        upload_timeline_video,
    },
};

const ALLOWED_IMAGE_SUFFIXES: &[&str] = &[
    "zadn.vn",
    "zdn.vn",
    "zaloapp.com",
    "zalo.me",
    "zing.vn",
];

const ALLOWED_VIDEO_SUFFIXES: &[&str] = &[
    "zadn.vn",
    "zdn.vn",
    "zaloapp.com",
    "zalo.me",
    "zing.vn",
    "zalocdn.com",
    "dlfl.vn",
    "dlmd.me",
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
                .unwrap_or("Máy chủ trả mã lỗi")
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
                        "Không giải mã được dữ liệu phiên từ máy chủ".into(),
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

// Serialize read/merge/write so simultaneous feed/detail reads cannot lose observed IDs.
static TYPO_CATALOG_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Danh mục nền bài Nhật ký thật của Zalo (cmd 1413/0, nhóm 12 — Android tar.d/g1v.W0). Lưu đệm theo
/// expireTimeInSecs máy chủ trả (mặc định 20 phút như Android); lỗi mạng ⇒ dùng bản đệm cũ.
async fn typo_catalog(app: &App, uid: i64) -> Value {
    let path = app.zalo.dir.join(format!("timeline_typo_catalog_{uid}_g{TYPO_CATALOG_GROUP_FEED}.json"));
    let cached: Option<Value> = tokio::fs::read(&path).await.ok().and_then(|b| serde_json::from_slice(&b).ok());
    let now = now_ms();
    if let Some(c) = &cached {
        let fetched = c["fetched_ms"].as_i64().unwrap_or(0);
        let ttl = c["expire_ms"].as_i64().filter(|v| *v > 0).unwrap_or(1_200_000);
        let schema = c["pack_schema"].as_i64().unwrap_or(0);
        if now - fetched < ttl && schema == 2 {
            let mut items = c["items"].as_array().cloned().unwrap_or_default();
            let changed = super::typo_pack::hydrate_catalog_items(&app.zalo.dir, || app.zalo.mobile.http_client().ok(), &mut items).await;
            let items_val = json!(items);
            if changed {
                let mut record = c.clone();
                record["items"] = items_val.clone();
                if let Ok(bytes) = serde_json::to_vec(&record) {
                    if let Err(e) = crate::storage::write_private_atomic_async(&path, &bytes).await {
                        eprintln!("cannot persist typo catalog: {e}");
                    }
                }
            }
            return items_val;
        }
    }
    let params = TYPO_CATALOG_GROUP_FEED.to_le_bytes().to_vec();
    let data = match socket_json(app, CMD_TYPO_CATALOG, SUBCMD_TYPO_CATALOG, params).await {
        Ok(v) => v,
        Err(resp) => {
            eprintln!("[timeline] typo catalog status={}", resp.status());
            let Some(c) = cached else { return json!([]); };
            let mut items = c["items"].as_array().cloned().unwrap_or_default();
            super::typo_pack::hydrate_catalog_items(&app.zalo.dir, || app.zalo.mobile.http_client().ok(), &mut items).await;
            return json!(items);
        }
    };
    log_shape_once(&TYPO_CATALOG_SHAPE_LOGGED, "typo_catalog", &data);
    let d = data.get("data").filter(|v| v.is_object()).unwrap_or(&data);
    let mut items: Vec<Value> = d["effects"].as_array().map(|a| a.iter().filter_map(|e| {
        let id = e["id"].as_i64().filter(|v| *v > 0)?;
        let version = e["version"].as_i64().filter(|v| *v >= 0).unwrap_or(0);
        Some(json!({"id": id, "version": version, "preview": e["preview"].as_str().unwrap_or("").trim(),
            "name": e["name"].as_str().unwrap_or(""), "cate_id": e["cateID"], "cate_title": e["cate_title"].as_str().unwrap_or(""),
            "cate_order": e["cate_order"], "color": e["color"], "color_hint": e["color_hint"],
            "attachment": e["attachment"]}))
    }).collect()).unwrap_or_default();
    super::typo_pack::hydrate_catalog_items(&app.zalo.dir, || app.zalo.mobile.http_client().ok(), &mut items).await;
    let expire_ms = d["expireTimeInSecs"].as_i64().unwrap_or(0).saturating_mul(1000);
    let record = json!({"pack_schema": 2, "fetched_ms": now, "expire_ms": expire_ms, "items": items});
    if let Ok(bytes) = serde_json::to_vec(&record) {
        if let Err(e) = crate::storage::write_private_atomic_async(&path, &bytes).await {
            eprintln!("cannot persist typo catalog: {e}");
        }
    }
    record["items"].clone()
}

async fn observed_templates(app: &App, uid: i64, posts: &[crate::mobile::timeline::TimelinePost]) -> Value {
    let _guard = TYPO_CATALOG_LOCK.lock().await;
    let path = app.zalo.dir.join(format!("timeline_typofeed_{uid}.json"));
    let mut entries: Vec<Value> = match tokio::fs::read(&path).await {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(entries) => entries,
            Err(e) => { eprintln!("invalid typofeed catalog: {e}"); return json!([]); }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => { eprintln!("cannot read typofeed catalog: {e}"); return json!([]); },
    };
    for post in posts.iter().filter(|p| p.typofeed != 0) {
        let entry = json!({"typofeed_id": post.typofeed, "typofeed_info": post.typofeed_info,
            "sample": "Chữ mẫu", "ftype": post.ftype}); // không lưu chữ của bài (có thể chứa tên người)
        if let Some(old) = entries.iter_mut().find(|v| v["typofeed_id"] == post.typofeed && v["ftype"] == post.ftype) {
            *old = entry;
        } else { entries.push(entry); }
    }
    if !posts.is_empty() {
        if let Ok(bytes) = serde_json::to_vec(&entries) {
            if let Err(e) = crate::storage::write_private_atomic_async(&path, &bytes).await {
                eprintln!("cannot persist observed typofeed catalog: {e}");
            }
        }
    }
    json!(entries)
}

pub(super) async fn feed(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let session = match require_mobile(&app, &headers) { Ok(s) => s, Err(r) => return r };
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
    let page = parse_timeline_feed(&data, cursor.as_ref());
    observed_templates(&app, session.uid, &page.posts).await;
    Json(page).into_response()
}

pub(super) async fn post_detail(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(fid_str): Path<String>,
) -> Response {
    let session = match require_mobile(&app, &headers) { Ok(s) => s, Err(r) => return r };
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
        Some(post) => {
            observed_templates(&app, session.uid, std::slice::from_ref(&post)).await;
            Json(post).into_response()
        },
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
    let params = build_reactions_list_params(fid, last_uid, DEFAULT_DEVICE_TYPE);
    // Log protocol failures before converting them to HTTP; never log the user cursor.
    let result = match app.zalo.mobile
        .send_socket_command_with_meta(CMD_FEED_REACTIONS_LIST, SUBCMD_FEED_REACTIONS_LIST, params).await {
        Ok(raw) => unwrap_socket_data_for_gen(&app, raw).await,
        Err(err) => Err(err),
    };
    let data = match result {
        Ok(data) => data,
        Err(err) => {
            eprintln!("[timeline] reactions fid={} ec={:?} msg={}", fid, err.code(), err.to_string().replace(['\r', '\n'], " "));
            return mobile_error_response(err);
        }
    };
    log_shape_once(&REACTIONS_SHAPE_LOGGED, "reactions", &data);
    Json(parse_reactions_list(&data)).into_response()
}

static REACTIONS_SHAPE_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TYPO_CATALOG_SHAPE_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static REACTIONS_SETTINGS_SHAPE_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ghi MỘT lần tên khoá (không ghi giá trị) để đối chiếu bộ phân tích với phản hồi thật.
fn log_shape_once(flag: &std::sync::atomic::AtomicBool, what: &str, data: &Value) {
    if flag.swap(true, std::sync::atomic::Ordering::Relaxed) { return; }
    fn keys(v: &Value) -> String {
        match v {
            Value::Object(m) => m.iter().map(|(k, v)| match v {
                Value::Array(a) => format!("{k}[{}]{{{}}}", a.len(), a.first().map(keys).unwrap_or_default()),
                Value::Object(_) => format!("{k}{{{}}}", keys(v)),
                _ => k.clone(),
            }).collect::<Vec<_>>().join(","),
            Value::Array(a) => format!("[{}]{{{}}}", a.len(), a.first().map(keys).unwrap_or_default()),
            _ => String::new(),
        }
    }
    eprintln!("[timeline] {what} shape: {}", keys(data));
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
    let react_context = body
        .get("react_context")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, 10) as i32;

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

    // co20.java:141-177 (unreact 190/3) vs co20.java:17-22 (react 189/5)
    let (cmd, subcmd, params) = if new_reaction_id == 0 {
        let prev = if current_reaction_id > 0 {
            current_reaction_id
        } else {
            1
        };
        (
            CMD_FEED_UNREACT,
            SUBCMD_FEED_UNREACT,
            build_unreact_params(fid, prev, FEED_SOURCE_TIMELINE),
        )
    } else {
        (
            CMD_FEED_REACTION,
            SUBCMD_FEED_REACTION,
            build_react_params_with_context(
                fid,
                new_reaction_id,
                current_reaction_id,
                FEED_SOURCE_TIMELINE,
                react_context,
            ),
        )
    };
    if let Err(resp) = socket_json(&app, cmd, subcmd, params).await {
        return resp;
    }
    Json(json!({
        "ok": true,
        "feed_id": fid,
        "new_reaction_id": new_reaction_id,
        "current_reaction_id": current_reaction_id,
        "react_context": react_context,
    }))
    .into_response()
}

fn extract_id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Number(n) => n
            .as_i64()
            .map(|v| v.to_string())
            .or_else(|| n.as_u64().map(|v| v.to_string())),
        _ => None,
    }
}

fn resolve_user_pc_id(app: &App, raw: &str) -> Result<String, Response> {
    let trimmed = raw.trim();
    if crate::mobile::id_map::is_pc_id(trimmed) {
        let wire = app
            .zalo
            .mobile
            .id_map()
            .wire_mobile_id(crate::mobile::id_map::IdKind::User, trimmed);
        if !crate::mobile::id_map::is_pc_id(&wire) {
            return Ok(wire);
        }
        let own_uid = app
            .zalo
            .local_ingress()
            .map(|ing| ing.own_uid().to_owned())
            .or_else(|| app.zalo.active_uid());
        if own_uid.as_deref().map(str::trim) == Some(trimmed)
            && let Some(sess) = app.zalo.mobile.session_snapshot()
            && sess.uid > 0
        {
            return Ok(sess.uid.to_string());
        }
        return Err(super::error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
    }
    Ok(trimmed.to_owned())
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
    let reply_to_uid = match body.get("reply_to_uid").and_then(extract_id_text) {
        Some(raw) => match resolve_user_pc_id(&app, &raw) {
            Ok(resolved) => resolved.parse::<i64>().unwrap_or(0).max(0),
            Err(resp) => return resp,
        },
        None => 0,
    };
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

/// Danh sách cho UI/HA: mỗi mẫu đã gặp ⇒ id = mã typofeed (chuỗi), kèm typofeed_info nếu có.
fn presets_from_templates(templates: &Value) -> Vec<Value> {
    templates.as_array().map(|a| a.iter().filter_map(|t| {
        let id = t["typofeed_id"].as_i64().filter(|v| *v > 0)?;
        let mut p = json!({"id": id.to_string(), "typofeed_id": id, "ftype": t["ftype"],
            "sample": t["sample"], "typofeed_info": t["typofeed_info"]});
        // Phẳng hoá màu để UI xem trước (bg_color/text_color…) đọc trực tiếp như trước.
        if let Some(info) = t["typofeed_info"].as_object() {
            for (k, v) in info { p[k.as_str()] = v.clone(); }
        }
        Some(p)
    }).collect()).unwrap_or_default()
}
fn resolve_preset(body: &mut Value, catalog: &[Value]) -> Result<(), String> {
    let Some(id) = body.get("typo_preset") else { return Ok(()) };
    let id = match id { Value::String(s) => s.trim().to_owned(), Value::Number(n) => n.to_string(), _ => return Err("typo_preset_khong_hop_le".into()) };
    if body.get("typofeed").is_some() || body.get("typofeed_id").is_some() { return Err("typo_preset_typofeed_xung_dot".into()); }
    let preset = catalog.iter().find(|p| p["id"].as_str() == Some(id.as_str())).ok_or("typo_preset_khong_tim_thay")?;
    body["typofeed_id"] = preset["typofeed_id"].clone();
    if !preset["typofeed_info"].is_null() { body["typofeed"] = preset["typofeed_info"].clone(); }
    body.as_object_mut().unwrap().remove("typo_preset");
    Ok(())
}
#[derive(Debug, PartialEq, Eq)]
enum MultipartPayload {
    Photo(Vec<u8>),
    Album(Vec<Vec<u8>>),
    Video { bytes: Vec<u8>, ext: String },
}

fn validate_photo_bytes(bytes: &[u8]) -> Result<(u32, u32), &'static str> {
    if bytes.len() > MAX_TIMELINE_PHOTO_BYTES {
        return Err("anh_qua_lon");
    }
    if !matches!(
        crate::zalo::image_size::format(bytes),
        Some("jpg" | "png" | "webp")
    ) {
        return Err("anh_khong_hop_le");
    }
    let (w, h) = crate::zalo::image_size::image_size(bytes);
    if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
        return Err("anh_khong_hop_le");
    }
    Ok((w, h))
}

fn validate_http_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 4096
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("link_url_khong_hop_le");
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "link_url_khong_hop_le")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("link_url_khong_hop_le");
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err("link_url_khong_hop_le");
    }
    Ok(trimmed.to_owned())
}

async fn feed_reactions_config(
    app: &App,
    session: &MobileSession,
) -> (FeedReactionsConfig, &'static str) {
    if let Some(raw_json) = session.feed_reactions_json.as_deref() {
        if let Ok(v) = serde_json::from_str::<Value>(raw_json) {
            if let Some(cfg) = parse_feed_reactions_config(&v) {
                return (cfg, "session_settings");
            }
        }
    }

    let path = app
        .zalo
        .dir
        .join(format!("timeline_feed_reactions_{}.json", session.uid));
    let now = now_ms();
    let cached: Option<Value> = tokio::fs::read(&path)
        .await
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let cached_cfg = cached
        .as_ref()
        .and_then(|c| c.get("config").cloned())
        .and_then(|v| serde_json::from_value::<FeedReactionsConfig>(v).ok())
        .filter(|cfg| !cfg.items.is_empty());

    if let (Some(c), Some(cfg)) = (&cached, &cached_cfg) {
        let fetched = c.get("fetched_ms").and_then(Value::as_i64).unwrap_or(0);
        if now.saturating_sub(fetched) < 21_600_000 {
            return (cfg.clone(), "remote_settings_cache");
        }
    }

    if let Ok(raw) = app.zalo.mobile.fetch_remote_settings(&["social"]).await {
        log_shape_once(
            &REACTIONS_SETTINGS_SHAPE_LOGGED,
            "feed_reactions_settings",
            &raw,
        );
        if let Some(cfg) = parse_feed_reactions_config(&raw) {
            let record = json!({"fetched_ms": now, "config": &cfg});
            if let Ok(bytes) = serde_json::to_vec(&record) {
                if let Err(e) = crate::storage::write_private_atomic_async(&path, &bytes).await {
                    eprintln!("cannot persist feed reactions config: {e}");
                }
            }
            return (cfg, "remote_settings");
        }
    }

    if let Some(cfg) = cached_cfg {
        return (cfg, "remote_settings_stale");
    }

    (default_android_feed_reactions(), "android_default_ew9")
}

fn multipart_post(mut att: super::attachment::Attachment) -> Result<(Value, MultipartPayload), String> {
    let mut body = json!({});
    for (key, value) in att.fields {
        let value = if matches!(
            key.as_str(),
            "tags"
                | "privacy_ids"
                | "location"
                | "checkin"
                | "typofeed"
                | "typofeed_id"
                | "sticker_id"
                | "width"
                | "height"
                | "song"
        ) {
            serde_json::from_str(&value).map_err(|_| format!("{key}_khong_hop_le"))?
        } else {
            Value::String(value)
        };
        body[&key] = value;
    }

    if att.files.contains_key("video") && att.files.len() > 1 {
        return Err("khong_ho_tro:video_va_anh_cung_bai".into());
    }

    let video_via_file_key = !att.files.contains_key("video")
        && att.files.len() == 1
        && body["type"] == "video"
        && att
            .files
            .get("file")
            .is_some_and(|p| crate::zalo::image_size::format(&p.data).is_none());

    if att.files.contains_key("video") || video_via_file_key {
        if att.files.len() != 1 {
            return Err("khong_ho_tro:video_va_anh_cung_bai".into());
        }
        let part = att.files.into_iter().next().unwrap().1;
        if body.get("type").is_none() {
            body["type"] = json!("video");
        }
        if body["type"] != "video" {
            return Err("video_can_type_video".into());
        }
        if part.data.is_empty() {
            return Err("video_khong_hop_le".into());
        }
        if part.data.len() > MAX_TIMELINE_VIDEO_BYTES {
            return Err("video_qua_lon".into());
        }
        if crate::zalo::image_size::format(&part.data).is_some() {
            return Err("khong_ho_tro:video_va_anh_cung_bai".into());
        }
        if body.get("video_id").is_some() {
            return Err("video_input_xung_dot".into());
        }
        let raw_ext = part
            .filename
            .rsplit('.')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let ext = match raw_ext.as_str() {
            "mp4" | "mov" | "webm" => raw_ext,
            _ => "mp4".to_owned(),
        };
        if body.get("width").is_none() || body["width"].is_null() {
            body["width"] = json!(720);
        }
        if body.get("height").is_none() || body["height"].is_null() {
            body["height"] = json!(1280);
        }
        return Ok((
            body,
            MultipartPayload::Video {
                bytes: part.data,
                ext,
            },
        ));
    }

    if att.files.is_empty() {
        return Err("chua_ho_tro:photos".into());
    }

    let parts: Vec<Vec<u8>> = if att.files.len() == 1 && att.files.contains_key("file") {
        vec![att.files.remove("file").unwrap().data]
    } else {
        let mut indexed: Vec<(usize, Vec<u8>)> = Vec::with_capacity(att.files.len());
        for (key, part) in att.files {
            let Some(idx) = key
                .strip_prefix("file_")
                .and_then(|s| s.parse::<usize>().ok())
            else {
                return Err("chua_ho_tro:photos".into());
            };
            indexed.push((idx, part.data));
        }
        indexed.sort_by_key(|(idx, _)| *idx);
        indexed.into_iter().map(|(_, data)| data).collect()
    };

    if body.get("video").is_some() || body["type"] == "video" {
        return Err("khong_ho_tro:video_va_anh_cung_bai".into());
    }

    if parts.len() == 1 {
        let bytes = parts.into_iter().next().unwrap();
        if body.get("type").is_none() {
            body["type"] = json!("photo");
        }
        if body["type"] != "photo" {
            return Err("file_can_type_photo".into());
        }
        if ["data_base64", "photo_id", "width", "height", "photos", "video_id"]
            .iter()
            .any(|k| body.get(*k).is_some())
        {
            return Err("photo_input_xung_dot".into());
        }
        validate_photo_bytes(&bytes)?;
        return Ok((body, MultipartPayload::Photo(bytes)));
    }

    if parts.len() > 20 {
        return Err("album_qua_20_anh".into());
    }
    if body.get("type").is_none() {
        body["type"] = json!("album");
    }
    if body["type"] != "album" {
        return Err("chua_ho_tro:photos".into());
    }
    if ["data_base64", "photo_id", "width", "height", "photos", "video_id"]
        .iter()
        .any(|k| body.get(*k).is_some())
    {
        return Err("photo_input_xung_dot".into());
    }
    for bytes in &parts {
        validate_photo_bytes(bytes)?;
    }
    Ok((body, MultipartPayload::Album(parts)))
}

fn parse_privacy_kind(body: &Value) -> Result<PostPrivacy, String> {
    match body.get("privacy") {
        None | Some(Value::Null) => Ok(PostPrivacy::OnlyMe),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "" | "only_me" | "1" => Ok(PostPrivacy::OnlyMe),
            "friends" | "0" => Ok(PostPrivacy::Friends),
            "some" | "2" => Ok(PostPrivacy::Some),
            "except" | "3" => Ok(PostPrivacy::Except),
            _ => Err("chua_ho_tro:privacy".into()),
        },
        Some(Value::Number(n)) => match n.as_i64() {
            Some(1) => Ok(PostPrivacy::OnlyMe),
            Some(0) => Ok(PostPrivacy::Friends),
            Some(2) => Ok(PostPrivacy::Some),
            Some(3) => Ok(PostPrivacy::Except),
            _ => Err("chua_ho_tro:privacy".into()),
        },
        _ => Err("chua_ho_tro:privacy".into()),
    }
}

/// Reject unknown settings before any upload/write: silently dropping one can change the audience.
fn validate_post_request(body: &Value) -> Result<(&str, PostPrivacy, Option<TypofeedInfo>, PostExtras), String> {
    let fields = body.as_object().ok_or("json_phai_la_object")?;
    let video = fields.contains_key("video") || fields.contains_key("video_id") || body["type"] == "video";
    let photo = ["data_base64", "photo_id", "photos", "image"]
        .iter()
        .any(|k| fields.contains_key(*k))
        || matches!(body["type"].as_str(), Some("photo" | "album"));
    if video && photo {
        return Err("khong_ho_tro:video_va_anh_cung_bai".into());
    }
    for key in fields.keys() {
        if !matches!(
            key.as_str(),
            "account"
                | "type"
                | "text"
                | "caption"
                | "privacy"
                | "privacy_ids"
                | "typofeed_id"
                | "typofeed"
                | "tags"
                | "location"
                | "checkin"
                | "photo_id"
                | "width"
                | "height"
                | "data_base64"
                | "photos"
                | "video_id"
                | "sticker_id"
                | "link_url"
                | "song"
        ) {
            return Err(format!("chua_ho_tro:{key}"));
        }
    }
    let kind = match body.get("type") {
        None => "text",
        Some(v) => v.as_str().ok_or("type_khong_hop_le")?,
    };
    if !matches!(kind, "text" | "photo" | "album" | "video" | "sticker" | "link") {
        return Err(format!("chua_ho_tro:{kind}"));
    }
    let privacy = parse_privacy_kind(body)?;
    let privacy_ids: Vec<i32> = match body.get("privacy_ids") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            if arr.len() > 500 {
                return Err("privacy_ids_qua_100".into());
            }
            let mut seen = std::collections::HashSet::with_capacity(arr.len());
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let parsed = match item {
                    Value::Number(n) => n.as_i64(),
                    Value::String(s) => s.trim().parse::<i64>().ok(),
                    _ => None,
                }
                .filter(|&v| v > 0 && v <= i32::MAX as i64)
                .ok_or("privacy_ids_khong_hop_le")?;
                let id = parsed as i32;
                if seen.insert(id) {
                    out.push(id);
                }
            }
            if out.len() > MAX_PRIVACY_IDS {
                return Err("privacy_ids_qua_100".into());
            }
            out
        }
        _ => return Err("privacy_ids_khong_hop_le".into()),
    };
    for key in ["text", "caption"] {
        if body.get(key).is_some_and(|v| !v.is_string()) { return Err(format!("{key}_khong_hop_le")); }
    }
    if body.get("text").is_some() && body.get("caption").is_some() {
        return Err("text_caption_xung_dot".into());
    }
    let typofeed_id = match body.get("typofeed_id") {
        None => 0,
        Some(v) => v.as_i64().and_then(|n| i32::try_from(n).ok()).filter(|n| *n >= 0)
            .ok_or("typofeed_id_khong_hop_le")?,
    };
    let tf = match body.get("typofeed").filter(|v| !v.is_null()) {
        Some(v) => {
            let obj = v.as_object().ok_or("typofeed_khong_hop_le")?;
            for key in obj.keys() {
                if !matches!(key.as_str(), "typo_type" | "text_color" | "bg_color" | "ratio" | "align" | "type_bg_render") {
                    return Err(format!("chua_ho_tro:typofeed.{key}"));
                }
            }
            Some(serde_json::from_value::<TypofeedInfo>(v.clone()).map_err(|_| "typofeed_khong_hop_le")?)
        }
        None => None,
    };
    if tf.as_ref().is_some_and(|tf| !tf.ratio.is_finite() || tf.ratio <= 0.0) { return Err("typofeed_ratio_khong_hop_le".into()); }
    if tf.is_some() && typofeed_id == 0 { return Err("typofeed_thieu_id".into()); }
    if let Some(obj) = body.get("location").and_then(Value::as_object) {
        for key in obj.keys() {
            if !matches!(key.as_str(), "longitude" | "latitude" | "name") {
                return Err(format!("chua_ho_tro:location.{key}"));
            }
        }
    }
    let sticker_id = match body.get("sticker_id") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .filter(|n| *n >= 0)
            .ok_or("sticker_id_khong_hop_le")?,
    };
    let song = match body.get("song").filter(|v| !v.is_null()) {
        Some(v) => {
            let obj = v.as_object().ok_or("song_khong_hop_le")?;
            for key in obj.keys() {
                if !matches!(key.as_str(), "id" | "enable_lyric") {
                    return Err(format!("chua_ho_tro:song.{key}"));
                }
            }
            Some(serde_json::from_value::<PostSong>(v.clone()).map_err(|_| "song_khong_hop_le")?)
        }
        None => None,
    };
    let extras: PostExtras = serde_json::from_value(json!({
        "typofeed_id": typofeed_id,
        "tags": body.get("tags").cloned().unwrap_or(json!([])),
        "privacy_ids": privacy_ids,
        "location": body.get("location").cloned().unwrap_or(Value::Null),
        "checkin": body.get("checkin").cloned().unwrap_or(json!(false)),
        "sticker_id": sticker_id,
        "song": song,
    })).map_err(|_| "tags_location_checkin_khong_hop_le")?;
    extras.validate().map_err(|e| e.to_string())?;
    validate_privacy(privacy, &extras.privacy_ids).map_err(|e| e.to_string())?;

    match kind {
        "text" => {
            for key in ["photo_id", "width", "height", "data_base64", "photos", "video_id", "link_url"] {
                if body.get(key).is_some() {
                    return Err(format!("chua_ho_tro:text.{key}"));
                }
            }
            if extras.sticker_id > 0 {
                return Err("chua_ho_tro:text.sticker_id".into());
            }
            if extras.song.is_some() {
                return Err("chua_ho_tro:text.song".into());
            }
        }
        "photo" => {
            if extras.checkin {
                return Err("chua_ho_tro:photo.checkin".into());
            }
            if extras.sticker_id > 0 {
                return Err("chua_ho_tro:photo.sticker_id".into());
            }
            for key in ["photos", "video_id", "link_url"] {
                if body.get(key).is_some() {
                    return Err(format!("chua_ho_tro:photo.{key}"));
                }
            }
        }
        "album" => {
            if extras.checkin {
                return Err("chua_ho_tro:album.checkin".into());
            }
            if extras.sticker_id > 0 {
                return Err("chua_ho_tro:album.sticker_id".into());
            }
            if tf.is_some() {
                return Err("chua_ho_tro:album.typofeed".into());
            }
            for key in ["photo_id", "width", "height", "data_base64", "video_id", "link_url"] {
                if body.get(key).is_some() {
                    return Err(format!("chua_ho_tro:album.{key}"));
                }
            }
        }
        "video" => {
            if extras.checkin {
                return Err("chua_ho_tro:video.checkin".into());
            }
            if extras.sticker_id > 0 {
                return Err("chua_ho_tro:video.sticker_id".into());
            }
            if extras.song.is_some() {
                return Err("chua_ho_tro:video.song".into());
            }
            if tf.is_some() {
                return Err("chua_ho_tro:video.typofeed".into());
            }
            for key in ["photo_id", "data_base64", "photos", "link_url"] {
                if body.get(key).is_some() {
                    return Err(format!("chua_ho_tro:video.{key}"));
                }
            }
        }
        "sticker" => {
            if extras.checkin {
                return Err("chua_ho_tro:sticker.checkin".into());
            }
            if extras.sticker_id <= 0 {
                return Err("sticker_id_khong_hop_le".into());
            }
            if tf.is_some() || extras.typofeed_id > 0 {
                return Err("chua_ho_tro:sticker.typofeed".into());
            }
            if extras.song.is_some() {
                return Err("chua_ho_tro:sticker.song".into());
            }
            for key in ["photo_id", "width", "height", "data_base64", "photos", "video_id", "link_url"] {
                if body.get(key).is_some() {
                    return Err(format!("chua_ho_tro:sticker.{key}"));
                }
            }
        }
        "link" => {
            if extras.checkin {
                return Err("chua_ho_tro:link.checkin".into());
            }
            let raw_url = body
                .get("link_url")
                .and_then(Value::as_str)
                .ok_or("link_url_khong_hop_le")?;
            validate_http_url(raw_url)?;
            if tf.is_some() || extras.typofeed_id > 0 {
                return Err("chua_ho_tro:link.typofeed".into());
            }
            if extras.sticker_id > 0 {
                return Err("chua_ho_tro:link.sticker_id".into());
            }
            if extras.song.is_some() {
                return Err("chua_ho_tro:link.song".into());
            }
            for key in ["photo_id", "width", "height", "data_base64", "photos", "video_id"] {
                if body.get(key).is_some() {
                    return Err(format!("chua_ho_tro:link.{key}"));
                }
            }
        }
        _ => {}
    }
    Ok((kind, privacy, tf, extras))
}

fn options_catalog() -> Value {
    json!({
        "version": 1, "default_privacy": "only_me",
        "types": ["text", "photo", "album", "video", "sticker", "link"], "privacy": ["only_me", "friends", "some", "except"],
        "limits": {
            "text_utf8_bytes": 10000,
            "tags": 255,
            "privacy_ids_max": MAX_PRIVACY_IDS,
            "json_bytes": super::MAX_JSON,
            "album_min_photos": 2,
            "album_max_photos": 20,
            "photos_per_post": 20,
            "photo_bytes": MAX_TIMELINE_PHOTO_BYTES,
            "video_bytes": MAX_TIMELINE_VIDEO_BYTES
        },
        "typofeed": {"fields": ["typo_type", "text_color", "bg_color", "ratio", "align", "type_bg_render"],
            "colors": {"encoding": "signed_i32", "values": []},
            "backgrounds": [], "fonts": [], "font_sizes": [], "alignments": [], "render_types": [],
            "catalog_status": "observed", "templates": [], "source": "account_feed", "preview_images_available": false, "catalog_endpoint": null,
            "reason": "Chỉ các mã đã gặp trong feed tài khoản; nguồn di động không cung cấp catalog/phông/ảnh nền."},
        "supported_settings": {
            "text": ["privacy", "privacy_ids", "typofeed_id", "typofeed", "tags", "location", "checkin"],
            "photo": ["privacy", "privacy_ids", "typofeed_id", "typofeed", "tags", "location", "song"],
            "album": ["privacy", "privacy_ids", "typofeed_id", "tags", "location", "song"],
            "video": ["privacy", "privacy_ids", "typofeed_id", "tags", "location", "width", "height"],
            "sticker": ["privacy", "privacy_ids", "sticker_id", "tags", "location"],
            "link": ["privacy", "privacy_ids", "link_url", "tags", "location"]
        },
        "unsupported": ["story", "public", "custom", "schedule_at", "expires_in", "comments_enabled",
            "font", "font_size", "gradient", "background_url", "add_mutual_timeline"],
        "unsupported_error_prefix": "chua_ho_tro:",
        "photo_input": ["photo_id+width+height", "data_base64 (within JSON limit)", "multipart /api/timeline/post", "multipart /api/timeline/post_photo"]
    })
}

pub(super) async fn post_options(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let mut options = options_catalog();
    if let Some(session) = app.zalo.mobile.session_with_gen().map(|(_, s)| s) {
        let templates = observed_templates(&app, session.uid, &[]).await;
        options["typo_presets"] = json!(presets_from_templates(&templates));
        options["typofeed"]["templates"] = templates;
        options["typo_catalog"] = typo_catalog(&app, session.uid).await;
        let (reactions_cfg, reactions_source) = feed_reactions_config(&app, &session).await;
        options["reactions"] = json!(reactions_cfg.items);
        options["reactions_enabled"] = json!(reactions_cfg.enabled);
        options["reactions_source"] = json!(reactions_source);
    }
    Json(options).into_response()
}

pub(super) async fn create_post(State(app): State<Arc<App>>, request: Request) -> Response {
    let (session_gen, session) = match require_mobile_with_gen(&app, request.headers()) {
        Ok(s) => s, Err(resp) => return resp,
    };
    let multipart = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.to_ascii_lowercase().starts_with("multipart/form-data"));
    let (mut body, media) = if multipart {
        let att = match super::attachment::read_limited(request, MAX_TIMELINE_VIDEO_BYTES + super::MAX_JSON + 8192).await { Ok(a) => a, Err(e) => return e };
        match multipart_post(att) { Ok((b, m)) => (b, Some(m)), Err(e) => return error(StatusCode::BAD_REQUEST, &e) }
    } else {
        (match super::send::body(request).await { Ok(v) => v, Err(e) => return e }, None)
    };
    let expected_account = app.zalo.mobile.routing_uid();
    if multipart && body.get("account").is_some_and(|v| v.as_str() != expected_account.as_deref()) {
        return error(StatusCode::BAD_REQUEST, "account_xung_dot");
    }
    if body.get("typo_preset").is_some() {
        let catalog = presets_from_templates(&observed_templates(&app, session.uid, &[]).await);
        if let Err(e) = resolve_preset(&mut body, &catalog) { return error(StatusCode::BAD_REQUEST, &e); }
    }
    if let Some(tags) = body.get_mut("tags").and_then(Value::as_array_mut) {
        for tag in tags.iter_mut() {
            let Some(raw) = extract_id_text(tag) else {
                continue;
            };
            if crate::mobile::id_map::is_pc_id(&raw) {
                let wire = match resolve_user_pc_id(&app, &raw) {
                    Ok(c) => c,
                    Err(resp) => return resp,
                };
                let uid_i32 = match wire.parse::<u32>().ok().filter(|&v| v > 0) {
                    Some(id) => id as i32,
                    None => return super::error(StatusCode::BAD_REQUEST, "tags_khong_hop_le"),
                };
                *tag = json!(uid_i32);
            }
        }
    }
    let should_resolve_privacy_ids = match body.get("privacy_ids") {
        Some(Value::Array(ids)) => match parse_privacy_kind(&body) {
            Ok(p) if !p.requires_list() && !ids.is_empty() => false,
            Ok(_) if ids.len() > 500 => {
                return error(StatusCode::BAD_REQUEST, "privacy_ids_qua_100");
            }
            Ok(_) => true,
            Err(_) => false,
        },
        _ => false,
    };
    if should_resolve_privacy_ids {
        if let Some(ids) = body.get_mut("privacy_ids").and_then(Value::as_array_mut) {
            for item in ids.iter_mut() {
                let Some(raw) = extract_id_text(item) else {
                    continue;
                };
                if crate::mobile::id_map::is_pc_id(&raw) {
                    let wire = match resolve_user_pc_id(&app, &raw) {
                        Ok(c) => c,
                        Err(resp) => return resp,
                    };
                    let uid_i32 = match wire
                        .parse::<u32>()
                        .ok()
                        .filter(|&v| v > 0 && v <= i32::MAX as u32)
                    {
                        Some(id) => id as i32,
                        None => return super::error(StatusCode::BAD_REQUEST, "privacy_ids_khong_hop_le"),
                    };
                    if uid_i32 as i64 == session.uid {
                        return super::error(StatusCode::BAD_REQUEST, "privacy_ids_khong_hop_le");
                    }
                    *item = json!(uid_i32);
                } else if raw.parse::<i64>().ok().filter(|&v| v > 0) == Some(session.uid) {
                    return super::error(StatusCode::BAD_REQUEST, "privacy_ids_khong_hop_le");
                }
            }
        }
    }
    let (kind, privacy, typofeed, extras) = match validate_post_request(&body) {
        Ok(v) => v, Err(e) => return error(StatusCode::BAD_REQUEST, &e),
    };
    let text = body.get("text").or_else(|| body.get("caption")).and_then(Value::as_str).unwrap_or("");
    let (cmd, subcmd, params) = match kind {
        "photo" => {
            let file_bytes = match media {
                Some(MultipartPayload::Photo(bytes)) => Some(bytes),
                Some(_) => return error(StatusCode::BAD_REQUEST, "photo_input_xung_dot"),
                None => None,
            };
            let (id, width, height) = if file_bytes.is_some() || body.get("data_base64").is_some() {
                if ["photo_id", "width", "height"].iter().any(|key| body.get(*key).is_some()) {
                    return error(StatusCode::BAD_REQUEST, "photo_input_xung_dot");
                }
                let bytes = match file_bytes.or_else(|| body.get("data_base64").and_then(Value::as_str).and_then(|s| STANDARD.decode(s).ok())) {
                    Some(v) if !v.is_empty() => v,
                    _ => return error(StatusCode::BAD_REQUEST, "data_base64_khong_hop_le"),
                };
                let (w, h) = match validate_photo_bytes(&bytes) {
                    Ok(dims) => dims,
                    Err(e) => return error(StatusCode::BAD_REQUEST, e),
                };
                // Validate caption/options before creating an uploaded resource.
                if let Err(e) = build_create_photo_post_with_extras(1, text, privacy, w as i32, h as i32, now_ms(), DEFAULT_DEVICE_TYPE, &extras) {
                    return mobile_error_response(e);
                }
                let client = match app.zalo.mobile.http_client() { Ok(c) => c, Err(e) => return mobile_error_response(e) };
                let id = match upload_timeline_photo(&client, &session, &bytes, w, h, None, Some((&app.zalo.mobile, session_gen))).await {
                    Ok(id) => id,
                    Err(MobileError::SessionExpired { code, message }) => {
                        app.zalo.mobile.mark_session_expired_for_gen(session_gen, code, &message).await;
                        return mobile_error_response(MobileError::SessionExpired { code, message });
                    }
                    Err(e) => return mobile_error_response(e),
                };
                (id, w as i32, h as i32)
            } else {
                let id = body.get("photo_id").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
                let dimension = |key: &str| body.get(key).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).filter(|n| *n > 0);
                match (id.filter(|n| *n > 0), dimension("width"), dimension("height")) {
                    (Some(id), Some(w), Some(h)) => (id, w, h),
                    _ => return error(StatusCode::BAD_REQUEST, "photo_id_width_height_khong_hop_le"),
                }
            };
            (
                CMD_FEED_POST_PHOTO,
                SUBCMD_FEED_POST_PHOTO,
                build_create_photo_post_with_extras(id, text, privacy, width, height, now_ms(), DEFAULT_DEVICE_TYPE, &extras),
            )
        }
        "album" => {
            let photos: Vec<(i64, i32, i32)> = match media {
                Some(MultipartPayload::Album(list)) => {
                    if body.get("photos").is_some() {
                        return error(StatusCode::BAD_REQUEST, "photo_input_xung_dot");
                    }
                    let mut measured = Vec::with_capacity(list.len());
                    for bytes in list {
                        let (w, h) = match validate_photo_bytes(&bytes) {
                            Ok(dims) => dims,
                            Err(e) => return error(StatusCode::BAD_REQUEST, e),
                        };
                        measured.push((bytes, w, h));
                    }
                    // Pre-validate caption/extras before uploading any photo.
                    if let Err(e) = build_create_album_post_params(&[(1, 10, 10), (2, 10, 10)], text, privacy, now_ms(), DEFAULT_DEVICE_TYPE, &extras) {
                        return mobile_error_response(e);
                    }
                    let client = match app.zalo.mobile.http_client() { Ok(c) => c, Err(e) => return mobile_error_response(e) };
                    let mut uploaded = Vec::with_capacity(measured.len());
                    for (bytes, w, h) in measured {
                        let pid = match upload_timeline_photo(&client, &session, &bytes, w, h, None, Some((&app.zalo.mobile, session_gen))).await {
                            Ok(pid) => pid,
                            Err(MobileError::SessionExpired { code, message }) => {
                                app.zalo.mobile.mark_session_expired_for_gen(session_gen, code, &message).await;
                                return mobile_error_response(MobileError::SessionExpired { code, message });
                            }
                            Err(e) => return mobile_error_response(e),
                        };
                        uploaded.push((pid, w as i32, h as i32));
                    }
                    uploaded
                }
                Some(_) => return error(StatusCode::BAD_REQUEST, "photo_input_xung_dot"),
                None => {
                    let Some(arr) = body.get("photos").and_then(Value::as_array) else {
                        return error(StatusCode::BAD_REQUEST, "photos_khong_hop_le");
                    };
                    if arr.len() < 2 {
                        return error(StatusCode::BAD_REQUEST, "photos_khong_hop_le");
                    }
                    if arr.len() > 20 {
                        return error(StatusCode::BAD_REQUEST, "album_qua_20_anh");
                    }
                    let mut parsed = Vec::with_capacity(arr.len());
                    for item in arr {
                        let pid = item.get("photo_id").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())).filter(|n| *n > 0);
                        let w = item.get("width").and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).filter(|n| *n > 0);
                        let h = item.get("height").and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).filter(|n| *n > 0);
                        match (pid, w, h) {
                            (Some(id), Some(w), Some(h)) => parsed.push((id, w, h)),
                            _ => return error(StatusCode::BAD_REQUEST, "photos_khong_hop_le"),
                        }
                    }
                    parsed
                }
            };
            (
                CMD_FEED_POST_ALBUM,
                SUBCMD_FEED_POST_ALBUM,
                build_create_album_post_params(&photos, text, privacy, now_ms(), DEFAULT_DEVICE_TYPE, &extras),
            )
        }
        "video" => {
            let (video_id, width, height) = match media {
                Some(MultipartPayload::Video { bytes, ext }) => {
                    if body.get("video_id").is_some() {
                        return error(StatusCode::BAD_REQUEST, "video_input_xung_dot");
                    }
                    let dim_or = |key: &str, default_val: i32| -> Result<i32, Response> {
                        match body.get(key) {
                            None | Some(Value::Null) => Ok(default_val),
                            Some(v) => v
                                .as_i64()
                                .and_then(|n| i32::try_from(n).ok())
                                .filter(|n| *n > 0)
                                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "kich_thuoc_video_khong_hop_le")),
                        }
                    };
                    let w = match dim_or("width", 720) { Ok(v) => v, Err(r) => return r };
                    let h = match dim_or("height", 1280) { Ok(v) => v, Err(r) => return r };
                    if let Err(e) = build_create_video_post_params("1", text, privacy, w, h, now_ms(), &extras) {
                        return mobile_error_response(e);
                    }
                    let client = match app.zalo.mobile.http_client() { Ok(c) => c, Err(e) => return mobile_error_response(e) };
                    let vid = match upload_timeline_video(&client, &session, &bytes, &ext, w as u32, h as u32, None, Some((&app.zalo.mobile, session_gen))).await {
                        Ok(vid) => vid,
                        Err(MobileError::SessionExpired { code, message }) => {
                            app.zalo.mobile.mark_session_expired_for_gen(session_gen, code, &message).await;
                            return mobile_error_response(MobileError::SessionExpired { code, message });
                        }
                        Err(e) => return mobile_error_response(e),
                    };
                    (vid, w, h)
                }
                Some(_) => return error(StatusCode::BAD_REQUEST, "video_input_xung_dot"),
                None => {
                    let vid = body.get("video_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                    let w = body.get("width").and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).filter(|n| *n > 0);
                    let h = body.get("height").and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).filter(|n| *n > 0);
                    match (vid, w, h) {
                        (Some(v), Some(w), Some(h)) => (v.to_owned(), w, h),
                        _ => return error(StatusCode::BAD_REQUEST, "video_id_width_height_khong_hop_le"),
                    }
                }
            };
            (
                CMD_FEED_POST_VIDEO,
                SUBCMD_FEED_POST_VIDEO,
                build_create_video_post_params(&video_id, text, privacy, width, height, now_ms(), &extras),
            )
        }
        "sticker" => (
            CMD_FEED_POST_TEXT,
            SUBCMD_FEED_POST_TEXT,
            build_create_text_post_with_extras(text, privacy, None, now_ms(), DEFAULT_DEVICE_TYPE, &extras),
        ),
        "link" => {
            let link_url = body.get("link_url").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let link_text = if text.trim().is_empty() {
                link_url.to_owned()
            } else if text.contains(link_url) {
                text.to_owned()
            } else {
                format!("{}\n{}", text.trim(), link_url)
            };
            // Android FeedLinkAsyncOperation in dj8.invokeSuspend was skipped by JADX,
            // so Ralo sends verified 1233/4 text+URL without guessing an unverified packet.
            (
                CMD_FEED_POST_TEXT,
                SUBCMD_FEED_POST_TEXT,
                build_create_text_post_with_extras(&link_text, privacy, None, now_ms(), DEFAULT_DEVICE_TYPE, &extras),
            )
        }
        _ => (
            CMD_FEED_POST_TEXT,
            SUBCMD_FEED_POST_TEXT,
            build_create_text_post_with_extras(text, privacy, typofeed.as_ref(), now_ms(), DEFAULT_DEVICE_TYPE, &extras),
        ),
    };
    let params = match params { Ok(p) => p, Err(e) => return mobile_error_response(e) };
    let data = match socket_json(&app, cmd, subcmd, params).await { Ok(d) => d, Err(resp) => return resp };
    Json(json!({"ok": true, "feed_id": parse_posted_feed_id(&data), "privacy": privacy, "data": data})).into_response()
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
    for key in att.fields.keys() {
        if !matches!(key.as_str(), "caption" | "privacy" | "account" | "typofeed_id" | "typofeed") {
            return error(StatusCode::BAD_REQUEST, &format!("chua_ho_tro:{key}"));
        }
    }
    if att.files.len() != 1 {
        return error(StatusCode::BAD_REQUEST, "chua_ho_tro:photos");
    }
    let id = match att.fields.get("typofeed_id") {
        None => 0,
        Some(v) => match v.parse::<i32>() { Ok(n) if n >= 0 => n, _ => return error(StatusCode::BAD_REQUEST, "typofeed_id_khong_hop_le") },
    };
    let tf: Value = match att.fields.get("typofeed") {
        None => Value::Null,
        Some(v) => match serde_json::from_str(v) { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "typofeed_khong_hop_le") },
    };
    let privacy_body = json!({"type":"photo", "privacy": att.fields.get("privacy"), "typofeed_id":id, "typofeed":tf});
    let (privacy, extras) = match validate_post_request(&privacy_body) {
        Ok((_, privacy, _, extras)) => (privacy, extras),
        Err(e) => return error(StatusCode::BAD_REQUEST, &e),
    };
    if caption.len() > crate::mobile::timeline::MAX_POST_UTF8_BYTES {
        return error(StatusCode::BAD_REQUEST, "caption_qua_dai");
    }

    let (measured_w, measured_h) = crate::zalo::image_size::image_size(&part.data);
    let width = if measured_w > 0 { measured_w } else { 720 };
    let height = if measured_h > 0 { measured_h } else { 720 };

    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(err) => return mobile_error_response(err),
    };
    let photo_id = match upload_timeline_photo(&client, &session, &part.data, width, height, None, Some((&app.zalo.mobile, session_gen))).await {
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

    let params = match build_create_photo_post_with_extras(
        photo_id,
        caption,
        privacy,
        width as i32,
        height as i32,
        now_ms(),
        DEFAULT_DEVICE_TYPE,
        &extras,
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

pub(super) async fn link_preview(State(app): State<Arc<App>>, request: Request) -> Response {
    if let Err(resp) = require_mobile(&app, request.headers()) {
        return resp;
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let raw_url = body.get("url").and_then(Value::as_str).unwrap_or("");
    let url = match validate_http_url(raw_url) {
        Ok(u) => u,
        Err(msg) => return error(StatusCode::BAD_REQUEST, msg),
    };
    let params = match build_link_preview_params(&url) {
        Ok(p) => p,
        Err(e) => return mobile_error_response(e),
    };
    let data = match socket_json(&app, CMD_LINK_PREVIEW, SUBCMD_LINK_PREVIEW, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    Json(parse_link_preview(&data)).into_response()
}

pub(super) async fn sticker_packs(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let session = match require_mobile(&app, &headers) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let path = app
        .zalo
        .dir
        .join(format!("timeline_sticker_packs_{}.json", session.uid));
    let now = now_ms();
    let cached: Option<Value> = tokio::fs::read(&path)
        .await
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(c) = &cached {
        let fetched = c.get("fetched_ms").and_then(Value::as_i64).unwrap_or(0);
        if now.saturating_sub(fetched) < 1_800_000 {
            if let Some(packs) = c.get("packs").filter(|v| v.is_array()).cloned() {
                return Json(json!({"packs": packs})).into_response();
            }
        }
    }
    let params = build_sticker_cates_params();
    let data = match socket_json(&app, CMD_STICKER_CATES, SUBCMD_STICKER_CATES, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let packs = parse_sticker_cates(&data);
    let record = json!({"fetched_ms": now, "packs": &packs});
    if let Ok(bytes) = serde_json::to_vec(&record) {
        if let Err(e) = crate::storage::write_private_atomic_async(&path, &bytes).await {
            eprintln!("cannot persist sticker packs: {e}");
        }
    }
    Json(json!({"packs": packs})).into_response()
}

pub(super) async fn sticker_pack_items(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(cate_id_str): Path<String>,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let cate_id = match cate_id_str.trim().parse::<i32>() {
        Ok(id) if id > 0 => id,
        _ => return error(StatusCode::BAD_REQUEST, "ma_bo_sticker_khong_hop_le"),
    };
    let params = match build_sticker_items_params(cate_id, 9, -1) {
        Ok(p) => p,
        Err(e) => return mobile_error_response(e),
    };
    let data = match socket_json(&app, CMD_STICKER_ITEMS, SUBCMD_STICKER_ITEMS, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    Json(json!({
        "cate_id": cate_id,
        "stickers": parse_sticker_items(&data, cate_id),
    }))
    .into_response()
}

pub(super) async fn music_catalog(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let cate_id = query_i32(&uri, "cate_id").clamp(0, i16::MAX as i32) as i16;
    let page = query_i32(&uri, "page").clamp(0, i16::MAX as i32) as i16;
    let page_size = {
        let raw = query_i32(&uri, "page_size");
        if raw <= 0 {
            20_i16
        } else {
            raw.clamp(1, 50) as i16
        }
    };
    let params = build_music_catalog_params(cate_id, page_size, page, 0);
    let data = match socket_json(&app, CMD_MUSIC_CATALOG, SUBCMD_MUSIC_CATALOG, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let has_more = data
        .get("hasMore")
        .is_some_and(|v| v.as_i64() == Some(1) || v.as_bool() == Some(true));
    Json(json!({
        "songs": parse_music_songs(&data),
        "categories": data.get("categories").cloned().unwrap_or_else(|| json!([])),
        "has_more": has_more,
    }))
    .into_response()
}

pub(super) async fn music_search(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let raw_q = query_value(&uri, "q").unwrap_or_default();
    let q = raw_q.trim();
    if q.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_tu_khoa_nhac");
    }
    let count = {
        let raw = query_i32(&uri, "count");
        if raw <= 0 {
            20_i16
        } else {
            raw.clamp(1, 50) as i16
        }
    };
    let params = match build_music_search_params(q, count, 84) {
        Ok(p) => p,
        Err(e) => return mobile_error_response(e),
    };
    let data = match socket_json(&app, CMD_MUSIC_SEARCH, SUBCMD_MUSIC_SEARCH, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    Json(json!({
        "songs": parse_music_songs(&data),
    }))
    .into_response()
}

pub(super) async fn music_info(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(song_id): Path<String>,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let params = match build_music_info_params(&song_id) {
        Ok(p) => p,
        Err(e) => return mobile_error_response(e),
    };
    let data = match socket_json(&app, CMD_MUSIC_INFO, SUBCMD_MUSIC_INFO, params).await {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let song = parse_music_songs(&data).into_iter().next();
    Json(json!({
        "song": song,
        "data": data,
    }))
    .into_response()
}

pub(super) async fn friends(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let session = match require_mobile(&app, &headers) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let path = app
        .zalo
        .dir
        .join(format!("timeline_friends_{}.json", session.uid));
    let now = now_ms();
    let cached: Option<Value> = tokio::fs::read(&path)
        .await
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let cached_friends = cached
        .as_ref()
        .and_then(|c| c.get("friends"))
        .filter(|v| v.is_array())
        .cloned();
    if let (Some(c), Some(list)) = (&cached, &cached_friends) {
        let fetched = c.get("fetched_ms").and_then(Value::as_i64).unwrap_or(0);
        if now.saturating_sub(fetched) < 1_800_000 {
            return Json(json!({
                "source": "cache",
                "friends": list,
            }))
            .into_response();
        }
    }
    match app.zalo.mobile.fetch_mobile_friends().await {
        Ok(list) => {
            let record = json!({"fetched_ms": now, "friends": &list});
            if let Ok(bytes) = serde_json::to_vec(&record) {
                if let Err(e) = crate::storage::write_private_atomic_async(&path, &bytes).await {
                    eprintln!("cannot persist timeline friends: {e}");
                }
            }
            Json(json!({
                "source": "loginfriend",
                "friends": list,
            }))
            .into_response()
        }
        Err(e @ MobileError::SessionExpired { .. }) => mobile_error_response(e),
        Err(_) => {
            if let Some(list) = cached_friends {
                Json(json!({
                    "source": "cache_stale",
                    "friends": list,
                }))
                .into_response()
            } else {
                Json(json!({
                    "source": "feed_fallback",
                    "friends": [],
                }))
                .into_response()
            }
        }
    }
}

fn fold_vi_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        if matches!(ch, '\u{0300}'..='\u{036F}') {
            continue;
        }
        let mapped = match ch {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
            | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
            | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            other => other,
        };
        out.push(mapped);
    }
    out
}

pub(super) async fn places(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let raw_lat = query_value(&uri, "lat")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let raw_lng = query_value(&uri, "lng")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            query_value(&uri, "lon")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });

    let (lat_s, lng_s) = match (raw_lat, raw_lng) {
        (Some(_), None) | (None, Some(_)) => {
            return error(StatusCode::BAD_REQUEST, "toa_do_khong_hop_le");
        }
        (None, None) => {
            return Json(json!({
                "ok": true,
                "places": [],
                "src_type": 0,
                "has_more": false,
                "needs_location": true,
                "keyword_search_supported": false,
                "message": "Cho phép truy cập vị trí để hiện địa điểm gần đây",
            }))
            .into_response();
        }
        (Some(lat_s), Some(lng_s)) => (lat_s, lng_s),
    };

    let (Ok(lat), Ok(lng)) = (lat_s.parse::<f64>(), lng_s.parse::<f64>()) else {
        return error(StatusCode::BAD_REQUEST, "toa_do_khong_hop_le");
    };
    let page = {
        let p = query_i32(&uri, "page");
        if p > 0 { p } else { 1_i32 }
    };
    let limit = {
        let l = query_i32(&uri, "limit");
        if l > 0 { l.clamp(1, 50) } else { 30_i32 }
    };
    let src_type = query_i32(&uri, "src_type").clamp(0, 255) as u8;

    let params = match build_nearby_places_params(lng, lat, page, limit, src_type) {
        Ok(p) => p,
        Err(err) => return mobile_error_response(err),
    };
    let data = match socket_json(
        &app,
        CMD_FEED_NEARBY_PLACES,
        SUBCMD_FEED_NEARBY_PLACES,
        params,
    )
    .await
    {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let result = parse_nearby_places_response(&data, limit);
    let q = query_value(&uri, "q").unwrap_or_default();
    let needle = fold_vi_ascii(q.trim());
    let places: Vec<TimelinePlace> = if needle.is_empty() {
        result.places
    } else {
        result
            .places
            .into_iter()
            .filter(|p| {
                fold_vi_ascii(&p.name).contains(&needle)
                    || fold_vi_ascii(&p.address).contains(&needle)
            })
            .collect()
    };

    Json(json!({
        "ok": true,
        "places": places,
        "src_type": result.src_type,
        "has_more": result.has_more,
        "needs_location": false,
        "keyword_search_supported": false,
    }))
    .into_response()
}

fn validate_zalo_media_url(raw: &str, allowed_suffixes: &[&str]) -> Result<reqwest::Url, ()> {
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
    let allowed = allowed_suffixes
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")));
    if !allowed {
        return Err(());
    }
    Ok(url)
}

pub(super) fn validate_zalo_image_url(raw: &str) -> Result<reqwest::Url, ()> {
    validate_zalo_media_url(raw, ALLOWED_IMAGE_SUFFIXES)
}

pub(super) fn validate_zalo_video_url(raw: &str) -> Result<reqwest::Url, ()> {
    validate_zalo_media_url(raw, ALLOWED_VIDEO_SUFFIXES)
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

fn normalize_video_content_type(raw_ct: &str) -> Option<HeaderValue> {
    let ct = raw_ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if ct.is_empty() || ct == "application/octet-stream" || ct == "binary/octet-stream" {
        return Some(HeaderValue::from_static("video/mp4"));
    }
    if ct.starts_with("video/")
        || ct == "application/vnd.apple.mpegurl"
        || ct == "application/x-mpegurl"
    {
        return HeaderValue::from_str(&ct).ok();
    }
    None
}

async fn stream_video_from_url(
    client: &reqwest::Client,
    initial_url: reqwest::Url,
    is_head: bool,
    range_header: Option<HeaderValue>,
    if_range_header: Option<HeaderValue>,
    allow_test_http: bool,
) -> Response {
    let mut current_url = initial_url.clone();
    let mut resp_opt: Option<reqwest::Response> = None;

    for hop in 0..=3_u8 {
        let mut req = if is_head {
            client.head(current_url.clone())
        } else {
            client.get(current_url.clone())
        }
        .header(header::USER_AGENT, UA_UX_HTTP)
        .header(header::ACCEPT, "*/*");

        if let Some(ref val) = range_header {
            req = req.header(header::RANGE, val.clone());
        }
        if let Some(ref val) = if_range_header {
            req = req.header(header::IF_RANGE, val.clone());
        }

        let resp = match tokio::time::timeout(Duration::from_secs(15), req.send()).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                if e.is_timeout() {
                    return error(StatusCode::GATEWAY_TIMEOUT, "het_gio_tai_video");
                }
                return error(StatusCode::BAD_GATEWAY, "khong_tai_duoc_video");
            }
            Err(_) => return error(StatusCode::GATEWAY_TIMEOUT, "het_gio_tai_video"),
        };

        let status = resp.status();
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            if hop == 3_u8 {
                return error(StatusCode::FORBIDDEN, "chuyen_huong_bi_chan");
            }
            let Some(loc) = resp
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return error(StatusCode::FORBIDDEN, "chuyen_huong_bi_chan");
            };
            let Ok(next) = current_url.join(loc) else {
                return error(StatusCode::FORBIDDEN, "chuyen_huong_bi_chan");
            };
            if allow_test_http {
                let same_or_loopback = matches!(next.scheme(), "http" | "https")
                    && next.host_str().is_some_and(|h| {
                        let bare = h.trim_matches(['[', ']']);
                        initial_url.host_str() == Some(h)
                            || bare == "127.0.0.1"
                            || bare == "localhost"
                            || bare == "::1"
                    });
                if !same_or_loopback {
                    return error(StatusCode::FORBIDDEN, "chuyen_huong_bi_chan");
                }
            } else if validate_zalo_video_url(next.as_str()).is_err() {
                return error(StatusCode::FORBIDDEN, "chuyen_huong_bi_chan");
            }
            current_url = next;
            continue;
        }

        resp_opt = Some(resp);
        break;
    }

    let Some(resp) = resp_opt else {
        return error(StatusCode::FORBIDDEN, "chuyen_huong_bi_chan");
    };

    let status = resp.status();
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        let mut out_headers = HeaderMap::new();
        if let Some(cr) = resp.headers().get(header::CONTENT_RANGE) {
            out_headers.insert(header::CONTENT_RANGE, cr.clone());
        }
        out_headers.insert(
            header::ACCEPT_RANGES,
            resp.headers()
                .get(header::ACCEPT_RANGES)
                .cloned()
                .unwrap_or_else(|| HeaderValue::from_static("bytes")),
        );
        out_headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        out_headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        return (
            StatusCode::RANGE_NOT_SATISFIABLE,
            out_headers,
            axum::body::Body::empty(),
        )
            .into_response();
    }

    if status != StatusCode::OK && status != StatusCode::PARTIAL_CONTENT {
        return error(StatusCode::BAD_GATEWAY, "zalo_tra_loi_video");
    }

    let raw_ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(content_type) = normalize_video_content_type(raw_ct) else {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong_phai_video");
    };

    let mut out_headers = HeaderMap::new();
    out_headers.insert(header::CONTENT_TYPE, content_type);
    out_headers.insert(
        header::ACCEPT_RANGES,
        resp.headers()
            .get(header::ACCEPT_RANGES)
            .cloned()
            .unwrap_or_else(|| HeaderValue::from_static("bytes")),
    );
    for name in [
        header::CONTENT_RANGE,
        header::CONTENT_LENGTH,
        header::ETAG,
        header::LAST_MODIFIED,
    ] {
        if let Some(val) = resp.headers().get(&name).cloned() {
            out_headers.insert(name, val);
        }
    }
    out_headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline"),
    );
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

    if is_head {
        return (status, out_headers, axum::body::Body::empty()).into_response();
    }

    let stream = futures_util::stream::unfold(Some(resp), |state| async move {
        let mut r = state?;
        match tokio::time::timeout(Duration::from_secs(25), r.chunk()).await {
            Ok(Ok(Some(chunk))) => Some((Ok::<Bytes, std::io::Error>(chunk), Some(r))),
            Ok(Ok(None)) => None,
            Ok(Err(err)) => Some((Err(std::io::Error::other(err)), None)),
            Err(_) => Some((
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "video_chunk_timeout",
                )),
                None,
            )),
        }
    });
    (status, out_headers, axum::body::Body::from_stream(stream)).into_response()
}

pub(super) async fn video(
    State(app): State<Arc<App>>,
    method: axum::http::Method,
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
    let url = match validate_zalo_video_url(trimmed) {
        Ok(u) => u,
        Err(()) => return error(StatusCode::FORBIDDEN, "dia_chi_khong_thuoc_ten_mien_zalo"),
    };
    if app.zalo.mobile.session_snapshot().is_none() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
    }

    let client = match app.zalo.mobile.streaming_http_client() {
        Ok(c) => c,
        Err(err) => return mobile_error_response(err),
    };

    stream_video_from_url(
        &client,
        url,
        method == axum::http::Method::HEAD,
        headers.get(header::RANGE).cloned(),
        headers.get(header::IF_RANGE).cloned(),
        false,
    )
    .await
}

pub(super) async fn typo_font(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((id_str, ver_str)): Path<(String, String)>,
) -> Response {
    if let Err(resp) = require_mobile(&app, &headers) {
        return resp;
    }
    let Some(id) = id_str.trim().parse::<i64>().ok().filter(|v| *v > 0) else {
        return error(StatusCode::BAD_REQUEST, "ma_mau_nen_khong_hop_le");
    };
    let Some(version) = ver_str.trim().parse::<i64>().ok().filter(|v| *v >= 0) else {
        return error(StatusCode::BAD_REQUEST, "ma_mau_nen_khong_hop_le");
    };
    let Some((mime, bytes)) = super::typo_pack::read_cached_font(&app.zalo.dir, id, version).await
    else {
        return error(StatusCode::NOT_FOUND, "khong_tim_thay_phong_chu");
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
        HeaderValue::from_static("private, max-age=86400, immutable"),
    );
    (StatusCode::OK, out_headers, Bytes::from(bytes)).into_response()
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
    fn presets_from_observed_templates_resolve_to_typofeed_id() {
        let tf = json!({"typo_type":12,"text_color":-1,"bg_color":-132877,"align":1,"ratio":0.85,"type_bg_render":0});
        let templates = json!([{"typofeed_id":15714,"typofeed_info":tf,"sample":"Chữ mẫu","ftype":1},
                               {"typofeed_id":204737,"typofeed_info":null,"sample":"Chữ mẫu","ftype":7},
                               {"typofeed_id":0,"typofeed_info":null,"sample":"x","ftype":1}]);
        let presets = presets_from_templates(&templates);
        assert_eq!(presets.len(), 2);
        let mut body = json!({"text":"hello","typo_preset":"15714"});
        resolve_preset(&mut body, &presets).unwrap();
        assert_eq!(body["typofeed_id"], 15714);
        assert_eq!(body["typofeed"], tf);
        assert!(validate_post_request(&body).is_ok());
        let mut body2 = json!({"text":"hi","typo_preset":204737});
        resolve_preset(&mut body2, &presets).unwrap();
        assert_eq!(body2["typofeed_id"], 204737);
        assert!(body2.get("typofeed").is_none());
        assert!(resolve_preset(&mut json!({"typo_preset":"missing"}), &presets).is_err());
        assert!(resolve_preset(&mut json!({"typo_preset":"15714","typofeed_id":1}), &presets).is_err());
    }

    #[test]
    fn multipart_fixture_keeps_large_image_and_structured_options() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(640u32.to_be_bytes()); png.extend(480u32.to_be_bytes());
        png.resize(70 * 1024, 0);
        let mut raw = b"--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"fake.txt\"\r\nContent-Type: text/plain\r\n\r\n".to_vec();
        raw.extend(&png);
        raw.extend(b"\r\n--fixture\r\nContent-Disposition: form-data; name=\"tags\"\r\n\r\n[123]\r\n--fixture--\r\n");
        let att = super::super::attachment::parse(&raw, "multipart/form-data; boundary=fixture").unwrap();
        let (body, payload) = multipart_post(att).unwrap();
        assert_eq!(payload, MultipartPayload::Photo(png));
        assert_eq!(body["tags"], json!([123]));
        assert_eq!(body["type"], "photo");
        assert!(validate_post_request(&body).is_ok());
        for body in [json!({"type":"video","photo_id":"12"}), json!({"type":"photo","video":{}}), json!({"video":{},"data_base64":"x"})] {
            assert_eq!(validate_post_request(&body).unwrap_err(), "khong_ho_tro:video_va_anh_cung_bai");
        }
        let mut att = super::super::attachment::parse(&raw, "multipart/form-data; boundary=fixture").unwrap();
        att.files.get_mut("file").unwrap().data = b"not an image".to_vec();
        assert_eq!(multipart_post(att).unwrap_err(), "anh_khong_hop_le");
    }

    #[test]
    fn multipart_album_and_video_validation() {
        let mut png1 = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png1.extend(320u32.to_be_bytes());
        png1.extend(240u32.to_be_bytes());
        let mut png2 = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png2.extend(640u32.to_be_bytes());
        png2.extend(480u32.to_be_bytes());

        // 2-photo album in out-of-order multipart keys sorts numerically by index
        let mut raw_album = b"--fix\r\nContent-Disposition: form-data; name=\"file_1\"; filename=\"b.png\"\r\n\r\n".to_vec();
        raw_album.extend(&png2);
        raw_album.extend(b"\r\n--fix\r\nContent-Disposition: form-data; name=\"file_0\"; filename=\"a.png\"\r\n\r\n");
        raw_album.extend(&png1);
        raw_album.extend(b"\r\n--fix\r\nContent-Disposition: form-data; name=\"song\"\r\n\r\n{\"id\":\"ZW123\",\"enable_lyric\":true}\r\n--fix--\r\n");
        let att = super::super::attachment::parse(&raw_album, "multipart/form-data; boundary=fix").unwrap();
        let (body, payload) = multipart_post(att).unwrap();
        assert_eq!(payload, MultipartPayload::Album(vec![png1.clone(), png2.clone()]));
        assert_eq!(body["type"], "album");
        assert!(validate_post_request(&body).is_ok());

        // <2 photos with type=album rejected
        let mut raw_one = b"--fix\r\nContent-Disposition: form-data; name=\"file_0\"; filename=\"a.png\"\r\n\r\n".to_vec();
        raw_one.extend(&png1);
        raw_one.extend(b"\r\n--fix\r\nContent-Disposition: form-data; name=\"type\"\r\n\r\nalbum\r\n--fix--\r\n");
        let att_one = super::super::attachment::parse(&raw_one, "multipart/form-data; boundary=fix").unwrap();
        assert_eq!(multipart_post(att_one).unwrap_err(), "file_can_type_photo");

        // video + file conflict rejected
        let mut raw_conflict = b"--fix\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\n\r\n".to_vec();
        raw_conflict.extend(&png1);
        raw_conflict.extend(b"\r\n--fix\r\nContent-Disposition: form-data; name=\"video\"; filename=\"v.mp4\"\r\n\r\nfakevideo\r\n--fix--\r\n");
        let att_conflict = super::super::attachment::parse(&raw_conflict, "multipart/form-data; boundary=fix").unwrap();
        assert_eq!(multipart_post(att_conflict).unwrap_err(), "khong_ho_tro:video_va_anh_cung_bai");

        // video multipart defaults width/height and extracts lowercase ext
        let raw_video = b"--fix\r\nContent-Disposition: form-data; name=\"video\"; filename=\"clip.MOV\"\r\n\r\n\x00\x00\x00\x18ftypqt  \r\n--fix--\r\n";
        let att_video = super::super::attachment::parse(raw_video, "multipart/form-data; boundary=fix").unwrap();
        let (vbody, vpayload) = multipart_post(att_video).unwrap();
        assert_eq!(
            vpayload,
            MultipartPayload::Video {
                bytes: b"\x00\x00\x00\x18ftypqt  ".to_vec(),
                ext: "mov".to_owned(),
            }
        );
        assert_eq!(vbody["type"], "video");
        assert_eq!(vbody["width"], 720);
        assert_eq!(vbody["height"], 1280);
        assert!(validate_post_request(&vbody).is_ok());

        // video key with non-video type rejected
        let raw_bad_vtype = b"--fix\r\nContent-Disposition: form-data; name=\"video\"; filename=\"clip.mp4\"\r\n\r\nfakevideo\r\n--fix\r\nContent-Disposition: form-data; name=\"type\"\r\n\r\nphoto\r\n--fix--\r\n";
        let att_bad_vtype = super::super::attachment::parse(raw_bad_vtype, "multipart/form-data; boundary=fix").unwrap();
        assert_eq!(multipart_post(att_bad_vtype).unwrap_err(), "video_can_type_video");
    }

    #[test]
    fn post_contract_rejects_unsupported_settings_before_writes() {
        for (body, expected) in [
            (json!({"text":"x", "font_size":24}), "chua_ho_tro:font_size"),
            (json!({"type":"story"}), "chua_ho_tro:story"),
            (json!({"privacy":"public"}), "chua_ho_tro:privacy"),
            (json!({"privacy":"custom", "tags":[]}), "chua_ho_tro:privacy"),
            (json!({"typofeed":{"font":"a"}}), "chua_ho_tro:typofeed.font"),
            (json!({"type":"photo", "checkin":true,"location":{"longitude":1,"latitude":2,"name":"a"}}), "chua_ho_tro:photo.checkin"),
            (json!({"type":"sticker"}), "sticker_id_khong_hop_le"),
            (json!({"type":"sticker", "sticker_id":0}), "sticker_id_khong_hop_le"),
            (json!({"type":"sticker", "sticker_id":42, "typofeed_id":1}), "chua_ho_tro:sticker.typofeed"),
            (json!({"type":"sticker", "sticker_id":42, "song":{"id":"s1"}}), "chua_ho_tro:sticker.song"),
            (json!({"type":"sticker", "sticker_id":42, "checkin":true, "location":{"longitude":1,"latitude":2,"name":"a"}}), "chua_ho_tro:sticker.checkin"),
            (json!({"type":"link"}), "link_url_khong_hop_le"),
            (json!({"type":"link", "link_url":"ftp://example.com"}), "link_url_khong_hop_le"),
            (json!({"type":"link", "link_url":"https://example.com\nfoo"}), "link_url_khong_hop_le"),
            (json!({"type":"link", "link_url":"https://example.com", "song":{"id":"s1"}}), "chua_ho_tro:link.song"),
            (json!({"type":"link", "link_url":"https://example.com", "checkin":true, "location":{"longitude":1,"latitude":2,"name":"a"}}), "chua_ho_tro:link.checkin"),
            (json!({"type":"text", "song":{"id":"s1"}}), "chua_ho_tro:text.song"),
            (json!({"type":"video", "song":{"id":"s1"}}), "chua_ho_tro:video.song"),
            (json!({"type":"photo", "song":{"id":"s1", "extra":1}}), "chua_ho_tro:song.extra"),
        ] {
            assert_eq!(validate_post_request(&body).unwrap_err(), expected);
        }
        for id in [15714, 204737] {
            for kind in ["text", "photo"] {
                assert_eq!(validate_post_request(&json!({"type":kind, "typofeed_id":id})).unwrap().3.typofeed_id, id);
            }
        }
        for id in [json!(-1), json!(2147483648_i64), json!(1.5), json!("15714")] {
            assert!(validate_post_request(&json!({"typofeed_id":id})).is_err());
        }
        assert_eq!(validate_post_request(&json!({"type":"sticker", "sticker_id":999})).unwrap().3.sticker_id, 999);
        assert!(validate_post_request(&json!({"type":"link", "link_url":"https://example.com/a", "text":"check"})).is_ok());
        assert_eq!(
            validate_post_request(&json!({"type":"photo", "photo_id":1, "width":10, "height":10, "song":{"id":"ZW123", "enable_lyric":true}})).unwrap().3.song,
            Some(PostSong { id: "ZW123".into(), enable_lyric: true })
        );
        assert_eq!(validate_post_request(&json!({"text":"x","account":"123"})).unwrap().1, PostPrivacy::OnlyMe);
        assert_eq!(validate_post_request(&json!({"privacy":0})).unwrap().1, PostPrivacy::Friends);
        assert_eq!(validate_post_request(&json!({"privacy":""})).unwrap().1, PostPrivacy::OnlyMe);
        assert_eq!(validate_post_request(&json!({"privacy":" FRIENDS "})).unwrap().1, PostPrivacy::Friends);
        assert!(validate_post_request(&json!({"tags":[-1]})).is_err());
        assert!(validate_post_request(&json!({"location":{"longitude":181,"latitude":0,"name":""}})).is_err());
        assert!(validate_post_request(&json!({"text":42})).is_err());
        assert!(validate_post_request(&json!({"text":"x", "caption":"y"})).is_err());
    }

    #[test]
    fn catalog_discloses_missing_catalog_without_fabricated_values() {
        let options = options_catalog();
        assert_eq!(options["default_privacy"], "only_me");
        assert_eq!(options["typofeed"]["catalog_status"], "observed");
        assert_eq!(options["typofeed"]["fonts"], json!([]));
        assert_eq!(options["types"], json!(["text", "photo", "album", "video", "sticker", "link"]));
        assert_eq!(options["privacy"], json!(["only_me", "friends", "some", "except"]));
        assert_eq!(options["limits"]["privacy_ids_max"], MAX_PRIVACY_IDS);
        let unsupported = options["unsupported"].as_array().unwrap();
        assert!(!unsupported.iter().any(|v| v == "exclude" || v == "privacy_ids"));
    }

    #[test]
    fn privacy_some_except_validation_multipart_and_fold_vi_ascii() {
        // Valid some / except with deduplication and string IDs
        let (_, p_some, _, ex_some) =
            validate_post_request(&json!({"text":"hi","privacy":"some","privacy_ids":[2001, "2002", 2001]})).unwrap();
        assert_eq!(p_some, PostPrivacy::Some);
        assert_eq!(ex_some.privacy_ids, vec![2001, 2002]);

        let (_, p_exc, _, ex_exc) =
            validate_post_request(&json!({"text":"hi","privacy":3,"privacy_ids":["3001"]})).unwrap();
        assert_eq!(p_exc, PostPrivacy::Except);
        assert_eq!(ex_exc.privacy_ids, vec![3001]);

        let (_, p_some_num, _, ex_some_num) =
            validate_post_request(&json!({"text":"hi","privacy":"2","privacy_ids":[2001]})).unwrap();
        assert_eq!(p_some_num, PostPrivacy::Some);
        assert_eq!(ex_some_num.privacy_ids, vec![2001]);

        let (_, p_exc_str, _, ex_exc_str) =
            validate_post_request(&json!({"text":"hi","privacy":" EXCEPT ","privacy_ids":[2002]})).unwrap();
        assert_eq!(p_exc_str, PostPrivacy::Except);
        assert_eq!(ex_exc_str.privacy_ids, vec![2002]);

        // Reject unsupported privacy values and invalid privacy_ids combinations
        let over_100: Vec<i32> = (1_i32..=101_i32).collect();
        let over_500: Vec<i32> = (1_i32..=501_i32).collect();
        for (body, expected) in [
            (json!({"text":"hi","privacy":4,"privacy_ids":[2001]}), "chua_ho_tro:privacy"),
            (json!({"text":"hi","privacy":"some"}), "privacy_ids_trong"),
            (json!({"text":"hi","privacy":"except","privacy_ids":[]}), "privacy_ids_trong"),
            (json!({"text":"hi","privacy":"only_me","privacy_ids":[2001]}), "privacy_ids_khong_ap_dung"),
            (json!({"text":"hi","privacy":"friends","privacy_ids":[2001]}), "privacy_ids_khong_ap_dung"),
            (json!({"text":"hi","privacy":"some","privacy_ids":[0]}), "privacy_ids_khong_hop_le"),
            (json!({"text":"hi","privacy":"some","privacy_ids":["abc"]}), "privacy_ids_khong_hop_le"),
            (json!({"text":"hi","privacy":"some","privacy_ids":2001}), "privacy_ids_khong_hop_le"),
            (json!({"text":"hi","privacy":"some","privacy_ids":over_100}), "privacy_ids_qua_100"),
            (json!({"text":"hi","privacy":"some","privacy_ids":over_500}), "privacy_ids_qua_100"),
        ] {
            assert_eq!(validate_post_request(&body).unwrap_err(), expected);
        }

        // Multipart parses privacy_ids JSON field
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(320_u32.to_be_bytes());
        png.extend(240_u32.to_be_bytes());
        let mut raw = b"--pfix\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\n\r\n".to_vec();
        raw.extend(&png);
        raw.extend(b"\r\n--pfix\r\nContent-Disposition: form-data; name=\"privacy\"\r\n\r\nexcept\r\n--pfix\r\nContent-Disposition: form-data; name=\"privacy_ids\"\r\n\r\n[2001,2002]\r\n--pfix--\r\n");
        let att = super::super::attachment::parse(&raw, "multipart/form-data; boundary=pfix").unwrap();
        let (mbody, _) = multipart_post(att).unwrap();
        assert_eq!(mbody["privacy_ids"], json!([2001, 2002]));
        let (_, mp, _, mex) = validate_post_request(&mbody).unwrap();
        assert_eq!(mp, PostPrivacy::Except);
        assert_eq!(mex.privacy_ids, vec![2001, 2002]);

        // Vietnamese ASCII folding (including NFD-decomposed combining marks)
        assert_eq!(fold_vi_ascii("Đường Nguyễn Huệ, TP. Hồ Chí Minh"), "duong nguyen hue, tp. ho chi minh");
        assert_eq!(fold_vi_ascii("Quán Cà Phê Ăn Sáng"), "quan ca phe an sang");
        assert_eq!(fold_vi_ascii("ỲÝỶỸỴ ƯỪỨỬỮỰ ƠỜỚỞỠỢ"), "yyyyy uuuuuu oooooo");
        assert_eq!(
            fold_vi_ascii("Đu\u{031B}o\u{031B}\u{0300}ng Nguye\u{0302}\u{0303}n Hue\u{0323}\u{0302}"),
            "duong nguyen hue"
        );
    }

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
        ));
        let metadata = crate::accounts::Accounts::open(&config.data_dir, None);
        let accounts = Arc::new(Mutex::new(AccountRegistry {
            metadata,
            root: Arc::clone(&zalo),
            additional: BTreeMap::new(),
            pending_mobile: BTreeMap::new(),
        }));
        let devices = Arc::clone(&zalo.devices);
        let qr = Arc::new(AccountQr::new(endpoints));
        let privacy = Arc::new(Mutex::new(privacy::Gate::default()));
        let proxy = Arc::new(crate::proxy::ProxyStore::new(&config.data_dir));
        let app = Arc::new(App {
            config,
            auth,
            zalo,
            devices,
            accounts,
            qr,
            privacy,
            proxy,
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

    #[test]
    fn validate_zalo_video_url_allows_zalo_cdns_and_rejects_unsafe_urls() {
        for ok in [
            "https://video.zadn.vn/v.mp4",
            "https://f12.zdn.vn/a.mp4",
            "https://cdn.zaloapp.com/a.mp4",
            "https://media.zalo.me/a.mp4",
            "https://v.zing.vn/a.mp4",
            "https://cdn.zalocdn.com/v.mp4",
            "https://fg41.dlfl.vn/fake/video1",
            "https://cdn.dlmd.me/v.mp4",
            "https://zadn.vn:443/v.mp4",
        ] {
            assert!(validate_zalo_video_url(ok).is_ok(), "expected ok for {ok}");
        }
        for bad in [
            "",
            "   ",
            "http://video.zadn.vn/v.mp4",
            "https://127.0.0.1/v.mp4",
            "https://[::1]/v.mp4",
            "https://localhost/v.mp4",
            "https://sub.localhost/v.mp4",
            "https://evil.example/v.mp4",
            "https://zadn.vn.evil.com/v.mp4",
            "https://user:pass@video.zadn.vn/v.mp4",
            "https://video.zadn.vn:8443/v.mp4",
            "https://video.zadn.vn/a b.mp4",
        ] {
            assert!(validate_zalo_video_url(bad).is_err(), "expected err for {bad}");
        }
    }

    #[tokio::test]
    async fn video_proxy_streams_chunks_without_buffering_whole_file() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let gate_srv = Arc::clone(&gate);
        let app = Router::new().route(
            "/stream.mp4",
            get(move || {
                let gate = Arc::clone(&gate_srv);
                async move {
                    let stream = futures_util::stream::unfold(0_u8, move |step| {
                        let gate = Arc::clone(&gate);
                        async move {
                            match step {
                                0_u8 => Some((
                                    Ok::<Bytes, std::io::Error>(Bytes::from_static(b"chunk-one-")),
                                    1_u8,
                                )),
                                1_u8 => {
                                    gate.notified().await;
                                    Some((
                                        Ok::<Bytes, std::io::Error>(Bytes::from_static(b"chunk-two")),
                                        2_u8,
                                    ))
                                }
                                _ => None,
                            }
                        }
                    });
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "video/mp4")],
                        axum::body::Body::from_stream(stream),
                    )
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = crate::mobile::login::build_streaming_http_client(None).unwrap();
        let url = reqwest::Url::parse(&format!("http://{addr}/stream.mp4")).unwrap();
        let resp = stream_video_from_url(&client, url, false, None, None, true).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("video/mp4")
        );
        assert_eq!(
            resp.headers()
                .get(header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );

        let mut body_stream = resp.into_body().into_data_stream();
        let first = tokio::time::timeout(Duration::from_secs(2), body_stream.next())
            .await
            .expect("chunk 1 must arrive before chunk 2 is released")
            .unwrap()
            .unwrap();
        assert!(!first.is_empty());
        assert!(b"chunk-one-".starts_with(&first) || first.starts_with(b"chunk-one-"));

        gate.notify_one();

        let mut collected = first.to_vec();
        while let Some(chunk) = tokio::time::timeout(Duration::from_secs(2), body_stream.next())
            .await
            .unwrap()
        {
            collected.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(collected.as_slice(), b"chunk-one-chunk-two");
        srv.abort();
    }

    #[tokio::test]
    async fn video_proxy_supports_range_head_and_rejects_non_video() {
        let payload: Vec<u8> = (0_usize..131_072_usize).map(|i| (i % 251) as u8).collect();
        let payload_arc = Arc::new(payload);

        let app = Router::new()
            .route(
                "/video.mp4",
                get({
                    let payload = Arc::clone(&payload_arc);
                    move |method: axum::http::Method, headers: HeaderMap| {
                        let payload = Arc::clone(&payload);
                        async move {
                            let total = payload.len();
                            let is_head = method == axum::http::Method::HEAD;
                            if let Some(range_val) =
                                headers.get(header::RANGE).and_then(|v| v.to_str().ok())
                            {
                                if range_val == "bytes=0-65535" {
                                    let end: usize = 65_535;
                                    let slice_len = end + 1_usize;
                                    let mut out = HeaderMap::new();
                                    out.insert(
                                        header::CONTENT_TYPE,
                                        HeaderValue::from_static("video/mp4"),
                                    );
                                    out.insert(
                                        header::ACCEPT_RANGES,
                                        HeaderValue::from_static("bytes"),
                                    );
                                    out.insert(
                                        header::CONTENT_RANGE,
                                        HeaderValue::from_str(&format!("bytes 0-{end}/{total}"))
                                            .unwrap(),
                                    );
                                    out.insert(
                                        header::CONTENT_LENGTH,
                                        HeaderValue::from_str(&slice_len.to_string()).unwrap(),
                                    );
                                    let body = if is_head {
                                        axum::body::Body::empty()
                                    } else {
                                        axum::body::Body::from(payload[..=end].to_vec())
                                    };
                                    return (StatusCode::PARTIAL_CONTENT, out, body)
                                        .into_response();
                                }
                                let mut out = HeaderMap::new();
                                out.insert(
                                    header::CONTENT_RANGE,
                                    HeaderValue::from_str(&format!("bytes */{total}")).unwrap(),
                                );
                                return (
                                    StatusCode::RANGE_NOT_SATISFIABLE,
                                    out,
                                    axum::body::Body::empty(),
                                )
                                    .into_response();
                            }
                            let mut out = HeaderMap::new();
                            out.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
                            out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                            out.insert(
                                header::CONTENT_LENGTH,
                                HeaderValue::from_str(&total.to_string()).unwrap(),
                            );
                            let body = if is_head {
                                axum::body::Body::empty()
                            } else {
                                axum::body::Body::from((*payload).clone())
                            };
                            (StatusCode::OK, out, body).into_response()
                        }
                    }
                }),
            )
            .route(
                "/not-video",
                get(|| async {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html>nope</html>",
                    )
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = crate::mobile::login::build_streaming_http_client(None).unwrap();
        let video_url = reqwest::Url::parse(&format!("http://{addr}/video.mp4")).unwrap();

        let resp_range = stream_video_from_url(
            &client,
            video_url.clone(),
            false,
            Some(HeaderValue::from_static("bytes=0-65535")),
            None,
            true,
        )
        .await;
        assert_eq!(resp_range.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp_range
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 0-65535/131072")
        );
        assert_eq!(
            resp_range
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("65536")
        );
        assert_eq!(
            resp_range
                .headers()
                .get(header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        let range_bytes = axum::body::to_bytes(resp_range.into_body(), 128 * 1024)
            .await
            .unwrap();
        assert_eq!(range_bytes.len(), 65_536);

        let resp_416 = stream_video_from_url(
            &client,
            video_url.clone(),
            false,
            Some(HeaderValue::from_static("bytes=999999-")),
            None,
            true,
        )
        .await;
        assert_eq!(resp_416.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            resp_416
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes */131072")
        );

        let resp_head = stream_video_from_url(&client, video_url, true, None, None, true).await;
        assert_eq!(resp_head.status(), StatusCode::OK);
        assert_eq!(
            resp_head
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("131072")
        );
        assert_eq!(
            resp_head
                .headers()
                .get(header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        let head_bytes = axum::body::to_bytes(resp_head.into_body(), 1024)
            .await
            .unwrap();
        assert!(head_bytes.is_empty());

        let html_url = reqwest::Url::parse(&format!("http://{addr}/not-video")).unwrap();
        let resp_html = stream_video_from_url(&client, html_url, false, None, None, true).await;
        assert_eq!(resp_html.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        srv.abort();
    }
}
