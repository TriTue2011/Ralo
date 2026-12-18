use std::{
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use axum::{http::StatusCode, response::Response};
use serde_json::{Map, Value, json};

use super::{bad, error, execute, ids, seen, send};
use crate::bounded_cache::BoundedCache;
use crate::{
    calls::{CallEntry, service::CallServiceError},
    receive::Receive,
    zalo::{
        chat::{CHAT, GROUP, new_client_id},
        contacts::{
            classify_contact_meta,
            profile_sync::{RATE_LIMIT_RETRY_SECONDS, SYNC_BATCH},
        },
        cursor,
    },
};

const CONVERS_HOST: &str = "https://tt-convers-wpa.chat.zalo.me";
const PROFILE_HOST: &str = "https://profile-wpa.zalo.me";
/// Auth domain của Zalo (wpa.zalo.me) — PC gọi viewer key ở đây, không qua service map.
const AUTH_HOST: &str = "https://wpa.zalo.me";
const DEFAULT_CODEC: &str =
    "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]";
const VIEWER_KEY_TTL: Duration = Duration::from_secs(900);

static NATIVE_CALL_ID: AtomicU32 = AtomicU32::new(0);
/// Trần số khoá viewer-key đệm mỗi loại (khoá = `uid|device|session_fp|host`; vài tài khoản × vài host).
const VIEWER_CACHE_MAX: usize = 128;
static ZCLOUD_VIEWER_CACHE: LazyLock<Mutex<BoundedCache<Value>>> =
    LazyLock::new(|| Mutex::new(BoundedCache::new(VIEWER_CACHE_MAX, VIEWER_KEY_TTL)));
static ZFAMILY_VIEWER_CACHE: LazyLock<Mutex<BoundedCache<Value>>> =
    LazyLock::new(|| Mutex::new(BoundedCache::new(VIEWER_CACHE_MAX, VIEWER_KEY_TTL)));

/// Xoá viewer-key đệm của một uid (đăng xuất / xoá / đổi tài khoản) — khoá bắt đầu bằng `uid|`.
pub(super) fn clear_viewer_cache_for_uid(uid: &str) {
    let prefix = format!("{uid}|");
    for cache in [&*ZCLOUD_VIEWER_CACHE, &*ZFAMILY_VIEWER_CACHE] {
        cache.lock().unwrap().remove_prefix(&prefix);
    }
}

pub(super) async fn dispatch(
    receive: &Arc<Receive>,
    action: &str,
    body: &Value,
) -> Result<Value, Response> {
    match action {
        // --- A. 24 noi_san services ---
        "get_own_id" => {
            let own = receive.chat.own();
            Ok(json!({"uid": own, "own_id": own}))
        }
        "undo" => undo(receive, body).await,
        "send_seen_event" => send_seen_event(receive, body).await,
        "send_delivered_event" => send_delivered_event(receive, body).await,
        "update_pin_conversations" => update_pin_conversations(receive, body).await,
        "get_group_info_v2" => get_group_info_v2(receive, body).await,
        "request_sync_from_phone" => request_sync_from_phone(receive, body),
        "pull_mobile" => pull_mobile(receive, body).await,
        "cancel_pull_mobile" => cancel_pull_mobile(receive, body).await,
        "download_transfer_sync" => download_transfer_sync(receive, body).await,
        "get_sync_data" => get_sync_data(receive, body).await,
        "send_voice_call" => send_voice_call(receive, body).await,
        "request_voice_call" => request_voice_call(receive, body).await,
        "send_request_voice_call" => send_request_voice_call(receive, body).await,
        "ring_ring_voice_call" => ring_ring_voice_call(receive, body).await,
        "answer_voice_call" => answer_voice_call(receive, body).await,
        "answer_ack_voice_call" => answer_ack_voice_call(receive, body).await,
        "cancel_voice_call" => cancel_voice_call(receive, body).await,
        "end_voice_call" => end_voice_call(receive, body).await,
        "log_end_voice_call" => log_end_voice_call(receive, body).await,
        "request_audio_to_video_call" => request_audio_to_video_call(receive, body).await,
        "update_call_media_state" => update_call_media_state(receive, body).await,
        "create_controller" => Ok(json!({
            "ready": true,
            "engine": "ralo_call_service",
            "snapshot": receive.calls.snapshot(),
        })),
        "create_rtc_session" => create_rtc_session(receive, body),

        // --- B. 23 moi_lam services ---
        "update_active_status" => update_active_status(receive, body).await,
        "undo_multi_message" => undo_multi_message(receive, body).await,
        "send_report" => send_report(receive, body).await,
        "get_o_a_profile" => get_o_a_profile(receive, body).await,
        "sync_profiles" => sync_profiles(receive, body).await,
        "get_cloud_viewer_key" => {
            get_viewer_key(receive, body, &ZCLOUD_VIEWER_CACHE, "/api/getCloudViewerKey").await
        }
        "get_family_viewer_key" => {
            get_viewer_key(receive, body, &ZFAMILY_VIEWER_CACHE, "/api/getFamilyViewerKey").await
        }
        "hold_voice_call" => voicecall_hold(receive, body, "holdreq", "holdresp").await,
        "unhold_voice_call" => voicecall_hold(receive, body, "unholdreq", "unholdresp").await,
        "request_share_screen_call" => request_share_screen_call(receive, body).await,
        "get_group_call_state" => get_group_call_state(receive, body).await,
        "request_group_call" => request_group_call(receive, body).await,
        "send_request_group_call" => send_request_group_call(receive, body).await,
        "add_user_group_call" => add_user_group_call(receive, body).await,
        "answer_group_call" => group_call_simple(receive, body, "group/answer", true, 1).await,
        "cancel_group_call" => group_call_simple(receive, body, "group/cancel", true, 0).await,
        "end_group_call" => group_call_simple(receive, body, "group/endcall", true, 3).await,
        "ring_ring_group_call" => group_call_simple(receive, body, "group/ringring", true, 0).await,
        "finish_group_call" => group_call_simple(receive, body, "group/finish", true, 0).await,
        "notify_group_call" => notify_group_call(receive, body).await,
        "join_group_call" => join_group_call(receive, body).await,
        "share_screen_group_call" => share_screen_group_call(receive, body).await,
        "ping_group_call" => group_call_simple(receive, body, "group/ping", false, 0).await,
        "broadcast_group_call_state" => broadcast_group_call_state(receive, body).await,
        _ => Err(error(StatusCode::NOT_IMPLEMENTED, "chua_trien_khai")),
    }
}

// ---------------------------------------------------------------------------
// Shared parsing & error helpers
// ---------------------------------------------------------------------------

fn present<'a>(body: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|k| body.get(*k).filter(|v| !v.is_null() && v.as_str() != Some("")))
}

fn id_from_val(v: &Value, err_code: &str) -> Result<String, Response> {
    if !matches!(v, Value::String(_) | Value::Number(_)) {
        return Err(bad(err_code));
    }
    let s = cursor::text(v);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(bad(err_code));
    }
    Ok(trimmed.to_owned())
}

fn req_id_any(body: &Value, keys: &[&str], missing_code: &str) -> Result<String, Response> {
    let v = present(body, keys).ok_or_else(|| bad(missing_code))?;
    id_from_val(v, missing_code)
}

fn opt_id_any(body: &Value, keys: &[&str]) -> Result<Option<String>, Response> {
    let Some(v) = present(body, keys) else {
        return Ok(None);
    };
    if !matches!(v, Value::String(_) | Value::Number(_)) {
        return Err(bad("tham so ID phai la chuoi hoac so"));
    }
    let s = cursor::text(v);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_owned()))
    }
}

fn req_str_any<'a>(body: &'a Value, keys: &[&str], missing_code: &str, type_code: &str) -> Result<&'a str, Response> {
    let v = present(body, keys).ok_or_else(|| bad(missing_code))?;
    let s = v.as_str().ok_or_else(|| bad(type_code))?.trim();
    if s.is_empty() {
        return Err(bad(missing_code));
    }
    Ok(s)
}

