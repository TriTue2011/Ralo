use std::{collections::BTreeMap, sync::Arc};

use axum::{body::Body, extract::Request, http::{StatusCode, Uri}, response::Response};
use crate::accounts::{Accounts, valid_uid};

use super::{AccountRuntime, App, authenticated, error, MAX_JSON};

pub(super) struct PendingMobile {
    pub(super) runtime: Arc<AccountRuntime>,
    pub(super) created: std::time::Instant,
}

pub(super) struct AccountRegistry {
    pub(super) metadata: Accounts,
    pub(super) root: Arc<AccountRuntime>,
    pub(super) additional: BTreeMap<String, Arc<AccountRuntime>>,
    pub(super) pending_mobile: BTreeMap<String, PendingMobile>,
}

impl AccountRegistry {
    fn named(&self, uid: &str) -> Option<&Arc<AccountRuntime>> {
        if !valid_uid(uid) { return None; }
        let root_uid = self.root_uid();
        if uid == root_uid
            || (root_uid.is_empty() && self.root.mobile.routing_uid().as_deref() == Some(uid))
        {
            Some(&self.root)
        } else {
            self.additional.get(uid)
        }
    }

    pub(super) fn root_uid(&self)->String {
        self.root.uid().unwrap_or_else(||self.metadata.root_uid().to_owned())
    }

    pub(super) fn selected_uid(&self)->String {
        let runtime=self.default();
        if Arc::ptr_eq(runtime,&self.root){self.root_uid()}
        else{self.additional.iter().find(|(_,candidate)|Arc::ptr_eq(runtime,candidate)).unwrap().0.clone()}
    }

    pub(super) fn default(&self) -> &Arc<AccountRuntime> {
        self.named(self.metadata.default_uid()).unwrap_or(&self.root)
    }

    pub(super) fn select(&self, selector: &str) -> Result<Arc<AccountRuntime>, Response> {
        self.named(selector).cloned().ok_or_else(|| error(StatusCode::NOT_FOUND, "khong_ro_tai_khoan"))
    }

    pub(super) fn runtimes(&self) -> impl Iterator<Item = &Arc<AccountRuntime>> {
        std::iter::once(&self.root).chain(self.additional.values())
    }
}

pub(super) fn query_account(uri: &Uri) -> Option<String> {
    reqwest::Url::parse(&format!("http://local.invalid/?{}", uri.query()?)).ok()?
        .query_pairs().find(|(key, _)| key == "account").map(|(_, value)| value.into_owned())
}

pub(super) fn gate_action(path: &str, pending: bool) -> Option<&str> {
    if matches!(path, "/api/svc/catalog" | "/api/svc/status" | "/api/svc/status/trace") {
        None
    } else if path.starts_with("/api/thread/")
        && (path.ends_with("/history") || path.ends_with("/updates") || path.ends_with("/export"))
    {
        None
    } else if path == "/api/backup/run" || path == "/api/reaction/list" {
        None
    } else if path.starts_with("/api/thread/") && path.ends_with("/send") {
        Some("send_text_1to1")
    } else if path.starts_with("/api/thread/") && path.ends_with("/seen") {
        Some("mark_seen")
    } else if path.starts_with("/api/thread/") && path.ends_with("/sendfile") {
        Some("send_media")
    } else if path.starts_with("/api/thread/") && path.ends_with("/sendvoice") {
        Some("send_voice")
    } else if path.starts_with("/api/thread/") && path.ends_with("/sendlink") {
        Some("send_link")
    } else if path.starts_with("/api/thread/") && path.ends_with("/sendcontact") {
        Some("send_contact")
    } else if path.starts_with("/api/thread/") && path.ends_with("/sendlocation") {
        Some("send_location")
    } else if path == "/api/voice2text" || path.starts_with("/api/voice2text/") {
        Some("voice2text")
    } else if path == "/api/stickers/search" {
        Some("search_sticker")
    } else if path == "/api/stickers/recommended" {
        Some("get_recommended_stickers")
    } else if path.starts_with("/api/stickers/category/") {
        Some("get_sticker_category_detail")
    } else if path.starts_with("/api/stickers/detail/") {
        Some("get_stickers_detail")
    } else if path.starts_with("/api/group/")
        && (path.ends_with("/polls") || path.ends_with("/poll_non_voters"))
    {
        Some("get_list_board")
    } else if path.starts_with("/api/group/") && path.ends_with("/remove_members") {
        Some("remove_user_from_group")
    } else if path == "/api/feed" {
        Some("contacts_profiles")
    } else if path == "/api/feed/image" {
        Some("receive_media")
    } else if path == "/api/sync/retry" {
        Some("sync_retry")
    } else if path == "/api/contacts" {
        Some("contacts")
    } else if path == "/api/contacts/profiles" {
        Some("contacts_profiles")
    } else if path == "/api/timeline" || path.starts_with("/api/timeline/") {
        Some("timeline")
    } else if path.starts_with("/api/mobile/")
        && path != "/api/mobile/status"
        && !path.starts_with("/api/mobile/qr_login/")
        && !pending
    {
        Some("mobile")
    } else if path.starts_with("/api/svc/") {
        path.strip_prefix("/api/svc/")
    } else if path.starts_with("/api/call/") || path == "/api/calls" || path.starts_with("/api/calltrace") {
        Some("call")
    } else if path.starts_with("/api/qr/") {
        Some("qr_login")
    } else if path.starts_with("/api/history-sync/") {
        Some(path)
    } else {
        None
    }
}

