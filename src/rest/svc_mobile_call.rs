//! Mobile-mode dispatch for `/api/svc/{action}` (1-1 and group call services).

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{
    ids,
    super::{
        App, authenticated, error,
        send::{self, bad},
    },
};
use crate::{
    calls::{
        CallEntry,
        service::{CallService, CallServiceError},
    },
    mobile::call::MobileCallSignaling,
    zalo::cursor,
};

const DEFAULT_CODEC: &str =
    "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]";

static MOBILE_CALL_ID: AtomicU32 = AtomicU32::new(0);

/// 27 hành động gọi 1-1 và gọi nhóm chạy qua phiên Điện thoại (khớp `account_mode.rs`).
pub(super) const ACTIONS: &[&str] = &[
    // 1-1 (15)
    "request_voice_call",
    "send_request_voice_call",
    "send_voice_call",
    "ring_ring_voice_call",
    "answer_voice_call",
    "answer_ack_voice_call",
    "cancel_voice_call",
    "end_voice_call",
    "log_end_voice_call",
    "hold_voice_call",
    "unhold_voice_call",
    "request_audio_to_video_call",
    "update_call_media_state",
    "create_controller",
    "create_rtc_session",
    // Nhóm (12)
    "request_group_call",
    "send_request_group_call",
    "ring_ring_group_call",
    "cancel_group_call",
    "answer_group_call",
    "end_group_call",
    "add_user_group_call",
    "join_group_call",
    "finish_group_call",
    "ping_group_call",
    "get_group_call_state",
    "broadcast_group_call_state",
];

pub(super) async fn dispatch(app: &Arc<App>, action: &str, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if action.is_empty()
        || !action
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !include_str!("svc_actions.txt")
            .split_whitespace()
            .any(|a| a == action)
    {
        return error(StatusCode::NOT_FOUND, "action_khong_hop_le");
    }
    if let Err(resp) = super::super::account_mode::require(app.zalo.mode(), action) {
        return resp;
    }
    if !app.zalo.is_logged_in() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
    }
    let Some(calls) = app.zalo.call_service() else {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
    };
    let Some(sig) = calls.mobile_signaling() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "kho_goi_dien_thoai_chua_san_sang");
    };
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };

    match execute(&calls, &sig, action, &body).await {
        Ok(data) => Json(json!({ "ok": true, "action": action, "data": data })).into_response(),
        Err(resp) => resp,
    }
}

async fn execute(
    calls: &Arc<CallService>,
    sig: &MobileCallSignaling,
    action: &str,
    body: &Value,
) -> Result<Value, Response> {
    match action {
        "send_voice_call" => send_voice_call(calls, body).await,
        "request_voice_call" => request_voice_call(sig, body).await,
        "send_request_voice_call" => send_request_voice_call(sig, body).await,
        "ring_ring_voice_call" => ring_ring_voice_call(calls, sig, body).await,
        "answer_voice_call" => answer_voice_call(calls, body).await,
        "answer_ack_voice_call" => answer_ack_voice_call(calls, sig, body).await,
        "cancel_voice_call" => cancel_voice_call(calls, body).await,
        "end_voice_call" => end_voice_call(calls, body).await,
        "log_end_voice_call" => log_end_voice_call(calls, sig, body).await,
        "hold_voice_call" => voicecall_hold(calls, sig, body, "holdreq", "holdresp").await,
        "unhold_voice_call" => voicecall_hold(calls, sig, body, "unholdreq", "unholdresp").await,
        "request_audio_to_video_call" => request_audio_to_video_call(calls, sig, body).await,
        "update_call_media_state" => update_call_media_state(calls, sig, body).await,
        "create_controller" => Ok(json!({
            "ready": true,
            "engine": "ralo_call_service",
            "snapshot": calls.snapshot(),
        })),
        "create_rtc_session" => create_rtc_session(calls, body),
        "get_group_call_state" => get_group_call_state(calls, sig, body).await,
        "request_group_call" => request_group_call(sig, body).await,
        "send_request_group_call" => send_request_group_call(sig, body).await,
        "add_user_group_call" => add_user_group_call(sig, body).await,
        "answer_group_call" => group_call_simple(calls, sig, body, "group/answer", true, 1).await,
        "cancel_group_call" => group_call_simple(calls, sig, body, "group/cancel", true, 0).await,
        "end_group_call" => group_call_simple(calls, sig, body, "group/endcall", true, 3).await,
        "ring_ring_group_call" => group_call_simple(calls, sig, body, "group/ringring", true, 0).await,
        "finish_group_call" => finish_group_call(calls, sig, body).await,
        "join_group_call" => join_group_call(calls, sig, body).await,
        "ping_group_call" => group_call_simple(calls, sig, body, "group/ping", false, 0).await,
        "broadcast_group_call_state" => broadcast_group_call_state(calls, sig, body).await,
        _ => Err(error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro_dien_thoai")),
    }
}

// ---------------------------------------------------------------------------
// Shared parsing & error helpers (matching svc_native.rs)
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

fn req_str_any<'a>(
    body: &'a Value,
    keys: &[&str],
    missing_code: &str,
    type_code: &str,
) -> Result<&'a str, Response> {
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

