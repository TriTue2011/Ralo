//! REST API quản lý nguồn AI (P1) và gợi ý trả lời thủ công `/api/ai/suggest`.
use std::{net::{IpAddr, SocketAddr}, sync::Arc};
use axum::{
    Json,
    extract::{ConnectInfo, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use crate::ai::{
    AiCallError, MAX_CONTEXT_MESSAGES, SourceKind, UntrustedMessage, build_ha_prompt,
    build_suggest_prompts, default_base_url_for_provider, ha, normalize_provider, openai,
    provider_from_raw_type, valid_source_id,
};
use super::{App, MAX_JSON, auth, authenticated, error, read_body};

pub(super) async fn read_json_object(request: Request, allow_empty: bool) -> Result<Value, Response> {
    let raw = read_body(request.into_body(), MAX_JSON)
        .await
        .map_err(|e| e.response("json_qua_lon"))?;
    if allow_empty && raw.is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_slice(&raw)
        .map_err(|_| error(StatusCode::BAD_REQUEST, "json_khong_hop_le"))?;
    if !value.is_object() {
        return Err(error(StatusCode::BAD_REQUEST, "json_phai_la_object"));
    }
    Ok(value)
}

pub(super) async fn verify_confirm(
    app: &Arc<App>,
    peer: IpAddr,
    confirm_raw: Option<&Value>,
) -> Result<(), Response> {
    let has_non_null = confirm_raw.is_some_and(|v| !v.is_null());
    let confirm = confirm_raw.and_then(Value::as_str).map(str::to_owned);
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let no_app_password = app.config.personal_mode || app.ingress_prefix.is_some();
        if no_app_password && app.config.pin.is_none() && !app.zalo.ai.has_ai_pin() {
            return Err(error(StatusCode::FORBIDDEN, "can_dat_pin"));
        }
        let mut auth = app.auth.lock().unwrap();
        let at = auth::now();
        if auth.blocked(peer, at, 5) {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"error": "qua_nhieu_lan_sai", "retry_after_seconds": 900})),
            )
                .into_response());
        }
        let Some(candidate) = confirm.as_deref().filter(|s| !s.is_empty()) else {
            if has_non_null {
                auth.fail(peer, at);
            }
            return Err(error(StatusCode::FORBIDDEN, "can_xac_nhan_lai"));
        };
        let password_ok = !no_app_password && auth.password(&app.config).verify(candidate);
        let config_pin_ok = app
            .config
            .pin
            .as_ref()
            .is_some_and(|pin| pin.verify(candidate));
        let ai_pin_ok = app.zalo.ai.verify_ai_pin(candidate);
        if password_ok || config_pin_ok || ai_pin_ok {
            auth.reset(peer);
            Ok(())
        } else {
            auth.fail(peer, at);
            Err(error(StatusCode::FORBIDDEN, "can_xac_nhan_lai"))
        }
    })
    .await
    .unwrap_or_else(|_| Err(error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo")))
}

pub(super) async fn list_sources(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let mut view = app.zalo.ai.public_view();
    let needs_ai_pin = (app.config.personal_mode || app.ingress_prefix.is_some())
        && app.config.pin.is_none()
        && !app.zalo.ai.has_ai_pin();
    view["needs_ai_pin"] = json!(needs_ai_pin);
    ([(header::CACHE_CONTROL, "no-store")], Json(view)).into_response()
}

pub(super) async fn get_source(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    match app.zalo.ai.public_source_view(&id) {
        Ok(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Err(code @ "khong_tim_thay") => error(StatusCode::NOT_FOUND, code),
        Err(code) => error(StatusCode::BAD_REQUEST, code),
    }
}

pub(super) async fn create_source(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }
    let ai = app.zalo.ai.clone();
    match tokio::task::spawn_blocking(move || ai.create_source(&body)).await {
        Ok(Ok(view)) => (StatusCode::CREATED, Json(view)).into_response(),
        Ok(Err(code @ "ai_id_da_ton_tai")) => error(StatusCode::CONFLICT, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn put_source(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !valid_source_id(&id) {
        return error(StatusCode::BAD_REQUEST, "ai_id_khong_hop_le");
    }
    if let Err(e) = verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }
    let ai = app.zalo.ai.clone();
    let id_clone = id.clone();
    match tokio::task::spawn_blocking(move || ai.upsert_source(&id_clone, &body)).await {
        Ok(Ok(view)) => Json(view).into_response(),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn delete_source(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match read_json_object(request, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !valid_source_id(&id) {
        return error(StatusCode::BAD_REQUEST, "ai_id_khong_hop_le");
    }
    if let Err(e) = verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }
    let ai = app.zalo.ai.clone();
    let id_clone = id.clone();
    match tokio::task::spawn_blocking(move || ai.delete_source(&id_clone)).await {
        Ok(Ok(())) => Json(json!({"ok": true})).into_response(),
        Ok(Err(code @ "khong_tim_thay")) => error(StatusCode::NOT_FOUND, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn set_default(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }
    let Some(id) = body
        .get("id")
        .or_else(|| body.get("source_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error(StatusCode::BAD_REQUEST, "ai_id_khong_hop_le");
    };
    let id_owned = id.to_owned();
    let ai = app.zalo.ai.clone();
    match tokio::task::spawn_blocking(move || ai.set_default(&id_owned)).await {
        Ok(Ok(())) => Json(json!({"ok": true, "default": id})).into_response(),
        Ok(Err(code @ "khong_tim_thay")) => error(StatusCode::NOT_FOUND, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn set_pin(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let no_app_password = app.config.personal_mode || app.ingress_prefix.is_some();
    let needs_confirm = !no_app_password || app.config.pin.is_some() || app.zalo.ai.has_ai_pin();
    if needs_confirm
        && let Err(e) = verify_confirm(&app, peer.ip(), body.get("confirm")).await
    {
        return e;
    }
    let Some(pin) = body.get("pin").and_then(Value::as_str).map(str::to_owned) else {
        return error(StatusCode::BAD_REQUEST, "pin_khong_hop_le");
    };
    let ai = app.zalo.ai.clone();
    match tokio::task::spawn_blocking(move || ai.set_ai_pin(&pin)).await {
        Ok(Ok(())) => Json(json!({"ok": true})).into_response(),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

struct ProbeTarget {
    saved_source_id: Option<String>,
    saved_version: Option<u64>,
    kind: SourceKind,
    base_url: String,
    api_key: Option<String>,
    model: String,
    agent_id: String,
    timeout_s: u64,
    max_tokens: u32,
}

fn resolve_probe_target(app: &App, body: &Value) -> Result<(ProbeTarget, bool), Response> {
    let source_id = body
        .get("source_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let has_draft_fields = body.get("base_url").is_some()
        || body.get("api_key").is_some()
        || body.get("type").is_some()
        || body.get("provider").is_some()
        || body.get("agent_id").is_some();
    let is_draft = source_id.is_none() || has_draft_fields;

    let saved = if let Some(sid) = source_id {
        match app.zalo.ai.get_source_snapshot(sid) {
            Some(snap) => Some(snap),
            None if !has_draft_fields => return Err(error(StatusCode::NOT_FOUND, "khong_tim_thay")),
            None => None,
        }
    } else {
        None
    };

    if !is_draft {
        let (src, key, version) =
            saved.ok_or_else(|| error(StatusCode::NOT_FOUND, "khong_tim_thay"))?;
        let model = body
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(src.model);
        let timeout_s = body
            .get("timeout_s")
            .and_then(Value::as_u64)
            .unwrap_or(src.timeout_s)
            .clamp(1, crate::ai::MAX_TIMEOUT_S);
        let max_tokens = body
            .get("max_tokens")
            .and_then(Value::as_u64)
            .map(|v| v.min(u64::from(crate::ai::MAX_TOKENS_CAP)) as u32)
            .unwrap_or(src.max_tokens);
        return Ok((
            ProbeTarget {
                saved_source_id: Some(src.id),
                saved_version: Some(version),
                kind: src.kind,
                base_url: src.base_url,
                api_key: key,
                model,
                agent_id: src.agent_id,
                timeout_s,
                max_tokens,
            },
            false,
        ));
    }

    let explicit_provider = match body.get("provider") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(
            normalize_provider(s)
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "ai_loai_khong_hop_le"))?,
        ),
        Some(_) => return Err(error(StatusCode::BAD_REQUEST, "ai_loai_khong_hop_le")),
    };

    let raw_type_opt = match body.get("type") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err(error(StatusCode::BAD_REQUEST, "ai_loai_khong_hop_le")),
    };

    let kind = match raw_type_opt {
        Some(raw) => SourceKind::parse(raw)
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "ai_loai_khong_hop_le"))?,
        None => explicit_provider
            .and_then(SourceKind::parse)
            .or_else(|| saved.as_ref().map(|(s, _, _)| s.kind))
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "ai_loai_khong_hop_le"))?,
    };
    if let Some(p) = explicit_provider
        && SourceKind::parse(p) != Some(kind)
    {
        return Err(error(StatusCode::BAD_REQUEST, "ai_loai_khong_hop_le"));
    }
    let provider: &str = if let Some(p) = explicit_provider {
        p
    } else if let Some(tp) = raw_type_opt.and_then(provider_from_raw_type) {
        tp
    } else {
        saved
            .as_ref()
            .map(|(s, _, _)| s.provider.as_str())
            .filter(|p| p.is_empty() || SourceKind::parse(p) == Some(kind))
            .unwrap_or("")
    };

    let raw_draft_url = body.get("base_url").and_then(Value::as_str);
    let (base_url, url_matches_saved) = match raw_draft_url {
        Some(raw) => {
            let trimmed = raw.trim();
            if kind == SourceKind::Ha
                && ((trimmed.is_empty() && ha::supervisor_token().is_some())
                    || ha::is_supervisor_url(trimmed))
            {
                let matches_saved = saved
                    .as_ref()
                    .is_some_and(|(s, _, _)| s.base_url == ha::SUPERVISOR_BASE);
                (ha::SUPERVISOR_BASE.to_owned(), matches_saved)
            } else if kind == SourceKind::Openai
                && trimmed.is_empty()
                && let Some(default_url) = default_base_url_for_provider(provider)
            {
                (default_url.to_owned(), false)
            } else {
                // Mượn khoá cũ chỉ khi `base_url` trong nháp trùng từng byte với bản đã lưu.
                let matches_saved = saved
                    .as_ref()
                    .is_some_and(|(s, _, _)| s.kind == kind && raw == s.base_url);
                (trimmed.trim_end_matches('/').to_owned(), matches_saved)
            }
        }
        None => match saved.as_ref() {
            Some((s, _, _)) => {
                if kind == SourceKind::Openai
                    && s.kind != kind
                    && let Some(default_url) = default_base_url_for_provider(provider)
                {
                    (default_url.to_owned(), false)
                } else {
                    (s.base_url.clone(), s.kind == kind)
                }
            }
            None => {
                if kind == SourceKind::Ha && ha::supervisor_token().is_some() {
                    (ha::SUPERVISOR_BASE.to_owned(), false)
                } else if kind == SourceKind::Openai
                    && let Some(default_url) = default_base_url_for_provider(provider)
                {
                    (default_url.to_owned(), false)
                } else {
                    return Err(error(StatusCode::BAD_REQUEST, "ai_url_khong_hop_le"));
                }
            }
        },
    };

    if kind == SourceKind::Ha
        && !ha::is_supervisor_url(&base_url)
        && app.zalo.ai.is_addon()
    {
        return Err(error(StatusCode::BAD_REQUEST, "ai_dich_bi_chan"));
    }

    let draft_key = body
        .get("api_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let api_key = if draft_key.is_some() {
        draft_key
    } else if url_matches_saved {
        saved.as_ref().and_then(|(_, k, _)| k.clone())
    } else {
        None
    };

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            saved
                .as_ref()
                .map(|(s, _, _)| s.model.clone())
                .unwrap_or_default()
        });

    let agent_id = if kind == SourceKind::Ha {
        let raw_agent = match body.get("agent_id").and_then(Value::as_str) {
            Some(s) => s,
            None => saved
                .as_ref()
                .map(|(s, _, _)| s.agent_id.as_str())
                .unwrap_or(""),
        };
        ha::validate_agent_id(raw_agent).map_err(|c| error(StatusCode::BAD_REQUEST, c))?
    } else {
        String::new()
    };

    let timeout_s = body
        .get("timeout_s")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| {
            saved
                .as_ref()
                .map(|(s, _, _)| s.timeout_s)
                .unwrap_or(crate::ai::DEFAULT_TIMEOUT_S)
        })
        .clamp(1, crate::ai::MAX_TIMEOUT_S);
    let max_tokens = body
        .get("max_tokens")
        .and_then(Value::as_u64)
        .map(|v| v.min(u64::from(crate::ai::MAX_TOKENS_CAP)) as u32)
        .unwrap_or_else(|| saved.as_ref().map(|(s, _, _)| s.max_tokens).unwrap_or(crate::ai::DEFAULT_MAX_TOKENS));

    Ok((
        ProbeTarget {
            saved_source_id: saved.map(|(s, _, _)| s.id),
            saved_version: None,
            kind,
            base_url,
            api_key,
            model,
            agent_id,
            timeout_s,
            max_tokens,
        },
        true,
    ))
}

fn test_error_response(err: &AiCallError, models: Vec<String>) -> Response {
    if err.code == "ai_dich_bi_chan" || err.code == "ai_url_khong_hop_le" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": err.code,
                "error_code": err.code,
                "step": "connect",
                "models": [],
            })),
        )
            .into_response();
    }
    let top_error = if err.action_done {
        "ha_thuc_thi_hanh_dong"
    } else {
        "nguon_ai_loi"
    };
    let mut obj = json!({
        "ok": false,
        "error": top_error,
        "error_code": err.code,
        "step": err.step,
        "models": models,
    });
    if err.auth_passed {
        if let Some(status) = err.http_status {
            obj["http_status"] = json!(status);
        }
        if let Some(lat) = err.latency_ms {
            obj["latency_ms"] = json!(lat);
        }
    }
    (StatusCode::BAD_GATEWAY, Json(obj)).into_response()
}

