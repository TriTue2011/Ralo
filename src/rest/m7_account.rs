use std::sync::Arc;

use axum::{extract::Request, http::StatusCode, response::Response};

use super::{AccountRuntime, App, authenticated, error};
use crate::receive::Receive;

pub(super) fn account(app: &App, request: &Request) -> Result<Arc<AccountRuntime>, Response> {
    if !authenticated(app, request.headers()) {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    Ok(app.zalo.clone())
}

pub(super) fn receiving(app: &App, request: &Request) -> Result<Arc<Receive>, Response> {
    let account = account(app, request)?;
    super::account_mode::require(account.mode(), "receive")?;
    if !account.has_session() {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"));
    }
    account.receive().ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang"))
}