fn opt_str_any(body: &Value, keys: &[&str], type_code: &str) -> Result<Option<String>, Response> {
    let Some(v) = present(body, keys) else {
        return Ok(None);
    };
    let s = v.as_str().ok_or_else(|| bad(type_code))?;
    Ok(Some(s.to_owned()))
}

fn parse_thread_kind(body: &Value) -> Result<&'static str, Response> {
    let Some(v) = present(body, &["type", "thread_type", "threadType"]) else {
        return Ok("user");
    };
    let s = cursor::text(v);
    match s.trim().to_ascii_lowercase().as_str() {
        "0" | "user" => Ok("user"),
        "1" | "group" => Ok("group"),
        _ => Err(bad("type phai la user|group")),
    }
}

fn parse_bool(v: &Value, err_code: &str) -> Result<bool, Response> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(bad(err_code)),
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(bad(err_code)),
        },
        _ => Err(bad(err_code)),
    }
}

fn parse_i64(v: &Value, err_code: &str) -> Result<i64, Response> {
    v.as_i64()
        .or_else(|| v.as_str()?.trim().parse::<i64>().ok())
        .ok_or_else(|| bad(err_code))
}

fn parse_u64(v: &Value, err_code: &str) -> Result<u64, Response> {
    crate::zalo::chat::integer(v).ok_or_else(|| bad(err_code))
}

fn parse_u32_id(v: &Value, err_code: &str) -> Result<u32, Response> {
    v.as_u64()
        .or_else(|| v.as_str()?.trim().parse::<u64>().ok())
        .filter(|n| (1..=u32::MAX as u64).contains(n))
        .map(|n| n as u32)
        .ok_or_else(|| bad(err_code))
}

fn opt_call_id(body: &Value) -> Result<Option<u32>, Response> {
    let Some(v) = present(body, &["call_id", "callId"]) else {
        return Ok(None);
    };
    parse_u32_id(v, "call_id phai la so nguyen uint32").map(Some)
}

fn next_native_call_id() -> u32 {
    NATIVE_CALL_ID.fetch_max((crate::auth::now() as u32).max(1), Ordering::Relaxed);
    let prev = NATIVE_CALL_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |old| {
            Some(if old >= u32::MAX { 1 } else { old + 1 })
        })
        .unwrap_or(1);
    if prev >= u32::MAX { 1 } else { prev + 1 }
}

fn parse_json_array(v: &Value, err_code: &str) -> Result<Vec<Value>, Response> {
    match v {
        Value::Array(arr) => Ok(arr.clone()),
        Value::String(s) => serde_json::from_str::<Vec<Value>>(s).map_err(|_| bad(err_code)),
        _ => Err(bad(err_code)),
    }
}

fn parse_tri_state(body: &Value, keys: &[&str], err_code: &str) -> Result<i64, Response> {
    let Some(v) = present(body, keys) else {
        return Ok(-1);
    };
    if let Some(b) = v.as_bool() {
        return Ok(i64::from(b));
    }
    let n = parse_i64(v, err_code)?;
    if matches!(n, -1 | 0 | 1) {
        Ok(n)
    } else {
        Err(bad(err_code))
    }
}

fn parse_status_01(body: &Value, keys: &[&str], default: i64) -> Result<i64, Response> {
    let Some(v) = present(body, keys) else {
        return Ok(default);
    };
    if let Some(b) = v.as_bool() {
        return Ok(i64::from(b));
    }
    let n = parse_i64(v, "status phai la 0 hoac 1")?;
    if matches!(n, 0 | 1) {
        Ok(n)
    } else {
        Err(bad("status phai la 0 hoac 1"))
    }
}

fn call_service_err(err: CallServiceError) -> Response {
    match err {
        CallServiceError::Bad(code) => bad(code),
        CallServiceError::Unsupported("group_call_unsupported") => {
            error(StatusCode::CONFLICT, "group_call_unsupported")
        }
        CallServiceError::Unsupported(code) => bad(code),
        CallServiceError::Business(code) | CallServiceError::Conflict(code) => {
            error(StatusCode::CONFLICT, code)
        }
        CallServiceError::BadGateway(code) | CallServiceError::BadGatewayDiag(code, _) => {
            error(StatusCode::BAD_GATEWAY, code)
        }
        CallServiceError::Upstream(e) => send::upstream(e),
    }
}

fn require_active_call(receive: &Receive, body: &Value) -> Result<(u32, CallEntry), Response> {
    let req_id = opt_call_id(body)?;
    let entry = receive
        .calls
        .active_call(req_id)
        .ok_or_else(|| error(StatusCode::CONFLICT, "no_live_call"))?;
    let cid = entry
        .call_id
        .parse::<u32>()
        .map_err(|_| error(StatusCode::CONFLICT, "no_live_call"))?;
    Ok((cid, entry))
}

fn infer_thread_from_raw(raw: &Value, group: bool, own: &str) -> String {
    if group {
        let g = crate::store::first(raw, &["grid", "idTo", "toUid", "uidFrom"]);
        return g.strip_prefix('g').unwrap_or(&g).to_owned();
    }
    for key in ["idTo", "toUid"] {
        let v = cursor::text(&raw[key]);
        let t = v.trim();
        if !t.is_empty() && t != "0" && t != own {
            return t.to_owned();
        }
    }
    for key in ["uidFrom", "fromUid", "idTo", "toUid"] {
        let v = cursor::text(&raw[key]);
        let t = v.trim();
        if !t.is_empty() {
            return t.to_owned();
        }
    }
    String::new()
}

// ---------------------------------------------------------------------------
// A. 24 noi_san implementations
// ---------------------------------------------------------------------------

async fn undo(receive: &Arc<Receive>, body: &Value) -> Result<Value, Response> {
    let data_obj = body.get("data").filter(|v| v.is_object());
    let thread_val = present(body, &["thread_id", "threadId"])
        .or_else(|| data_obj.and_then(|d| present(d, &["idTo", "toUid", "grid", "threadId"])))
        .ok_or_else(|| bad("thieu thread_id"))?;
    let thread = id_from_val(thread_val, "thieu thread_id")?;
    let kind = parse_thread_kind(body)?;
    let msg_val = present(body, &["msg_id", "msgId", "globalMsgId"])
        .or_else(|| data_obj.and_then(|d| present(d, &["msgId", "globalMsgId"])))
        .ok_or_else(|| bad("thieu msg_id"))?;
    let msg_id = id_from_val(msg_val, "thieu msg_id")?;
    let cli_val = present(body, &["cli_msg_id", "cliMsgId"])
        .or_else(|| data_obj.and_then(|d| present(d, &["cliMsgId"])));
    let cli_msg_id = match cli_val {
        Some(v) => json!(id_from_val(v, "cli_msg_id khong hop le")?),
        None => Value::Null,
    };
    let norm = json!({
        "thread_id": thread,
        "type": kind,
        "msg_id": msg_id,
        "cli_msg_id": cli_msg_id,
    });
    execute(receive, "undo_message", &norm).await.map(|(value, _, _)| value)
}

/// Extract raw message objects from `"messages"` or object-array `"msgs"`.
fn extract_raw_messages(body: &Value) -> Result<Option<Vec<Value>>, Response> {
    if let Some(msgs_val) = present(body, &["messages"]) {
        let raws = parse_json_array(msgs_val, "messages phai la danh sach JSON")?;
        if !raws.is_empty() {
            if raws.iter().any(|m| !m.is_object()) {
                return Err(bad("messages phai la danh sach object"));
            }
            return Ok(Some(raws));
        }
    }
    if let Some(msgs_val) = present(body, &["msgs"])
        && let Ok(raws) = parse_json_array(msgs_val, "msgs phai la danh sach JSON")
        && !raws.is_empty()
        && raws.iter().all(|m| m.is_object())
    {
        return Ok(Some(raws));
    }
    Ok(None)
}

