//! Trung tâm thông báo (`GET /api/notifications`, `POST /api/notifications/read`).
use std::sync::Arc;

use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{App, error};

const VALID_KINDS: [&str; 5] = ["all", "mention", "missed_call", "friend_request", "sync_error"];
const CANDIDATE_SCAN_LIMIT: usize = 300;
const DEFAULT_LIST_LIMIT: usize = 50;
const MAX_LIST_LIMIT: usize = 200;

fn valid_kind(kind: &str) -> bool {
    VALID_KINDS.contains(&kind)
}

fn truncate_clean(s: &str, max_chars: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn redact_text(s: &str) -> String {
    let mut parts = Vec::new();
    for word in s.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            parts.push(crate::webhooks::redact_url(word));
        } else if lower.contains("zpw_sek=")
            || lower.contains("cookie=")
            || lower.contains("token=")
            || lower.contains("password=")
            || lower.contains("authorization:")
        {
            parts.push("[đã ẩn]".to_owned());
        } else {
            parts.push(word.to_owned());
        }
    }
    truncate_clean(&parts.join(" "), 180)
}

fn normalize_ts(v: &Value, fallback: f64) -> f64 {
    let Some(raw) = v.as_f64().or_else(|| v.as_i64().map(|n| n as f64)) else {
        return fallback;
    };
    if !raw.is_finite() || raw <= 0.0 {
        return fallback;
    }
    if raw > 1e12 { raw / 1000.0 } else { raw }
}

fn canonicalize_thread_id(
    id_map: Option<&crate::mobile::id_map::IdMapStore>,
    thread_type: &str,
    raw_id: &str,
) -> String {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match id_map {
        Some(map) => {
            let kind = if thread_type == "group" {
                crate::mobile::id_map::IdKind::Group
            } else {
                crate::mobile::id_map::IdKind::User
            };
            map.canonical_id(kind, trimmed)
        }
        None => trimmed.to_owned(),
    }
}

fn resolve_sender(
    msg: &Value,
    book: &crate::zalo::contacts::ContactBook,
    id_map: Option<&crate::mobile::id_map::IdMapStore>,
) -> String {
    let raw_sender_id = msg["sender_id"].as_str().unwrap_or("");
    let sender_id = match id_map {
        Some(map) if !raw_sender_id.trim().is_empty() => {
            map.canonical_id(crate::mobile::id_map::IdKind::User, raw_sender_id)
        }
        _ => raw_sender_id.to_owned(),
    };
    let raw_name = msg["sender_name"].as_str().unwrap_or("").trim();
    if crate::zalo::contacts::is_valid_display_name(raw_name, raw_sender_id)
        && crate::zalo::contacts::is_valid_display_name(raw_name, &sender_id)
    {
        return raw_name.to_owned();
    }
    if let Some(name) = book
        .name("user", &sender_id)
        .or_else(|| book.name("user", raw_sender_id))
    {
        return name;
    }
    if !sender_id.is_empty() {
        sender_id
    } else {
        "Ai đó".to_owned()
    }
}

