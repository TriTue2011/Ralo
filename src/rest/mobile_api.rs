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
    id_map::IdKind,
    login::{
        LoginOutcome, MobileError, QrLoginError, VerifyAnswerResult, VerifyQuestionResult,
        confirm_pcweb_qr, decode_pcweb_qr_input,
    },
    redact::mask_id,
    session::DeviceProfile,
};

fn mobile_error_response(err: MobileError) -> Response {
    let status = err.status_code();
    let code = err.code();
    let message = match &err {
        MobileError::Server { message, .. } | MobileError::SessionExpired { message, .. } => message.clone(),
        _ => err.to_string(),
    };
    (
        status,
        Json(json!({
            "error": err.to_string(),
            "error_message": message,
            "code": code,
        })),
    )
        .into_response()
}

fn outcome_response(app: &App, outcome: LoginOutcome) -> Response {
    if let LoginOutcome::Authenticated { session } = &outcome {
        let is_existing = match install_mobile(app, session.uid) {
            Ok(v) => v,
            Err(response) => return response,
        };
        if is_existing {
            app.zalo.start_mobile_local_workers();
        }
    }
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
    if body.get("risk_ack").and_then(Value::as_bool) != Some(true) {
        return error(StatusCode::BAD_REQUEST, "can_dong_y_dang_xuat_dien_thoai");
    }
    let pending = app.accounts.lock().unwrap().pending_mobile.values().any(|r| Arc::ptr_eq(&r.runtime, &app.zalo));
    if app.zalo.pc_enabled() && !pending {
        if let Err(e) = super::account_mode::require(crate::accounts::SessionMode::Pc, "mobile") { return e; }
    }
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
    // Hồ sơ thiết bị: thiếu/null ⇒ giữ nguyên danh tính đã lưu (mặc định iPhone như cũ).
    let profile = match body.get("device_profile") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match DeviceProfile::parse(raw) {
            Some(p) => Some(p),
            None => return error(StatusCode::BAD_REQUEST, "device_profile_khong_hop_le"),
        },
        Some(_) => return error(StatusCode::BAD_REQUEST, "device_profile_khong_hop_le"),
    };

    match app
        .zalo
        .mobile
        .login_password_with_profile(phone, password, captcha_token, profile)
        .await
    {
        Ok(outcome) => outcome_response(&app, outcome),
        Err(err) => mobile_error_response(err),
    }
}

async fn optional_json_object(request: Request) -> Result<Value, Response> {
    let raw = super::read_body(request.into_body(), super::MAX_JSON)
        .await
        .map_err(|e| e.response("json_qua_lon"))?;
    if raw.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_slice(&raw)
        .map_err(|_| error(StatusCode::BAD_REQUEST, "json_khong_hop_le"))?;
    if !value.is_object() {
        return Err(error(StatusCode::BAD_REQUEST, "json_phai_la_object"));
    }
    Ok(value)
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
        Ok(outcome) => outcome_response(&app, outcome),
        Err(err) => mobile_error_response(err),
    }
}

// 401 chỉ dành cho phiên ứng dụng: frontend chuyển /login khi nhận 401.
fn two_fa_error_response(err: MobileError) -> Response {
    if let MobileError::SessionExpired { code: 102, message } = &err {
        return (StatusCode::BAD_REQUEST, Json(json!({"error_message": message, "error_code": 102}))).into_response();
    }
    mobile_error_response(err)
}

pub(super) async fn secure_2fa_methods(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    match app.zalo.mobile.secure_2fa(None, None).await {
        Ok(value) => Json(value).into_response(),
        Err(err) => two_fa_error_response(err),
    }
}

async fn secure_2fa_submit(app: Arc<App>, request: Request, verify: bool) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::send::body(request).await { Ok(v) => v, Err(e) => return e };
    let Some(method) = body.get("method").and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()) else {
        return error(StatusCode::BAD_REQUEST, "method phải là số nguyên");
    };
    let code = if verify {
        match body.get("code").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            Some(code) => Some(code),
            None => return error(StatusCode::BAD_REQUEST, "Chưa nhập mã xác minh"),
        }
    } else { None };
    match app.zalo.mobile.secure_2fa(Some(method), code).await {
        Ok(value) => Json(value).into_response(),
        Err(err) => two_fa_error_response(err),
    }
}

