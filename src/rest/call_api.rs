use std::sync::Arc;
use axum::{Json, extract::{State, Request, Path}, http::{StatusCode, HeaderMap, header, Uri}, response::{IntoResponse, Response}};
use serde_json::{Value, json};

use super::{App, MAX_JSON, error, send};

pub(super) fn caller_kind(app: &App, headers: &HeaderMap) -> &'static str {
    if app.ingress_prefix.is_some() {
        return "ingress";
    }
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim_start().get(..7).is_some_and(|p| p.eq_ignore_ascii_case("bearer ")))
    {
        return "bearer";
    }
    let ua = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    if headers.contains_key("x-hassio-key")
        || headers.contains_key("x-home-assistant")
        || ua.contains("HomeAssistant")
        || ua.contains("aiohttp")
    {
        return "ha";
    }
    if !super::token(headers).is_empty() {
        return "cookie";
    }
    "none"
}

pub(super) fn safe_call_path(path: &str) -> String {
    let clean = path.split(['?', '#']).next().unwrap_or("");
    for prefix in [
        "/api/call/audio/out/",
        "/api/call/audio/tap/",
        "/api/call/audio/in/",
        "/api/call/video/in/",
    ] {
        if clean.starts_with(prefix) {
            return prefix.trim_end_matches('/').to_owned();
        }
    }
    clean.chars().take(48).collect()
}

pub(super) fn existing_call_id_calls(calls: &crate::calls::service::CallService, cid: Option<u32>) -> Option<u32> {
    cid.filter(|id| calls.store.has_call(*id))
}

#[allow(dead_code)]
pub(super) fn existing_call_id(receive: &crate::receive::Receive, cid: Option<u32>) -> Option<u32> {
    existing_call_id_calls(&receive.calls, cid)
}

pub(super) fn trace_rest_call(
    trace: &crate::calls::trace::CallTrace,
    call_id: Option<u32>,
    caller: &str,
    path: &str,
    status: StatusCode,
    err: Option<&str>,
    extra: &str,
) {
    let mut parts = vec![
        format!("caller={caller}"),
        format!("path={}", safe_call_path(path)),
        format!("http_status={}", status.as_u16()),
    ];
    if let Some(cid) = call_id.filter(|id| *id > 0) {
        parts.push(format!("call_id={cid}"));
    }
    if let Some(e) = err.filter(|s| !s.is_empty()) {
        parts.push(format!("err={}", crate::calls::trace::safe_reason(e)));
    }
    if !extra.is_empty() {
        parts.push(extra.to_owned());
    }
    let detail = parts.join(" ");
    if let Some(cid) = call_id.filter(|id| *id > 0) {
        trace.note(cid, "rest_call", &detail);
    } else {
        trace.note_general("rest_call", &detail);
    }
}