/// Resolve once before dispatch. Every existing handler receives the same selected
/// runtime, including handlers that parse multipart or consume a streaming body.
pub(super) async fn context(app: Arc<App>, mut request: Request) -> Result<(Arc<App>, Request, Option<tokio::sync::OwnedRwLockReadGuard<()>>), Response> {
    let route_path = request.uri().path().to_owned();
    let path = route_path.as_str();
    let scoped = path == "/api/status" || path.starts_with("/api/qr/") || path == "/api/zalo/logout"
        || path == "/api/calls" || path.starts_with("/api/call/") || path.starts_with("/api/calltrace")
        || path.starts_with("/api/thread/") || path.starts_with("/api/svc/") || matches!(path,"/api/contacts"|"/api/contacts/profiles")
        || path == "/api/auto-delete" || path.starts_with("/api/auto-delete/")
        || path == "/api/history/search"
        || matches!(path, "/api/conversations" | "/api/watch" | "/api/inbox/summary" | "/api/events")
        || path.starts_with("/api/webhooks") || path.starts_with("/api/retention")
        || path.starts_with("/api/history-sync/") || path.starts_with("/api/settings/") || path.starts_with("/api/voice2text")
        || path.starts_with("/api/group/") || path.starts_with("/api/file/") || path == "/api/sync/retry"
        || path.starts_with("/api/stickers/") || path == "/api/reaction/list"
        || path == "/api/diagnostics" || path == "/api/engine/status"
        || path == "/api/feed" || path == "/api/feed/image"
        || path == "/api/ai/suggest" || path.starts_with("/api/ai/autoreply") || path.starts_with("/api/ai/kb")
        || path == "/api/ai/sources" || path.starts_with("/api/ai/sources/")
        || matches!(path, "/api/ai/default" | "/api/ai/pin" | "/api/ai/models" | "/api/ai/test")
        || path.starts_with("/api/automation/")
        || path == "/api/notifications" || path.starts_with("/api/notifications/")
        || path == "/api/backup" || path.starts_with("/api/backup/")
        || path.starts_with("/api/mobile/") || path == "/api/timeline" || path.starts_with("/api/timeline/");
    let token_audio = path.starts_with("/api/call/audio/out/") || path.starts_with("/api/call/audio/tap/") || path == "/api/call/video/view" || path == "/api/call/video/ws";
    if !scoped || token_audio { return Ok((app, request, None)); }
    if !authenticated(&app, request.headers()) { return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app")); }
    let mut selector = query_account(request.uri());
    let raw_audio = path.starts_with("/api/call/audio/in/") || path.starts_with("/api/call/video/in/");
    let is_multipart_route = path.ends_with("/sendfile") || path.ends_with("/sendvoice")
        || path == "/api/call/say" || path == "/api/settings/wallpapers/upload"
        || (path.starts_with("/api/ai/kb/categories/") && path.ends_with("/docs"))
        || path == "/api/timeline/post_photo" || path == "/api/timeline/post"
        || matches!(
            path,
            "/api/svc/change_account_avatar"
                | "/api/svc/change_group_avatar"
                | "/api/svc/upload_attachment"
                | "/api/svc/upload_product_photo"
                | "/api/svc/upload_backup_chunk"
        );
    let multipart = is_multipart_route && request.headers().get("content-type").and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.as_bytes().get(..10).is_some_and(|p| p.eq_ignore_ascii_case(b"multipart/")));
    let mut qr_add = false;
    if matches!(request.method().as_str(), "POST" | "PUT" | "DELETE") && !raw_audio && !multipart {
        let (parts, body) = request.into_parts();
        let raw = super::read_body(body, MAX_JSON).await.map_err(|e| e.response("json_qua_lon"))?;
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&raw) {
            if let Some(account) = value.get("account") {
                let account = account.as_str().ok_or_else(|| error(StatusCode::BAD_REQUEST, "account_phai_la_chuoi"))?;
                if selector.as_ref().is_some_and(|chosen| chosen != account) {
                    return Err(error(StatusCode::BAD_REQUEST, "account_khong_khop"));
                }
                selector = Some(account.into());
            }
            if path == "/api/qr/new" && value.get("add").and_then(serde_json::Value::as_bool) == Some(true) {
                qr_add = true;
            }
        }
        request = Request::from_parts(parts, Body::from(raw));
    }
    let zalo = {
        let accounts = app.accounts.lock().unwrap();
        if path.starts_with("/api/mobile/") {
            let login_id = reqwest::Url::parse(&format!("http://local.invalid{}", request.uri())).ok()
                .and_then(|url| url.query_pairs().find(|(k, _)| k == "login_id").map(|(_, v)| v.into_owned()));
            if let Some(id) = login_id {
                if selector.is_some() { return Err(error(StatusCode::BAD_REQUEST, "account_va_login_id_khong_duoc_dung_chung")); }
                accounts.pending_mobile.get(&id).filter(|p| p.created.elapsed().as_secs() < 1800).map(|p| p.runtime.clone()).ok_or_else(|| error(StatusCode::NOT_FOUND, "phien_them_tai_khoan_khong_con"))?
            } else { match selector { Some(uid) => accounts.select(&uid)?, None => accounts.default().clone() } }
        } else { match selector { Some(uid) => accounts.select(&uid)?, None => accounts.default().clone() } }
    };
    let guard = zalo.mode_switch.clone().read_owned().await;
    let mode = zalo.mode();
    let pending = app.accounts.lock().unwrap().pending_mobile.values().any(|p| Arc::ptr_eq(&p.runtime, &zalo));
    if path == "/api/qr/status" {
        let query_add = request.uri().query().is_some_and(|q| {
            reqwest::Url::parse(&format!("http://local.invalid/?{q}"))
                .ok()
                .is_some_and(|u| u.query_pairs().any(|(k, v)| k == "add" && (v == "1" || v == "true")))
        });
        qr_add = query_add || app.qr.is_adding();
    }
    let action = if qr_add && path.starts_with("/api/qr/") {
        None
    } else {
        gate_action(path, pending)
    };
    if let Some(action) = action {
        super::account_mode::require(mode, action)?;
    }
    if let Some(query) = request.uri().query() {
        if let Ok(url) = reqwest::Url::parse(&format!("http://local.invalid/?{query}")) {
            let backend = super::account_mode::selected_backend(mode);
            if url.query_pairs().any(|(k, v)| k == "backend" && v != backend) {
                return Err(error(StatusCode::NOT_IMPLEMENTED, "backend_khong_ho_tro"));
            }
        }
    }
    let scoped_app = Arc::new(App { config: app.config.clone(), auth: app.auth.clone(), devices: zalo.devices.clone(),
        zalo, accounts: app.accounts.clone(), qr: app.qr.clone(),
        privacy: app.privacy.clone(), proxy: app.proxy.clone(), ingress_prefix: app.ingress_prefix.clone() });
    Ok((scoped_app, request, Some(guard)))
}