fn opt_i64_any(body: &Value, keys: &[&str], err_code: &str) -> Result<Option<i64>, Response> {
    let Some(v) = present(body, keys) else {
        return Ok(None);
    };
    parse_i64(v, err_code).map(Some)
}

fn parse_u64(v: &Value, err_code: &str) -> Result<u64, Response> {
    crate::zalo::chat::integer(v).ok_or_else(|| bad(err_code))
}

fn parse_u32_id(v: &Value, err_code: &str) -> Result<u32, Response> {
    v.as_u64()
        .or_else(|| v.as_str()?.trim().parse::<u64>().ok())
        .filter(|n| (1_u64..=u32::MAX as u64).contains(n))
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
    MOBILE_CALL_ID.fetch_max((crate::auth::now() as u32).max(1), Ordering::Relaxed);
    let prev = MOBILE_CALL_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |old| {
            Some(if old >= u32::MAX { 1 } else { old + 1 })
        })
        .unwrap_or(1);
    if prev >= u32::MAX { 1 } else { prev + 1 }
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

fn require_active_call(calls: &CallService, body: &Value) -> Result<(u32, CallEntry), Response> {
    let req_id = opt_call_id(body)?;
    let entry = calls
        .active_call(req_id)
        .ok_or_else(|| error(StatusCode::CONFLICT, "no_live_call"))?;
    let cid = entry
        .call_id
        .parse::<u32>()
        .map_err(|_| error(StatusCode::CONFLICT, "no_live_call"))?;
    Ok((cid, entry))
}

// ---------------------------------------------------------------------------
// 1-1 call actions (15)
// ---------------------------------------------------------------------------

async fn send_voice_call(calls: &Arc<CallService>, body: &Value) -> Result<Value, Response> {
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
    calls.request(&norm).await.map_err(call_service_err)
}

async fn request_voice_call(sig: &MobileCallSignaling, body: &Value) -> Result<Value, Response> {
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
    sig.voicecall(
        "requestcall",
        json!({
            "calleeId": callee_id,
            "callId": cid,
            "codec": codec,
            "typeRequest": type_request,
            "imei": "",
        }),
    )
    .await
    .map_err(send::upstream)
}

async fn send_request_voice_call(
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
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
    sig.voicecall(
        "request",
        json!({
            "calleeId": callee_id,
            "rtcpAddress": rtcp_address,
            "rtpAddress": rtp_address,
            "codec": codec,
            "session": session,
            "callId": cid,
            "imei": "",
            "extendData": extend_data,
            "subCommand": sub_command,
        }),
    )
    .await
    .map_err(send::upstream)
}

async fn ring_ring_voice_call(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, call) = require_active_call(calls, body)?;
    let caller = opt_id_any(body, &["caller_id", "callerId"])?.unwrap_or(call.thread_id);
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => 0,
    };
    sig.voicecall(
        "ringring",
        json!({
            "callerId": caller,
            "callId": cid,
            "status": status,
            "imei": "",
        }),
    )
    .await
    .map_err(send::upstream)
}

async fn answer_voice_call(calls: &Arc<CallService>, body: &Value) -> Result<Value, Response> {
    let cid = opt_call_id(body)?;
    calls.answer_with(cid, body).await.map_err(call_service_err)
}

async fn answer_ack_voice_call(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, call) = require_active_call(calls, body)?;
    let callee = opt_id_any(body, &["callee_id", "calleeId", "caller_id", "callerId"])?
        .unwrap_or(call.thread_id);
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => 0,
    };
    sig.voicecall(
        "answerack",
        json!({
            "calleeId": callee,
            "callId": cid,
            "status": status,
            "imei": "",
        }),
    )
    .await
    .map_err(send::upstream)
}