#[allow(dead_code)]
pub(super) fn receiving_traced(
    app: &App,
    request: &Request,
    caller: &str,
    path: &str,
    call_id: Option<u32>,
) -> Result<Arc<crate::receive::Receive>, Response> {
    if !super::authenticated(app, request.headers()) {
        trace_rest_call(&app.zalo.trace, call_id, caller, path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), "");
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    if !app.zalo.has_session() {
        trace_rest_call(&app.zalo.trace, call_id, caller, path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap"), "");
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"));
    }
    match app.zalo.receive() {
        Some(receive) => Ok(receive),
        None => {
            trace_rest_call(&app.zalo.trace, call_id, caller, path, StatusCode::SERVICE_UNAVAILABLE, Some("kho_nhan_tin_chua_san_sang"), "");
            Err(error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang"))
        }
    }
}

pub(super) fn call_service_traced(
    app: &App,
    request: &Request,
    caller: &str,
    path: &str,
    call_id: Option<u32>,
) -> Result<Arc<crate::calls::service::CallService>, Response> {
    if !super::authenticated(app, request.headers()) {
        trace_rest_call(&app.zalo.trace, call_id, caller, path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), "");
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    if !app.zalo.is_logged_in() {
        trace_rest_call(&app.zalo.trace, call_id, caller, path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap"), "");
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"));
    }
    match app.zalo.call_service() {
        Some(calls) => Ok(calls),
        None => {
            trace_rest_call(&app.zalo.trace, call_id, caller, path, StatusCode::SERVICE_UNAVAILABLE, Some("kho_nhan_tin_chua_san_sang"), "");
            Err(error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang"))
        }
    }
}

pub(super) async fn body_traced(
    trace: &crate::calls::trace::CallTrace,
    request: Request,
    caller: &str,
    path: &str,
) -> Result<Value, Response> {
    let raw = match super::read_body(request.into_body(), MAX_JSON).await {
        Ok(raw) => raw,
        Err(e) => {
            let response = e.response("json_qua_lon");
            trace_rest_call(trace, None, caller, path, response.status(), Some("json_qua_lon"), "");
            return Err(response);
        }
    };
    let value: Value = match serde_json::from_slice(&raw) {
        Ok(value) => value,
        Err(_) => {
            trace_rest_call(trace, None, caller, path, StatusCode::BAD_REQUEST, Some("json_khong_hop_le"), "");
            return Err(error(StatusCode::BAD_REQUEST, "json_khong_hop_le"));
        }
    };
    if !value.is_object() {
        trace_rest_call(trace, None, caller, path, StatusCode::BAD_REQUEST, Some("json_phai_la_object"), "");
        return Err(send::bad("json_phai_la_object"));
    }
    Ok(value)
}

fn id(body: &Value) -> Result<Option<u32>, Response> {
    let Some(value) = body.get("call_id").filter(|value| !value.is_null() && *value != "") else { return Ok(None) };
    let parsed = value.as_u64().or_else(|| value.as_str()?.trim().parse::<u64>().ok());
    match parsed.filter(|number| (1..=u32::MAX as u64).contains(number)) {
        Some(number) => Ok(Some(number as u32)),
        None => Err(send::bad("call_id phai la so nguyen uint32")),
    }
}

pub(super) fn id_traced(
    trace: &crate::calls::trace::CallTrace,
    body: &Value,
    caller: &str,
    path: &str,
) -> Result<Option<u32>, Response> {
    match id(body) {
        Ok(v) => Ok(v),
        Err(resp) => {
            trace_rest_call(trace, None, caller, path, StatusCode::BAD_REQUEST, Some("call_id_khong_hop_le"), "");
            Err(resp)
        }
    }
}

fn service_error_status_and_code(err: &crate::calls::service::CallServiceError) -> (StatusCode, &str) {
    use crate::calls::service::CallServiceError;
    match err {
        CallServiceError::Business(code) => (StatusCode::OK, *code),
        CallServiceError::Unsupported(code) => {
            if *code == "group_call_unsupported" {
                (StatusCode::OK, *code)
            } else {
                (StatusCode::BAD_REQUEST, *code)
            }
        }
        CallServiceError::Bad(code) => (StatusCode::BAD_REQUEST, *code),
        CallServiceError::Conflict(code) => (StatusCode::CONFLICT, *code),
        CallServiceError::Upstream(crate::zalo::chat::Error::LoggedOut) => (StatusCode::UNAUTHORIZED, err.error()),
        CallServiceError::BadGateway(_) | CallServiceError::BadGatewayDiag(_, _) | CallServiceError::Upstream(_) => (StatusCode::BAD_GATEWAY, err.error()),
    }
}

fn requested_suffix(existing: Option<u32>, requested: Option<u32>) -> String {
    if existing.is_none() {
        requested.map_or_else(String::new, |cid| format!("requested_call_id={cid}"))
    } else {
        String::new()
    }
}

fn result(result: Result<Value, crate::calls::service::CallServiceError>) -> Response {
    use crate::calls::service::CallServiceError;
    match result {
        Ok(value) => Json(value).into_response(),
        Err(CallServiceError::Business(code)) => Json(json!({"ok":false,"error":code})).into_response(),
        Err(CallServiceError::Unsupported("group_call_unsupported")) => Json(json!({"ok":false,"error":"group_call_unsupported","hint":"app chua ho tro cuoc goi nhom"})).into_response(),
        Err(CallServiceError::Conflict("upgrade_video_unsupported")) => (
            StatusCode::CONFLICT,
            Json(json!({"ok": false, "error": "upgrade_video_unsupported", "hint": "May chu khong ho tro chuyen cuoc goi thoai sang video"})),
        ).into_response(),
        Err(CallServiceError::Conflict(code)) => (
            StatusCode::CONFLICT,
            Json(json!({"ok": false, "error": code})),
        ).into_response(),
        Err(CallServiceError::Bad(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(CallServiceError::Unsupported(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(CallServiceError::BadGateway(code)) => error(StatusCode::BAD_GATEWAY, code),
        Err(CallServiceError::BadGatewayDiag(code, _)) => error(StatusCode::BAD_GATEWAY, code),
        Err(CallServiceError::Upstream(upstream_error)) => {
            let status = if matches!(upstream_error, crate::zalo::chat::Error::LoggedOut) {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::BAD_GATEWAY
            };
            error(status, &upstream_error.to_string())
        }
    }
}

pub(super) async fn list(State(app): State<Arc<App>>, request: Request) -> Response {
    if !super::authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if !app.zalo.is_logged_in() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    }
    let Some(calls) = app.zalo.call_service() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang");
    };
    Json(calls.snapshot()).into_response()
}

pub(super) async fn audio_out(State(app): State<Arc<App>>, Path(token): Path<String>, uri: Uri, headers: HeaderMap) -> Response {
    let caller = caller_kind(&app, &headers);
    let path = uri.path().to_owned();
    let runtimes = {
        let accounts = app.accounts.lock().unwrap();
        if let Some(uid) = super::account_registry::query_account(&uri) {
            match accounts.select(&uid) {
                Ok(runtime) => vec![runtime],
                Err(_) => {
                    trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("token_khong_hop_le"), "");
                    return error(StatusCode::NOT_FOUND, "token_khong_hop_le");
                }
            }
        } else {
            accounts.runtimes().cloned().collect::<Vec<_>>()
        }
    };
    let Some((trace, rx)) = runtimes.iter().find_map(|runtime| {
        runtime
            .call_service()
            .and_then(|calls| calls.subscribe_audio(&token).map(|rx| (runtime.trace.clone(), rx)))
    }) else {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("token_khong_hop_le"), "");
        return error(StatusCode::NOT_FOUND, "token_khong_hop_le");
    };
    trace_rest_call(&trace, None, caller, &path, StatusCode::OK, None, "");
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let playout = crate::calls::audio::AudioPlayout::new();
    let stream = futures_util::stream::unfold((true, rx, tick, playout), |(first, mut rx, mut tick, mut playout)| async move {
        if first { return Some((Ok::<_, std::io::Error>(crate::calls::audio::wav_header()), (false, rx, tick, playout))); }
        tick.tick().await;
        let frame = playout.next_frame(&mut rx)?;
        Some((Ok(frame), (false, rx, tick, playout)))
    });
    ([(header::CONTENT_TYPE, "audio/wav"), (header::CACHE_CONTROL, "no-store")], axum::body::Body::from_stream(stream)).into_response()
}

pub(super) async fn audio_in(State(app): State<Arc<App>>, Path(id): Path<u32>, request: Request) -> Response {
    let caller = caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let req_extra = format!("requested_call_id={id}");
    if !super::authenticated(&app, request.headers()) {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), &req_extra);
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let mic_client: Option<String> = request
        .headers()
        .get("x-ralo-mic-client")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_graphic()))
        .map(str::to_owned);
    let mic_takeover = request
        .headers()
        .get("x-ralo-mic-takeover")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        == Some("1");
    let bytes = match super::read_body(request.into_body(), 64000).await {
        Ok(b) => b,
        Err(e) => {
            let response = e.response("am_thanh_qua_lon");
            trace_rest_call(&app.zalo.trace, None, caller, &path, response.status(), Some("am_thanh_qua_lon"), &req_extra);
            return response;
        }
    };
    if bytes.is_empty() {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("am_thanh_rong"), &req_extra);
        return error(StatusCode::BAD_REQUEST, "am_thanh_rong");
    }
    let Some(calls) = app.zalo.call_service() else {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::CONFLICT, Some("chua_co_media"), &req_extra);
        return error(StatusCode::CONFLICT, "chua_co_media");
    };
    let log_id = existing_call_id_calls(&calls, Some(id));
    let extra = if log_id.is_none() { req_extra.as_str() } else { "" };
    match calls.send_pcm_from(id, &bytes, mic_client.as_deref(), mic_takeover) {
        Ok(frames) => {
            if app.zalo.trace.should_log_audio_in(id) {
                trace_rest_call(&app.zalo.trace, log_id, caller, &path, StatusCode::OK, None, extra);
            }
            Json(json!({"ok":true,"call_id":id,"bytes":bytes.len(),"frames":frames,"errors":0,"last_error":""})).into_response()
        }
        Err(crate::calls::service::SendPcmError::MicInUse) => {
            trace_rest_call(&app.zalo.trace, log_id, caller, &path, StatusCode::CONFLICT, Some("mic_in_use"), extra);
            error(StatusCode::CONFLICT, "mic_in_use")
        }
        Err(crate::calls::service::SendPcmError::NoMedia) => {
            trace_rest_call(&app.zalo.trace, log_id, caller, &path, StatusCode::CONFLICT, Some("chua_co_media"), extra);
            error(StatusCode::CONFLICT, "chua_co_media")
        }
    }
}