async fn persist_saved_resolved_base_url(
    app: &App,
    target: &ProbeTarget,
    resolved_base_url: &str,
) -> bool {
    let (Some(sid), Some(expected_version)) =
        (target.saved_source_id.as_ref(), target.saved_version)
    else {
        return false;
    };
    let ai = app.zalo.ai.clone();
    let sid = sid.clone();
    let expected_base_url = target.base_url.clone();
    let resolved = resolved_base_url.to_owned();
    tokio::task::spawn_blocking(move || {
        ai.update_resolved_base_url(&sid, expected_version, &expected_base_url, &resolved)
    })
    .await
    .unwrap_or(false)
}

pub(super) async fn list_models(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !app.zalo.ai.check_probe_limit(peer.ip()) {
        return error(StatusCode::TOO_MANY_REQUESTS, "qua_gioi_han");
    }
    let (target, is_draft) = match resolve_probe_target(&app, &body) {
        Ok(pair) => pair,
        Err(e) => return e,
    };
    if is_draft
        && let Err(e) = verify_confirm(&app, peer.ip(), body.get("confirm")).await
    {
        return e;
    }
    if target.kind == SourceKind::Ha {
        return Json(json!({"models": []})).into_response();
    }
    match openai::list_models(
        &target.base_url,
        target.api_key.as_deref(),
        app.zalo.ai.ralo_port(),
        target.timeout_s,
    )
    .await
    {
        Ok(res) => {
            let persisted = if !is_draft && res.resolved_base_url != target.base_url {
                Some(
                    persist_saved_resolved_base_url(&app, &target, &res.resolved_base_url).await,
                )
            } else {
                None
            };
            let mut resp = json!({
                "models": res.models,
                "resolved_base_url": res.resolved_base_url,
            });
            if let Some(flag) = persisted {
                resp["resolved_base_url_persisted"] = json!(flag);
            }
            Json(resp).into_response()
        }
        Err(err) if err.code == "ai_dich_bi_chan" || err.code == "ai_url_khong_hop_le" => {
            error(StatusCode::BAD_REQUEST, err.code)
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "nguon_ai_loi",
                "step": err.step,
                "detail": err.code,
            })),
        )
            .into_response(),
    }
}