#[cfg(test)]
mod tests {
    use super::gate_action;

    #[test]
    fn gate_action_maps_all_routes_explicitly() {
        assert_eq!(gate_action("/api/svc/catalog", false), None);
        assert_eq!(gate_action("/api/svc/status", false), None);
        assert_eq!(gate_action("/api/svc/status/trace", false), None);
        assert_eq!(gate_action("/api/svc/send_message", false), Some("send_message"));

        assert_eq!(gate_action("/api/thread/42/history", false), None);
        assert_eq!(gate_action("/api/thread/42/updates", false), None);
        assert_eq!(gate_action("/api/thread/42/export", false), None);
        assert_eq!(gate_action("/api/backup/run", false), None);
        assert_eq!(gate_action("/api/reaction/list", false), None);

        assert_eq!(gate_action("/api/thread/42/send", false), Some("send_text_1to1"));
        assert_eq!(gate_action("/api/thread/42/seen", false), Some("mark_seen"));
        assert_eq!(gate_action("/api/thread/42/sendfile", false), Some("send_media"));
        assert_eq!(gate_action("/api/thread/42/sendvoice", false), Some("send_voice"));
        assert_eq!(gate_action("/api/thread/42/sendlink", false), Some("send_link"));
        assert_eq!(gate_action("/api/thread/42/sendcontact", false), Some("send_contact"));
        assert_eq!(gate_action("/api/thread/42/sendlocation", false), Some("send_location"));
        assert_eq!(gate_action("/api/voice2text", false), Some("voice2text"));
        assert_eq!(gate_action("/api/voice2text/abc", false), Some("voice2text"));

        assert_eq!(gate_action("/api/stickers/search", false), Some("search_sticker"));
        assert_eq!(gate_action("/api/stickers/recommended", false), Some("get_recommended_stickers"));
        assert_eq!(gate_action("/api/stickers/category/12", false), Some("get_sticker_category_detail"));
        assert_eq!(gate_action("/api/stickers/detail/99", false), Some("get_stickers_detail"));

        assert_eq!(gate_action("/api/group/88/polls", false), Some("get_list_board"));
        assert_eq!(gate_action("/api/group/88/poll_non_voters", false), Some("get_list_board"));
        assert_eq!(gate_action("/api/group/88/remove_members", false), Some("remove_user_from_group"));

        assert_eq!(gate_action("/api/feed", false), Some("contacts_profiles"));
        assert_eq!(gate_action("/api/feed/image", false), Some("receive_media"));
        assert_eq!(gate_action("/api/sync/retry", false), Some("sync_retry"));
        assert_eq!(gate_action("/api/contacts", false), Some("contacts"));
        assert_eq!(gate_action("/api/contacts/profiles", false), Some("contacts_profiles"));
        assert_eq!(gate_action("/api/timeline", false), Some("timeline"));
        assert_eq!(gate_action("/api/timeline/feed", false), Some("timeline"));

        assert_eq!(gate_action("/api/mobile/status", false), None);
        assert_eq!(gate_action("/api/mobile/qr_login/decode", false), None);
        assert_eq!(gate_action("/api/mobile/qr_login/confirm", false), None);
        assert_eq!(gate_action("/api/mobile/login", false), Some("mobile"));
        assert_eq!(gate_action("/api/mobile/login", true), None);

        assert_eq!(gate_action("/api/calls", false), Some("call"));
        assert_eq!(gate_action("/api/call/request", false), Some("call"));
        assert_eq!(gate_action("/api/calltrace/1", false), Some("call"));
        assert_eq!(gate_action("/api/qr/new", false), Some("qr_login"));
        assert_eq!(gate_action("/api/history-sync/start", false), Some("/api/history-sync/start"));
        assert_eq!(gate_action("/api/thread/fake", false), None);
        assert_eq!(gate_action("/api/unknown/route", false), None);
    }
}