pub(super) async fn video_in(State(app): State<Arc<App>>, Path(id): Path<u32>, request: Request) -> Response {
    use crate::calls::browser_cam::{FeedError, MAX_JPEG};
    let caller = caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let req_extra = format!("requested_call_id={id}");
    if !super::authenticated(&app, request.headers()) {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), &req_extra);
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let bytes = match super::read_body(request.into_body(), MAX_JPEG).await {
        Ok(b) => b,
        Err(e) => {
            let response = e.response("khung_qua_lon");
            trace_rest_call(&app.zalo.trace, None, caller, &path, response.status(), Some("khung_qua_lon"), &req_extra);
            return response;
        }
    };
    let Some(calls) = app.zalo.call_service() else {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::CONFLICT, Some("chua_co_media"), &req_extra);
        return error(StatusCode::CONFLICT, "chua_co_media");
    };
    let log_id = existing_call_id_calls(&calls, Some(id));
    let extra = if log_id.is_none() { req_extra.as_str() } else { "" };
    match calls.video_in(id, &bytes) {
        Ok(()) => {
            if app.zalo.trace.should_log_video_in(id) {
                trace_rest_call(&app.zalo.trace, log_id, caller, &path, StatusCode::OK, None, extra);
            }
            Json(json!({"ok":true,"call_id":id,"bytes":bytes.len()})).into_response()
        }
        Err(FeedError::TooLarge) => {
            trace_rest_call(&app.zalo.trace, log_id, caller, &path, StatusCode::PAYLOAD_TOO_LARGE, Some("khung_qua_lon"), extra);
            error(StatusCode::PAYLOAD_TOO_LARGE, "khung_qua_lon")
        }
        Err(FeedError::BadFrame) => {
            trace_rest_call(&app.zalo.trace, log_id, caller, &path, StatusCode::BAD_REQUEST, Some("khung_khong_phai_jpeg"), extra);
            error(StatusCode::BAD_REQUEST, "khung_khong_phai_jpeg")
        }
        Err(FeedError::TooFast) => error(StatusCode::TOO_MANY_REQUESTS, "khung_qua_nhanh"),
        Err(FeedError::NoSource) => {
            trace_rest_call(&app.zalo.trace, log_id, caller, &path, StatusCode::CONFLICT, Some("chua_co_media"), extra);
            error(StatusCode::CONFLICT, "chua_co_media")
        }
    }
}

fn safe_trace_token(raw: Option<&str>, max_len: usize) -> String {
    let mut out = String::new();
    if let Some(text) = raw {
        for b in text.trim().bytes() {
            if out.len() >= max_len {
                break;
            }
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') {
                out.push(b as char);
            } else if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
        }
    }
    let trimmed = out.trim_end_matches('_');
    if trimmed.is_empty() { "-".to_owned() } else { trimmed.to_owned() }
}

pub(super) async fn client_trace(State(app): State<Arc<App>>, request: Request) -> Response {
    if !super::authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let caller = caller_kind(&app, request.headers());
    let body = match send::body(request).await {
        Ok(body) => body,
        Err(error) => return error,
    };
    let parsed_call_id: Option<u32> = body
        .get("call_id")
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse::<u64>().ok()))
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);
    let target_id: u32 = app
        .zalo
        .call_service()
        .and_then(|calls| existing_call_id_calls(&calls, parsed_call_id))
        .unwrap_or(0);
    if body.get("kind").and_then(Value::as_str) == Some("audio") || body.get("audio_stage").is_some() {
        let audio_stage = match body
            .get("audio_stage")
            .or_else(|| body.get("stage"))
            .and_then(Value::as_str)
            .map(str::trim)
        {
            Some(
                s @ ("periodic"
                | "final"
                | "mic_track_ended"
                | "mic_track_muted"
                | "mic_track_unmuted"
                | "mic_recovered"
                | "mic_recover_err"
                | "mic_chunk_switch"
                | "spk_underrun"
                | "spk_reconnected"
                | "other"),
            ) => s,
            _ => "other",
        };
        let num = |k: &str| body.get(k).and_then(Value::as_u64);
        let metrics = crate::calls::service::ClientAudioMetrics {
            spk_buf_ms: num("spk_buf_ms").filter(|&n| n <= 10000),
            spk_target_ms: num("spk_target_ms").filter(|&n| n <= 2000),
            spk_underruns: num("spk_underruns"),
            spk_silence_ms: num("spk_silence_ms"),
            spk_plc_ms: num("spk_plc_ms"),
            spk_dropped_late: num("spk_dropped_late"),
            spk_rate_milli: num("spk_rate_milli").filter(|&n| (500..=2000).contains(&n)),
            mic_chunk_ms: num("mic_chunk_ms").filter(|&n| (10..=200).contains(&n)),
            mic_chunks_sent: num("mic_chunks_sent"),
            mic_dropped_local: num("mic_dropped_local"),
            mic_recoveries: num("mic_recoveries"),
            mic_rtt_ms: num("mic_rtt_ms").filter(|&n| n <= 10000),
        };
        if target_id > 0 {
            if let Some(calls) = app.zalo.call_service() {
                calls.record_client_audio_metrics_stage(target_id, metrics.clone(), audio_stage == "final");
            }
        }
        let mut parts = vec![
            format!("caller={caller}"),
            format!("audio_stage={audio_stage}"),
        ];
        for (k, v) in [
            ("spk_buf_ms", metrics.spk_buf_ms),
            ("spk_target_ms", metrics.spk_target_ms),
            ("spk_underruns", metrics.spk_underruns),
            ("spk_silence_ms", metrics.spk_silence_ms),
            ("spk_plc_ms", metrics.spk_plc_ms),
            ("spk_dropped_late", metrics.spk_dropped_late),
            ("spk_rate_milli", metrics.spk_rate_milli),
            ("mic_chunk_ms", metrics.mic_chunk_ms),
            ("mic_chunks_sent", metrics.mic_chunks_sent),
            ("mic_dropped_local", metrics.mic_dropped_local),
            ("mic_recoveries", metrics.mic_recoveries),
            ("mic_rtt_ms", metrics.mic_rtt_ms),
        ] {
            if let Some(val) = v {
                parts.push(format!("{k}={val}"));
            }
        }
        let audio_detail = safe_trace_token(body["detail"].as_str(), 40);
        if audio_detail != "-" {
            parts.push(format!("audio_detail={audio_detail}"));
        }
        let detail = parts.join(" ");
        app.zalo.trace.note(target_id, "client_audio", &detail);
        return Json(json!({"ok": true})).into_response();
    }
    let cam_stage = match body
        .get("stage")
        .or_else(|| body.get("cam_stage"))
        .and_then(Value::as_str)
        .map(str::trim)
    {
        Some(
            s @ ("get_media_err"
            | "get_media_fallback"
            | "video_play_err"
            | "video_no_frame"
            | "canvas_encode_err"
            | "canvas_fallback_dataurl"
            | "post_err"
            | "track_ended"
            | "track_muted"
            | "track_unmuted"
            | "server_start_err"
            | "first_frame_ok"
            | "cam_stopped"),
        ) => s,
        _ => "other",
    };
    let err_name = safe_trace_token(body["error_name"].as_str(), 40);
    let mut parts = vec![
        format!("caller={caller}"),
        format!("cam_stage={cam_stage}"),
        format!("err_name={err_name}"),
    ];
    if let Some(status) = body.get("http_status").and_then(Value::as_u64).filter(|&n| n <= 999) {
        parts.push(format!("http_status={status}"));
    }
    if let Some(w) = body.get("video_w").and_then(Value::as_u64).filter(|&n| n <= 16384) {
        parts.push(format!("video_w={w}"));
    }
    if let Some(h) = body.get("video_h").and_then(Value::as_u64).filter(|&n| n <= 16384) {
        parts.push(format!("video_h={h}"));
    }
    if let Some(rs) = body.get("ready_state").and_then(Value::as_u64).filter(|&n| n <= 4) {
        parts.push(format!("ready_state={rs}"));
    }
    if let Some(fs) = body.get("frames_sent").and_then(Value::as_u64) {
        parts.push(format!("frames_sent={fs}"));
    }
    if let Some(secure) = body
        .get("secure_ctx")
        .and_then(|v| v.as_bool().or_else(|| v.as_u64().map(|n| n != 0)))
    {
        parts.push(format!("secure_ctx={}", if secure { 1 } else { 0 }));
    }
    let desktop = safe_trace_token(body["desktop"].as_str(), 16);
    if desktop != "-" {
        parts.push(format!("desktop={desktop}"));
    }
    let encode_mode = safe_trace_token(body["encode_mode"].as_str(), 16);
    if encode_mode != "-" {
        parts.push(format!("encode_mode={encode_mode}"));
    }
    let cam_detail = safe_trace_token(body["detail"].as_str(), 40);
    if cam_detail != "-" {
        parts.push(format!("cam_detail={cam_detail}"));
    }
    let detail = parts.join(" ");
    app.zalo.trace.note(target_id, "client_cam", &detail);
    Json(json!({"ok": true})).into_response()
}