async fn cancel_voice_call(calls: &CallService, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(calls, body)?;
    if call.direction == "in" && call.status == "incoming" {
        calls.reject(Some(cid)).await.map_err(call_service_err)
    } else {
        calls.end(Some(cid)).await.map_err(call_service_err)
    }
}

async fn end_voice_call(calls: &CallService, body: &Value) -> Result<Value, Response> {
    let cid = opt_call_id(body)?;
    let reject = match present(body, &["reject"]) {
        Some(v) => parse_bool(v, "reject phai la bool")?,
        None => false,
    };
    if reject {
        calls.reject(cid).await.map_err(call_service_err)
    } else {
        calls.end(cid).await.map_err(call_service_err)
    }
}

async fn log_end_voice_call(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let req_cid = opt_call_id(body)?;
    let entry: Option<CallEntry> = if let Some(cid) = req_cid {
        calls.store.find(cid)
    } else {
        calls.store.active().or_else(|| {
            calls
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
                .map(|at| {
                    (call.ended_at.unwrap_or_else(crate::auth::now) - at)
                        .max(0.0_f64)
                        .round() as u64
                })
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
    sig.voicecall(
        "logendcall",
        json!({
            "call_id": cid,
            "partner_id": partner,
            "status": status,
            "logdata": logdata,
            "duration": duration,
            "role": role,
            "imei": "",
        }),
    )
    .await
    .map_err(send::upstream)
}

async fn voicecall_hold(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
    req_act: &str,
    resp_act: &str,
) -> Result<Value, Response> {
    let (cid, call) = require_active_call(calls, body)?;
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
    sig.voicecall(
        act,
        json!({
            "uidTo": uid_to,
            "callId": cid,
            "status": status,
            "imei": "",
        }),
    )
    .await
    .map_err(send::upstream)
}

async fn request_audio_to_video_call(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, call) = require_active_call(calls, body)?;
    let accept = match present(body, &["accept"]) {
        Some(v) => parse_bool(v, "accept phai la bool")?,
        None => false,
    };
    let status_is_2 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")? == 2,
        None => false,
    };
    if accept || status_is_2 {
        // Android cmd=421 chap nhan chuyen tu thoai sang video (reasonCode=10).
        sig.voicecall(
            "conf",
            json!({
                "calleeId": call.thread_id,
                "callId": cid,
                "isOnCam": 1,
                "isOnMic": -1,
                "reasonCode": 10,
                "data": "",
            }),
        )
        .await
        .map_err(send::upstream)
    } else {
        if call.status != "answered" {
            return Err(call_service_err(CallServiceError::Business("chua_nghe_may")));
        }
        sig.voicecall(
            "requestaudio2video",
            json!({"uidTo": call.thread_id, "callId": cid, "status": 1}),
        )
        .await
        .map(|_| json!({"call_id": cid, "upgraded": true}))
        .map_err(send::upstream)
    }
}

async fn update_call_media_state(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, call) = require_active_call(calls, body)?;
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
    sig.voicecall(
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

fn create_rtc_session(calls: &CallService, body: &Value) -> Result<Value, Response> {
    let (cid, call) = require_active_call(calls, body)?;
    let snap = calls.snapshot();
    let media = snap
        .get("calls")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find(|c| c["call_id"] == call.call_id))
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
// Group call actions (12)
// ---------------------------------------------------------------------------

fn resolve_group_call_ids(
    calls: &CallService,
    body: &Value,
    allow_active_fallback: bool,
) -> Result<(u32, String), Response> {
    let req_cid = opt_call_id(body)?;
    let req_gid = opt_id_any(body, &["group_id", "groupId", "grid", "thread_id", "threadId"])?;
    if let (Some(cid), Some(gid)) = (req_cid, req_gid.as_ref()) {
        return Ok((cid, gid.clone()));
    }
    if allow_active_fallback {
        if let Some(call) = calls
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

async fn get_group_call_state(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let req_cid = opt_call_id(body)?;
    let req_gid = opt_id_any(body, &["group_id", "groupId", "grid", "thread_id", "threadId"])?;
    let active_group = if req_cid.is_none() || req_gid.is_none() {
        calls
            .active_call(req_cid)
            .filter(|c| c.call_type == "group")
    } else {
        None
    };
    let cid = match req_cid {
        Some(cid) => cid,
        None => active_group
            .as_ref()
            .and_then(|c| c.call_id.parse::<u32>().ok())
            .ok_or_else(|| bad("thieu call_id"))?,
    };
    let gid = req_gid.or_else(|| active_group.map(|c| c.thread_id));
    let mut payload = json!({
        "callId": cid,
        "imei": "",
    });
    if let Some(gid) = gid {
        payload["groupId"] = json!(gid);
    }
    if let Some(host_call) = opt_i64_any(body, &["host_call", "hostCall"], "host_call phai la so")? {
        payload["hostCall"] = json!(host_call);
    }
    if let Some(v) = present(body, &["data"]) {
        payload["data"] = v.clone();
    }
    sig.voicecall("group/state", payload)
        .await
        .map_err(send::upstream)
}

async fn request_group_call(sig: &MobileCallSignaling, body: &Value) -> Result<Value, Response> {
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
    let type_request: i64 =
        match present(body, &["type_request", "typeRequest", "call_type", "callType"]) {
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
    let data = match present(body, &["data"]) {
        Some(v) => v.clone(),
        None => json!({"codec": codec}),
    };
    sig.voicecall(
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

async fn send_request_group_call(
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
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
        "imei": "",
    });
    if let Some(session) = opt_str_any(
        body,
        &["session", "session_id", "sessionId"],
        "session phai la chuoi",
    )? {
        payload["session"] = json!(session);
    }
    if let Some(rtp) = opt_str_any(body, &["rtp_address", "rtpAddress"], "rtp_address phai la chuoi")? {
        payload["rtpAddress"] = json!(rtp);
    }
    if let Some(rtcp) = opt_str_any(
        body,
        &["rtcp_address", "rtcpAddress"],
        "rtcp_address phai la chuoi",
    )? {
        payload["rtcpAddress"] = json!(rtcp);
    }
    if let Some(codec) = opt_str_any(body, &["codec"], "codec phai la chuoi")? {
        payload["codec"] = json!(codec);
    }
    if let Some(ext) = opt_str_any(
        body,
        &["extend_data", "extendData"],
        "extend_data phai la chuoi",
    )? {
        payload["extendData"] = json!(ext);
    }
    sig.voicecall("group/request", payload)
        .await
        .map_err(send::upstream)
}

async fn add_user_group_call(sig: &MobileCallSignaling, body: &Value) -> Result<Value, Response> {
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
        "imei": "",
    });
    if let Some(host_call) = opt_i64_any(body, &["host_call", "hostCall"], "host_call phai la so")? {
        payload["hostCall"] = json!(host_call);
    }
    if let Some(session) = opt_str_any(
        body,
        &["session", "session_id", "sessionId"],
        "session phai la chuoi",
    )? {
        payload["session"] = json!(session);
    }
    if let Some(ext) = opt_str_any(
        body,
        &["extend_data", "extendData"],
        "extend_data phai la chuoi",
    )? {
        payload["extendData"] = json!(ext);
    }
    if let Some(v) = present(body, &["data"]) {
        payload["data"] = v.clone();
    }
    sig.voicecall("group/adduser", payload)
        .await
        .map_err(send::upstream)
}

async fn finish_group_call(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(calls, body, true)?;
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => 150,
    };
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "status": status,
        "imei": "",
    });
    if let Some(v) = present(body, &["member_ids", "memberIds", "members", "uids"]) {
        payload["memberIds"] = json!(ids(v)?);
    }
    if let Some(v) = present(body, &["duration"]) {
        payload["duration"] = json!(parse_u64(v, "duration phai la so nguyen khong am")?);
    }
    if let Some(join_time) = opt_i64_any(body, &["join_time", "joinTime"], "join_time phai la so")? {
        payload["joinTime"] = json!(join_time);
    }
    if let Some(v) = present(body, &["logdata"]) {
        if !matches!(v, Value::String(_) | Value::Object(_)) {
            return Err(bad("logdata phai la chuoi hoac object"));
        }
        payload["logdata"] = v.clone();
    }
    if let Some(v) = present(body, &["data"]) {
        payload["data"] = v.clone();
    }
    if let Some(host_call) = opt_i64_any(body, &["host_call", "hostCall"], "host_call phai la so")? {
        payload["hostCall"] = json!(host_call);
    }
    sig.voicecall("group/finish", payload)
        .await
        .map_err(send::upstream)
}

