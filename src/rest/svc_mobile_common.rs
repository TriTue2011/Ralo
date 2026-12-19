//! Shared REST dispatch, parameter parsing, and mobile error helpers for `/api/svc/{action}` domain dispatchers.
#![allow(dead_code)]

use std::{
    collections::{BTreeMap, HashSet},
    future::Future,
    time::Duration,
};

use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::super::{
    App, authenticated, error,
    send::{self, bad},
};
use crate::mobile::{
    constants::{ERR_FEMC_INVALID_SESSION, ERR_SESSION_EXPIRED},
    login::MobileError,
    personal::{http_get_signed_hosts, http_post_encrypted_hosts},
    session::{MobileDeviceIdentity, MobileSession},
    svc_common::{
        check_inner_code, http_get_signed_with_headers_hosts, unwrap_socket_value,
    },
};

pub(super) async fn dispatch_with<F, Fut>(
    app: &App,
    action: &str,
    request: Request,
    exec: F,
) -> Response
where
    F: FnOnce(u64, MobileSession, Value) -> Fut,
    Fut: Future<Output = Result<Value, Response>>,
{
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
    let Some((session_gen, session)) = app.zalo.mobile.session_with_gen() else {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
    };
    if session.is_expired() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
    }
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };

    match exec(session_gen, session, body).await {
        Ok(mut data) => {
            let mut envelope = json!({ "ok": true, "action": action });
            if let Some(obj) = data.as_object_mut() {
                if let Some(ralo) = obj.remove("__ralo_auto_delete") {
                    envelope["ralo_auto_delete"] = ralo;
                }
                if let Some(msg) = obj.remove("__ralo_message") {
                    envelope["message"] = msg;
                }
                if let Some(v) = obj.remove("__ttl_ap_dung_ms") {
                    envelope["ttl_ap_dung_ms"] = v;
                }
                if let Some(v) = obj.remove("__ttl_canh_bao") {
                    envelope["ttl_canh_bao"] = v;
                }
                if let Some(warn) = obj.remove("__ttl_warning")
                    && let Some(warn_str) = warn.as_str()
                {
                    send::append_warning(&mut envelope, warn_str);
                }
            }
            envelope["data"] = data;
            Json(envelope).into_response()
        }
        Err(resp) => resp,
    }
}

pub(in crate::rest) async fn mobile_error_response(
    app: &App,
    session_gen: u64,
    err: MobileError,
) -> Response {
    match &err {
        MobileError::SessionExpired { code, message } => {
            app.zalo
                .mobile
                .mark_session_expired_for_gen(session_gen, *code, message)
                .await;
        }
        MobileError::Server { code, message }
            if *code == ERR_SESSION_EXPIRED || *code == ERR_FEMC_INVALID_SESSION =>
        {
            app.zalo
                .mobile
                .mark_session_expired_for_gen(session_gen, *code, message)
                .await;
        }
        _ => {}
    }
    if let MobileError::Transport(ref m) = err
        && let Some(cid) = m.strip_prefix("chua_ro_da_gui client_id=")
    {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "chua_ro_da_gui",
                "delivery": "unknown",
                "client_id": cid,
                "message": "Chưa rõ đã gửi; hãy đối chiếu tin nhắn trước khi gửi lại"
            })),
        )
            .into_response();
    }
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

pub(in crate::rest) async fn resolve_hosts(
    app: &App,
    session_gen: u64,
    res: Result<Vec<String>, MobileError>,
) -> Result<Vec<String>, Response> {
    match res {
        Ok(hosts) => Ok(hosts),
        Err(err) => Err(mobile_error_response(app, session_gen, err).await),
    }
}

pub(super) async fn http_get(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    base_urls: &[String],
    path: &str,
    extra_params: &BTreeMap<String, String>,
) -> Result<Value, Response> {
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    match http_get_signed_hosts(&client, session, base_urls, path, extra_params).await {
        Ok(val) => Ok(val),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
    }
}