async fn send_seen_event(receive: &Arc<Receive>, body: &Value) -> Result<Value, Response> {
    let kind = parse_thread_kind(body)?;
    let group = kind == "group";
    if let Some(raws) = extract_raw_messages(body)? {
        if raws.len() > 200 {
            return Err(bad("qua_nhieu_tin_nhan"));
        }
        let thread = match opt_id_any(body, &["thread_id", "threadId"])? {
            Some(t) => t,
            None => {
                let inferred = infer_thread_from_raw(&raws[0], group, &receive.chat.own());
                if inferred.is_empty() {
                    return Err(bad("thieu thread_id"));
                }
                inferred
            }
        };
        let host = if group { GROUP } else { CHAT };
        let path = if group {
            "/api/group/seenv2"
        } else {
            "/api/message/seenv2"
        };
        let mut last = Value::Null;
        for chunk in raws.chunks(50) {
            let entries = receive.chat.msg_infos(chunk, group);
            let mut infos = json!({"data": entries});
            infos[if group { "grid" } else { "senderId" }] = json!(thread);
            last = receive
                .chat
                .request(
                    true,
                    host,
                    path,
                    json!({"msgInfos": infos.to_string(), "imei": receive.chat.device()}),
                )
                .await
                .map_err(send::upstream)?;
        }
        let store = receive.ingress.store.clone();
        let k = kind.to_owned();
        let t = thread.clone();
        if let Ok(Ok(true)) = tokio::task::spawn_blocking(move || store.mark_read(&k, &t)).await {
            receive.ingress.events.publish_for(
                &receive.chat.own(),
                json!({
                    "type": "mark_seen",
                    "thread_type": kind,
                    "thread_id": thread,
                    "unread": 0,
                    "at": crate::auth::now(),
                }),
            );
        }
        return Ok(last);
    }
    let thread = req_id_any(body, &["thread_id", "threadId"], "thieu thread_id")?;
    let msg_ids_val = present(body, &["msg_ids", "msgIds", "msgs"]).unwrap_or(&Value::Null);
    let msg_ids = ids(msg_ids_val)?;
    seen(receive, kind, &thread, msg_ids).await
}

async fn send_delivered_event(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let kind = parse_thread_kind(body)?;
    let group = kind == "group";
    let opt_thread = opt_id_any(body, &["thread_id", "threadId"])?;

    if let Some(mut raws) = extract_raw_messages(body)? {
        if raws.len() > 50 {
            let skip = raws.len() - 50;
            raws = raws.split_off(skip);
        }
        let thread = match opt_thread {
            Some(t) => t,
            None => {
                let inferred = infer_thread_from_raw(&raws[0], group, &receive.chat.own());
                if inferred.is_empty() {
                    return Err(bad("thieu thread_id"));
                }
                inferred
            }
        };
        return receive
            .chat
            .send_delivered(kind, &thread, &raws)
            .await
            .map_err(send::upstream);
    }

    let msg_ids_val = present(body, &["msg_ids", "msgIds", "msgs"]).unwrap_or(&Value::Null);
    let msg_ids = ids(msg_ids_val)?;
    if msg_ids.is_empty() {
        return Err(bad("thieu messages hoac msg_ids"));
    }
    let thread = opt_thread.ok_or_else(|| bad("thieu thread_id"))?;
    let store = receive.ingress.store.clone();
    let k = kind.to_owned();
    let t = thread.clone();
    let history = tokio::task::spawn_blocking(move || store.history(&k, &t, 200, 0, None))
        .await
        .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
        .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
        .0;
    let mut raws: Vec<Value> = history
        .iter()
        .rev()
        .filter(|m| {
            m["raw"].is_object()
                && msg_ids.iter().any(|mid| {
                    [&m["id"], &m["raw"]["msgId"], &m["raw"]["cliMsgId"]]
                        .iter()
                        .any(|v| cursor::text(v) == *mid)
                })
        })
        .take(50)
        .map(|m| m["raw"].clone())
        .collect();
    raws.reverse();
    if raws.is_empty() {
        raws = msg_ids
            .iter()
            .take(50)
            .map(|mid| {
                json!({
                    "msgId": mid,
                    "cliMsgId": mid,
                    "uidFrom": thread,
                    "idTo": receive.chat.own(),
                })
            })
            .collect();
    }
    receive
        .chat
        .send_delivered(kind, &thread, &raws)
        .await
        .map_err(send::upstream)
}

async fn update_pin_conversations(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let kind = parse_thread_kind(body)?;
    let prefix = if kind == "group" { "g" } else { "u" };
    let convs: Vec<String> = if let Some(v) = present(body, &["conversations"]) {
        ids(v)?
            .into_iter()
            .map(|s| {
                if s.starts_with('u') || s.starts_with('g') {
                    s
                } else {
                    format!("{prefix}{s}")
                }
            })
            .collect()
    } else if let Some(v) = present(body, &["thread_ids", "threadIds", "thread_id", "threadId"]) {
        ids(v)?
            .into_iter()
            .map(|s| format!("{prefix}{s}"))
            .collect()
    } else {
        return Err(bad("thieu conversations hoac thread_id"));
    };
    if convs.is_empty() {
        return Err(bad("thieu conversations hoac thread_id"));
    }

    let use_v1 = match present(body, &["use_v1", "useV1"]) {
        Some(v) => parse_bool(v, "use_v1 phai la bool")?,
        None => false,
    };
    let version_val = present(body, &["version"]);
    if use_v1 || version_val.is_some() {
        let version_num: i64 = match version_val {
            Some(v) => parse_i64(v, "version phai la so")?,
            None => 0,
        };
        return receive
            .chat
            .request(
                true,
                CONVERS_HOST,
                "/api/pinconvers/update",
                json!({
                    "conversations": convs,
                    "version": version_num,
                    "imei": receive.chat.device(),
                }),
            )
            .await
            .map_err(send::upstream);
    }

    let action_type: i64 = if let Some(v) = present(body, &["action_type", "actionType"]) {
        let n = parse_i64(v, "action_type phai la 1 hoac 2")?;
        if !matches!(n, 1 | 2) {
            return Err(bad("action_type phai la 1 hoac 2"));
        }
        n
    } else if let Some(v) = present(body, &["pinned"]) {
        if parse_bool(v, "pinned phai la bool")? {
            1
        } else {
            2
        }
    } else {
        1
    };

    receive
        .chat
        .request(
            true,
            CONVERS_HOST,
            "/api/pinconvers/updatev2",
            json!({"actionType": action_type, "conversations": convs}),
        )
        .await
        .map_err(send::upstream)
}

