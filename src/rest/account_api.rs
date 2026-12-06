use std::sync::Arc;
use axum::{Json, extract::{Request, State}, http::{HeaderMap, StatusCode}, response::{IntoResponse, Response}};
use serde_json::json;

use super::{App, AccountRuntime, authenticated, error, send};

pub(super) async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let (rows, default) = {
        let accounts = app.accounts.lock().unwrap();
        let default = accounts.selected_uid();
        let mut rows = Vec::new();
        let root_uid = accounts.root_uid();
        if !root_uid.is_empty() {
            let (display_name, avatar) = accounts.metadata.profile(&root_uid);
            rows.push((
                root_uid.clone(),
                accounts.root.clone(),
                accounts.metadata.label(&root_uid).to_owned(),
                display_name.to_owned(),
                avatar.to_owned(),
            ));
        }
        for (uid, runtime) in &accounts.additional {
            let (display_name, avatar) = accounts.metadata.profile(uid);
            rows.push((
                uid.clone(),
                runtime.clone(),
                accounts.metadata.label(uid).to_owned(),
                display_name.to_owned(),
                avatar.to_owned(),
            ));
        }
        (rows, default)
    };
    let mut out = Vec::with_capacity(rows.len());
    for (uid, runtime, label, mut display_name, mut avatar) in rows {
        let (login, _, phone, client) = runtime.summary();
        let (unread, book_name) = if let Some(receive) = runtime.receive() {
            if display_name.is_empty() || avatar.is_empty() {
                super::svc::load_account_profile(&app, &receive).await;
                let accounts = app.accounts.lock().unwrap();
                let (name, image) = accounts.metadata.profile(&uid);
                display_name = name.to_owned();
                avatar = image.to_owned();
            }
            let book_name = if display_name.is_empty() {
                receive.contacts.book().name("user", &uid).unwrap_or_default()
            } else {
                String::new()
            };
            let store = receive.ingress.store.clone();
            let unread = tokio::task::spawn_blocking(move || store.unread_total().unwrap_or(0_u64))
                .await
                .unwrap_or(0_u64);
            (unread, book_name)
        } else {
            (0_u64, String::new())
        };
        if display_name.is_empty() && !book_name.is_empty() {
            display_name = book_name;
        }
        let mut entry = json!({
            "default": uid == default,
            "uid": uid,
            "phonenum": phone,
            "login": login,
            "label": label,
            "unread": unread,
        });
        if login {
            entry["client"] = json!(client);
        }
        let s2m = runtime.send2me_id();
        if !s2m.is_empty() {
            entry["send2me_id"] = json!(s2m);
        }
        if !display_name.is_empty() {
            entry["display_name"] = json!(display_name);
        }
        if !avatar.is_empty() {
            entry["avatar"] = json!(avatar);
        }
        out.push(entry);
    }
    Json(json!({"accounts":out,"default":default})).into_response()
}

pub(super) async fn default(State(app): State<Arc<App>>, request: Request) -> Response {
    update(app, request, false).await
}

pub(super) async fn label(State(app): State<Arc<App>>, request: Request) -> Response {
    update(app, request, true).await
}

async fn update(app: Arc<App>, request: Request, label: bool) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let body = match send::body(request).await { Ok(body) => body, Err(e) => return e };
    let Some(uid) = body["uid"].as_str().filter(|uid| crate::accounts::valid_uid(uid)) else {
        return error(StatusCode::BAD_REQUEST, "uid_khong_hop_le");
    };
    let mut accounts = app.accounts.lock().unwrap();
    if let Err(e) = accounts.select(uid) { return e; }
    let result = if label {
        let Some(label) = body["label"].as_str() else { return error(StatusCode::BAD_REQUEST, "label_phai_la_chuoi"); };
        accounts.metadata.set_label(uid, label)
    } else { accounts.metadata.set_default(uid) };
    if result.is_err() { return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_tai_khoan"); }
    Json(json!({"ok":true})).into_response()
}

pub(super) fn install(app: &App, source: &Arc<AccountRuntime>, add: bool,
    session: crate::zalo::session::Session, protocol: (i64, i64)) -> Result<Arc<AccountRuntime>, &'static str> {
    let uid = session.uid_text();
    if !crate::accounts::valid_uid(&uid) { return Err("uid_khong_hop_le"); }
    let target = {
        let mut accounts = app.accounts.lock().unwrap();
        let replacing_default=!add&&Arc::ptr_eq(accounts.default(),source);
        let target = if uid == accounts.root_uid() { accounts.root.clone() }
            else if let Some(runtime) = accounts.additional.get(&uid) { runtime.clone() }
            else if !add && Arc::ptr_eq(source, &accounts.root) && accounts.root_uid().is_empty() { accounts.root.clone() }
            else {
                let dir = accounts.metadata.prepare_additional(&uid).map_err(|_| "khong_tao_duoc_thu_muc_tai_khoan")?;
                Arc::new(accounts.root.sibling(&app.config, &dir, &uid))
            };
        target.install(session, protocol)?;
        target.hooks.inherit_if_empty(&source.hooks.config());
        target.hooks.inherit_if_empty(&accounts.default().hooks.config());
        target.hooks.inherit_if_empty(&accounts.root.hooks.config());
        if Arc::ptr_eq(&target, &accounts.root) {
            accounts.metadata.remember_root(&uid).map_err(|_| "khong_luu_duoc_tai_khoan")?;
        } else {
            accounts.additional.insert(uid.clone(), target.clone());
            if accounts.root_uid().is_empty() && accounts.metadata.default_uid().is_empty() {
                accounts.metadata.set_default(&uid).map_err(|_| "khong_luu_duoc_tai_khoan")?;
            }
        }
        if !add&&!Arc::ptr_eq(source,&target) {
            if Arc::ptr_eq(source,&accounts.root) {
                let uid=accounts.root_uid();
                accounts.metadata.remember_root(&uid).map_err(|_|"khong_luu_duoc_tai_khoan")?;
            }
            if replacing_default {accounts.metadata.set_default(&uid).map_err(|_|"khong_luu_duoc_tai_khoan")?;}
            if let Some(old_uid) = source.uid() { super::svc::clear_viewer_caches_for_uid(&old_uid); }
            source.logout().map_err(|_|"khong_xoa_duoc_phien_zalo")?;
        }
        target
    };
    target.start_receiving(Arc::downgrade(&app.accounts));
    if let Some(receive) = target.receive() {
        receive.phone_sync.schedule_auto_sync_after_qr();
    }
    Ok(target)
}