pub(super) async fn request(State(app): State<Arc<App>>, request: Request) -> Response {
    let caller = caller_kind(&app, request.headers());
    let is_client = super::client_guard::is_ralo_client(request.headers());
    let path = request.uri().path().to_owned();
    let calls = match call_service_traced(&app, &request, caller, &path, None) { Ok(calls) => calls, Err(error) => return error };
    let mut body = match body_traced(&app.zalo.trace, request, caller, &path).await { Ok(body) => body, Err(error) => return error };
    if is_client {
        if let Err(code) = super::client_guard::validate_client_call_payload(&body) {
            trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::FORBIDDEN, Some(code), "");
            return error(StatusCode::FORBIDDEN, code);
        }
    }
    if let Some(kind) = body.get("type").filter(|value| !value.is_null()).and_then(Value::as_str) {
        if !matches!(kind, "user"|"video"|"group") {
            trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
            return send::bad("type phai la user|video|group");
        }
    }
    if body.get("type").is_some_and(|value| !value.is_null() && !value.is_string()) {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
        return send::bad("type phai la chuoi");
    }
    if body.get("video").is_some_and(|value| !value.is_null() && !value.is_boolean()) {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
        return send::bad("video phai la bool");
    }
    for key in ["peer_name", "codec", "srtp", "extend_profile"] {
        if let Err(error) = send::text(&body, key) {
            trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
            return error;
        }
    }
    if body["srtp"].as_str().is_some_and(|mode| !matches!(mode, "" | "sess" | "off" | "key")) {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
        return send::bad("srtp phai la sess|off|key");
    }
    if body["extend_profile"].as_str().is_some_and(|mode| !matches!(mode, "" | "native" | "pc" | "zca")) {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
        return send::bad("extend_profile khong hop le");
    }
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let mapped = body
            .get("callee_id")
            .filter(|&v| matches!(v, Value::String(_) | Value::Number(_)))
            .map(crate::zalo::cursor::text)
            .map(|raw| raw.trim().to_owned())
            .filter(|trimmed| !trimmed.is_empty() && crate::mobile::id_map::is_pc_id(trimmed))
            .map(|trimmed| {
                let id_kind = if body.get("type").and_then(Value::as_str) == Some("group") {
                    crate::mobile::id_map::IdKind::Group
                } else {
                    crate::mobile::id_map::IdKind::User
                };
                let id_map = app.zalo.mobile.id_map();
                let wire = id_map.wire_mobile_id(id_kind, &trimmed);
                let canonical = id_map.canonical_id(id_kind, &trimmed);
                (wire, canonical)
            });
        if let Some((wire, canonical)) = mapped {
            if crate::mobile::id_map::is_pc_id(&wire) {
                trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::CONFLICT, Some("chua_anh_xa_id_dien_thoai"), "");
                return super::error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai");
            }
            body["callee_id"] = json!(canonical);
        }
    }
    let settings = match call_options_for(&app, &body, is_client) {
        Ok(settings) => settings,
        Err(error) => {
            trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
            return error;
        }
    };
    let response = calls.request(&body).await;
    if let Ok(value) = &response {
        if value.get("ended_reason").is_none() {
            if let Some(id) = value["call_id"].as_u64().filter(|id| calls.active_call(Some(*id as u32)).is_some()) {
                calls.remember_devices(id as u32, settings);
                if !is_client {
                    calls.auto_media_devices(id as u32);
                }
            }
        }
    }
    match &response {
        Ok(val) => {
            let cid = val["call_id"].as_u64().map(|n| n as u32);
            let err_opt = val["request_error"].as_str().filter(|s| !s.is_empty());
            trace_rest_call(&app.zalo.trace, cid, caller, &path, StatusCode::OK, err_opt, "");
        }
        Err(err) => {
            let (status, code) = service_error_status_and_code(err);
            trace_rest_call(&app.zalo.trace, None, caller, &path, status, Some(code), "");
        }
    }
    result(response)
}

pub(super) async fn answer(State(app): State<Arc<App>>, request: Request) -> Response {
    let caller = caller_kind(&app, request.headers());
    let is_client = super::client_guard::is_ralo_client(request.headers());
    let path = request.uri().path().to_owned();
    let calls = match call_service_traced(&app, &request, caller, &path, None) { Ok(calls) => calls, Err(error) => return error };
    let body = match body_traced(&app.zalo.trace, request, caller, &path).await { Ok(body) => body, Err(error) => return error };
    if is_client {
        if let Err(code) = super::client_guard::validate_client_call_payload(&body) {
            trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::FORBIDDEN, Some(code), "");
            return error(StatusCode::FORBIDDEN, code);
        }
    }
    let call_id = match id_traced(&app.zalo.trace, &body, caller, &path) { Ok(id) => id, Err(error) => return error };
    let existing = existing_call_id_calls(&calls, call_id);
    let settings = match call_options_for(&app, &body, is_client) {
        Ok(settings) => settings,
        Err(error) => {
            trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
            return error;
        }
    };
    if let Err(error) = send::text(&body, "codec") {
        trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::BAD_REQUEST, Some("codec_khong_hop_le"), "");
        return error;
    }
    let pre_status = call_id
        .and_then(|cid| calls.store.find(cid))
        .map(|c| c.status)
        .or_else(|| if call_id.is_none() { calls.active_call(None).map(|c| c.status) } else { None });
    let response = calls.answer_with(call_id, &body).await;
    if let Ok(value) = &response {
        if value["already"] != true {
            if let Some(id) = value["call_id"].as_u64().filter(|id| calls.active_call(Some(*id as u32)).is_some()) {
                calls.remember_devices(id as u32, settings);
                if !is_client {
                    calls.auto_media_devices(id as u32);
                }
            }
        }
    }
    match &response {
        Ok(value) => {
            let cid = value["call_id"].as_u64().map(|n| n as u32).or(existing);
            let already = value["already"] == true;
            let warn = value["warning"].as_str().unwrap_or("");
            let extra = match (already, warn.is_empty()) {
                (true, false) => format!("already=true warning={warn}"),
                (true, true) => "already=true".into(),
                (false, false) => format!("warning={warn}"),
                (false, true) => String::new(),
            };
            trace_rest_call(&app.zalo.trace, cid, caller, &path, StatusCode::OK, None, &extra);
        }
        Err(err) => {
            let (mut status, code) = service_error_status_and_code(err);
            if matches!(err, crate::calls::service::CallServiceError::Upstream(_) | crate::calls::service::CallServiceError::BadGateway(_) | crate::calls::service::CallServiceError::BadGatewayDiag(_, _)) {
                status = if code == "chua_dang_nhap" { StatusCode::UNAUTHORIZED } else { StatusCode::OK };
            }
            let req_part = requested_suffix(existing, call_id);
            let extra = if code == "no_incoming_call" {
                let outcome = match pre_status.as_deref() {
                    Some("answered") => "already_answered",
                    Some("ended" | "error") => "call_ended",
                    _ => "no_incoming_call",
                };
                if req_part.is_empty() {
                    format!("outcome={outcome}")
                } else {
                    format!("outcome={outcome} {req_part}")
                }
            } else {
                req_part
            };
            trace_rest_call(&app.zalo.trace, existing, caller, &path, status, Some(code), &extra);
        }
    }
    match response {
        Err(error @ (crate::calls::service::CallServiceError::Upstream(_) | crate::calls::service::CallServiceError::BadGateway(_) | crate::calls::service::CallServiceError::BadGatewayDiag(_, _))) => {
            if error.error() == "chua_dang_nhap" { return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"); }
            if let Some(diag) = error.diag() {
                return Json(json!({"ok": false, "error": error.error(), "diag": diag})).into_response();
            }
            business(error.error())
        }
        response => result(response),
    }
}