async fn group_call_simple(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
    subpath: &str,
    allow_active_fallback: bool,
    default_status: i64,
) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(calls, body, allow_active_fallback)?;
    let status: i64 = match present(body, &["status"]) {
        Some(v) => parse_i64(v, "status phai la so")?,
        None => default_status,
    };
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "status": status,
        "imei": "",
    });
    if let Some(v) = present(body, &["member_ids", "memberIds", "members", "uids"]) {
        payload["memberIds"] = json!(ids(v)?);
    }
    if let Some(codec) = opt_str_any(body, &["codec"], "codec phai la chuoi")? {
        payload["codec"] = json!(codec);
    }
    if let Some(session) = opt_str_any(
        body,
        &["session", "session_id", "sessionId"],
        "session phai la chuoi",
    )? {
        payload["session"] = json!(session);
    }
    if let Some(rtp) = opt_str_any(body, &["rtp_address", "rtpAddress"], "rtp_address phai la chuoi")? {
        payload["rtpAddress"] = json!(rtp);
    }
    if let Some(rtcp) = opt_str_any(
        body,
        &["rtcp_address", "rtcpAddress"],
        "rtcp_address phai la chuoi",
    )? {
        payload["rtcpAddress"] = json!(rtcp);
    }
    if let Some(ext) = opt_str_any(
        body,
        &["extend_data", "extendData"],
        "extend_data phai la chuoi",
    )? {
        payload["extendData"] = json!(ext);
    }
    if let Some(host_call) = opt_i64_any(body, &["host_call", "hostCall"], "host_call phai la so")? {
        payload["hostCall"] = json!(host_call);
    }
    if let Some(v) = present(body, &["data"]) {
        payload["data"] = v.clone();
    }
    if let Some(call_state) = opt_i64_any(body, &["call_state", "callState"], "call_state phai la so")? {
        payload["callState"] = json!(call_state);
    }
    if let Some(audio_state) = opt_i64_any(body, &["audio_state", "audioState"], "audio_state phai la so")? {
        payload["audioState"] = json!(audio_state);
    }
    if let Some(video_state) = opt_i64_any(body, &["video_state", "videoState"], "video_state phai la so")? {
        payload["videoState"] = json!(video_state);
    }
    if let Some(v) = present(body, &["duration"]) {
        payload["duration"] = json!(parse_u64(v, "duration phai la so nguyen khong am")?);
    }
    sig.voicecall(subpath, payload)
        .await
        .map_err(send::upstream)
}

