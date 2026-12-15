use std::sync::Arc;
use axum::{
    Json,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use super::{App, send};

pub(super) async fn list(State(app): State<Arc<App>>, request: Request) -> Response {
    if !super::authenticated(&app, request.headers()) {
        return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let raw_query = request.uri().query().unwrap_or("");
    let parsed = reqwest::Url::parse(&format!("http://local.invalid/?{raw_query}")).ok();
    let mut thread_id: Option<String> = None;
    let mut kind: Option<String> = None;
    if let Some(url) = parsed.as_ref() {
        for (k, v) in url.query_pairs() {
            let trimmed = v.trim();
            let opt = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
            match k.as_ref() {
                "thread_id" => thread_id = opt,
                "type" => kind = opt,
                _ => {}
            }
        }
    }
    if thread_id.is_none() && kind.is_none() {
        if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
            return Json(app.zalo.deletion.list_canonical(&app.zalo.mobile.id_map()))
                .into_response();
        }
        return Json(app.zalo.deletion.list()).into_response();
    }
    let Some(tid) = thread_id else {
        return send::bad("Thiếu thread_id");
    };
    let k = kind.unwrap_or_else(|| "user".to_owned());
    if !matches!(k.as_str(), "user" | "group") {
        return send::bad("type phai la user|group");
    }
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let id_map = app.zalo.mobile.id_map();
        let id_kind = if k == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let canonical = id_map.canonical_id(id_kind, &tid);
        let aliases = id_map.alias_ids(id_kind, &tid);
        return Json(
            app.zalo
                .deletion
                .list_for_thread_aliases(&k, &canonical, &aliases),
        )
        .into_response();
    }
    Json(app.zalo.deletion.list_for_thread(&k, &tid)).into_response()
}

pub(super) async fn options(State(app): State<Arc<App>>, request: Request) -> Response {
    if !super::authenticated(&app, request.headers()) {
        return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    Json(json!({
        "tu_xoa_sau": ["10s", "1m", "5m", "1h", "1d", "7d"],
        "don_vi": ["s", "m", "h", "d"],
        "hoi_thoai_ngay": [0, 1, 7, 14],
        "hoi_thoai_ngay_apk": [0, 1, 7, 30],
        "che_do": ["auto", "hai_phia", "phia_toi", "thu_hoi"],
        "mo_ta_che_do": {
            "auto": "Tự động (xoá cho mọi người trong nhóm, không được thì chỉ phía tôi)",
            "hai_phia": "Hai phía (xoá cho mọi người trong nhóm, không được thì giữ tin)",
            "phia_toi": "Chỉ phía tôi",
            "thu_hoi": "Thu hồi (người khác thấy \"đã thu hồi\")"
        },
        "mac_dinh_quy_tac": "phia_toi",
        "mac_dinh_hen": "auto",
        "luc": "Unix timestamp (giây)",
        "gioi_han": "Máy chủ quyết định; Ralo không đặt trần thời lượng"
    }))
    .into_response()
}

fn is_present(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(_) => true,
    }
}

fn parse_luc(v: &Value) -> Result<f64, &'static str> {
    let at = v
        .as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .ok_or("luc không hợp lệ")?;
    if !at.is_finite() || at < 0.0 {
        return Err("luc không hợp lệ");
    }
    Ok(at)
}