pub(super) async fn reject(State(app): State<Arc<App>>, request: Request) -> Response {
    let caller = caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let calls = match call_service_traced(&app, &request, caller, &path, None) { Ok(calls) => calls, Err(error) => return error };
    let body = match body_traced(&app.zalo.trace, request, caller, &path).await { Ok(body) => body, Err(error) => return error };
    let call_id = match id_traced(&app.zalo.trace, &body, caller, &path) { Ok(id) => id, Err(error) => return error };
    let existing = existing_call_id_calls(&calls, call_id);
    match calls.reject(call_id).await {
        Ok(value) => {
            let cid = value["ended_call_id"].as_u64().map(|n| n as u32).or(existing);
            let err_opt = value["zalo_error"].as_str().filter(|s| !s.is_empty());
            trace_rest_call(&app.zalo.trace, cid, caller, &path, StatusCode::OK, err_opt, "");
            Json(value).into_response()
        }
        Err(err) => {
            let (status, code) = service_error_status_and_code(&err);
            let extra = requested_suffix(existing, call_id);
            trace_rest_call(&app.zalo.trace, existing, caller, &path, status, Some(code), &extra);
            result(Err(err))
        }
    }
}

pub(super) async fn end(State(app): State<Arc<App>>, request: Request) -> Response {
    let caller = caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let calls = match call_service_traced(&app, &request, caller, &path, None) { Ok(calls) => calls, Err(error) => return error };
    let body = match body_traced(&app.zalo.trace, request, caller, &path).await { Ok(body) => body, Err(error) => return error };
    let call_id = match id_traced(&app.zalo.trace, &body, caller, &path) { Ok(id) => id, Err(error) => return error };
    let existing = existing_call_id_calls(&calls, call_id);
    let response = calls.end(call_id).await;
    match &response {
        Ok(val) => {
            let cid = val["ended_call_id"].as_u64().map(|n| n as u32).or(existing);
            let err_opt = val["zalo_error"].as_str().filter(|s| !s.is_empty());
            let extra = requested_suffix(cid, call_id);
            trace_rest_call(&app.zalo.trace, cid, caller, &path, StatusCode::OK, err_opt, &extra);
        }
        Err(err) => {
            let (status, code) = service_error_status_and_code(err);
            trace_rest_call(&app.zalo.trace, existing, caller, &path, status, Some(code), "");
        }
    }
    result(response)
}

pub(super) async fn media(State(app): State<Arc<App>>, request: Request) -> Response {
    media_command(app, request, None).await
}