fn sync_notifications(
    store: &crate::store::Store,
    uid: &str,
    book: &crate::zalo::contacts::ContactBook,
    id_map: Option<&crate::mobile::id_map::IdMapStore>,
    calls_snapshot: &Value,
    receive_status: &Value,
    health_summary: &Value,
    deliveries: &[Value],
    is_mobile: bool,
    now: f64,
) -> Result<(), crate::store::Error> {
    let mut batch: Vec<(String, String, String, String, String, String, String, f64)> = Vec::new();
    let candidates = store.scan_recent_notification_candidates(CANDIDATE_SCAN_LIMIT)?;
    for (thread_type, raw_thread_id, dedup_key, msg) in candidates {
        if msg["is_self"] == true || msg["recalled"] == true {
            continue;
        }
        let thread_id = canonicalize_thread_id(id_map, &thread_type, &raw_thread_id);
        let msg_id = crate::store::first(&msg, &["id", "client_id", "global_msg_id"]);
        let dedup_key = if dedup_key.is_empty() {
            crate::store::dedup_key(&msg)
        } else {
            dedup_key
        };
        let ts = normalize_ts(&msg["time"], now);
        let sender = resolve_sender(&msg, book, id_map);
        let thread_title = book
            .name(&thread_type, &thread_id)
            .or_else(|| book.name(&thread_type, &raw_thread_id))
            .unwrap_or_else(|| thread_id.clone());

        if msg["call_record"]["missed"] == true {
            let call_id = msg["call_record"]["call_id"].as_str().unwrap_or("").trim();
            let notif_id = if !call_id.is_empty() {
                format!("missed_call:{call_id}")
            } else {
                format!("missed_call:{thread_type}:{thread_id}:{dedup_key}")
            };
            let title = format!("Cuộc gọi nhỡ từ {sender}");
            let body = truncate_clean(msg["text"].as_str().unwrap_or("Cuộc gọi nhỡ"), 160);
            batch.push((
                notif_id,
                "missed_call".to_owned(),
                title,
                if body.is_empty() {
                    "Cuộc gọi nhỡ".to_owned()
                } else {
                    body
                },
                thread_type,
                thread_id,
                msg_id,
                ts,
            ));
            continue;
        }

        if crate::ingress::is_friend_request_message(&msg) {
            let notif_id = format!("friend_request:{thread_type}:{thread_id}:{dedup_key}");
            let title = format!("Lời mời kết bạn từ {sender}");
            let body = truncate_clean(msg["text"].as_str().unwrap_or(""), 160);
            batch.push((
                notif_id,
                "friend_request".to_owned(),
                title,
                if body.is_empty() {
                    "Bạn có lời mời kết bạn mới".to_owned()
                } else {
                    body
                },
                thread_type,
                thread_id,
                msg_id,
                ts,
            ));
            continue;
        }

        if thread_type == "group" && crate::ingress::message_mentions_uid(&msg, uid) {
            let notif_id = format!("mention:{thread_type}:{thread_id}:{dedup_key}");
            let title = format!("{sender} đã nhắc bạn trong {thread_title}");
            let body = truncate_clean(msg["text"].as_str().unwrap_or(""), 160);
            batch.push((
                notif_id,
                "mention".to_owned(),
                title,
                body,
                thread_type,
                thread_id,
                msg_id,
                ts,
            ));
        }
    }

    if let Some(calls) = calls_snapshot.get("calls").and_then(Value::as_array) {
        for call in calls {
            if call["direction"].as_str() != Some("in") {
                continue;
            }
            if !matches!(call["status"].as_str(), Some("ended" | "error")) {
                continue;
            }
            if !call["answered_at"].is_null() {
                continue;
            }
            let call_id = call["call_id"].as_str().unwrap_or("").trim();
            if call_id.is_empty() {
                continue;
            }
            let raw_thread_id = call["thread_id"].as_str().unwrap_or("");
            let thread_type = call["type"].as_str().filter(|s| !s.is_empty()).unwrap_or("user");
            let thread_id = canonicalize_thread_id(id_map, thread_type, raw_thread_id);
            let peer = call["peer"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(if thread_id.is_empty() { "Không rõ" } else { &thread_id });
            let detail = call["detail"].as_str().unwrap_or("").trim();
            let ts = call["ended_at"]
                .as_f64()
                .or_else(|| call["started_at"].as_f64())
                .filter(|t| t.is_finite() && *t > 0.0)
                .unwrap_or(now);
            let notif_id = format!("missed_call:{call_id}");
            let title = format!("Cuộc gọi nhỡ từ {peer}");
            let body = if detail.is_empty() {
                "Cuộc gọi nhỡ".to_owned()
            } else {
                format!("Cuộc gọi nhỡ ({})", truncate_clean(detail, 80))
            };
            batch.push((
                notif_id,
                "missed_call".to_owned(),
                title,
                body,
                thread_type.to_owned(),
                thread_id,
                call_id.to_owned(),
                ts,
            ));
        }
    }

    if let Some(sync_err) = receive_status["sync_error"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        let digest = crate::auth::digest(sync_err);
        let key = &digest[..16];
        let notif_id = format!("sync_error:sync:{key}");
        let body = redact_text(sync_err);
        batch.push((
            notif_id,
            "sync_error".to_owned(),
            "Lỗi đồng bộ tin nhắn Zalo".to_owned(),
            body,
            String::new(),
            String::new(),
            String::new(),
            now,
        ));
    }
    if let Some(ctrl_err) = receive_status["ctrl_error"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        let digest = crate::auth::digest(ctrl_err);
        let key = &digest[..16];
        let notif_id = format!("sync_error:ctrl:{key}");
        let body = redact_text(ctrl_err);
        batch.push((
            notif_id,
            "sync_error".to_owned(),
            "Lỗi kênh điều khiển Zalo".to_owned(),
            body,
            String::new(),
            String::new(),
            String::new(),
            now,
        ));
    }

    if let Some(events) = health_summary.get("events").and_then(Value::as_array) {
        for ev in events {
            if ev["kind"].as_str() != Some("session_end") {
                continue;
            }
            let detail = ev["detail"].as_str().unwrap_or("").trim();
            if detail == crate::zalo::health::REASON_LOCAL_LOGOUT {
                continue;
            }
            let at = ev["t"]
                .as_f64()
                .or_else(|| ev["at"].as_f64())
                .filter(|t| t.is_finite() && *t > 0.0)
                .unwrap_or(now);
            let detail_digest = crate::auth::digest(detail);
            let notif_id = format!("sync_error:session_end:{}:{}", at as u64, &detail_digest[..12]);
            let session_label = if is_mobile {
                "Phiên Điện thoại"
            } else {
                "Phiên PC/Web"
            };
            let body = match detail {
                crate::zalo::health::REASON_REMOTE_REVOKED => {
                    format!("{session_label} bị thu hồi hoặc đăng nhập ở thiết bị khác")
                }
                crate::zalo::health::REASON_SESSION_REJECTED => {
                    format!("{session_label} hết hạn hoặc bị máy chủ từ chối")
                }
                _ => redact_text(detail),
            };
            batch.push((
                notif_id,
                "sync_error".to_owned(),
                format!("{session_label} đã kết thúc"),
                body,
                String::new(),
                String::new(),
                String::new(),
                at,
            ));
        }
    }

    for delivery in deliveries {
        if delivery["ok"] == true {
            continue;
        }
        let reason = delivery["reason"].as_str().unwrap_or("");
        if matches!(reason, "disabled" | "no_url") {
            continue;
        }
        let hook_kind = delivery["kind"].as_str().unwrap_or("webhook");
        let dest = delivery["dest"].as_str().unwrap_or("");
        let at = delivery["at"].as_f64().or_else(|| delivery["at"].as_u64().map(|n| n as f64)).unwrap_or(now);
        let status_code = delivery["status"].as_u64();
        let notif_id = format!("sync_error:webhook:{hook_kind}:{}:{reason}", at as u64);
        let title = format!("Gửi webhook {hook_kind} thất bại");
        let body = match status_code {
            Some(code) if !dest.is_empty() => format!("{dest} ({reason}, HTTP {code})"),
            Some(code) => format!("{reason} (HTTP {code})"),
            None if !dest.is_empty() => format!("{dest} ({reason})"),
            None => redact_text(reason),
        };
        batch.push((
            notif_id,
            "sync_error".to_owned(),
            title,
            body,
            String::new(),
            String::new(),
            String::new(),
            at,
        ));
    }

    if !batch.is_empty() {
        let _ = store.record_notifications_batch(&batch)?;
    }

    Ok(())
}

pub(super) async fn list(State(app): State<Arc<App>>, headers: HeaderMap, uri: Uri) -> Response {
    let ingress = match super::receive::local_ingress(&app, &headers) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let params = super::receive::query(&uri);
    let kind_str = params
        .get("kind")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("all")
        .to_owned();
    if !valid_kind(&kind_str) {
        return error(StatusCode::BAD_REQUEST, "kind_khong_hop_le");
    }
    let unread_only = match params.get("unread_only").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => false,
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        Some(_) => return error(StatusCode::BAD_REQUEST, "unread_only_khong_hop_le"),
    };
    let limit: usize = match params.get("limit").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => DEFAULT_LIST_LIMIT,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1_usize..=MAX_LIST_LIMIT).contains(&n) => n,
            _ => return error(StatusCode::BAD_REQUEST, "limit_khong_hop_le"),
        },
    };

    let store = ingress.store.clone();
    let uid = store.uid().to_owned();
    let book = app.zalo.local_contact_book();
    let is_mobile = app.zalo.mode() == crate::accounts::SessionMode::Mobile;
    let id_map_opt = is_mobile.then(|| app.zalo.mobile.id_map());
    let id_map_for_sync = id_map_opt.clone();
    let calls_snapshot = app
        .zalo
        .receive()
        .map(|r| r.calls.snapshot())
        .or_else(|| app.zalo.call_service().map(|c| c.snapshot()))
        .unwrap_or_else(|| json!({"active": false, "calls": []}));
    let receive_status = app.zalo.receive_status();
    let health_summary = app.zalo.health.summary(20_usize);
    let deliveries = app.zalo.hooks.last_deliveries();
    let now = crate::auth::now();
    let kind_filter = if kind_str == "all" {
        None
    } else {
        Some(kind_str.clone())
    };

    let res = tokio::task::spawn_blocking(move || {
        sync_notifications(
            &store,
            &uid,
            &book,
            id_map_for_sync.as_deref(),
            &calls_snapshot,
            &receive_status,
            &health_summary,
            &deliveries,
            is_mobile,
            now,
        )?;
        store.list_notifications(kind_filter.as_deref(), unread_only, limit)
    })
    .await;

    match res {
        Ok(Ok((mut notifications, counts, unread))) => {
            for item in &mut notifications {
                if let Some(obj) = item.as_object_mut() {
                    if let Some(ref map) = id_map_opt
                        && let Some(raw_tid) = obj.get("thread_id").and_then(Value::as_str).map(str::to_owned)
                        && !raw_tid.trim().is_empty()
                    {
                        let tt = obj.get("thread_type").and_then(Value::as_str).unwrap_or("user");
                        let canon = canonicalize_thread_id(Some(map.as_ref()), tt, &raw_tid);
                        if canon != raw_tid {
                            obj.insert("thread_id".to_owned(), json!(canon));
                        }
                    }
                    let is_read = obj.get("read").and_then(Value::as_bool).unwrap_or(false);
                    obj.entry("unread").or_insert_with(|| json!(!is_read));
                }
            }
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(json!({
                    "items": notifications.clone(),
                    "notifications": notifications,
                    "counts": counts,
                    "unread": unread,
                    "limit": limit,
                    "kind": kind_str,
                    "unread_only": unread_only,
                })),
            )
                .into_response()
        }
        Ok(Err(_)) | Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    }
}

