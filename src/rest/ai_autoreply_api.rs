//! REST API cho AI tự trả lời nối đất (`/api/ai/autoreply*`) và Kho dữ liệu theo phạm trù (`/api/ai/kb/*`).
use std::{net::SocketAddr, sync::Arc};
use axum::{
    Json,
    extract::{ConnectInfo, Path, Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use crate::ai::{
    autoreply::{AutoReplyConfig, IncomingMessage},
    kb::{Category, CategorySourceInput, KbSourceConfig, KbSourceKind, KbStore},
};
use super::{App, authenticated, error};

pub(super) async fn get_config(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let mut cfg = app.zalo.autoreply.get_config();
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        crate::ai::autoreply::canonicalize_config_rules(&mut cfg, &app.zalo.mobile.id_map());
    }
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "config": cfg }))).into_response()
}

pub(super) async fn put_config(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }

    let mut cfg_val = body
        .get("config")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| body.clone());
    if let Some(obj) = cfg_val.as_object_mut() {
        obj.remove("confirm");
        obj.remove("account");
    }
    let mut next: AutoReplyConfig = match serde_json::from_value(cfg_val) {
        Ok(c) => c,
        Err(_) => return error(StatusCode::BAD_REQUEST, "cau_hinh_khong_hop_le"),
    };
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        crate::ai::autoreply::canonicalize_config_rules(&mut next, &app.zalo.mobile.id_map());
    }

    let svc = app.zalo.autoreply.clone();
    let ai = app.zalo.ai.clone();
    match tokio::task::spawn_blocking(move || svc.save_config(&ai, next)).await {
        Ok(Ok(saved)) => Json(json!({ "ok": true, "config": saved })).into_response(),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn list_logs(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let limit = super::receive::query(&uri)
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    let mut logs = app.zalo.autoreply.list_logs(limit);
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let id_map = app.zalo.mobile.id_map();
        for entry in &mut logs {
            let kind = if entry.thread_type == "group" {
                crate::mobile::id_map::IdKind::Group
            } else {
                crate::mobile::id_map::IdKind::User
            };
            entry.thread_id = id_map.canonical_id(kind, &entry.thread_id);
            entry.sender_id =
                id_map.canonical_id(crate::mobile::id_map::IdKind::User, &entry.sender_id);
        }
    }
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "logs": logs }))).into_response()
}