async fn media_command(app: Arc<App>, request: Request, forced: Option<&str>) -> Response {
    let upgrade = forced == Some("upgrade");
    let caller = caller_kind(&app, request.headers());
    let is_client = super::client_guard::is_ralo_client(request.headers());
    let path = request.uri().path().to_owned();
    let calls = match call_service_traced(&app, &request, caller, &path, None) { Ok(calls) => calls, Err(error) => return error };
    let mut body = match body_traced(&app.zalo.trace, request, caller, &path).await { Ok(body) => body, Err(error) => return error };
    let call_id = match id_traced(&app.zalo.trace, &body, caller, &path) { Ok(id) => id, Err(error) => return error };
    let existing = existing_call_id_calls(&calls, call_id);
    if body.get("action").is_some_and(|value| !value.is_null() && !value.is_string()) {
        trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::BAD_REQUEST, Some("action_khong_hop_le"), "");
        return error(StatusCode::BAD_REQUEST, "action_khong_hop_le");
    }
    if body.get("target").is_some_and(|value| !value.is_null() && !value.is_string()) {
        trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::BAD_REQUEST, Some("target_khong_hop_le"), "");
        return error(StatusCode::BAD_REQUEST, "target_khong_hop_le");
    }
    let action = body.get("action").and_then(Value::as_str).unwrap_or("start").to_owned();
    let action = action.as_str();
    let valid_action = if upgrade {
        matches!(action, "start" | "stop" | "status" | "gain" | "standby" | "request" | "accept" | "reject")
    } else {
        matches!(action, "start" | "stop" | "status" | "gain" | "standby")
    };
    if !valid_action {
        trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::BAD_REQUEST, Some("action_khong_hop_le"), "");
        return error(StatusCode::BAD_REQUEST, "action_khong_hop_le");
    }
    let target = forced.unwrap_or_else(|| body.get("target").and_then(Value::as_str).unwrap_or("both")).to_owned();
    let target = target.as_str();
    if !matches!(target, "mic" | "speaker" | "video" | "both" | "accept_video" | "upgrade") {
        trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::BAD_REQUEST, Some("target_khong_hop_le"), "");
        return error(StatusCode::BAD_REQUEST, "target_khong_hop_le");
    }
    if is_client {
        if let Err(code) = super::client_guard::validate_client_media_command(action, target, forced, &body) {
            trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::FORBIDDEN, Some(code), "");
            return error(StatusCode::FORBIDDEN, code);
        }
        if upgrade
            && matches!(action, "request" | "accept")
            && body
                .get("camera_url")
                .is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()))
        {
            body["camera_url"] = json!("off");
        }
    }
    for key in ["source", "ha_device", "mode"] {
        if let Err(error) = send::text(&body, key) {
            trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
            return error;
        }
    }
    let Some(call) = calls.active_call(call_id) else {
        let code = if upgrade { "chua_nghe_may" } else { "no_live_call" };
        trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::OK, Some(code), "");
        return business(code);
    };
    let call_id = call.call_id.parse::<u32>().unwrap();
    let defaults = if is_client {
        crate::calls::devices::defaults_personal()
    } else {
        app.devices.get(app.zalo.summary().3)
    };
    let mut settings = calls.call_devices(call_id, defaults.clone());
    if is_client {
        let cam_browser = settings
            .get("camera_url")
            .and_then(Value::as_str)
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("browser"));
        settings["camera_url"] = json!(if cam_browser { "browser" } else { "" });
        settings["mic_url"] = json!("");
        settings["speaker_url"] = json!("");
        settings["camera_sub_url"] = json!("");
        settings["auto_mic"] = json!(false);
        settings["auto_video_on_request"] = json!(false);
        if let Some(obj) = settings.as_object_mut() {
            obj.remove("standby");
            obj.remove("standby_loi");
        }
    }
    if action == "standby" {
        let got = match remember_standby(&mut settings, &body, app.devices.personal_mode) {
            Ok(got) => got,
            Err(error) => {
                trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "action=standby");
                return error;
            }
        };
        calls.remember_devices(call_id, settings);
        trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, None, "action=standby");
        return Json(json!({"ok":true,"call_id":call_id,"standby":got})).into_response();
    }
    if action == "gain" {
        if !matches!(target, "mic" | "speaker") {
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::BAD_REQUEST, Some("target_khong_hop_le"), "action=gain");
            return send::bad("target phai la mic|speaker");
        }
        let level = body.get("level").filter(|v| !v.is_null());
        let step = body.get("step").filter(|v| !v.is_null());
        if level.is_some() == step.is_some() {
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "action=gain");
            return send::bad("can level hoac step");
        }
        let (mic_g, spk_g) = calls.effective_gain(call_id, &settings);
        let key = format!("{target}_gain");
        let current = if target == "mic" { mic_g as f64 } else { spk_g as f64 };
        let value = if let Some(level) = level {
            crate::calls::devices::number(level)
        } else {
            step.and_then(crate::calls::devices::number).map(|n| n + current)
        };
        let Some(value) = value else {
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "action=gain");
            return send::bad("gain phai la so");
        };
        settings[&key] = json!(value.round().clamp(0.0, 300.0) as u64);
    }
    if let Some(picked) = body["ha_device"].as_str().filter(|v| !v.is_empty()) {
        let kind = if matches!(target, "video" | "upgrade" | "accept_video") { "camera" } else { target };
        let Some(device) = app.devices.lookup(kind, picked) else {
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
            return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":"thiet_bi_ha_khong_co_trong_danh_sach"}))).into_response();
        };
        if let Some(url) = crate::calls::devices::preferred_url(&device, kind) {
            body[format!("{kind}_url")] = json!(url);
        }
        if kind == "camera" && body.get("camera_sub_url").is_none() {
            body["camera_sub_url"] = json!("");
        }
        if kind == "mic" { body["mic_format"] = device["format"].clone(); }
    }
    if let Some(source) = body.get("source").cloned() {
        let key = match target { "mic" => "mic_url", "speaker" => "speaker_url", _ => "camera_url" };
        body[key] = source;
        if key == "camera_url" && body.get("camera_sub_url").is_none() {
            body["camera_sub_url"] = json!("");
        }
    }
    let explicit_camera_off = body["camera_url"].as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("off"));
    for key in ["mic_url", "speaker_url", "camera_url", "camera_sub_url"] {
        if body[key].as_str().is_some_and(|s| s.eq_ignore_ascii_case("off")) { body[key] = json!(""); }
    }
    if let Some(flag) = body["echo_guard"].as_str() {
        body["echo_guard"] = json!(matches!(flag.to_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    }
    for key in ["width", "height", "fps", "bitrate_kbps"] {
        if let Some(value) = body.get(key).cloned() {
            if !body["video"].is_object() { body["video"] = json!({}); }
            body["video"][key] = value;
        }
    }
    if let Err(code) = crate::calls::devices::merge_mode(&mut settings, &body, app.devices.personal_mode) {
        trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "");
        return send::bad(&code);
    }
    let explicit_auto = body["mode"].as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("auto"));
    let is_auto_url = |v: &Value| {
        v.as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("off") && *s != "browser")
            .map(str::to_owned)
    };
    if explicit_auto {
        if matches!(target, "video" | "upgrade" | "accept_video" | "both")
            && body.get("camera_url").is_none()
            && body.get("camera_sub_url").is_none()
            && body.get("ha_device").is_none()
            && body.get("source").is_none()
        {
            settings["camera_url"] = json!("");
            if let Some(obj) = settings.as_object_mut() {
                obj.remove("camera_sub_url");
            }
            if let Some(val) = is_auto_url(&settings["standby"]["camera_url"]) {
                settings["camera_url"] = json!(val);
            } else if crate::calls::devices::select_camera_url(&defaults).is_some_and(|u| u != "browser") {
                if let Some(val) = is_auto_url(&defaults["camera_url"]) {
                    settings["camera_url"] = json!(val);
                }
                if let Some(sub) = is_auto_url(&defaults["camera_sub_url"]) {
                    settings["camera_sub_url"] = json!(sub);
                }
            }
        }
        if matches!(target, "mic" | "both")
            && body.get("mic_url").is_none()
            && body.get("ha_device").is_none()
            && body.get("source").is_none()
        {
            settings["mic_url"] = json!("");
            let standby_mic_fmt = settings["standby"].get("mic_format").filter(|v| !v.is_null()).cloned();
            if let Some(val) = is_auto_url(&settings["standby"]["mic_url"]) {
                settings["mic_url"] = json!(val);
                if body.get("mic_format").is_none() {
                    if let Some(fmt) = standby_mic_fmt {
                        settings["mic_format"] = fmt;
                    }
                }
            } else if let Some(val) = is_auto_url(&defaults["mic_url"]) {
                settings["mic_url"] = json!(val);
                if body.get("mic_format").is_none() {
                    if let Some(fmt) = defaults.get("mic_format").filter(|v| !v.is_null()) {
                        settings["mic_format"] = fmt.clone();
                    }
                }
            }
        }
        if matches!(target, "speaker" | "both")
            && body.get("speaker_url").is_none()
            && body.get("ha_device").is_none()
            && body.get("source").is_none()
        {
            settings["speaker_url"] = json!("");
            if let Some(val) = is_auto_url(&settings["standby"]["speaker_url"]) {
                settings["speaker_url"] = json!(val);
            } else if let Some(val) = is_auto_url(&defaults["speaker_url"]) {
                settings["speaker_url"] = json!(val);
            }
        }
    }
    if upgrade && action == "request" {
        if ["ha_device", "source", "camera_url", "camera_sub_url", "width", "height", "fps", "bitrate_kbps", "video", "mode"]
            .iter()
            .any(|key| body.get(*key).is_some_and(|v| !v.is_null()))
        {
            if explicit_camera_off {
                if let Some(standby) = settings.get_mut("standby").and_then(Value::as_object_mut) {
                    standby.remove("camera_url");
                }
            }
            calls.remember_devices(call_id, settings);
        }
        let extra = format!("action={action} target={target}");
        let response = calls.request_video_upgrade(call_id).await;
        match &response {
            Ok(_) => trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, None, &extra),
            Err(err) => {
                let (status, code) = service_error_status_and_code(err);
                trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, status, Some(code), &extra);
            }
        }
        return result(response);
    }
    if upgrade && action == "accept" {
        if explicit_camera_off {
            if let Some(standby) = settings.get_mut("standby").and_then(Value::as_object_mut) {
                standby.remove("camera_url");
            }
        }
        let extra = format!("action={action} target={target}");
        let response = calls.respond_video_upgrade(call_id, true, None, Some(settings)).await;
        match &response {
            Ok(_) => trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, None, &extra),
            Err(err) => {
                let (status, code) = service_error_status_and_code(err);
                trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, status, Some(code), &extra);
            }
        }
        return result(response);
    }
    if upgrade && action == "reject" {
        let reason_raw = match send::text(&body, "reason") {
            Ok(r) => r,
            Err(resp) => {
                trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::BAD_REQUEST, Some("loi_cau_hinh"), "action=reject");
                return resp;
            }
        };
        let reason_opt = (!reason_raw.trim().is_empty()).then_some(reason_raw.trim());
        let extra = format!("action={action} target={target}");
        let response = calls.respond_video_upgrade(call_id, false, reason_opt, None).await;
        match &response {
            Ok(_) => trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, None, &extra),
            Err(err) => {
                let (status, code) = service_error_status_and_code(err);
                trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, status, Some(code), &extra);
            }
        }
        return result(response);
    }
    if action == "start" {
        if call.status != "answered" {
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, Some("chua_nghe_may"), &format!("action={action} target={target}"));
            return business("chua_nghe_may");
        }
        if target == "accept_video" && body.get("camera_url").is_none() && body.get("camera_sub_url").is_none() {
            settings["camera_url"] = json!("");
            if let Some(obj) = settings.as_object_mut() { obj.remove("camera_sub_url"); }
        }
        for (key, kind, standby_kind) in [("mic_url", "mic", "mic"), ("speaker_url", "speaker", "speaker"), ("camera_url", "video", "camera")] {
            if target == kind || (key == "camera_url" && target == "upgrade") {
                let missing = if key == "camera_url" {
                    crate::calls::devices::select_camera_url(&settings).is_none()
                } else {
                    settings[key] == ""
                };
                if missing && (key != "camera_url" || (body.get(key).is_none() && body.get("camera_sub_url").is_none())) {
                    if let Some(val) = settings["standby"][key].as_str().filter(|s| !s.is_empty()) {
                        settings[key] = json!(val);
                    }
                    if key == "mic_url" && body.get("mic_format").is_none() {
                        if let Some(format) = settings["standby"]["mic_format"].as_str() { settings["mic_format"] = json!(format); }
                    }
                }
                let still_missing = if key == "camera_url" {
                    crate::calls::devices::select_camera_url(&settings).is_none()
                } else {
                    settings[key].as_str().unwrap_or("").is_empty()
                };
                if still_missing && !(target == "upgrade" && explicit_camera_off) {
                    let fallback = match key { "mic_url" => "chua_co_mic_url", "speaker_url" => "chua_co_speaker_url", _ => "chua_co_camera" };
                    let reason = settings["standby_loi"][standby_kind].as_str().filter(|s| !s.is_empty()).unwrap_or(fallback);
                    trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, Some(reason), &format!("action={action} target={target}"));
                    return business(reason);
                }
            }
        }
    }
    let has_auto_cam = |v: &Value| crate::calls::devices::select_camera_url(v).is_some_and(|u| u != "browser");
    let standby_camera = has_auto_cam(&settings)
        || settings["standby"]["camera_url"]
            .as_str()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty() && s != "browser" && !s.eq_ignore_ascii_case("off"))
        || has_auto_cam(&defaults);
    let mut response = calls.control_media(call_id, action, target, settings).await;
    if action == "status" {
        if let Ok(val) = &mut response {
            if let Some(obj) = val.as_object_mut() {
                obj.insert("standby_camera".into(), json!(standby_camera));
            }
        }
    }
    let extra = format!("action={action} target={target}");
    match &response {
        Ok(_) => trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, None, &extra),
        Err(err) => {
            let (status, code) = service_error_status_and_code(err);
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, status, Some(code), &extra);
        }
    }
    result(response)
}