pub(super) async fn http_get_with_headers(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    base_urls: &[String],
    path: &str,
    extra_params: &BTreeMap<String, String>,
    extra_headers: &[(&str, &str)],
) -> Result<Value, Response> {
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    match http_get_signed_with_headers_hosts(
        &client,
        session,
        base_urls,
        path,
        extra_params,
        extra_headers,
    )
    .await
    {
        Ok(val) => Ok(val),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
    }
}

pub(super) async fn http_post(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
    base_urls: &[String],
    path: &str,
    inner_params: &Value,
) -> Result<Value, Response> {
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    match http_post_encrypted_hosts(&client, session, device, base_urls, path, inner_params).await {
        Ok(val) => Ok(val),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
    }
}

pub(in crate::rest) async fn socket_call_unwrapped_timeout(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
    timeout: Duration,
) -> Result<(u64, Value), (u64, MobileError)> {
    let resp = app
        .zalo
        .mobile
        .send_socket_command_with_meta_timeout(cmd, sub_cmd, params, timeout)
        .await
        .map_err(|e| (session_gen, e))?;
    let resp_gen = resp.session_gen;
    let zcid = (!resp.zcid.is_empty()).then_some(resp.zcid.as_str());
    let val = unwrap_socket_value(resp.value, zcid).map_err(|e| (resp_gen, e))?;
    Ok((resp_gen, val))
}

pub(super) async fn socket_call_unwrapped(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<(u64, Value), (u64, MobileError)> {
    socket_call_unwrapped_timeout(app, session_gen, cmd, sub_cmd, params, Duration::from_secs(15))
        .await
}

pub(super) async fn socket_call_checked(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, (u64, MobileError)> {
    let (resp_gen, val) = socket_call_unwrapped(app, session_gen, cmd, sub_cmd, params).await?;
    check_inner_code(&val).map_err(|e| (resp_gen, e))?;
    Ok(val)
}

pub(in crate::rest) async fn socket_checked(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, Response> {
    match socket_call_checked(app, session_gen, cmd, sub_cmd, params).await {
        Ok(val) => Ok(val),
        Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
    }
}

pub(in crate::rest) async fn socket_checked_timeout(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
    timeout: Duration,
) -> Result<Value, Response> {
    let res = match socket_call_unwrapped_timeout(app, session_gen, cmd, sub_cmd, params, timeout).await {
        Ok((resp_gen, val)) => check_inner_code(&val).map(|()| val).map_err(|e| (resp_gen, e)),
        Err(e) => Err(e),
    };
    match res {
        Ok(val) => Ok(val),
        Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
    }
}

pub(super) async fn socket_unwrapped(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, Response> {
    match socket_call_unwrapped(app, session_gen, cmd, sub_cmd, params).await {
        Ok((_, val)) => Ok(val),
        Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
    }
}

pub(super) async fn socket_binary_json_checked(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    msg_type: i8,
    destination: i32,
    destination_type: i8,
    client_id: i64,
    body: &[u8],
) -> Result<Value, Response> {
    let resp = match app
        .zalo
        .mobile
        .send_binary_json_with_meta(
            cmd,
            sub_cmd,
            msg_type,
            destination,
            destination_type,
            client_id,
            body,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    let resp_gen = resp.session_gen;
    let zcid = (!resp.zcid.is_empty()).then_some(resp.zcid.as_str());
    let val = match unwrap_socket_value(resp.value, zcid) {
        Ok(v) => v,
        Err(e) => return Err(mobile_error_response(app, resp_gen, e).await),
    };
    if let Err(e) = check_inner_code(&val) {
        return Err(mobile_error_response(app, resp_gen, e).await);
    }
    Ok(val)
}

// ---------------------------------------------------------------------------
// Input parameter parsers
// ---------------------------------------------------------------------------

pub(super) fn parse_positive_i64(body: &Value, keys: &[&str]) -> Result<i64, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("thieu {key}")));
            }
            trimmed
                .parse::<i64>()
                .map_err(|_| bad(&format!("{key} khong hop le")))?
        }
        _ => return Err(bad(&format!("{key} phai la chuoi hoac so"))),
    };
    if n <= 0 {
        return Err(bad(&format!("{key} phai la so nguyen duong")));
    }
    Ok(n)
}