pub(super) async fn action(
    State(app): State<Arc<App>>,
    Path(action): Path<String>,
    request: Request,
) -> Response {
    if !super::authenticated(&app, request.headers()) {
        return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let session_ctx = if action == "huy" {
        None
    } else if matches!(
        action.as_str(),
        "hen" | "xem_truoc" | "quy_tac" | "quy_tac_xem_truoc"
    ) {
        if !app.zalo.is_logged_in() {
            return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
        }
        let Some(ingress) = app.zalo.local_ingress() else {
            return super::error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang");
        };
        let own_uid = app
            .zalo
            .active_uid()
            .unwrap_or_else(|| ingress.own_uid().to_owned());
        Some((ingress, own_uid))
    } else {
        return send::bad("Thao tác không hợp lệ");
    };

    let b = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };

    if action == "huy" {
        let id = b
            .get("id")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            })
            .filter(|&n| n > 0);
        let Some(id) = id else {
            return send::bad("id không hợp lệ");
        };
        let res = app.zalo.deletion.cancel_safe(id).await;
        return match res {
            Ok(()) => Json(json!({"ok": true})).into_response(),
            Err(e) => send::bad(&e),
        };
    }

    let (ingress, own_uid) = session_ctx.unwrap();
    let k = match send::kind(&b) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let t_raw = crate::zalo::cursor::text(&b["thread_id"]);
    let t = t_raw.trim();
    if t.is_empty() {
        return send::bad("Thiếu thread_id");
    }
    let is_mobile = app.zalo.mode() == crate::accounts::SessionMode::Mobile;
    let (canonical_thread, thread_aliases) = if is_mobile {
        let id_map = app.zalo.mobile.id_map();
        let id_kind = if k == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let canonical = id_map.canonical_id(id_kind, t);
        let mut aliases = id_map.alias_ids(id_kind, t);
        if !aliases.iter().any(|a| a == t) {
            aliases.push(t.to_owned());
        }
        if !aliases.iter().any(|a| a == &canonical) {
            aliases.push(canonical.clone());
        }
        (canonical, aliases)
    } else {
        (t.to_owned(), vec![t.to_owned()])
    };
    let default_mode = if matches!(action.as_str(), "quy_tac" | "quy_tac_xem_truoc") {
        "phia_toi"
    } else {
        "auto"
    };
    let che_do = match b.get("che_do") {
        None | Some(Value::Null) => default_mode,
        Some(Value::String(s)) => {
            let s = s.trim();
            if matches!(s, "auto" | "hai_phia" | "phia_toi" | "thu_hoi") {
                s
            } else {
                return send::bad("che_do phải là auto, hai_phia, phia_toi hoặc thu_hoi");
            }
        }
        Some(_) => return send::bad("che_do phải là auto, hai_phia, phia_toi hoặc thu_hoi"),
    };

    if action == "quy_tac" {
        let seconds = match crate::auto_delete::duration(&b["giu_toi_da"]) {
            Ok(n) => n,
            Err(e) => return send::bad(e),
        };
        let deletion = app.zalo.deletion.clone();
        let k2 = k.to_owned();
        let t2 = canonical_thread.clone();
        let mode = che_do.to_owned();
        return match tokio::task::spawn_blocking(move || {
            deletion.rule_with_mode(&k2, &t2, seconds, &mode)
        })
        .await
        {
            Ok(Ok(())) => {
                if is_mobile && seconds > 0 {
                    app.zalo.start_mobile_local_workers();
                }
                let state_str = if seconds == 0 { "off" } else { "on" };
                let ttl_ms = seconds.saturating_mul(1000);
                let label = crate::auto_delete::format_duration_vi(seconds);
                crate::auto_delete::record_auto_delete_notice(
                    &ingress,
                    &own_uid,
                    k,
                    &canonical_thread,
                    ttl_ms,
                    state_str,
                    "ralo",
                    Some(&label),
                )
                .await;
                Json(json!({"ok": true})).into_response()
            }
            Ok(Err(e)) => send::bad(&e),
            Err(e) => super::error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        };
    }

    if action == "quy_tac_xem_truoc" {
        let seconds = match crate::auto_delete::duration(&b["giu_toi_da"]) {
            Ok(n) => n,
            Err(e) => return send::bad(e),
        };
        if seconds == 0 {
            return Json(crate::auto_delete::preview_for_rule(
                k,
                0u64,
                che_do,
                crate::store::DeletionCandidateCounts::default(),
            ))
            .into_response();
        }
        let now = crate::auth::now();
        let before = now - seconds as f64;
        let within_24h_since = now - 86_400.0_f64;
        let store = ingress.store.clone();
        let k2 = k.to_owned();
        let own2 = own_uid.clone();
        let aliases2 = thread_aliases.clone();
        let counts = match tokio::task::spawn_blocking(move || {
            let mut sum = crate::store::DeletionCandidateCounts::default();
            for alias in &aliases2 {
                let c = store.deletion_candidate_counts(&k2, alias, before, &own2, within_24h_since)?;
                sum.total = sum.total.saturating_add(c.total);
                sum.own_within_24h = sum.own_within_24h.saturating_add(c.own_within_24h);
                sum.own_over_24h = sum.own_over_24h.saturating_add(c.own_over_24h);
                sum.other = sum.other.saturating_add(c.other);
            }
            Ok::<_, crate::store::Error>(sum)
        })
        .await
        {
            Ok(Ok(counts)) => counts,
            Ok(Err(e)) => return send::bad(&e.to_string()),
            Err(_) => return super::error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
        };
        return Json(crate::auto_delete::preview_for_rule(
            k, seconds, che_do, counts,
        ))
        .into_response();
    }

    let mid = crate::zalo::cursor::text(&b["message_id"]);
    let mid = mid.trim().to_owned();
    if mid.is_empty() {
        return send::bad("Thiếu message_id");
    }

    let has_luc = is_present(b.get("luc"));
    let has_sau = is_present(b.get("sau"));
    if has_luc && has_sau {
        return send::bad("Chỉ chọn luc hoặc sau");
    }
    let at = if has_luc {
        match parse_luc(&b["luc"]) {
            Ok(n) => n,
            Err(e) => return send::bad(e),
        }
    } else if has_sau {
        match crate::auto_delete::duration(&b["sau"]) {
            Ok(n) => crate::auth::now() + n as f64,
            Err(e) => return send::bad(e),
        }
    } else if action == "hen" {
        return send::bad("Thiếu luc hoặc sau");
    } else {
        crate::auth::now()
    };

    let store = ingress.store.clone();
    let k2 = k.to_owned();
    let aliases2 = thread_aliases;
    let mid2 = mid.clone();
    let m = match tokio::task::spawn_blocking(move || {
        for alias in &aliases2 {
            if let Some(m) = store.deletion_message(&k2, alias, &mid2)? {
                return Ok::<_, crate::store::Error>(Some(m));
            }
        }
        Ok(None)
    })
    .await
    {
        Ok(Ok(Some(m))) => m,
        Ok(Ok(None)) => return send::bad("Tin chưa có trong kho Ralo; hãy đồng bộ trước"),
        Ok(Err(e)) => return send::bad(&e.to_string()),
        Err(_) => return super::error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    };

    let mobile_uid = if is_mobile {
        app.zalo.mobile.session_snapshot().map(|s| s.uid.to_string())
    } else {
        None
    };
    let own = crate::auto_delete::is_own(&m, &own_uid)
        || mobile_uid
            .as_deref()
            .is_some_and(|mu| crate::auto_delete::is_own(&m, mu));
    if action == "xem_truoc" {
        let ts = crate::auto_delete::msg_ts(&m);
        let preview = crate::auto_delete::preview_for_message(k, own, ts, at.max(crate::auth::now()), che_do);
        return Json(json!({
            "ok": true,
            "message_id": mid,
            "preview": preview,
        }))
        .into_response();
    }

    let deletion = app.zalo.deletion.clone();
    let k2 = k.to_owned();
    let t2 = canonical_thread;
    let mode = che_do.to_owned();
    match tokio::task::spawn_blocking(move || deletion.add_for_own(&k2, &t2, m, at, &mode, own)).await {
        Ok(Ok(job)) => {
            if is_mobile {
                app.zalo.start_mobile_local_workers();
            }
            Json(job).into_response()
        }
        Ok(Err(e)) => send::bad(&e),
        Err(e) => super::error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn resolve_thread_kind_and_aliases(
    app: &App,
    kind_raw: Option<&str>,
    id_raw: &str,
) -> Result<(&'static str, String, Vec<String>), Response> {
    let t = id_raw.trim();
    if t.is_empty() {
        return Err(send::bad("Thiếu thread_id"));
    }
    let k = match kind_raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("user") => "user",
        Some("group") => "group",
        Some(_) => return Err(send::bad("type phai la user|group")),
    };
    let (canonical, aliases) = if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let id_map = app.zalo.mobile.id_map();
        let id_kind = if k == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let canonical = id_map.canonical_id(id_kind, t);
        let canonical = if canonical.is_empty() {
            t.to_owned()
        } else {
            canonical
        };
        let mut aliases = id_map.alias_ids(id_kind, t);
        if !aliases.iter().any(|a| a == t) {
            aliases.push(t.to_owned());
        }
        if !aliases.iter().any(|a| a == &canonical) {
            aliases.push(canonical.clone());
        }
        (canonical, aliases)
    } else {
        (t.to_owned(), vec![t.to_owned()])
    };
    Ok((k, canonical, aliases))
}

