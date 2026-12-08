//! REST API for iOS 261002 native mobile session management (`/api/mobile/*`).

use std::sync::Arc;

use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{App, authenticated, error};
use crate::mobile::{
    login::{LoginOutcome, MobileError},
    redact::mask_id,
};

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

fn outcome_response(outcome: LoginOutcome) -> Response {
    match outcome {
        LoginOutcome::Authenticated { session } => Json(json!({
            "status": "authenticated",
            "uid": session.uid,
            "uid_masked": mask_id(session.uid),
            "display_name": session.display_name,
            "avatar_url": session.avatar_url,
            "has_key_set": session.has_valid_key_set(),
        }))
        .into_response(),
        other => Json(other).into_response(),
    }
}

pub(super) async fn status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    Json(app.zalo.mobile.status()).into_response()
}

pub(super) async fn login(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let phone = body
        .get("phone")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let password = body
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or("");
    if phone.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_so_dien_thoai");
    }
    if password.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_mat_khau");
    }
    let captcha_token = body
        .get("captcha_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match app
        .zalo
        .mobile
        .login_password(phone, password, captcha_token)
        .await
    {
        Ok(outcome) => outcome_response(outcome),
        Err(err) => mobile_error_response(err),
    }
}

/// Hoàn tất đăng nhập sau khi Zalo bắt xác minh thiết bị (mã 2048) và người dùng đã duyệt trên
/// điện thoại. Poll phiên verify tới khi duyệt rồi làm bước mật khẩu.
pub(super) async fn secure_complete(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let phone = body
        .get("phone")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    if phone.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_so_dien_thoai");
    }
    if password.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_mat_khau");
    }
    match app
        .zalo
        .mobile
        .complete_secure_verification(phone, password)
        .await
    {
        Ok(outcome) => outcome_response(outcome),
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn otp_request(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("sms");
    if !matches!(method, "sms" | "call" | "recent_device") {
        return error(StatusCode::BAD_REQUEST, "phuong_thuc_otp_khong_hop_le");
    }

    match app.zalo.mobile.request_otp(method).await {
        Ok(info) => Json(info).into_response(),
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn otp_verify(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let code = body
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if code.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_ma_otp");
    }

    match app.zalo.mobile.verify_otp(code).await {
        Ok(outcome) => outcome_response(outcome),
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    match app.zalo.mobile.logout().await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn trace(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    Json(app.zalo.mobile.trace_snapshot()).into_response()
}