pub(super) async fn secure_2fa_select(State(app): State<Arc<App>>, request: Request) -> Response {
    secure_2fa_submit(app, request, false).await
}

pub(super) async fn secure_2fa_verify(State(app): State<Arc<App>>, request: Request) -> Response {
    secure_2fa_submit(app, request, true).await
}

pub(super) async fn secure_qr(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match optional_json_object(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let force_new = body
        .get("force_new")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match app.zalo.mobile.start_secure_qr(force_new).await {
        Ok(qr) => Json(json!({
            "qr_image": qr.qr_image,
            "remain_secs": qr.remain_secs,
        }))
        .into_response(),
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn secure_qr_status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    match app.zalo.mobile.check_secure_qr_status().await {
        Ok(view) => Json(view).into_response(),
        Err(err) => mobile_error_response(err),
    }
}

fn qr_login_json_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({
            "ok": false,
            "error": code,
            "message": message,
        })),
    )
        .into_response()
}

fn ensure_live_mobile_session(app: &App) -> Result<(), Response> {
    let Some((_, session)) = app.zalo.mobile.session_with_gen() else {
        return Err(qr_login_json_error(
            StatusCode::BAD_REQUEST,
            "phien_dien_thoai_chua_san_sang",
            "Phiên Điện thoại chưa sẵn sàng hoặc chưa đăng nhập.",
        ));
    };
    if session.is_expired() {
        return Err(qr_login_json_error(
            StatusCode::BAD_REQUEST,
            "phien_dien_thoai_chua_san_sang",
            "Phiên Điện thoại đã hết hạn, vui lòng đăng nhập lại.",
        ));
    }
    Ok(())
}

/// Giải mã chuỗi QR đăng nhập PC/Web bằng phiên điện thoại hiện tại.
pub(super) async fn qr_login_decode(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if app.zalo.mode() != crate::accounts::SessionMode::Mobile {
        return qr_login_json_error(
            StatusCode::BAD_REQUEST,
            "chi_ho_tro_phien_dien_thoai",
            "Quét mã QR đăng nhập máy tính chỉ áp dụng cho phiên Điện thoại.",
        );
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let qr = match body.get("qr") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => {
            return qr_login_json_error(
                StatusCode::BAD_REQUEST,
                "qr_phai_la_chuoi",
                "Trường qr phải là chuỗi.",
            );
        }
    };
    let tk = match body.get("tk") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => {
            return qr_login_json_error(
                StatusCode::BAD_REQUEST,
                "qr_token_phai_la_chuoi",
                "Trường tk phải là chuỗi.",
            );
        }
    };
    let decoded = match decode_pcweb_qr_input(qr, tk) {
        Ok(v) => Ok(v),
        Err(QrLoginError::InvalidArgument(code)) => {
            let message = match code {
                "qr_khong_duoc_rong" => "Chuỗi mã QR không được để trống.",
                "qr_qua_dai" => "Chuỗi mã QR vượt quá độ dài cho phép.",
                "qr_khong_dung_dinh_dang" => {
                    "Chuỗi mã QR không đúng định dạng QR đăng nhập PC/Web (cần dạng Z<số>@<mã> hoặc URL /qr/l?tk=<mã>)."
                }
                "qr_token_khong_duoc_rong" => "qr_token không được để trống.",
                "qr_token_qua_dai" => "qr_token vượt quá độ dài cho phép.",
                "qr_token_khong_hop_le" => "qr_token không hợp lệ hoặc không khớp với URL /qr/l.",
                _ => "Chuỗi mã QR không hợp lệ.",
            };
            return qr_login_json_error(StatusCode::BAD_REQUEST, code, message);
        }
        Err(QrLoginError::Unsupported(code)) => Err(code),
    };
    if let Err(resp) = ensure_live_mobile_session(&app) {
        return resp;
    }
    match decoded {
        Ok(decoded) => Json(json!({
            "ok": true,
            "thiet_bi": decoded.thiet_bi,
            "qr_token": decoded.qr_token,
        }))
        .into_response(),
        Err(code) => {
            let message = match code {
                "chua_ho_tro_tra_cuu_thiet_bi_qr_dang_nhap" => {
                    "Đã nhận mã QR đăng nhập (/qr/l?tk=), nhưng chưa có giao thức RPC tra cứu thông tin thiết bị đăng nhập (ez8.invokeSuspend trong tài liệu APK không dịch ngược được)."
                }
                _ => {
                    "Chưa hỗ trợ giải mã QR đăng nhập máy tính (thiếu hàm socket gốc c.h và lệnh RPC tra cứu trong tài liệu APK)."
                }
            };
            qr_login_json_error(StatusCode::NOT_IMPLEMENTED, code, message)
        }
    }
}