pub(super) async fn get_keep(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
) -> Response {
    let ingress = match super::receive::local_ingress(&app, &headers) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let params = super::receive::query(&uri);
    let (k, canonical, aliases) = match resolve_thread_kind_and_aliases(
        &app,
        params.get("type").map(String::as_str),
        &id,
    ) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let store = ingress.store.clone();
    let k2 = k.to_owned();
    let canonical2 = canonical.clone();
    let keep = match tokio::task::spawn_blocking(move || {
        store.ralo_auto_delete_keep_many(&k2, &canonical2, &aliases)
    })
    .await
    {
        Ok(Ok(v)) => v,
        Ok(Err(_)) | Err(_) => return super::error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    };
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "ok": true,
            "type": k,
            "thread_id": canonical,
            "giu_ban_luu": keep,
        })),
    )
        .into_response()
}

pub(super) async fn set_keep(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    request: Request,
) -> Response {
    let ingress = match super::receive::local_ingress(&app, request.headers()) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let uri = request.uri().clone();
    let b = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let params = super::receive::query(&uri);
    if params
        .get("type")
        .is_none_or(|s| s.trim().is_empty())
        && b.get("type").is_some_and(|v| !v.is_null() && !v.is_string())
    {
        return send::bad("type phai la user|group");
    }
    let kind_raw = params
        .get("type")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| b.get("type").and_then(Value::as_str));
    let (k, canonical, aliases) = match resolve_thread_kind_and_aliases(&app, kind_raw, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(want) = b.get("giu_ban_luu").and_then(Value::as_bool) else {
        return super::error(StatusCode::BAD_REQUEST, "giu_ban_luu_khong_hop_le");
    };
    let now = crate::auth::now();
    let store = ingress.store.clone();
    let k2 = k.to_owned();
    let canonical2 = canonical.clone();
    // Hàm kho trả `true` = đã lưu; giá trị hiệu lực là `want` (đã lưu nguyên giá trị đó).
    let saved = match tokio::task::spawn_blocking(move || {
        store.set_ralo_auto_delete_keep_many(&k2, &canonical2, &aliases, want, now)
    })
    .await
    {
        Ok(Ok(_)) => want,
        Ok(Err(_)) | Err(_) => return super::error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    };
    ingress.events.publish_for(
        ingress.account(),
        json!({
            "type": "auto_delete_keep",
            "thread_type": k,
            "thread_id": canonical,
            "giu_ban_luu": saved,
            "at": now,
        }),
    );
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "ok": true,
            "type": k,
            "thread_id": canonical,
            "giu_ban_luu": saved,
        })),
    )
        .into_response()
}