pub(super) fn parse_positive_i32(body: &Value, keys: &[&str]) -> Result<i32, Response> {
    let n = parse_positive_i64(body, keys)?;
    i32::try_from(n).map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0])))
}

pub(super) fn parse_optional_i64(body: &Value, keys: &[&str]) -> Result<Option<i64>, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Ok(None);
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<i64>()
                .map_err(|_| bad(&format!("{key} khong hop le")))?
        }
        _ => return Err(bad(&format!("{key} phai la so nguyen"))),
    };
    Ok(Some(n))
}

pub(super) fn parse_i64_default(body: &Value, keys: &[&str], default: i64) -> Result<i64, Response> {
    Ok(parse_optional_i64(body, keys)?.unwrap_or(default))
}

pub(super) fn parse_required_str(body: &Value, keys: &[&str]) -> Result<String, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null())
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    let s = match val {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return Err(bad(&format!("{key} phai la chuoi"))),
    };
    if s.is_empty() {
        return Err(bad(&format!("thieu {key}")));
    }
    Ok(s)
}

pub(super) fn parse_optional_str(body: &Value, keys: &[&str]) -> Result<Option<String>, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null())
            .map(|v| (k, v))
    }) else {
        return Ok(None);
    };
    match val {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                Ok(Some(t.to_owned()))
            }
        }
        Value::Number(n) => Ok(Some(n.to_string())),
        _ => Err(bad(&format!("{key} phai la chuoi"))),
    }
}

pub(super) fn parse_ids_i64(body: &Value, keys: &[&str]) -> Result<Vec<i64>, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    let raw_items: Vec<String> = match val {
        Value::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Number(n) => {
            let i = n
                .as_i64()
                .ok_or_else(|| bad(&format!("{key} khong hop le")))?;
            vec![i.to_string()]
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => {
                        let t = s.trim();
                        if t.is_empty() {
                            return Err(bad("danh sach ID khong hop le"));
                        }
                        out.push(t.to_owned());
                    }
                    Value::Number(n) => {
                        let i = n
                            .as_i64()
                            .ok_or_else(|| bad("danh sach ID khong hop le"))?;
                        out.push(i.to_string());
                    }
                    _ => return Err(bad("danh sach ID khong hop le")),
                }
            }
            out
        }
        _ => return Err(bad("danh sach ID khong hop le")),
    };
    if raw_items.is_empty() {
        return Err(bad(&format!("thieu {key}")));
    }
    if raw_items.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    let mut seen = HashSet::with_capacity(raw_items.len());
    let mut out = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let bare = item.strip_suffix("_0").unwrap_or(&item).trim();
        let id = bare
            .parse::<i64>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?;
        if seen.insert(id) {
            out.push(id);
        }
    }
    Ok(out)
}

pub(super) fn parse_ids_i32(body: &Value, keys: &[&str]) -> Result<Vec<i32>, Response> {
    let ids = parse_ids_i64(body, keys)?;
    ids.into_iter()
        .map(|n| i32::try_from(n).map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0]))))
        .collect()
}

pub(super) fn parse_str_list(body: &Value, keys: &[&str]) -> Result<Vec<String>, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    let out: Vec<String> = match val {
        Value::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Number(n) => vec![n.to_string()],
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => {
                        let t = s.trim();
                        if t.is_empty() {
                            return Err(bad(&format!("{key} khong hop le")));
                        }
                        out.push(t.to_owned());
                    }
                    Value::Number(n) => out.push(n.to_string()),
                    _ => return Err(bad(&format!("{key} khong hop le"))),
                }
            }
            out
        }
        _ => return Err(bad(&format!("{key} khong hop le"))),
    };
    if out.is_empty() {
        return Err(bad(&format!("thieu {key}")));
    }
    if out.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    Ok(out)
}