pub(super) async fn test_source(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if !app.zalo.ai.check_probe_limit(peer.ip()) {
        return error(StatusCode::TOO_MANY_REQUESTS, "qua_gioi_han");
    }
    let (target, is_draft) = match resolve_probe_target(&app, &body) {
        Ok(pair) => pair,
        Err(e) => return e,
    };
    if is_draft
        && let Err(e) = verify_confirm(&app, peer.ip(), body.get("confirm")).await
    {
        return e;
    }

    let ralo_port = app.zalo.ai.ralo_port();
    match target.kind {
        SourceKind::Openai => {
            let models_res = match openai::list_models(
                &target.base_url,
                target.api_key.as_deref(),
                ralo_port,
                target.timeout_s,
            )
            .await
            {
                Ok(r) => r,
                Err(err) => return test_error_response(&err, Vec::new()),
            };
            // Chưa chọn model: chỉ tự dùng khi nguồn có ĐÚNG MỘT model. Nhiều model (vd Viettel: OCR, embedding, TTS… lẫn
            // chat) mà lấy model đầu danh sách thì có thể thử nhầm model không phải chat ⇒ «phản hồi rỗng» khó hiểu (19/12).
            let model_to_test = if !target.model.is_empty() {
                target.model.clone()
            } else if models_res.models.len() == 1 {
                models_res.models[0].clone()
            } else {
                String::new()
            };
            if model_to_test.is_empty() {
                let err = AiCallError::at(
                    "models",
                    "chua_chon_model",
                    true,
                    Some(models_res.http_status),
                    Some(models_res.latency_ms),
                );
                return test_error_response(&err, models_res.models);
            }
            match openai::chat(
                &models_res.resolved_base_url,
                target.api_key.as_deref(),
                &model_to_test,
                "Reply OK.",
                "ping",
                target.max_tokens,
                ralo_port,
                target.timeout_s,
            )
            .await
            {
                Ok(chat_res) => {
                    let persisted = if !is_draft && models_res.resolved_base_url != target.base_url {
                        Some(
                            persist_saved_resolved_base_url(
                                &app,
                                &target,
                                &models_res.resolved_base_url,
                            )
                            .await,
                        )
                    } else {
                        None
                    };
                    let mut resp = json!({
                        "ok": true,
                        "step": "chat",
                        "error_code": "",
                        "models": models_res.models,
                        "http_status": chat_res.http_status,
                        "latency_ms": chat_res.latency_ms,
                        "resolved_base_url": models_res.resolved_base_url,
                    });
                    if let Some(flag) = persisted {
                        resp["resolved_base_url_persisted"] = json!(flag);
                    }
                    Json(resp).into_response()
                }
                Err(err) => test_error_response(&err, models_res.models),
            }
        }
        SourceKind::Ha => {
            if let Err(err) = ha::check_api(
                &target.base_url,
                target.api_key.as_deref(),
                ralo_port,
                target.timeout_s,
            )
            .await
            {
                return test_error_response(&err, Vec::new());
            }
            match ha::process(
                &target.base_url,
                target.api_key.as_deref(),
                &target.agent_id,
                "ping",
                None,
                ralo_port,
                target.timeout_s,
            )
            .await
            {
                Ok(chat_res) => Json(json!({
                    "ok": true,
                    "step": "chat",
                    "error_code": "",
                    "models": [],
                    "http_status": chat_res.http_status,
                    "latency_ms": chat_res.latency_ms,
                }))
                .into_response(),
                Err(err) => {
                    if err.action_done
                        && let Some(ref sid) = target.saved_source_id
                    {
                        let ai = app.zalo.ai.clone();
                        let sid = sid.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            ai.disable_source_for_action_done(&sid);
                        })
                        .await;
                    }
                    test_error_response(&err, Vec::new())
                }
            }
        }
    }
}