pub(super) async fn upgrade_video(State(app): State<Arc<App>>, request: Request) -> Response {
    media_command(app, request, Some("upgrade")).await
}
pub(super) async fn video(State(app): State<Arc<App>>, request: Request) -> Response {
    media_command(app, request, Some("video")).await
}

fn business(code: &str) -> Response { Json(json!({"ok":false,"error":code})).into_response() }

fn remember_standby(settings: &mut Value, body: &Value, personal: bool) -> Result<Vec<&'static str>, Response> {
    let mut standby = settings.get("standby").cloned().unwrap_or_else(|| json!({}));
    let mut got = Vec::new();
    for key in ["mic_url", "mic_format", "camera_url", "speaker_url"] {
        if let Some(value) = body.get(format!("standby_{key}")) {
            if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty() || s.trim().eq_ignore_ascii_case("off")) { continue; }
            let mut patch = json!({});
            patch[key] = value.clone();
            let mut checked = crate::calls::devices::defaults();
            crate::calls::devices::merge_mode(&mut checked, &patch, personal).map_err(|code| send::bad(&code))?;
            standby[key] = checked[key].clone();
            got.push(key);
        }
    }
    if !got.is_empty() { settings["standby"] = standby; }
    let mut reasons = settings.get("standby_loi").cloned().unwrap_or_else(|| json!({}));
    for kind in ["mic", "camera", "speaker"] {
        let reason = send::text(body, &format!("standby_loi_{kind}"))?;
        if !reason.is_empty() {
            reasons[kind] = json!(reason.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(110).collect::<String>());
        }
    }
    if reasons.as_object().is_some_and(|values| !values.is_empty()) { settings["standby_loi"] = reasons; }
    got.sort_unstable();
    Ok(got)
}