/// Xác nhận hoặc từ chối yêu cầu đăng nhập PC/Web bằng `qr_token` trên phiên điện thoại.
pub(super) async fn qr_login_confirm(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if app.zalo.mode() != crate::accounts::SessionMode::Mobile {
        return qr_login_json_error(
            StatusCode::BAD_REQUEST,
            "chi_ho_tro_phien_dien_thoai",
            "Xác nhận mã QR đăng nhập máy tính chỉ áp dụng cho phiên Điện thoại.",
        );
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let qr_token = match body.get("qr_token") {
        None | Some(Value::Null) => {
            return qr_login_json_error(
                StatusCode::BAD_REQUEST,
                "qr_token_khong_duoc_rong",
                "Chưa cung cấp qr_token.",
            );
        }
        Some(Value::String(s)) => s.as_str(),
        Some(_) => {
            return qr_login_json_error(
                StatusCode::BAD_REQUEST,
                "qr_token_phai_la_chuoi",
                "Trường qr_token phải là chuỗi.",
            );
        }
    };
    let Some(dong_y) = body.get("dong_y").and_then(Value::as_bool) else {
        return qr_login_json_error(
            StatusCode::BAD_REQUEST,
            "dong_y_phai_la_bool",
            "Trường dong_y phải là giá trị boolean (true/false).",
        );
    };
    let confirmed = match confirm_pcweb_qr(qr_token, dong_y) {
        Ok(v) => Ok(v),
        Err(QrLoginError::InvalidArgument(code)) => {
            let message = match code {
                "qr_token_khong_duoc_rong" => "qr_token không được để trống.",
                "qr_token_qua_dai" => "qr_token vượt quá độ dài cho phép.",
                "qr_token_khong_hop_le" => {
                    "qr_token không hợp lệ (chỉ gồm ký tự ASCII in được, không chứa khoảng trắng)."
                }
                _ => "qr_token không hợp lệ.",
            };
            return qr_login_json_error(StatusCode::BAD_REQUEST, code, message);
        }
        Err(QrLoginError::Unsupported(code)) => Err(code),
    };
    if let Err(resp) = ensure_live_mobile_session(&app) {
        return resp;
    }
    match confirmed {
        Ok(res) => Json(json!({
            "ok": res.ok,
            "dong_y": res.dong_y,
        }))
        .into_response(),
        Err(code) => qr_login_json_error(
            StatusCode::NOT_IMPLEMENTED,
            code,
            "Chưa hỗ trợ xác nhận/từ chối QR đăng nhập máy tính (thiếu lệnh RPC xác nhận trong tài liệu APK).",
        ),
    }
}

pub(super) async fn secure_question(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if let Err(e) = optional_json_object(request).await {
        return e;
    }
    match app.zalo.mobile.fetch_secure_question().await {
        Ok(VerifyQuestionResult::AlreadyVerified { .. }) => Json(json!({
            "status": "already_verified",
        }))
        .into_response(),
        Ok(VerifyQuestionResult::Question {
            question_type,
            choices,
        }) => Json(json!({
            "status": "question",
            "question_type": question_type,
            "choices": choices,
        }))
        .into_response(),
        Ok(VerifyQuestionResult::Exhausted {
            error_code,
            error_message,
            enabled_qr,
        }) => Json(json!({
            "status": "exhausted",
            "error_code": error_code,
            "error_message": error_message,
            "enabled_qr": enabled_qr,
        }))
        .into_response(),
        Ok(VerifyQuestionResult::Error {
            error_code,
            error_message,
        }) => Json(json!({
            "status": "error",
            "error_code": error_code,
            "error_message": error_message,
        }))
        .into_response(),
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn secure_answer(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(arr) = body.get("answers").and_then(Value::as_array) else {
        return error(StatusCode::BAD_REQUEST, "answers_phai_la_mang");
    };
    let mut answers = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(s) = item.as_str() else {
            return error(StatusCode::BAD_REQUEST, "answers_phai_la_chuoi");
        };
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return error(StatusCode::BAD_REQUEST, "answers_khong_duoc_rong");
        }
        answers.push(trimmed.to_owned());
    }
    if answers.len() != 3 {
        return error(StatusCode::BAD_REQUEST, "can_chon_dung_3_ban_be");
    }
    match app.zalo.mobile.submit_secure_answer(&answers).await {
        Ok(VerifyAnswerResult::Verified { .. }) => Json(json!({
            "status": "verified",
        }))
        .into_response(),
        Ok(VerifyAnswerResult::WrongAnswer {
            error_code,
            error_message,
        }) => Json(json!({
            "status": "wrong_answer",
            "error_code": error_code,
            "error_message": error_message,
        }))
        .into_response(),
        Ok(VerifyAnswerResult::Exhausted {
            error_code,
            error_message,
            enabled_qr,
        }) => Json(json!({
            "status": "exhausted",
            "error_code": error_code,
            "error_message": error_message,
            "enabled_qr": enabled_qr,
        }))
        .into_response(),
        Ok(VerifyAnswerResult::SessionInvalid {
            error_code,
            error_message,
        }) => Json(json!({
            "status": "session_invalid",
            "error_code": error_code,
            "error_message": error_message,
        }))
        .into_response(),
        Ok(VerifyAnswerResult::Error {
            error_code,
            error_message,
        }) => Json(json!({
            "status": "error",
            "error_code": error_code,
            "error_message": error_message,
        }))
        .into_response(),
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
    if !matches!(method, "email" | "sms" | "call" | "recent_device") {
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
        Ok(outcome) => outcome_response(&app, outcome),
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    match app.zalo.mobile.logout().await {
        Ok(()) => {
            app.zalo.stop_mobile_local_workers();
            let id = {
                let mut accounts = app.accounts.lock().unwrap();
                let id = accounts.pending_mobile.iter().find(|(_, r)| Arc::ptr_eq(&r.runtime, &app.zalo)).map(|(id, _)| id.clone());
                if let Some(id) = &id { accounts.pending_mobile.remove(id); }
                id
            };
            if let Some(id) = id { let _ = std::fs::remove_dir_all(app.config.data_dir.join("mobile_pending").join(id)); }
            Json(json!({ "ok": true })).into_response()
        },
        Err(err) => mobile_error_response(err),
    }
}

pub(super) async fn trace(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    Json(app.zalo.mobile.trace_snapshot()).into_response()
}

pub(super) async fn id_map_get(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if let Err(e) = super::account_mode::require(app.zalo.mode(), "mobile") {
        return e;
    }
    if let Err(e) = super::receive::local_ingress(&app, &headers) {
        return e;
    }
    Json(app.zalo.mobile.id_map().snapshot()).into_response()
}

pub(super) async fn id_map_upsert(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if let Err(e) = super::account_mode::require(app.zalo.mode(), "mobile") {
        return e;
    }
    if let Err(e) = super::receive::local_ingress(&app, request.headers()) {
        return e;
    }
    let body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind_raw = match body.get("kind") {
        None | Some(Value::Null) => "user",
        Some(v) => match v.as_str() {
            Some(s) => s,
            None => return error(StatusCode::BAD_REQUEST, "kind_khong_hop_le"),
        },
    };
    let Some(kind) = IdKind::parse(kind_raw) else {
        return error(StatusCode::BAD_REQUEST, "kind_khong_hop_le");
    };
    let pc_id = body
        .get("pc_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let mobile_id = body
        .get("mobile_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let detail = body
        .get("detail")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mobile = app.zalo.mobile.clone();
    let map = mobile.id_map();
    let map_write = Arc::clone(&map);
    let now = crate::auth::now();
    let res = tokio::task::spawn_blocking(move || {
        let entry = map_write.upsert_manual(kind, &pc_id, &mobile_id, detail, now)?;
        mobile.on_id_map_changed();
        Ok(entry)
    })
    .await;
    match res {
        Ok(Ok(entry)) => Json(json!({
            "ok": true,
            "entry": entry,
            "id_map": map.snapshot(),
        }))
        .into_response(),
        Ok(Err(code @ "khong_luu_duoc_id_map")) => error(StatusCode::INTERNAL_SERVER_ERROR, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_id_map"),
    }
}

pub(super) async fn id_map_delete(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if let Err(e) = super::account_mode::require(app.zalo.mode(), "mobile") {
        return e;
    }
    if let Err(e) = super::receive::local_ingress(&app, request.headers()) {
        return e;
    }
    let query = super::receive::query(request.uri());
    let body = match optional_json_object(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind_raw = if let Some(q) = query.get("kind").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        q.to_owned()
    } else if let Some(v) = body.get("kind").filter(|v| !v.is_null()) {
        let Some(s) = v.as_str() else {
            return error(StatusCode::BAD_REQUEST, "kind_khong_hop_le");
        };
        s.to_owned()
    } else {
        "user".to_owned()
    };
    let Some(kind) = IdKind::parse(&kind_raw) else {
        return error(StatusCode::BAD_REQUEST, "kind_khong_hop_le");
    };
    let target = ["id", "pc_id", "mobile_id"]
        .iter()
        .find_map(|k| {
            query
                .get(*k)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    body.get(*k)
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                })
        })
        .unwrap_or_default();
    if target.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_id");
    }
    let mobile = app.zalo.mobile.clone();
    let map = mobile.id_map();
    let map_write = Arc::clone(&map);
    let res = tokio::task::spawn_blocking(move || {
        let removed = map_write.remove(kind, &target)?;
        if removed {
            mobile.on_id_map_changed();
        }
        Ok(removed)
    })
    .await;
    match res {
        Ok(Ok(removed)) => Json(json!({
            "ok": true,
            "removed": removed,
            "id_map": map.snapshot(),
        }))
        .into_response(),
        Ok(Err(code @ "khong_luu_duoc_id_map")) => error(StatusCode::INTERNAL_SERVER_ERROR, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_id_map"),
    }
}

pub(super) async fn id_map_reconcile(State(app): State<Arc<App>>, request: Request) -> Response {
    let headers = request.headers().clone();
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if let Err(e) = super::account_mode::require(app.zalo.mode(), "mobile") {
        return e;
    }
    let ingress = match super::receive::local_ingress(&app, &headers) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let body = match optional_json_object(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let refresh_contacts = body
        .get("refresh_contacts")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let socket_lookup = body
        .get("socket_lookup")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let need_load_contacts = refresh_contacts || !app.zalo.mobile.has_cached_contacts();
    let contacts_opt = if need_load_contacts {
        match app.zalo.mobile.get_contacts_inner(refresh_contacts, false).await {
            Ok(v) => Some(v),
            Err(err) => return mobile_error_response(err),
        }
    } else {
        None
    };
    match app
        .zalo
        .mobile
        .reconcile_id_map(&ingress.store, contacts_opt.as_ref(), socket_lookup)
        .await
    {
        Ok(snap) => Json(json!({
            "ok": true,
            "id_map": snap,
        }))
        .into_response(),
        Err(err) => {
            eprintln!("[mobile] reconcile_id_map loi: {err}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "khong_doi_soat_duoc_id_map")
        }
    }
}

/// A pending login has its own runtime; verification reuses /api/mobile/*?login_id=….
pub(super) async fn add_login(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let id = match crate::auth::random_token() { Ok(id) => id, Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_tao_duoc_phien") };
    let dir = app.config.data_dir.join("mobile_pending").join(&id);
    let runtime = {
        let mut accounts = app.accounts.lock().unwrap();
        accounts.pending_mobile.retain(|id, pending| {
            if pending.created.elapsed().as_secs() < 1800 { return true; }
            let _ = std::fs::remove_dir_all(app.config.data_dir.join("mobile_pending").join(id));
            false
        });
        if accounts.pending_mobile.len() >= 8 { return error(StatusCode::TOO_MANY_REQUESTS, "qua_nhieu_phien_dang_nhap"); }
        let runtime = Arc::new(accounts.root.sibling(&app.config, &dir, ""));
        accounts.pending_mobile.insert(id.clone(), super::account_registry::PendingMobile { runtime: runtime.clone(), created: std::time::Instant::now() });
        runtime
    };
    let scoped = Arc::new(App { config: app.config.clone(), auth: app.auth.clone(), devices: runtime.devices.clone(),
        zalo: runtime, accounts: app.accounts.clone(), qr: app.qr.clone(), privacy: app.privacy.clone(),
        proxy: app.proxy.clone(), ingress_prefix: app.ingress_prefix.clone() });
    let response = login(State(scoped), request).await;
    let (parts, body) = response.into_parts();
    let raw = axum::body::to_bytes(body, super::MAX_JSON).await.unwrap_or_default();
    let mut value: Value = serde_json::from_slice(&raw).unwrap_or(json!({"error":"phan_hoi_khong_hop_le"}));
    value["login_id"] = json!(id);
    if parts.status.is_client_error() || parts.status.is_server_error() {
        app.accounts.lock().unwrap().pending_mobile.remove(&id);
        let _ = std::fs::remove_dir_all(&dir);
    }
    (parts.status, Json(value)).into_response()
}

fn install_mobile(app: &App, uid: i64) -> Result<bool, Response> {
    let mut accounts = app.accounts.lock().unwrap();
    let Some(id) = accounts.pending_mobile.iter().find(|(_, r)| Arc::ptr_eq(&r.runtime, &app.zalo)).map(|(id, _)| id.clone()) else {
        let account_key: Option<String> = if Arc::ptr_eq(&app.zalo, &accounts.root) {
            let r = accounts.root_uid();
            (!r.is_empty()).then(|| r.to_owned())
        } else {
            accounts.additional.iter().find(|(_, r)| Arc::ptr_eq(r, &app.zalo)).map(|(k, _)| k.clone())
        };
        return if accounts.runtimes().any(|r| Arc::ptr_eq(r, &app.zalo)) {
            if let Some(key) = account_key {
                if uid > 0 {
                    let _ = accounts.metadata.set_mobile_uid(&key, uid);
                }
            }
            Ok(true)
        } else {
            Err(error(StatusCode::CONFLICT, "phien_them_tai_khoan_khong_con"))
        };
    };
    let snapshot = app.zalo.mobile.login_snapshot();
    if uid <= 0 || snapshot.session.as_ref().is_none_or(|s| s.uid != uid) {
        return Err(error(StatusCode::CONFLICT, "mobile_uid_khong_khop_phien_dang_nhap"));
    }
    let mobile_uid = uid;
    let uid = uid.to_string();
    if accounts.select(&uid).is_ok() {
        return Err((StatusCode::CONFLICT, Json(json!({"error":"tai_khoan_da_ton_tai", "uid":uid,
            "error_message":"UID đăng nhập trùng tài khoản đã có; phiên đã lưu được giữ nguyên."}))).into_response());
    }
    let dir = accounts.metadata.prepare_additional(&uid).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "khong_tao_duoc_thu_muc_tai_khoan"))?;
    let persist = (|| {
        crate::mobile::session::MobileSessionStore::new(&dir).save(&snapshot).map_err(mobile_error_response)?;
        accounts.metadata.set_mode(&uid, crate::accounts::SessionMode::Mobile)
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_che_do"))?;
        accounts.metadata.set_mobile_uid(&uid, mobile_uid)
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_tai_khoan"))?;
        if accounts.root_uid().is_empty() && accounts.metadata.default_uid().is_empty() {
            accounts.metadata.set_default(&uid).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_tai_khoan"))?;
        }
        Ok::<(), Response>(())
    })();
    if let Err(response) = persist {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(response);
    }
    let runtime = Arc::new(accounts.root.sibling_with_mobile_uid(&app.config, &dir, &uid, Some(mobile_uid)));
    runtime.mobile.start_background();
    runtime.start_mobile_local_workers();
    accounts.additional.insert(uid, runtime);
    accounts.pending_mobile.remove(&id);
    // The pending runtime is dropped after this request; only the installed runtime remains.
    let _ = std::fs::remove_dir_all(app.config.data_dir.join("mobile_pending").join(id));
    Ok(false)
}

#[cfg(test)]
mod add_tests {
    use super::*;
    use std::sync::Mutex;
    use crate::{mobile::session::{MobileSessionStore, MobileStateFile}, test_support::Fixture};

    fn fixture(root: &Fixture) -> App {
        let config = Arc::new(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let endpoints = crate::zalo::http::ZaloEndpoints::default();
        let runtime = Arc::new(super::super::AccountRuntime::load(&config, &root.0, None, endpoints.clone(), None,
            Arc::new(tokio::sync::Semaphore::new(1)), Arc::new(crate::events::EventHub::default())));
        let session = super::super::mobile_timeline_tests::sample_mobile_session(2002);
        let dir = root.0.join("mobile_pending/fixture");
        MobileSessionStore::new(&dir).save(&MobileStateFile { device:None, session:Some(session), updated_at_ms:1 }).unwrap();
        let pending = Arc::new(runtime.sibling(&config, &dir, ""));
        let mut pending_mobile = std::collections::BTreeMap::new();
        pending_mobile.insert("fixture".into(), super::super::account_registry::PendingMobile {
            runtime:pending.clone(), created:std::time::Instant::now() });
        let accounts = Arc::new(Mutex::new(super::super::AccountRegistry {
            metadata:crate::accounts::Accounts::open(&root.0, None), root:runtime, additional:Default::default(), pending_mobile }));
        App { auth:Arc::new(Mutex::new(crate::auth::Auth::load(&config))), devices:pending.devices.clone(), zalo:pending,
            accounts, qr:Arc::new(super::super::account_qr::AccountQr::new(endpoints)),
            privacy:Arc::new(Mutex::new(super::super::privacy::Gate::default())),
            proxy:Arc::new(crate::proxy::ProxyStore::new(&root.0)), config, ingress_prefix:None }
    }

    #[tokio::test]
    async fn returned_uid_creates_mobile_account_and_duplicate_preserves_session() {
        let root = Fixture::new(); let app = fixture(&root);
        let session = super::super::mobile_timeline_tests::sample_mobile_session(2002);
        assert_eq!(outcome_response(&app, LoginOutcome::Authenticated { session:session.clone() }).status(), StatusCode::OK);
        assert_eq!(app.accounts.lock().unwrap().metadata.mode("2002"), crate::accounts::SessionMode::Mobile);
        let path = root.0.join("accounts/2002/mobile_session.json");
        assert_eq!(MobileSessionStore::new(path.parent().unwrap()).load().unwrap().session.unwrap().uid, 2002);
        let before = std::fs::read(&path).unwrap();
        app.accounts.lock().unwrap().pending_mobile.insert("duplicate".into(), super::super::account_registry::PendingMobile {
            runtime:app.zalo.clone(), created:std::time::Instant::now() });
        assert_eq!(outcome_response(&app, LoginOutcome::Authenticated { session }).status(), StatusCode::CONFLICT);
        assert_eq!(std::fs::read(path).unwrap(), before);
    }

    #[tokio::test]
    async fn verification_outcomes_keep_same_pending_account_until_success() {
        let root = Fixture::new(); let app = fixture(&root);
        let outcomes = [LoginOutcome::SecureVerification { secure_url:"https://id.zalo.me/verify".into(), error_code:2048 },
            LoginOutcome::OtpRequired { fields:vec![], error_code:Some(2012), error_message:None, otp_length:6, sms_gateway:None, sms_content_hint:None }];
        for outcome in outcomes {
            assert_eq!(outcome_response(&app, outcome).status(), StatusCode::OK);
            assert!(app.accounts.lock().unwrap().select("2002").is_err());
            assert_eq!(app.accounts.lock().unwrap().pending_mobile.len(), 1);
        }
        let session = super::super::mobile_timeline_tests::sample_mobile_session(2002);
        assert_eq!(outcome_response(&app, LoginOutcome::Authenticated { session }).status(), StatusCode::OK);
        assert!(app.accounts.lock().unwrap().select("2002").is_ok());
        assert!(app.accounts.lock().unwrap().pending_mobile.is_empty());
    }
}