pub(super) async fn clear_logs(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }
    let svc = app.zalo.autoreply.clone();
    match tokio::task::spawn_blocking(move || svc.clear_logs()).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(code)) => error(StatusCode::INTERNAL_SERVER_ERROR, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn test_autoreply(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }

    let call_ai = body
        .get("call_ai")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if call_ai && !app.zalo.ai.check_probe_limit(peer.ip()) {
        return error(StatusCode::TOO_MANY_REQUESTS, "qua_gioi_han");
    }

    let group_hint = body
        .get("group_kind")
        .or_else(|| body.get("group"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let thread_type = body
        .get("thread_type")
        .and_then(Value::as_str)
        .unwrap_or(match group_hint {
            "group" | "nhom" => "group",
            _ => "user",
        })
        .to_owned();
    if !matches!(thread_type.as_str(), "user" | "group") {
        return error(StatusCode::BAD_REQUEST, "thread_type_khong_hop_le");
    }

    let target_id = body
        .get("target_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let thread_id = body
        .get("thread_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if target_id.is_empty() {
            "test-thread"
        } else {
            target_id
        })
        .to_owned();
    let sender_id = body
        .get("sender_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if target_id.is_empty() {
            &thread_id
        } else {
            target_id
        })
        .to_owned();
    let contact_status = body
        .get("contact_status")
        .and_then(Value::as_str)
        .unwrap_or(match group_hint {
            "friend" | "danh_ba" | "nguoi_cu_the" => "friend",
            _ => "stranger",
        })
        .to_owned();
    let is_stranger = body
        .get("is_stranger")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| contact_status == "stranger");

    let (thread_id, sender_id) = if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let id_map = app.zalo.mobile.id_map();
        let kind = if thread_type == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        (
            id_map.canonical_id(kind, &thread_id),
            id_map.canonical_id(crate::mobile::id_map::IdKind::User, &sender_id),
        )
    } else {
        (thread_id, sender_id)
    };

    let incoming = IncomingMessage {
        account_id: app.zalo.active_uid().unwrap_or_default(),
        thread_type,
        thread_id,
        sender_id,
        sender_name: body
            .get("sender_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned(),
        message_id: body
            .get("message_id")
            .and_then(Value::as_str)
            .unwrap_or("dry-run")
            .trim()
            .to_owned(),
        kind: body
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("text")
            .to_owned(),
        text: body
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        is_self: body.get("is_self").and_then(Value::as_bool).unwrap_or(false),
        is_stranger,
        contact_status,
        is_bot: body.get("is_bot").and_then(Value::as_bool).unwrap_or(false),
        is_oa: body.get("is_oa").and_then(Value::as_bool).unwrap_or(false),
        tre_giay: body.get("tre_giay").and_then(Value::as_u64).unwrap_or(0),
        tu_hang_cho: body
            .get("tu_hang_cho")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };

    let res = app
        .zalo
        .autoreply
        .dry_run(&app.zalo.ai, &incoming, call_ai)
        .await;
    if res.error == Some("ai_dich_bi_chan") {
        return error(StatusCode::BAD_REQUEST, "ai_dich_bi_chan");
    }

    let grounded = res.retrieval.as_ref().is_some_and(|r| r.grounded);
    let confidence = res.retrieval.as_ref().map_or(0.0_f64, |r| r.confidence);
    let routed_category_id = res
        .retrieval
        .as_ref()
        .and_then(|r| r.routed_category_id.clone());
    let routed_category_label = res
        .retrieval
        .as_ref()
        .and_then(|r| r.routed_category_label.clone());
    let snippets = res
        .retrieval
        .as_ref()
        .map(|r| r.chunks.clone())
        .unwrap_or_default();
    let reason = res
        .skip_reason
        .or_else(|| {
            if res.dung_cong_cu {
                None
            } else {
                res.retrieval.as_ref().map(|r| r.reason)
            }
        })
        .unwrap_or("");

    Json(json!({
        "matched": res.matched,
        "group_kind": res.group_kind,
        "mode": res.mode,
        "public_only": res.public_only,
        "skip_reason": res.skip_reason,
        "ai_source_id": res.ai_source_id,
        "grounded": grounded,
        "confidence": confidence,
        "routed_category_id": routed_category_id,
        "routed_category_label": routed_category_label,
        "snippets": snippets,
        "retrieval": res.retrieval,
        "reason": reason,
        "system_prompt": res.system_prompt,
        "user_prompt": res.user_prompt,
        "reply_text": res.reply_text,
        "reply_preview": res.reply_text,
        "would_send": res.would_send,
        "outcome": res.outcome,
        "error": res.error,
        "http_status": res.http_status,
        "latency_ms": res.latency_ms,
        "dung_kb": res.dung_kb,
        "dung_cong_cu": res.dung_cong_cu,
        "tools_used": res.tools_used,
        "tool_rounds": res.tool_rounds,
        "chi_noi_dung": res.chi_noi_dung,
        "kiem_can_cu": res.kiem_can_cu,
    }))
    .into_response()
}

pub(super) async fn test_mcp_server(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }
    if !app.zalo.ai.check_probe_limit(peer.ip()) {
        return error(StatusCode::TOO_MANY_REQUESTS, "qua_gioi_han");
    }

    let server_id = body
        .get("id")
        .or_else(|| body.get("server_id"))
        .and_then(Value::as_str);
    let draft_url = body
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let draft_token = body
        .get("auth_token")
        .or_else(|| body.get("token"))
        .or_else(|| body.get("api_key"))
        .and_then(Value::as_str);
    let draft_allow_private = body.get("allow_private").and_then(Value::as_bool);
    let draft_timeout_s = body.get("timeout_s").and_then(Value::as_u64);

    let (url, auth_token, allow_private, timeout_s) = match app
        .zalo
        .autoreply
        .resolve_mcp_server_for_test(
            server_id,
            draft_url,
            draft_token,
            draft_allow_private,
            draft_timeout_s,
        ) {
        Ok(v) => v,
        Err(code) => return error(StatusCode::BAD_REQUEST, code),
    };

    let ralo_port = app.zalo.ai.ralo_port();
    if let Err(code) = crate::net_guard::validate_mcp_url(url.trim(), ralo_port, allow_private) {
        return error(StatusCode::BAD_REQUEST, code);
    }

    match crate::ai::mcp::list_tools(&url, auth_token.as_deref(), allow_private, ralo_port, timeout_s)
        .await
    {
        Ok(tools) => {
            let list: Vec<Value> = tools
                .into_iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                    })
                })
                .collect();
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({ "ok": true, "tools": list })),
            )
                .into_response()
        }
        Err(err) => {
            if matches!(
                err.code,
                "ai_dich_bi_chan" | "ai_url_khong_hop_le" | "ai_chuyen_huong_bi_chan"
            ) {
                error(StatusCode::BAD_REQUEST, err.code)
            } else {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({
                        "error": err.code,
                        "http_status": err.http_status,
                    })),
                )
                    .into_response()
            }
        }
    }
}