async fn join_group_call(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(calls, body, false)?;
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "imei": "",
    });
    if let Some(codec) = opt_str_any(body, &["codec"], "codec phai la chuoi")? {
        payload["codec"] = json!(codec);
    }
    if let Some(v) = present(body, &["call_type", "callType"]) {
        payload["callType"] = json!(parse_i64(v, "call_type phai la so")?);
    }
    if let Some(host_call) = opt_i64_any(body, &["host_call", "hostCall"], "host_call phai la so")? {
        payload["hostCall"] = json!(host_call);
    }
    if let Some(v) = present(body, &["data"]) {
        payload["data"] = v.clone();
    }
    sig.voicecall("group/join", payload)
        .await
        .map_err(send::upstream)
}

async fn broadcast_group_call_state(
    calls: &CallService,
    sig: &MobileCallSignaling,
    body: &Value,
) -> Result<Value, Response> {
    let (cid, gid) = resolve_group_call_ids(calls, body, false)?;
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
    let mut payload = json!({
        "groupId": gid,
        "callId": cid,
        "data": data,
        "imei": "",
    });
    if cam >= 0 {
        payload["isOnCam"] = json!(cam);
    }
    if mic >= 0 {
        payload["isOnMic"] = json!(mic);
    }
    if share >= 0 {
        payload["isShareScreen"] = json!(share);
    }
    if let Some(host_call) = opt_i64_any(body, &["host_call", "hostCall"], "host_call phai la so")? {
        payload["hostCall"] = json!(host_call);
    }
    if let Some(call_state) = opt_i64_any(
        body,
        &["call_state", "callState", "status"],
        "call_state phai la so",
    )? {
        payload["callState"] = json!(call_state);
    }
    sig.voicecall("group/broadcast", payload)
        .await
        .map_err(send::upstream)
}
