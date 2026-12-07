use std::{collections::BTreeMap, sync::Arc};

use axum::{body::Body, extract::Request, http::{StatusCode, Uri}, response::Response};
use crate::accounts::{Accounts, valid_uid};

use super::{AccountRuntime, App, authenticated, error, MAX_JSON};

pub(super) struct AccountRegistry {
    pub(super) metadata: Accounts,
    pub(super) root: Arc<AccountRuntime>,
    pub(super) additional: BTreeMap<String, Arc<AccountRuntime>>,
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

/// Resolve once before dispatch. Every existing handler receives the same selected
/// runtime, including handlers that parse multipart or consume a streaming body.
pub(super) async fn context(app: Arc<App>, mut request: Request) -> Result<(Arc<App>, Request), Response> {
    let path = request.uri().path();
    let scoped = path == "/api/status" || path.starts_with("/api/qr/") || path == "/api/zalo/logout"
        || path == "/api/calls" || path.starts_with("/api/call/") || path.starts_with("/api/calltrace")
        || path.starts_with("/api/thread/") || path.starts_with("/api/svc/") || matches!(path,"/api/contacts"|"/api/contacts/profiles")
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
    let token_audio = path.starts_with("/api/call/audio/out/") || path.starts_with("/api/call/audio/tap/") || path == "/api/call/video/view";
    if !scoped || token_audio { return Ok((app, request)); }
    if !authenticated(&app, request.headers()) { return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app")); }
    let mut selector = query_account(request.uri());
    let raw_audio = path.starts_with("/api/call/audio/in/") || path.starts_with("/api/call/video/in/");
    let is_multipart_route = path.ends_with("/sendfile") || path.ends_with("/sendvoice")
        || path == "/api/call/say" || path == "/api/settings/wallpapers/upload"
        || (path.starts_with("/api/ai/kb/categories/") && path.ends_with("/docs"))
        || path == "/api/timeline/post_photo"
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
        }
        request = Request::from_parts(parts, Body::from(raw));
    }
    let zalo = {
        let accounts = app.accounts.lock().unwrap();
        match selector { Some(uid) => accounts.select(&uid)?, None => accounts.default().clone() }
    };
    let scoped_app = Arc::new(App { config: app.config.clone(), auth: app.auth.clone(), devices: zalo.devices.clone(),
        zalo, accounts: app.accounts.clone(), qr: app.qr.clone(),
        privacy: app.privacy.clone(), proxy: app.proxy.clone(), ingress_prefix: app.ingress_prefix.clone() });
    Ok((scoped_app, request))
}