fn category_json(kb: &KbStore, c: &Category) -> Value {
    let (doc_count, total_bytes) = kb.category_stats(&c.id);
    let (has_auth, auth_hint) = kb.auth_summary(&c.id);
    let (adapter_ready, adapter_note) = kb.adapter_status(c.source_type);
    json!({
        "id": c.id,
        "label": c.label,
        "cong_khai": c.cong_khai,
        "description": c.description,
        "source_type": c.source_type.as_str(),
        "source_config": c.source_config,
        "has_auth": has_auth,
        "auth_hint": auth_hint,
        "adapter_ready": adapter_ready,
        "adapter_note": adapter_note,
        "online_status": if c.source_type == KbSourceKind::Online { json!(kb.online_status(&c.id).unwrap_or_default()) } else { Value::Null },
        "created_at": c.created_at,
        "updated_at": c.updated_at,
        "doc_count": doc_count,
        "total_bytes": total_bytes,
    })
}

fn parse_source_input(body: &Value) -> Result<Option<CategorySourceInput>, &'static str> {
    let has_source_type = body.get("source_type").is_some_and(|v| !v.is_null());
    let has_source_config = body.get("source_config").is_some_and(|v| !v.is_null());
    let has_auth_token = body.get("auth_token").is_some_and(|v| !v.is_null());
    let has_clear_auth = body.get("clear_auth").is_some_and(|v| !v.is_null());
    if !has_source_type && !has_source_config && !has_auth_token && !has_clear_auth {
        return Ok(None);
    }

    let source_type = if let Some(st_val) = body.get("source_type").filter(|v| !v.is_null()) {
        let Some(raw) = st_val.as_str() else {
            return Err("loai_nguon_khong_hop_le");
        };
        let Some(kind) = KbSourceKind::parse(raw) else {
            return Err("loai_nguon_khong_hop_le");
        };
        Some(kind)
    } else {
        None
    };

    let auth_token = body
        .get("auth_token")
        .and_then(Value::as_str)
        .or_else(|| {
            body.get("source_config")
                .and_then(|v| v.get("auth_token"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned);

    let clear_auth = body
        .get("clear_auth")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let source_config = if let Some(cfg_val) = body.get("source_config").filter(|v| !v.is_null()) {
        let Some(mut obj) = cfg_val.as_object().cloned() else {
            return Err("cau_hinh_nguon_khong_hop_le");
        };
        obj.remove("auth_token");
        let parsed: KbSourceConfig = serde_json::from_value(Value::Object(obj))
            .map_err(|_| "cau_hinh_nguon_khong_hop_le")?;
        Some(parsed)
    } else {
        None
    };

    Ok(Some(CategorySourceInput {
        source_type,
        source_config,
        auth_token,
        clear_auth,
    }))
}

pub(super) async fn list_categories(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let kb = app.zalo.autoreply.kb();
    let cats = kb.list_categories();
    let items: Vec<Value> = cats.iter().map(|c| category_json(&kb, c)).collect();
    ([(header::CACHE_CONTROL, "no-store")], Json(json!({ "categories": items }))).into_response()
}

pub(super) async fn create_category(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }

    let label = body
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cong_khai = body
        .get("cong_khai")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let description = body
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let requested_id = body.get("id").and_then(Value::as_str).map(str::to_owned);
    let source = match parse_source_input(&body) {
        Ok(s) => s.unwrap_or_default(),
        Err(code) => return error(StatusCode::BAD_REQUEST, code),
    };

    let ralo_port = app.zalo.ai.ralo_port();
    let svc = app.zalo.autoreply.clone();
    match tokio::task::spawn_blocking(move || {
        let kb = svc.kb();
        let cat = kb.create_category_with_source(
            &label,
            cong_khai,
            &description,
            requested_id.as_deref(),
            source,
            ralo_port,
        )?;
        Ok::<_, &'static str>(category_json(&kb, &cat))
    })
    .await
    {
        Ok(Ok(cat_val)) => Json(json!({ "ok": true, "category": cat_val })).into_response(),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn update_category(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, false).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }

    let label = body.get("label").and_then(Value::as_str).map(str::to_owned);
    let cong_khai = body.get("cong_khai").and_then(Value::as_bool);
    let description = body
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let source = match parse_source_input(&body) {
        Ok(s) => s,
        Err(code) => return error(StatusCode::BAD_REQUEST, code),
    };

    let ralo_port = app.zalo.ai.ralo_port();
    let svc = app.zalo.autoreply.clone();
    let id_clone = id.clone();
    match tokio::task::spawn_blocking(move || {
        let kb = svc.kb();
        let updated = kb.update_category_with_source(
            &id_clone,
            label.as_deref(),
            cong_khai,
            description.as_deref(),
            source,
            ralo_port,
        )?;
        if !updated.cong_khai {
            svc.prune_private_from_stranger(&id_clone);
        }
        Ok::<_, &'static str>(category_json(&kb, &updated))
    })
    .await
    {
        Ok(Ok(cat_val)) => Json(json!({ "ok": true, "category": cat_val })).into_response(),
        Ok(Err(code @ "khong_tim_thay")) => error(StatusCode::NOT_FOUND, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn delete_category(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }

    let svc = app.zalo.autoreply.clone();
    let id_clone = id.clone();
    match tokio::task::spawn_blocking(move || {
        svc.kb().delete_category(&id_clone)?;
        svc.prune_category(&id_clone);
        Ok::<_, &'static str>(())
    })
    .await
    {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(code @ "khong_tim_thay")) => error(StatusCode::NOT_FOUND, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn list_docs(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(cat_id): Path<String>,
    uri: Uri,
) -> Response {
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let q = super::receive::query(&uri);
    let want_preview = q
        .get("preview")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let limit = q
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(3_usize)
        .clamp(1_usize, 20_usize);
    let svc = app.zalo.autoreply.clone();
    match tokio::task::spawn_blocking(move || {
        let kb = svc.kb();
        let mut docs = kb.list_docs(&cat_id)?;
        if !want_preview {
            return Ok::<_, &'static str>(json!({ "docs": docs }));
        }
        docs.truncate(limit);
        let preview_docs: Vec<Value> = docs
            .into_iter()
            .map(|d| {
                let preview = kb
                    .read_doc_preview(&cat_id, &d.id, 400_usize)
                    .unwrap_or_default();
                let mut val = serde_json::to_value(&d).unwrap_or_else(|_| json!({}));
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("preview".to_owned(), Value::String(preview));
                }
                val
            })
            .collect();
        Ok(json!({ "docs": preview_docs }))
    })
    .await
    {
        Ok(Ok(payload)) => ([(header::CACHE_CONTROL, "no-store")], Json(payload)).into_response(),
        Ok(Err(code @ "khong_tim_thay")) => error(StatusCode::NOT_FOUND, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn sync_online_category(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(cat_id): Path<String>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }

    let kb = app.zalo.autoreply.kb().clone();
    let Some(cat) = kb.get_category(&cat_id) else {
        return error(StatusCode::NOT_FOUND, "khong_tim_thay");
    };
    if cat.source_type != KbSourceKind::Online {
        return error(StatusCode::BAD_REQUEST, "nguon_khong_ho_tro_dong_bo");
    }

    let ralo_port = app.zalo.ai.ralo_port();
    if let Err(code) = crate::net_guard::validate_online_url(
        cat.source_config.online_url.trim(),
        ralo_port,
        false,
    ) {
        return error(StatusCode::BAD_REQUEST, code);
    }
    if kb.online_status(&cat_id).is_some_and(|s| s.syncing) {
        return error(StatusCode::CONFLICT, "dang_dong_bo");
    }

    let (tx, rx) =
        tokio::sync::oneshot::channel::<Result<crate::ai::kb::OnlineSyncStatus, &'static str>>();
    let kb_c = Arc::clone(&kb);
    let cat_id_c = cat_id.clone();
    tokio::spawn(async move {
        let res = crate::ai::online_sync::sync_online_category(
            kb_c,
            &cat_id_c,
            ralo_port,
            crate::ai::online_sync::OnlineSyncOptions::production(),
        )
        .await;
        let _ = tx.send(res);
    });

    match tokio::time::timeout(std::time::Duration::from_secs(15_u64), rx).await {
        Ok(Ok(Ok(status))) => {
            let updated_cat = kb.get_category(&cat_id);
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({
                    "ok": true,
                    "syncing": false,
                    "status": status,
                    "category": updated_cat.as_ref().map(|c| category_json(&kb, c)),
                })),
            )
                .into_response()
        }
        Ok(Ok(Err(code))) => match code {
            "dang_dong_bo" => error(StatusCode::CONFLICT, code),
            "khong_tim_thay" => error(StatusCode::NOT_FOUND, code),
            "ai_dich_bi_chan" | "ai_url_khong_hop_le" | "nguon_khong_ho_tro_dong_bo" => {
                error(StatusCode::BAD_REQUEST, code)
            }
            _ => (StatusCode::BAD_GATEWAY, Json(json!({ "error": code }))).into_response(),
        },
        Ok(Err(_)) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
        Err(_elapsed) => {
            let latest_cat = kb.get_category(&cat_id);
            let status = kb.online_status(&cat_id).unwrap_or_default();
            let syncing = status.syncing;
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({
                    "ok": true,
                    "syncing": syncing,
                    "status": status,
                    "category": category_json(&kb, latest_cat.as_ref().unwrap_or(&cat)),
                })),
            )
                .into_response()
        }
    }
}

pub(super) async fn upload_doc(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(cat_id): Path<String>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }

    let is_multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.as_bytes()
                .get(..10)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"multipart/"))
        });

    let (filename, bytes): (String, Vec<u8>) = if is_multipart {
        const MAX_MULTIPART_KB_BYTES: u64 = 512_u64 * 1024_u64;
        if request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .is_some_and(|len| len > MAX_MULTIPART_KB_BYTES)
        {
            return error(StatusCode::PAYLOAD_TOO_LARGE, "tai_lieu_qua_lon");
        }
        let query_acc = super::account_registry::query_account(request.uri());
        let attachment = match super::attachment::read(request).await {
            Ok(a) => a,
            Err(e) => return e,
        };
        if let Some(field_acc) = attachment.fields.get("account") {
            let selected_uid = app.zalo.active_uid().or_else(|| {
                let uid = app.accounts.lock().unwrap().selected_uid();
                if uid.is_empty() { None } else { Some(uid) }
            });
            if query_acc.as_deref().is_some_and(|q| q != field_acc)
                || (query_acc.is_none() && selected_uid.as_deref() != Some(field_acc.as_str()))
            {
                return error(StatusCode::BAD_REQUEST, "account_khong_khop");
            }
        }
        let confirm_val = attachment
            .fields
            .get("confirm")
            .map(|s| Value::String(s.clone()));
        if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), confirm_val.as_ref()).await {
            return e;
        }
        let Some(file) = attachment.files.get("file") else {
            return error(StatusCode::BAD_REQUEST, "thieu_file");
        };
        (file.filename.clone(), file.data.clone())
    } else {
        let body = match super::ai_api::read_json_object(request, false).await {
            Ok(v) => v,
            Err(e) => return e,
        };
        if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
            return e;
        }
        let filename = body
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let Some(content) = body
            .get("content")
            .or_else(|| body.get("text"))
            .and_then(Value::as_str)
        else {
            return error(StatusCode::BAD_REQUEST, "tai_lieu_rong");
        };
        (filename, content.as_bytes().to_vec())
    };

    let svc = app.zalo.autoreply.clone();
    match tokio::task::spawn_blocking(move || svc.kb().add_doc(&cat_id, &filename, &bytes)).await {
        Ok(Ok(doc)) => Json(json!({ "ok": true, "doc": doc })).into_response(),
        Ok(Err(code @ "khong_tim_thay")) => error(StatusCode::NOT_FOUND, code),
        Ok(Err(code @ "tai_lieu_qua_lon")) => error(StatusCode::PAYLOAD_TOO_LARGE, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}

pub(super) async fn delete_doc(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((cat_id, doc_id)): Path<(String, String)>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match super::ai_api::read_json_object(request, true).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = super::ai_api::verify_confirm(&app, peer.ip(), body.get("confirm")).await {
        return e;
    }

    let svc = app.zalo.autoreply.clone();
    match tokio::task::spawn_blocking(move || svc.kb().delete_doc(&cat_id, &doc_id)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(code @ "khong_tim_thay")) => error(StatusCode::NOT_FOUND, code),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "loi_noi_bo"),
    }
}
