use std::sync::Arc;

use axum::{extract::Request, http::StatusCode, response::Response};

use super::{AccountRuntime, App, account_registry, authenticated, error};
use crate::receive::Receive;

// The M10 router does not scope these paths. Resolve the same selector before
// accessing any account state. Call routes and POST voice2text use M10 directly.
pub(super) fn account(app: &App, request: &Request) -> Result<Arc<AccountRuntime>, Response> {
    if !authenticated(app, request.headers()) {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    let accounts = app.accounts.lock().unwrap();
    match account_registry::query_account(request.uri()) {
        Some(uid) => accounts.select(&uid),
        None => Ok(accounts.default().clone()),
    }
}

pub(super) fn receiving(app: &App, request: &Request) -> Result<Arc<Receive>, Response> {
    let account = account(app, request)?;
    if !account.has_session() {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"));
    }
    account.receive().ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang"))
}