pub(super) fn parse_page_param(
    body: &Value,
    key: &str,
    default: usize,
    max: usize,
) -> Result<usize, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(default);
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} sai kieu")))?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(default);
            }
            trimmed
                .parse::<i64>()
                .map_err(|_| bad(&format!("{key} sai kieu")))?
        }
        _ => return Err(bad(&format!("{key} sai kieu"))),
    };
    if n < 0 {
        return Err(bad(&format!("{key} phai la so nguyen khong am")));
    }
    if n == 0 {
        return Ok(default);
    }
    Ok(usize::try_from(n).unwrap_or(max).clamp(1, max))
}

pub(super) fn parse_bool_default(
    body: &Value,
    key: &str,
    default: bool,
) -> Result<bool, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(default);
    };
    match val {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(bad(&format!("{key} sai kieu"))),
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(bad(&format!("{key} sai kieu"))),
        },
        _ => Err(bad(&format!("{key} sai kieu"))),
    }
}

pub(super) fn parse_thread_kind(body: &Value) -> Result<&'static str, Response> {
    let Some(val) = ["type", "thread_type", "threadType"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
    else {
        return Ok("user");
    };
    match val {
        Value::Number(n) => match n.as_i64() {
            Some(0) => Ok("user"),
            Some(1) => Ok("group"),
            _ => Err(bad("type phai la user|group")),
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "0" | "user" => Ok("user"),
            "1" | "group" => Ok("group"),
            _ => Err(bad("type phai la user|group")),
        },
        _ => Err(bad("type phai la user|group")),
    }
}

pub(super) fn parse_remind_ms(value: &Value) -> Result<i64, Response> {
    let invalid = || bad("remind_time phai la ISO-8601 hoac epoch");
    if let Some(n) = value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse::<f64>().ok())
    {
        return if n.is_finite() && n >= 1e9 && n < (i64::MAX / 1000) as f64 {
            Ok(if n >= 1e12 { n as i64 } else { n as i64 * 1000 })
        } else {
            Err(invalid())
        };
    }
    let s = value.as_str().ok_or_else(invalid)?.trim();
    let date = s.get(..10).ok_or_else(invalid)?;
    let parts = date
        .split('-')
        .map(str::parse::<i64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| invalid())?;
    if parts.len() != 3 {
        return Err(invalid());
    }
    let (mut y, m, d) = (parts[0], parts[1], parts[2]);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return Err(invalid()),
    };
    if !(1..=9999).contains(&y) || !(1..=days).contains(&d) {
        return Err(invalid());
    }
    y -= i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yo = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let total_days = era * 146_097 + yo * 365 + yo / 4 - yo / 100 + doy - 719_468;
    let mut seconds = total_days * 86_400;
    let mut millis = 0_i64;
    if s.len() > 10 {
        if !matches!(s.as_bytes()[10], b'T' | b' ') {
            return Err(invalid());
        }
        let rest = &s[11..];
        let zone = rest.find(['Z', '+', '-']).unwrap_or(rest.len());
        let time = &rest[..zone];
        let fields = time.split(':').collect::<Vec<_>>();
        if !(2..=3).contains(&fields.len()) {
            return Err(invalid());
        }
        let h = fields[0].parse::<i64>().map_err(|_| invalid())?;
        let min = fields[1].parse::<i64>().map_err(|_| invalid())?;
        let sec = fields.get(2).unwrap_or(&"0").parse::<f64>().map_err(|_| invalid())?;
        if !(0..24).contains(&h) || !(0..60).contains(&min) || !(0.0..60.0).contains(&sec) {
            return Err(invalid());
        }
        seconds += h * 3600 + min * 60 + sec as i64;
        millis = (sec * 1000.0) as i64 % 1000;
        let offset = &rest[zone..];
        if !offset.is_empty() && offset != "Z" {
            let sign = if offset.starts_with('+') { 1 } else { -1 };
            let fields = offset[1..].split(':').collect::<Vec<_>>();
            if fields.len() != 2 {
                return Err(invalid());
            }
            let h = fields[0].parse::<i64>().map_err(|_| invalid())?;
            let m = fields[1].parse::<i64>().map_err(|_| invalid())?;
            if !(0..24).contains(&h) || !(0..60).contains(&m) {
                return Err(invalid());
            }
            seconds -= sign * (h * 3600 + m * 60);
        }
    }
    Ok(seconds * 1000 + millis)
}