fn call_options_for(app: &App, body: &Value, is_client: bool) -> Result<Value, Response> {
    if !is_client {
        return call_options(app, body);
    }
    let mut settings = crate::calls::devices::defaults_personal();
    let mut patch = json!({});
    if let Some(flag) = body["echo_guard"].as_str() {
        patch["echo_guard"] = json!(matches!(flag.to_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    } else if let Some(val) = body.get("echo_guard").filter(|v| !v.is_null()) {
        patch["echo_guard"] = val.clone();
    }
    for key in ["mic_gain", "speaker_gain"] {
        if let Some(val) = body.get(key).filter(|v| !v.is_null()) {
            patch[key] = val.clone();
        }
    }
    for key in ["width", "height", "fps", "bitrate_kbps"] {
        if let Some(val) = body
            .get(key)
            .filter(|v| !v.is_null())
            .or_else(|| body.get("video").and_then(|v| v.get(key)).filter(|v| !v.is_null()))
        {
            if !patch["video"].is_object() {
                patch["video"] = json!({});
            }
            patch["video"][key] = val.clone();
        }
    }
    crate::calls::devices::merge_mode(&mut settings, &patch, true).map_err(|code| send::bad(&code))?;
    let camera_browser = body
        .get("camera_url")
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("browser"));
    settings["camera_url"] = json!(if camera_browser { "browser" } else { "" });
    settings["mic_url"] = json!("");
    settings["speaker_url"] = json!("");
    settings["camera_sub_url"] = json!("");
    settings["auto_mic"] = json!(false);
    settings["auto_video_on_request"] = json!(false);
    Ok(settings)
}

fn call_options(app: &App, body: &Value) -> Result<Value, Response> {
    let mut settings = app.devices.get(app.zalo.summary().3);
    let mut patch = body.clone();
    for key in ["mic_url", "camera_url", "speaker_url", "camera_sub_url"] {
        if patch[key].as_str().is_some_and(|s| s.eq_ignore_ascii_case("off")) { patch[key] = json!(""); }
    }
    if let Some(flag) = patch["echo_guard"].as_str() {
        patch["echo_guard"] = json!(matches!(flag.to_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    }
    crate::calls::devices::merge_mode(&mut settings, &patch, app.devices.personal_mode).map_err(|code| send::bad(&code))?;
    remember_standby(&mut settings, body, app.devices.personal_mode)?;
    Ok(settings)
}

pub(super) async fn say(State(app): State<Arc<App>>, request: Request) -> Response {
    let caller = caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let calls = match call_service_traced(&app, &request, caller, &path, None) { Ok(calls) => calls, Err(error) => return error };
    if request.headers().get(header::CONTENT_LENGTH).and_then(|value| value.to_str().ok()).and_then(|value| value.parse::<usize>().ok()).is_some_and(|size| size > 8 * 1024 * 1024 + 4096) {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::PAYLOAD_TOO_LARGE, Some("am_thanh_qua_lon"), "");
        return error(StatusCode::PAYLOAD_TOO_LARGE, "am_thanh_qua_lon");
    }
    let ctype = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    // Thân tới 8 MiB: hạn riêng 120 giây (đường chậm vẫn qua được, client nhỏ giọt thì bị cắt).
    let raw = match super::read_body_within(request.into_body(), 8 * 1024 * 1024 + 4096, std::time::Duration::from_secs(120)).await {
        Ok(raw) => raw,
        Err(e) => {
            let response = e.response("am_thanh_qua_lon");
            trace_rest_call(&app.zalo.trace, None, caller, &path, response.status(), Some("am_thanh_qua_lon"), "");
            return response;
        }
    };
    let attachment = match super::attachment::parse(&raw, &ctype) {
        Ok(file) => file,
        Err(_) => {
            trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("thieu_file"), "");
            return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":"thieu_file"}))).into_response();
        }
    };
    let Some(file) = attachment.files.get("file") else {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("thieu_file"), "");
        return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":"thieu_file"}))).into_response();
    };
    if file.data.is_empty() {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("thieu_file"), "");
        return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":"thieu_file"}))).into_response();
    }
    if file.data.len() > 8 * 1024 * 1024 {
        trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::PAYLOAD_TOO_LARGE, Some("am_thanh_qua_lon"), "");
        return error(StatusCode::PAYLOAD_TOO_LARGE, "am_thanh_qua_lon");
    }
    let body = json!({"call_id": attachment.fields.get("call_id").cloned().unwrap_or_default()});
    let call_id = match id_traced(&app.zalo.trace, &body, caller, &path) { Ok(id) => id, Err(error) => return error };
    let existing = existing_call_id_calls(&calls, call_id);
    let Some(call) = calls.active_call(call_id) else {
        trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::OK, Some("chua_nghe_may"), "");
        return Json(json!({"ok":false,"error":"chua_nghe_may"})).into_response();
    };
    let call_id = call.call_id.parse::<u32>().unwrap_or(0);
    match calls.send_audio(call_id, &file.data) {
        Ok(()) => {
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, StatusCode::OK, None, "");
            Json(json!({"ok":true,"call_id":call_id,"bytes":file.data.len()})).into_response()
        }
        Err(err) => {
            let (status, code) = service_error_status_and_code(&err);
            trace_rest_call(&app.zalo.trace, Some(call_id), caller, &path, status, Some(code), "");
            result(Err(err))
        }
    }
}

pub(super) async fn devices(State(app): State<Arc<App>>, request: Request) -> Response {
    if let Err(error) = super::receive::require_local_auth(&app, request.headers()) { return error; }
    let active = app.zalo.summary().3;
    let mut url = reqwest::Url::parse("http://loopback.invalid/").unwrap();
    url.set_query(request.uri().query());
    let params: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
    let client = match crate::calls::devices::Devices::which(active, params.get("client").map(String::as_str)) {
        Ok(c) => c,
        Err(code) => return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":code}))).into_response(),
    };
    Json(json!({"ok":true,"devices":crate::calls::devices::public(app.devices.get(client)),"client":client,"active":active,"all":app.devices.public_all(active)})).into_response()
}
pub(super) async fn save_devices(State(app): State<Arc<App>>, request: Request) -> Response {
    if let Err(error) = super::receive::require_local_auth(&app, request.headers()) { return error; }
    let body = match send::body(request).await { Ok(body) => body, Err(error) => return error };
    let active = app.zalo.summary().3;
    if body.get("client").is_some_and(|v| !v.is_null() && !v.is_string()) {
        return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":"client phai la web hoac pc"}))).into_response();
    }
    let client = match crate::calls::devices::Devices::which(active, body["client"].as_str()) {
        Ok(c) => c,
        Err(code) => return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":code}))).into_response(),
    };
    match app.devices.update(client, &body) {
        Ok(devices) => Json(json!({"ok":true,"devices":devices,"client":client,"active":active})).into_response(),
        Err(code) => (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":code}))).into_response(),
    }
}
pub(super) async fn ha_devices(State(app): State<Arc<App>>, request: Request) -> Response {
    if let Err(error) = super::receive::require_local_auth(&app, request.headers()) { return error; }
    if app.config.personal_mode {
        return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":"che_do_may_ca_nhan_khong_dung_ha"}))).into_response();
    }
    let body = match send::body(request).await { Ok(body) => body, Err(error) => return error };
    match app.devices.replace_ha(&body) {
        Ok(count) => Json(json!({"ok":true,"count":count})).into_response(),
        Err(code) => (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":code}))).into_response(),
    }
}

pub(super) async fn ha_devices_get(State(app): State<Arc<App>>, request: Request) -> Response {
    if let Err(error) = super::receive::require_local_auth(&app, request.headers()) { return error; }
    Json(json!({"ok":true,"devices":app.devices.catalog()})).into_response()
}

pub(super) async fn calltrace(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !super::authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let trace = &app.zalo.trace;
    let calls = app.zalo.call_service();
    let empty = crate::calls::CallStore::default();
    let store = calls.as_ref().map(|calls| calls.store.as_ref()).unwrap_or(&empty);
    Json(json!({"ok":true,"enabled":trace.enabled(),"keep":trace.keep(),"calls":trace.list(store)})).into_response()
}

pub(super) async fn calltrace_read(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    if !super::authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let Some(text) = app.zalo.trace.read(&id) else { return error(StatusCode::NOT_FOUND, "khong_co_nhat_ky"); };
    let disposition = format!("inline; filename=\"calltrace-{id}.log\"");
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8"), (header::CONTENT_DISPOSITION, disposition.as_str())], text).into_response()
}