pub(super) async fn suggest(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if !app.zalo.is_logged_in() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    }
    let body = match read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };

    let Some(thread_id) = body
        .get("thread_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
    else {
        return error(StatusCode::BAD_REQUEST, "thread_id_khong_hop_le");
    };
    let thread_type = body
        .get("thread_type")
        .and_then(Value::as_str)
        .unwrap_or("user");
    if !matches!(thread_type, "user" | "group") {
        return error(StatusCode::BAD_REQUEST, "thread_type_khong_hop_le");
    }
    let action = body
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("reply");
    if !matches!(action, "reply" | "summarize" | "translate") {
        return error(StatusCode::BAD_REQUEST, "action_khong_hop_le");
    }
    let count: usize = body
        .get("count")
        .and_then(Value::as_u64)
        .unwrap_or(15)
        .clamp(1, MAX_CONTEXT_MESSAGES as u64) as usize;
    let instruction = body
        .get("instruction")
        .and_then(Value::as_str)
        .unwrap_or("");
    let target_text = body.get("target_text").and_then(Value::as_str);
    let target_lang = body.get("target_lang").and_then(Value::as_str);
    let source_id = body.get("source_id").and_then(Value::as_str);

    let _permit = match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        app.zalo.ai.suggest_slots.clone().acquire_owned(),
    )
    .await
    {
        Ok(Ok(permit)) => permit,
        _ => return error(StatusCode::TOO_MANY_REQUESTS, "qua_gioi_han"),
    };

    let (src, secret) = match app.zalo.ai.resolve_default_source(source_id) {
        Ok(pair) => pair,
        Err(code @ "khong_tim_thay") => return error(StatusCode::NOT_FOUND, code),
        Err(code) => return error(StatusCode::BAD_REQUEST, code),
    };
    if src.state == "disabled" {
        return error(StatusCode::BAD_REQUEST, "nguon_ai_da_tat");
    }
    if src.kind == SourceKind::Openai && src.model.trim().is_empty() {
        return error(StatusCode::BAD_REQUEST, "chua_chon_model");
    }

    let Some(uid) = app.zalo.active_uid() else {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    };
    let aliases = if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let id_kind = if thread_type == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let mut list = app.zalo.mobile.id_map().alias_ids(id_kind, thread_id);
        if list.is_empty() {
            list.push(thread_id.to_owned());
        }
        Some(list)
    } else {
        None
    };
    let tt = thread_type.to_owned();
    let tid = thread_id.to_owned();
    let existing_store = app.zalo.local_ingress().map(|r| r.store.clone());
    let dir = app.zalo.dir.clone();
    let history_res = tokio::task::spawn_blocking(move || -> Result<(Vec<Value>, bool), ()> {
        let store = match existing_store {
            Some(s) => s,
            None => Arc::new(crate::store::Store::open(&dir, &uid).map_err(|_| ())?),
        };
        if let Some(aliases) = aliases {
            store.history_many(&tt, &aliases, count, 0, None).map_err(|_| ())
        } else {
            store.history(&tt, &tid, count, 0, None).map_err(|_| ())
        }
    })
    .await;
    let (msgs, _) = match history_res {
        Ok(Ok(pair)) => pair,
        _ => return error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    };

    let items: Vec<UntrustedMessage> = msgs
        .iter()
        .filter(|m| m["recalled"] != true)
        .filter_map(|m| {
            let raw_text = m["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    m["content"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })?;
            let is_self = m["is_self"].as_bool().unwrap_or(false);
            let tu = if is_self {
                "Tôi".to_owned()
            } else {
                m["sender_name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        m["sender_id"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or("Khách")
                    .to_owned()
            };
            Some(UntrustedMessage {
                tu,
                noi_dung: raw_text.to_owned(),
            })
        })
        .collect();

    if items.is_empty()
        && !(action == "translate" && target_text.is_some_and(|s| !s.trim().is_empty()))
    {
        return error(StatusCode::BAD_REQUEST, "khong_co_tin_nhan");
    }

    let (system, user) = build_suggest_prompts(&items, instruction, action, target_lang, target_text);
    let ralo_port = app.zalo.ai.ralo_port();
    let res = match src.kind {
        SourceKind::Openai => {
            openai::chat(
                &src.base_url,
                secret.as_deref(),
                &src.model,
                &system,
                &user,
                src.max_tokens,
                ralo_port,
                src.timeout_s,
            )
            .await
        }
        SourceKind::Ha => {
            let prompt = build_ha_prompt(&system, &user);
            ha::process(
                &src.base_url,
                secret.as_deref(),
                &src.agent_id,
                &prompt,
                None,
                ralo_port,
                src.timeout_s,
            )
            .await
        }
    };

    match res {
        Ok(reply) => Json(json!({
            "text": reply.text,
            "model": reply.model,
            "latency_ms": reply.latency_ms,
            "source_id": src.id,
        }))
        .into_response(),
        Err(err) => {
            if err.action_done {
                let ai = app.zalo.ai.clone();
                let sid = src.id.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    ai.disable_source_for_action_done(&sid);
                })
                .await;
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({
                        "error": "ha_thuc_thi_hanh_dong",
                        "step": err.step,
                    })),
                )
                    .into_response();
            }
            let status = if err.code == "ai_dich_bi_chan" {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::BAD_GATEWAY
            };
            (
                status,
                Json(json!({
                    "error": "nguon_ai_loi",
                    "step": err.step,
                    "detail": err.code,
                })),
            )
                .into_response()
        }
    }
}