pub(super) async fn mark_read(State(app): State<Arc<App>>, request: Request) -> Response {
    let ingress = match super::receive::local_ingress(&app, request.headers()) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let mut body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Some(obj) = body.as_object_mut() {
        obj.remove("account");
    }

    let all = match body.get("all") {
        None | Some(Value::Null) => false,
        Some(v) => match v.as_bool() {
            Some(b) => b,
            None => return error(StatusCode::BAD_REQUEST, "all_phai_la_bool"),
        },
    };
    let id_opt = match body.get("id") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().map(str::trim) {
            Some(s) if !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control) => {
                Some(s.to_owned())
            }
            _ => return error(StatusCode::BAD_REQUEST, "id_khong_hop_le"),
        },
    };
    let kind_opt = match body.get("kind") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().map(str::trim) {
            Some(k) if valid_kind(k) => {
                if k == "all" {
                    None
                } else {
                    Some(k.to_owned())
                }
            }
            _ => return error(StatusCode::BAD_REQUEST, "kind_khong_hop_le"),
        },
    };
    if !all && id_opt.is_none() {
        return error(StatusCode::BAD_REQUEST, "thieu_id_hoac_all");
    }

    let store = ingress.store.clone();
    let uid = store.uid().to_owned();
    let now = crate::auth::now();
    let res = tokio::task::spawn_blocking(move || {
        store.mark_notifications_read(id_opt.as_deref(), all, kind_opt.as_deref(), now)
    })
    .await;

    match res {
        Ok(Ok((marked, unread))) => {
            ingress.events.publish_for(
                &uid,
                json!({
                    "type": "notifications_updated",
                    "marked": marked,
                    "unread": unread,
                    "at": now,
                }),
            );
            Json(json!({
                "ok": true,
                "marked": marked,
                "unread": unread,
            }))
            .into_response()
        }
        Ok(Err(_)) | Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    }
}