async fn get_group_info_v2(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let gid = req_id_any(body, &["group_id", "groupId", "grid", "thread_id"], "thieu group_id")?;
    let page: u64 = match present(body, &["page", "mpage"]) {
        Some(v) => parse_u64(v, "page phai la so nguyen khong am")?,
        None => 1,
    };
    let count: u64 = match present(body, &["count", "mcount"]) {
        Some(v) => parse_u64(v, "count phai la so nguyen khong am")?,
        None => 50,
    };
    let version: i64 = match present(body, &["version", "ver"]) {
        Some(v) => parse_i64(v, "version phai la so")?,
        None => 0,
    };
    let v1 = match present(body, &["v1"]) {
        Some(v) => parse_bool(v, "v1 phai la bool")?,
        None => false,
    };
    receive
        .chat
        .request(
            false,
            GROUP,
            if v1 {
                "/api/group/getgi"
            } else {
                "/api/group/getgi/v2"
            },
            json!({
                "grid": gid,
                "mpage": page,
                "mcount": count,
                "version": version,
                "avatar_size": 160,
                "member_avatar_size": 160,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

fn request_sync_from_phone(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let full = match present(body, &["full", "force_full", "forceFull", "resync"]) {
        Some(v) => parse_bool(v, "full phai la bool")?,
        None => false,
    };
    let res = if full {
        receive.phone_sync.start_full()
    } else {
        receive.phone_sync.start()
    };
    res.map_err(|code| error(StatusCode::CONFLICT, code))
}

async fn pull_mobile(receive: &Receive, body: &Value) -> Result<Value, Response> {
    if let Some(pk) = opt_str_any(body, &["public_key", "publicKey"], "public_key phai la chuoi")?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        let temp_key = opt_str_any(body, &["temp_key", "tempKey"], "temp_key phai la chuoi")?
            .unwrap_or_default();
        let from_seq: i64 = match present(body, &["from_seq_id", "fromSeqId", "from_seq"]) {
            Some(v) => parse_i64(v, "from_seq_id phai la so")?,
            None => 0,
        };
        let min_seq: i64 = match present(body, &["min_seq_id", "minSeqId", "min_seq"]) {
            Some(v) => parse_i64(v, "min_seq_id phai la so")?,
            None => 0,
        };
        return receive
            .phone_sync
            .pull_mobile_direct(&pk, &temp_key, from_seq, min_seq)
            .await
            .map_err(|e| {
                let status = if e == "chua_dang_nhap" {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::BAD_GATEWAY
                };
                error(status, &e)
            });
    }
    receive
        .phone_sync
        .start()
        .map_err(|code| error(StatusCode::CONFLICT, code))
}

async fn cancel_pull_mobile(receive: &Receive, body: &Value) -> Result<Value, Response> {
    if let Some(pk) = opt_str_any(body, &["public_key", "publicKey"], "public_key phai la chuoi")?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        return receive
            .phone_sync
            .cancel_pull_mobile_direct(&pk)
            .await
            .map_err(|e| {
                let status = if e == "chua_dang_nhap" {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::BAD_GATEWAY
                };
                error(status, &e)
            });
    }
    Ok(receive.phone_sync.cancel())
}

async fn download_transfer_sync(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let url = req_str_any(body, &["url"], "thieu url", "url phai la chuoi")?;
    let import = match present(body, &["import"]) {
        Some(v) => parse_bool(v, "import phai la bool")?,
        None => false,
    };
    receive
        .phone_sync
        .download_transfer_sync_url(url, import)
        .await
        .map_err(|code| match code {
            "chua_dang_nhap" => error(StatusCode::UNAUTHORIZED, code),
            "url_syncv2_bi_chan" => error(StatusCode::BAD_GATEWAY, "url_zalo_bi_chan"),
            _ => error(StatusCode::BAD_GATEWAY, code),
        })
}

async fn get_sync_data(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let url = req_str_any(body, &["url"], "thieu url", "url phai la chuoi")?;
    receive
        .phone_sync
        .download_sync_data_url(url)
        .await
        .map_err(|code| match code {
            "chua_dang_nhap" => error(StatusCode::UNAUTHORIZED, code),
            "url_backup_bi_chan" => error(StatusCode::BAD_GATEWAY, "url_zalo_bi_chan"),
            _ => error(StatusCode::BAD_GATEWAY, code),
        })
}

async fn send_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let callee_id = req_id_any(body, &["callee_id", "calleeId"], "thieu callee_id")?;
    let video_flag = match present(body, &["video"]) {
        Some(v) => parse_bool(v, "video phai la bool")?,
        None => false,
    };
    let req_type = match present(body, &["type"]) {
        Some(v) => v
            .as_str()
            .ok_or_else(|| bad("type phai la user|video|group"))?
            .trim()
            .to_ascii_lowercase(),
        None => String::new(),
    };
    let call_type = if req_type == "group" {
        "group"
    } else if video_flag || req_type == "video" {
        "video"
    } else if req_type.is_empty() || matches!(req_type.as_str(), "user" | "audio") {
        "user"
    } else {
        return Err(bad("type phai la user|video|group"));
    };
    let mut norm = json!({
        "callee_id": callee_id,
        "type": call_type,
        "video": call_type == "video",
    });
    if let Some(peer_name) =
        opt_str_any(body, &["peer_name", "peerName"], "peer_name phai la chuoi")?
    {
        norm["peer_name"] = json!(peer_name);
    }
    if let Some(codec) = opt_str_any(body, &["codec"], "codec phai la chuoi")? {
        norm["codec"] = json!(codec);
    }
    if let Some(srtp) = opt_str_any(body, &["srtp"], "srtp phai la chuoi")? {
        norm["srtp"] = json!(srtp);
    }
    if let Some(ep) = opt_str_any(
        body,
        &["extend_profile", "extendProfile"],
        "extend_profile phai la chuoi",
    )? {
        norm["extend_profile"] = json!(ep);
    }
    receive.calls.request(&norm).await.map_err(call_service_err)
}

async fn request_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let callee_id = req_id_any(body, &["callee_id", "calleeId"], "thieu callee_id")?;
    let cid: u32 = opt_call_id(body)?.unwrap_or_else(next_native_call_id);
    let codec = opt_str_any(body, &["codec"], "codec phai la chuoi")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CODEC.to_owned());
    let video = match present(body, &["video"]) {
        Some(v) => parse_bool(v, "video phai la bool")?,
        None => false,
    };
    let type_request: i64 =
        match present(body, &["type_request", "typeRequest", "call_type", "callType"]) {
            Some(v) => {
                let n = parse_i64(v, "type_request phai la 1 hoac 3")?;
                if !matches!(n, 1 | 3) {
                    return Err(bad("type_request phai la 1 hoac 3"));
                }
                n
            }
            None => {
                let req_type = match present(body, &["type"]) {
                    Some(v) => match v
                        .as_str()
                        .ok_or_else(|| bad("type phai la user|audio|video"))?
                        .trim()
                        .to_ascii_lowercase()
                        .as_str()
                    {
                        "video" => Some(3),
                        "user" | "audio" => Some(1),
                        _ => return Err(bad("type phai la user|audio|video")),
                    },
                    None => None,
                };
                if video {
                    3
                } else {
                    req_type.unwrap_or(1)
                }
            }
        };
    receive
        .chat
        .voicecall(
            "requestcall",
            json!({
                "calleeId": callee_id,
                "callId": cid,
                "codec": codec,
                "typeRequest": type_request,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn send_request_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let callee_id = req_id_any(body, &["callee_id", "calleeId"], "thieu callee_id")?;
    let cid: u32 = opt_call_id(body)?.ok_or_else(|| bad("thieu call_id"))?;
    let session = req_str_any(
        body,
        &["session", "session_id", "sessionId"],
        "thieu session",
        "session phai la chuoi",
    )?;
    let rtp_address = req_str_any(
        body,
        &["rtp_address", "rtpAddress"],
        "thieu rtp_address",
        "rtp_address phai la chuoi",
    )?;
    let rtcp_address = req_str_any(
        body,
        &["rtcp_address", "rtcpAddress"],
        "thieu rtcp_address",
        "rtcp_address phai la chuoi",
    )?;
    let codec = opt_str_any(body, &["codec"], "codec phai la chuoi")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CODEC.to_owned());
    let extend_data = opt_str_any(
        body,
        &["extend_data", "extendData"],
        "extend_data phai la chuoi",
    )?
    .unwrap_or_else(|| "{}".to_owned());
    let sub_command: i64 = match present(body, &["sub_command", "subCommand"]) {
        Some(v) => parse_i64(v, "sub_command phai la so")?,
        None => 3,
    };
    receive
        .chat
        .voicecall(
            "request",
            json!({
                "calleeId": callee_id,
                "rtcpAddress": rtcp_address,
                "rtpAddress": rtp_address,
                "codec": codec,
                "session": session,
                "callId": cid,
                "imei": receive.chat.device(),
                "extendData": extend_data,
                "subCommand": sub_command,
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn ring_ring_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    let caller = opt_id_any(body, &["caller_id", "callerId"])?.unwrap_or(call.thread_id);
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => 0,
    };
    receive
        .chat
        .voicecall(
            "ringring",
            json!({
                "callerId": caller,
                "callId": cid,
                "status": status,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn answer_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let cid = opt_call_id(body)?;
    receive
        .calls
        .answer_with(cid, body)
        .await
        .map_err(call_service_err)
}

async fn answer_ack_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    let callee = opt_id_any(body, &["callee_id", "calleeId", "caller_id", "callerId"])?
        .unwrap_or(call.thread_id);
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => 0,
    };
    receive
        .chat
        .voicecall(
            "answerack",
            json!({
                "calleeId": callee,
                "callId": cid,
                "status": status,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn cancel_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    if call.direction == "in" && call.status == "incoming" {
        receive
            .calls
            .reject(Some(cid))
            .await
            .map_err(call_service_err)
    } else {
        receive
            .calls
            .end(Some(cid))
            .await
            .map_err(call_service_err)
    }
}

async fn end_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let cid = opt_call_id(body)?;
    let reject = match present(body, &["reject"]) {
        Some(v) => parse_bool(v, "reject phai la bool")?,
        None => false,
    };
    if reject {
        receive.calls.reject(cid).await.map_err(call_service_err)
    } else {
        receive.calls.end(cid).await.map_err(call_service_err)
    }
}

async fn log_end_voice_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let req_cid = opt_call_id(body)?;
    let entry: Option<CallEntry> = if let Some(cid) = req_cid {
        receive.calls.store.find(cid)
    } else {
        receive.calls.store.active().or_else(|| {
            receive
                .calls
                .store
                .snapshot()
                .get("calls")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|v| serde_json::from_value::<CallEntry>(v.clone()).ok())
        })
    };

    let (cid, partner, default_role, default_duration, default_status): (u32, String, bool, u64, i64) =
        if let Some(call) = entry {
            let cid = call
                .call_id
                .parse::<u32>()
                .map_err(|_| error(StatusCode::CONFLICT, "no_live_call"))?;
            let partner = opt_id_any(body, &["partner_id", "partnerId", "thread_id", "uidTo"])?
                .unwrap_or(call.thread_id);
            let role = call.direction != "in";
            let dur = call
                .answered_at
                .map(|at| (call.ended_at.unwrap_or_else(crate::auth::now) - at).max(0.0).round() as u64)
                .unwrap_or(0);
            let status = if call.answered_at.is_some() { 50 } else { 103 };
            (cid, partner, role, dur, status)
        } else if let Some(cid) = req_cid {
            let partner = req_id_any(
                body,
                &["partner_id", "partnerId", "thread_id", "uidTo"],
                "thieu partner_id",
            )?;
            (cid, partner, true, 0, 103)
        } else {
            return Err(error(StatusCode::CONFLICT, "no_live_call"));
        };

    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => default_status,
    };
    let duration: u64 = match present(body, &["duration"]) {
        Some(v) => parse_u64(v, "duration phai la so nguyen khong am")?,
        None => default_duration,
    };
    let role = match present(body, &["role"]) {
        Some(v) => parse_bool(v, "role phai la bool")?,
        None => default_role,
    };
    let logdata = match present(body, &["logdata"]) {
        Some(Value::String(s)) => s.clone(),
        Some(v) if v.is_object() => v.to_string(),
        Some(_) => return Err(bad("logdata phai la chuoi hoac object")),
        None => json!({
            "Codec": ["opus/16000/1", "20"],
            "NewZRTC": 1,
            "RxTotalPkt": 0,
            "TxTotalPkt": 0,
            "SrtpMode": 0,
            "sysInfo": "zalo-rs",
        })
        .to_string(),
    };
    receive
        .chat
        .voicecall(
            "logendcall",
            json!({
                "call_id": cid,
                "partner_id": partner,
                "status": status,
                "logdata": logdata,
                "duration": duration,
                "role": role,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn request_audio_to_video_call(
    receive: &Receive,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    let accept = match present(body, &["accept"]) {
        Some(v) => parse_bool(v, "accept phai la bool")?,
        None => false,
    };
    let status_is_2 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")? == 2,
        None => false,
    };
    if accept || status_is_2 {
        receive
            .chat
            .voicecall(
                "requestaudio2video",
                json!({"uidTo": call.thread_id, "callId": cid, "status": 2}),
            )
            .await
            .map_err(send::upstream)
    } else {
        if call.status != "answered" {
            return Err(call_service_err(CallServiceError::Business("chua_nghe_may")));
        }
        receive
            .chat
            .voicecall(
                "requestaudio2video",
                json!({"uidTo": call.thread_id, "callId": cid, "status": 1}),
            )
            .await
            .map(|_| json!({"call_id": cid, "upgraded": true}))
            .map_err(send::upstream)
    }
}

async fn update_call_media_state(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    let cam: i64 = parse_tri_state(
        body,
        &["is_on_cam", "isOnCam", "camera", "cam"],
        "is_on_cam phai la -1|0|1 hoac bool",
    )?;
    let mic: i64 = parse_tri_state(
        body,
        &["is_on_mic", "isOnMic", "mic"],
        "is_on_mic phai la -1|0|1 hoac bool",
    )?;
    let data = match present(body, &["data"]) {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    };
    receive
        .chat
        .voicecall(
            "conf",
            json!({
                "calleeId": call.thread_id,
                "callId": cid,
                "isOnCam": cam,
                "isOnMic": mic,
                "data": data,
            }),
        )
        .await
        .map_err(send::upstream)
}

fn create_rtc_session(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    let snap = receive.calls.snapshot();
    let media = snap
        .get("calls")
        .and_then(Value::as_array)
        .and_then(|calls| calls.iter().find(|c| c["call_id"] == call.call_id))
        .and_then(|c| c.get("media"))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({
        "call_id": cid,
        "thread_id": call.thread_id,
        "status": call.status,
        "call_type": call.call_type,
        "media": media,
    }))
}

// ---------------------------------------------------------------------------
// B. 23 moi_lam implementations
// ---------------------------------------------------------------------------

async fn update_active_status(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let mode = opt_str_any(body, &["mode"], "mode phai la chuoi")?
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if mode == "keepalive" {
        return receive.chat.keep_alive().await.map_err(send::upstream);
    }
    let active_val = present(body, &["active"]).ok_or_else(|| bad("thieu active"))?;
    let is_active = match active_val {
        Value::Bool(b) => *b,
        Value::Number(n) => match n.as_i64() {
            Some(0) => false,
            Some(1) => true,
            _ => return Err(bad("active phai la bool hoac online|offline")),
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" | "online" | "active" | "ping" => true,
            "false" | "0" | "no" | "off" | "offline" | "deactive" | "inactive" => false,
            _ => return Err(bad("active phai la bool hoac online|offline")),
        },
        _ => return Err(bad("active phai la bool hoac online|offline")),
    };
    let path = if is_active {
        "/api/social/profile/ping"
    } else {
        "/api/social/profile/deactive"
    };
    let status: i64 = if is_active { 1 } else { 0 };
    receive
        .chat
        .request(
            false,
            PROFILE_HOST,
            path,
            json!({"status": status, "imei": receive.chat.device()}),
        )
        .await
        .map_err(send::upstream)
}

async fn undo_multi_message(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let thread = req_id_any(body, &["thread_id", "threadId"], "thieu thread_id")?;
    let kind = parse_thread_kind(body)?;
    let msgs_val = present(body, &["msgs", "messages"]).ok_or_else(|| bad("thieu msgs"))?;
    let items = parse_json_array(msgs_val, "msgs phai la danh sach JSON")?;
    if items.is_empty() || items.len() > 50 {
        return Err(bad("msgs phai co tu 1 den 50 tin"));
    }

    let mut wire_msgs = Vec::with_capacity(items.len());
    let mut local_pairs = Vec::with_capacity(items.len());
    for item in &items {
        if !item.is_object() {
            return Err(bad("moi tin trong msgs phai la object"));
        }
        let gmi = req_id_any(
            item,
            &["msg_id", "msgId", "globalMsgId"],
            "moi tin trong msgs can msg_id",
        )?;
        let cmi_val = present(item, &["cli_msg_id", "cliMsgId"]);
        let cmi_num: u64 = match cmi_val {
            Some(v) => parse_u64(v, "cli_msg_id phai la so nguyen khong am")?,
            None => 0,
        };
        let cmi_local = match cmi_val {
            Some(v) => v.clone(),
            None => Value::Null,
        };
        wire_msgs.push(json!({"globalMsgId": gmi, "cliMsgId": cmi_num}));
        local_pairs.push((gmi, cmi_local));
    }

    let mut req_body = json!({
        "msgs": wire_msgs,
        "clientId": new_client_id(),
        "imei": receive.chat.device(),
    });
    let (host, path) = if kind == "group" {
        req_body["grid"] = json!(thread);
        req_body["visibility"] = json!(0);
        (GROUP, "/api/group/undomulti")
    } else {
        req_body["toid"] = json!(thread);
        (CHAT, "/api/message/undomulti")
    };
    let data = receive
        .chat
        .request(true, host, path, req_body)
        .await
        .map_err(send::upstream)?;

    let store = receive.ingress.store.clone();
    let k = kind.to_owned();
    let t = thread.clone();
    let changed = tokio::task::spawn_blocking(move || {
        let mut all = Vec::new();
        for (gmi, cmi) in local_pairs {
            let ids = json!({"msgId": gmi, "cliMsgId": cmi});
            let mut list = store.change_message(&k, &t, &ids, false).map_err(|_| ())?;
            all.append(&mut list);
        }
        Ok::<Vec<String>, ()>(all)
    })
    .await
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
    .map_err(|()| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?;

    receive.ingress.events.publish_for(
        &receive.chat.own(),
        json!({
            "type": "recall",
            "thread_type": kind,
            "thread_id": thread,
            "msg_ids": changed,
            "at": crate::auth::now(),
        }),
    );
    Ok(data)
}

async fn send_report(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let thread = req_id_any(body, &["thread_id", "threadId"], "thieu thread_id")?;
    let kind = parse_thread_kind(body)?;
    let reason_val = present(body, &["reason"]).ok_or_else(|| bad("thieu reason"))?;
    let reason: i64 = parse_i64(reason_val, "reason phai la so nguyen 0..=10")?;
    if !(0..=10).contains(&reason) {
        return Err(bad("reason phai trong khoang 0..=10"));
    }
    let obj_id = opt_str_any(body, &["obj_id", "objId"], "obj_id phai la chuoi")?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if kind == "group" {
                "group.profile".to_owned()
            } else {
                "person.profile".to_owned()
            }
        });
    let content = opt_str_any(body, &["content"], "content phai la chuoi")?.unwrap_or_default();
    if reason == 0 && content.trim().is_empty() {
        return Err(bad("thieu content khi reason=0"));
    }
    receive
        .chat
        .request(
            true,
            PROFILE_HOST,
            "/api/report/abuse-v2",
            json!({
                "idTo": thread,
                "objId": obj_id,
                "reason": reason.to_string(),
                "content": content,
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn get_o_a_profile(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let oa_id = req_id_any(body, &["oa_id", "oaId", "thread_id"], "thieu oa_id")?;
    let data = receive
        .chat
        .request(
            true,
            PROFILE_HOST,
            "/api/social/friend/getprofiles/v2",
            json!({
                "phonebook_version": 0,
                "friend_pversion_map": [format!("{oa_id}_0")],
                "avatar_size": 160,
                "language": "vi",
                "show_online_status": 1,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)?;

    let profile = data
        .get("changed_profiles")
        .and_then(|m| m.get(&oa_id).or_else(|| m.as_object().and_then(|o| o.values().next())))
        .or_else(|| {
            data.get("unchanged_profiles")
                .and_then(|m| m.get(&oa_id).or_else(|| m.as_object().and_then(|o| o.values().next())))
        })
        .or_else(|| {
            data.get("profiles")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
        })
        .or_else(|| data.get("data").filter(|v| v.is_object()))
        .cloned()
        .unwrap_or(data);

    let meta = classify_contact_meta(&profile, false, false);
    let display_name = ["displayName", "zaloName", "dName", "name"]
        .iter()
        .find_map(|k| {
            profile
                .get(*k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_owned();
    let avatar = ["avatar", "avatarUrl", "avt"]
        .iter()
        .find_map(|k| {
            profile
                .get(*k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_owned();
    let oa_info = profile
        .get("oaInfo")
        .or_else(|| profile.get("oa_info"))
        .or_else(|| profile.get("oa"))
        .cloned()
        .unwrap_or(Value::Null);

    if !display_name.is_empty() || !avatar.is_empty() {
        let mut row = json!({
            "id": oa_id,
            "name": display_name,
            "avatar": avatar,
        });
        meta.attach_to_value(&mut row);
        receive.contacts.book().update_profiles(&[row]);
    }

    Ok(json!({
        "oa_id": oa_id,
        "display_name": display_name,
        "avatar": avatar,
        "is_oa": meta.is_oa,
        "is_verified": meta.verified,
        "is_zalo_bot": meta.is_bot,
        "description": meta.description,
        "oa_info": oa_info,
        "raw": profile,
    }))
}

/// Đồng bộ hồ sơ bạn bè qua `getprofiles/v2` (phiếu RALO-TRIEN-KHAI-1-11, P1-12).
/// Input: `{}` (đồng bộ toàn bộ bạn bè trong danh bạ) hoặc `{"user_ids": [...]}`.
/// `force: true` bỏ qua giới hạn 5 phút (như `FORCE_GET` của PC).
/// Trả tóm tắt đồng bộ + `changed_profiles`/`unchanged_profiles` gộp các chunk +
/// các dòng thay đổi mới ghi. Khi bị giới hạn thì KHÔNG gọi Zalo mà trả trạng thái
/// bền gần nhất kèm `throttled: true`. Chunk lỗi 429/upstream thì dừng, giữ phần
/// đã đồng bộ được (`partial: true`) để lần sau thử lại không mất tiến độ.
/// KHÔNG đọc feed/Nhật ký: chỉ thay đổi hồ sơ.
async fn sync_profiles(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let force = match body.get("force") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on")
        }
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    };
    let requested = ids(&body["user_ids"])?;
    let own = receive.chat.own();
    let book_ready = receive.contacts.book().friend_ids().is_some();
    let mut uids: Vec<String> = if requested.is_empty() {
        receive
            .contacts
            .book()
            .friend_ids()
            .map_or_else(Vec::new, |set| set.into_iter().collect())
    } else {
        requested
    }
    .into_iter()
    .map(|u| u.trim().to_owned())
    .filter(|u| {
        !u.is_empty() && u != "0" && *u != own && u.len() <= 128 && !u.chars().any(char::is_control)
    })
    .collect();
    uids.sort();
    uids.dedup();

    let sync = &receive.profile_sync;
    let now = crate::auth::now();
    let mut data = sync.state_json();
    data["synced"] = json!(0);
    data["changed_profiles"] = json!({});
    data["unchanged_profiles"] = json!({});
    data["changes"] = json!([]);
    data["throttled"] = json!(false);
    data["partial"] = json!(false);
    if uids.is_empty() {
        // Danh bạ chưa sẵn (chưa gọi getfriends) hoặc không có uid hợp lệ: không gọi
        // Zalo, không cập nhật last_sync_at để lần đồng bộ thật sau đó không bị chặn.
        data["changed"] = json!(0);
        data["unchanged"] = json!(0);
        data["contacts_ready"] = json!(book_ready);
        return Ok(data);
    }
    data["contacts_ready"] = json!(true);
    let wait = sync.retry_after(force, now);
    if wait > 0.0 {
        data["changed"] = data["last_changed"].clone();
        data["unchanged"] = data["last_unchanged"].clone();
        data["throttled"] = json!(true);
        data["retry_after_seconds"] = json!(wait.ceil() as u64);
        return Ok(data);
    }

    let phonebook_version = sync.phonebook_version();
    let mut merged_changed: Map<String, Value> = Map::new();
    let mut merged_unchanged: Map<String, Value> = Map::new();
    let mut all_rows = Vec::new();
    let mut total_changed = 0usize;
    let mut total_unchanged = 0usize;
    let mut synced = 0usize;
    let mut partial_error: Option<&str> = None;
    for chunk in uids.chunks(SYNC_BATCH) {
        let versions = sync.versions_for(chunk);
        match receive
            .contacts
            .fetch_profiles_v2_batch(&versions, phonebook_version)
            .await
        {
            Ok(raw) => {
                let outcome = sync.apply(&raw, now).await;
                total_changed += outcome.changed;
                total_unchanged += outcome.unchanged;
                for (k, v) in outcome.changed_profiles {
                    merged_changed.insert(k, v);
                }
                for (k, v) in outcome.unchanged_profiles {
                    merged_unchanged.insert(k, v);
                }
                all_rows.extend(outcome.changes);
                synced += chunk.len();
            }
            Err(err) => {
                partial_error =
                    Some(if err == "rate_limited" { "rate_limited" } else { "upstream" });
                break;
            }
        }
    }
    let partial = partial_error.is_some();
    if !partial {
        sync.mark_synced(now, total_changed, total_unchanged).await;
    }
    let mut data = sync.state_json();
    data["synced"] = json!(synced);
    data["changed"] = json!(total_changed);
    data["unchanged"] = json!(total_unchanged);
    data["changed_profiles"] = Value::Object(merged_changed);
    data["unchanged_profiles"] = Value::Object(merged_unchanged);
    data["changes"] = json!(all_rows);
    data["throttled"] = json!(false);
    data["partial"] = json!(partial);
    data["contacts_ready"] = json!(true);
    if partial {
        let err = partial_error.unwrap_or("upstream");
        data["error"] = json!(err);
        if err == "rate_limited" {
            data["retry_after_seconds"] = json!(RATE_LIMIT_RETRY_SECONDS);
        }
    }
    Ok(data)
}

fn viewer_cache_key(receive: &Receive) -> String {
    format!(
        "{}|{}|{}|{AUTH_HOST}",
        receive.chat.own(),
        receive.chat.device(),
        receive.chat.session_fingerprint(),
    )
}

async fn get_viewer_key(
    receive: &Receive,
    body: &Value,
    cache: &Mutex<BoundedCache<Value>>,
    path: &str,
) -> Result<Value, Response> {
    let force_refresh = match present(body, &["force_refresh", "forceRefresh"]) {
        Some(v) => parse_bool(v, "force_refresh phai la bool")?,
        None => false,
    };
    // PC gọi viewer key trên authDomain (https://wpa.zalo.me), params rỗng — không tra
    // service map zcloud/zfamily và không thêm imei (K7, P1-11a).
    let cache_key = viewer_cache_key(receive);
    if !force_refresh {
        let cached = cache.lock().unwrap().get_cloned(&cache_key);
        if let Some(cached) = cached {
            return Ok(cached);
        }
    }
    let data = receive
        .chat
        .request(false, AUTH_HOST, path, json!({}))
        .await
        .map_err(send::upstream)?;
    cache.lock().unwrap().insert(cache_key, data.clone());
    Ok(data)
}

async fn voicecall_hold(
    receive: &Receive,
    body: &Value,
    req_act: &str,
    resp_act: &str,
) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    let is_response = match present(body, &["is_response", "isResponse", "response"]) {
        Some(v) => parse_bool(v, "is_response phai la bool")?,
        None => false,
    };
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => 0,
    };
    let uid_to = opt_id_any(
        body,
        &["uid_to", "uidTo", "callee_id", "calleeId", "caller_id", "callerId"],
    )?
    .unwrap_or(call.thread_id);
    let act = if is_response { resp_act } else { req_act };
    receive
        .chat
        .voicecall(
            act,
            json!({
                "uidTo": uid_to,
                "callId": cid,
                "status": status,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn request_share_screen_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(receive, body)?;
    let status: i64 = parse_status_01(body, &["status", "enable", "enabled", "active"], 1)?;
    receive
        .chat
        .voicecall(
            "requestsharescreen",
            json!({
                "uidTo": call.thread_id,
                "callId": cid,
                "status": status,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

fn resolve_group_call_ids(
    receive: &Receive,
    body: &Value,
    allow_active_fallback: bool,
) -> Result<(u32, String), Response> {
    let req_cid = opt_call_id(body)?;
    let req_gid = opt_id_any(body, &["group_id", "groupId", "grid", "thread_id", "threadId"])?;
    if let (Some(cid), Some(gid)) = (req_cid, req_gid.as_ref()) {
        return Ok((cid, gid.clone()));
    }
    if allow_active_fallback {
        if let Some(call) = receive
            .calls
            .active_call(req_cid)
            .filter(|c| c.call_type == "group")
            && let Ok(cid) = call.call_id.parse::<u32>()
        {
            let gid = req_gid.unwrap_or(call.thread_id);
            return Ok((cid, gid));
        }
        if req_cid.is_none() && req_gid.is_none() {
            return Err(error(StatusCode::CONFLICT, "no_live_call"));
        }
    }
    if req_cid.is_none() {
        return Err(bad("thieu call_id"));
    }
    Err(bad("thieu group_id"))
}

fn req_member_ids(body: &Value) -> Result<Vec<String>, Response> {
    let v = present(body, &["member_ids", "memberIds", "members", "uids"])
        .ok_or_else(|| bad("thieu member_ids"))?;
    let members = ids(v)?;
    if members.is_empty() {
        return Err(bad("thieu member_ids"));
    }
    Ok(members)
}

async fn get_group_call_state(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let cid = opt_call_id(body)?;
    let gid = opt_id_any(body, &["group_id", "groupId", "grid", "thread_id", "threadId"])?;
    if cid.is_none() && gid.is_none() {
        return Err(bad("thieu call_id hoac group_id"));
    }
    let mut payload = json!({"imei": receive.chat.device()});
    if let Some(cid) = cid {
        payload["callId"] = json!(cid);
    }
    if let Some(gid) = gid {
        payload["groupId"] = json!(gid);
    }
    receive
        .chat
        .voicecall("group/state", payload)
        .await
        .map_err(send::upstream)
}

async fn request_group_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let gid = req_id_any(
        body,
        &["group_id", "groupId", "grid", "thread_id", "threadId"],
        "thieu group_id",
    )?;
    let members = req_member_ids(body)?;
    let cid: u32 = opt_call_id(body)?.unwrap_or_else(next_native_call_id);
    let video = match present(body, &["video"]) {
        Some(v) => parse_bool(v, "video phai la bool")?,
        None => false,
    };
    // PC makeCall (bundle PC): nhom+video=6, nhom+voice=5 (n?t?6:5:t?3:1); 1/3 la kieu
    // 1-1 nen bi tu choi o endpoint nhom — giong request_voice_call chi nhan 1|3.
    let type_request: i64 = match present(body, &["type_request", "typeRequest", "call_type", "callType"]) {
        Some(v) => {
            let n = parse_i64(v, "type_request phai la 5 hoac 6")?;
            if !matches!(n, 5 | 6) {
                return Err(bad("type_request phai la 5 hoac 6"));
            }
            n
        }
        None => {
            if video {
                6
            } else {
                5
            }
        }
    };
    let codec = opt_str_any(body, &["codec"], "codec phai la chuoi")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CODEC.to_owned());
    // PC group/requestcall (cmd 12433) gui dung {groupId,callId,typeRequest,data,partners}
    // (bundle PC: static requestCallGroup) — khong co codec/imei/memberIds/callType o
    // cap tren; codec di trong data. Caller co the truyen data rieng (giong
    // notify_group_call); khong truyen thi data mac dinh mang codec.
    let data = match present(body, &["data"]) {
        Some(v) => v.clone(),
        None => json!({"codec": codec}),
    };
    receive
        .chat
        .voicecall(
            "group/requestcall",
            json!({
                "groupId": gid,
                "callId": cid,
                "typeRequest": type_request,
                "data": data,
                "partners": members,
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn send_request_group_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let gid = req_id_any(
        body,
        &["group_id", "groupId", "grid", "thread_id", "threadId"],
        "thieu group_id",
    )?;
    let cid = opt_call_id(body)?.ok_or_else(|| bad("thieu call_id"))?;
    let members = req_member_ids(body)?;
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "memberIds": members,
        "imei": receive.chat.device(),
    });
    if let Some(session) = opt_str_any(body, &["session", "session_id", "sessionId"], "session phai la chuoi")? {
        payload["session"] = json!(session);
    }
    if let Some(rtp) = opt_str_any(body, &["rtp_address", "rtpAddress"], "rtp_address phai la chuoi")? {
        payload["rtpAddress"] = json!(rtp);
    }
    if let Some(rtcp) = opt_str_any(body, &["rtcp_address", "rtcpAddress"], "rtcp_address phai la chuoi")? {
        payload["rtcpAddress"] = json!(rtcp);
    }
    if let Some(codec) = opt_str_any(body, &["codec"], "codec phai la chuoi")? {
        payload["codec"] = json!(codec);
    }
    if let Some(ext) = opt_str_any(body, &["extend_data", "extendData"], "extend_data phai la chuoi")? {
        payload["extendData"] = json!(ext);
    }
    receive
        .chat
        .voicecall("group/request", payload)
        .await
        .map_err(send::upstream)
}

async fn add_user_group_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let gid = req_id_any(
        body,
        &["group_id", "groupId", "grid", "thread_id", "threadId"],
        "thieu group_id",
    )?;
    let cid = opt_call_id(body)?.ok_or_else(|| bad("thieu call_id"))?;
    let members = req_member_ids(body)?;
    receive
        .chat
        .voicecall(
            "group/adduser",
            json!({
                "groupId": gid,
                "callId": cid,
                "memberIds": members,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn group_call_simple(
    receive: &Receive,
    body: &Value,
    subpath: &str,
    allow_active_fallback: bool,
    default_status: i64,
) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(receive, body, allow_active_fallback)?;
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => default_status,
    };
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "status": status,
        "imei": receive.chat.device(),
    });
    if let Some(v) = present(body, &["member_ids", "memberIds", "members", "uids"]) {
        payload["memberIds"] = json!(ids(v)?);
    }
    if let Some(codec) = opt_str_any(body, &["codec"], "codec phai la chuoi")? {
        payload["codec"] = json!(codec);
    }
    if let Some(session) = opt_str_any(body, &["session", "session_id", "sessionId"], "session phai la chuoi")? {
        payload["session"] = json!(session);
    }
    if let Some(rtp) = opt_str_any(body, &["rtp_address", "rtpAddress"], "rtp_address phai la chuoi")? {
        payload["rtpAddress"] = json!(rtp);
    }
    if let Some(rtcp) = opt_str_any(body, &["rtcp_address", "rtcpAddress"], "rtcp_address phai la chuoi")? {
        payload["rtcpAddress"] = json!(rtcp);
    }
    if let Some(ext) = opt_str_any(body, &["extend_data", "extendData"], "extend_data phai la chuoi")? {
        payload["extendData"] = json!(ext);
    }
    receive
        .chat
        .voicecall(subpath, payload)
        .await
        .map_err(send::upstream)
}

async fn notify_group_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(receive, body, false)?;
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "imei": receive.chat.device(),
    });
    if let Some(v) = present(body, &["status"]) {
        payload["status"] = json!(parse_i64(v, "status phai la so")?);
    }
    if let Some(v) = present(body, &["type", "notify_type", "notifyType"]) {
        payload["type"] = v.clone();
    }
    if let Some(v) = present(body, &["data"]) {
        payload["data"] = v.clone();
    }
    receive
        .chat
        .voicecall("group/notify", payload)
        .await
        .map_err(send::upstream)
}

async fn join_group_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(receive, body, false)?;
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "imei": receive.chat.device(),
    });
    if let Some(codec) = opt_str_any(body, &["codec"], "codec phai la chuoi")? {
        payload["codec"] = json!(codec);
    }
    if let Some(v) = present(body, &["call_type", "callType"]) {
        payload["callType"] = json!(parse_i64(v, "call_type phai la so")?);
    }
    receive
        .chat
        .voicecall("group/join", payload)
        .await
        .map_err(send::upstream)
}

async fn share_screen_group_call(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(receive, body, false)?;
    let status: i64 = parse_status_01(body, &["status", "enable", "enabled", "active"], 1)?;
    receive
        .chat
        .voicecall(
            "group/sharescreen",
            json!({
                "groupId": gid,
                "callId": cid,
                "status": status,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

async fn broadcast_group_call_state(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(receive, body, false)?;
    let cam: i64 = parse_tri_state(
        body,
        &["is_on_cam", "isOnCam", "camera", "cam"],
        "is_on_cam phai la -1|0|1 hoac bool",
    )?;
    let mic: i64 = parse_tri_state(
        body,
        &["is_on_mic", "isOnMic", "mic"],
        "is_on_mic phai la -1|0|1 hoac bool",
    )?;
    let share: i64 = parse_tri_state(
        body,
        &["is_share_screen", "isShareScreen", "screen", "screen_share"],
        "is_share_screen phai la -1|0|1 hoac bool",
    )?;
    let data = match present(body, &["data"]) {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    };
    receive
        .chat
        .voicecall(
            "group/broadcast",
            json!({
                "groupId": gid,
                "callId": cid,
                "isOnCam": cam,
                "isOnMic": mic,
                "isShareScreen": share,
                "data": data,
                "imei": receive.chat.device(),
            }),
        )
        .await
        .map_err(send::upstream)
}

#[cfg(test)]
mod viewer_cache_tests {
    use super::*;

    #[test]
    fn clear_viewer_cache_for_uid_only_drops_that_uid() {
        // Dùng uid riêng để không đụng test khác chạy song song với cache tĩnh dùng chung.
        for cache in [&*ZCLOUD_VIEWER_CACHE, &*ZFAMILY_VIEWER_CACHE] {
            let mut guard = cache.lock().unwrap();
            guard.insert("vc-u1|dev|fp1|host".to_owned(), json!({"k": 1}));
            guard.insert("vc-u1|dev2|fp2|host".to_owned(), json!({"k": 2}));
            guard.insert("vc-u10|dev|fp3|host".to_owned(), json!({"k": 3}));
        }
        clear_viewer_cache_for_uid("vc-u1");
        for cache in [&*ZCLOUD_VIEWER_CACHE, &*ZFAMILY_VIEWER_CACHE] {
            let mut guard = cache.lock().unwrap();
            assert!(guard.get_cloned("vc-u1|dev|fp1|host").is_none());
            assert!(guard.get_cloned("vc-u1|dev2|fp2|host").is_none());
            assert_eq!(guard.get_cloned("vc-u10|dev|fp3|host"), Some(json!({"k": 3})));
            guard.remove("vc-u10|dev|fp3|host");
        }
    }
}
