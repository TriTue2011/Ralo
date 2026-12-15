//! API quản trị sao lưu SQLite (`GET/POST /api/backup`, `POST /api/backup/run`, `GET /api/backup/download/{name}`).
use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::json;

use super::{App, authenticated, error, token};

const DOWNLOAD_CHUNK: u64 = 256_u64 * 1024_u64;

pub(super) fn require_admin(app: &App, headers: &HeaderMap) -> Result<(), Response> {
    if !authenticated(app, headers) {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    if app.ingress_prefix.is_some() {
        return Ok(());
    }
    let valid = app
        .auth
        .lock()
        .unwrap()
        .validate(token(headers), &app.config.username, crate::auth::now());
    if !valid {
        return Err(error(StatusCode::FORBIDDEN, "chi_quan_tri"));
    }
    Ok(())
}

pub(super) async fn get_config(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(e) = require_admin(&app, &headers) {
        return e;
    }
    let account_dir = app.zalo.dir.clone();
    let data_dir = app.config.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let config = crate::backup::load_config(&account_dir);
        let backups = crate::backup::list_backups(&account_dir, &data_dir)?;
        Ok::<_, &'static str>((config, backups))
    })
    .await;
    match res {
        Ok(Ok((config, backups))) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "config": config, "backups": backups })),
        )
            .into_response(),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_sao_luu"),
    }
}

pub(super) async fn save_config(State(app): State<Arc<App>>, request: Request) -> Response {
    if let Err(e) = require_admin(&app, request.headers()) {
        return e;
    }
    let mut body = match super::send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Some(obj) = body.as_object_mut() {
        obj.remove("account");
    }
    let account_dir = app.zalo.dir.clone();
    let res = tokio::task::spawn_blocking(move || crate::backup::save_config_patch(&account_dir, &body)).await;
    match res {
        Ok(Ok(config)) => Json(json!({ "ok": true, "config": config })).into_response(),
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_luu_cau_hinh"),
    }
}

pub(super) async fn run_now(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(e) = require_admin(&app, &headers) {
        return e;
    }
    if !app.zalo.is_logged_in() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    }
    let Some(ingress) = app.zalo.local_ingress() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang");
    };
    let store = ingress.store.clone();
    let data_dir = app.config.data_dir.clone();
    let now = crate::auth::now();
    let res = tokio::task::spawn_blocking(move || {
        let (backup, pruned) = crate::backup::run_backup(&store, &data_dir, now)?;
        let config = crate::backup::load_config(store.dir());
        Ok::<_, &'static str>((backup, pruned, config))
    })
    .await;
    match res {
        Ok(Ok((backup, pruned, config))) => Json(json!({
            "ok": true,
            "backup": backup,
            "pruned": pruned,
            "config": config,
        }))
        .into_response(),
        Ok(Err(code)) => error(StatusCode::INTERNAL_SERVER_ERROR, code),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_sao_luu_csdl"),
    }
}

fn stream_backup_body(file: std::fs::File, len: u64) -> axum::body::Body {
    use std::io::Read;
    let stream = futures_util::stream::unfold(Some((file, len)), |state| async move {
        let (mut file, left) = state?;
        if left == 0_u64 {
            return None;
        }
        let want = left.min(DOWNLOAD_CHUNK) as usize;
        let read = tokio::task::spawn_blocking(move || {
            let mut buf = vec![0_u8; want];
            let result = file.read_exact(&mut buf).map(|()| buf);
            (file, result)
        })
        .await;
        match read {
            Ok((file, Ok(buf))) => {
                Some((Ok(Bytes::from(buf)), Some((file, left - (want as u64)))))
            }
            Ok((_, Err(err))) => Some((Err(err), None)),
            Err(err) => Some((Err(std::io::Error::other(err)), None)),
        }
    });
    axum::body::Body::from_stream(stream)
}

pub(super) async fn download(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(e) = require_admin(&app, &headers) {
        return e;
    }
    let account_dir = app.zalo.dir.clone();
    let data_dir = app.config.data_dir.clone();
    let name_q = name.clone();
    let opened = tokio::task::spawn_blocking(move || {
        let resolved = crate::backup::resolve_backup_file(&account_dir, &data_dir, &name_q)?;
        let file = std::fs::File::open(&resolved).map_err(|_| "khong_thay_ban_sao_luu")?;
        let meta = file.metadata().map_err(|_| "khong_thay_ban_sao_luu")?;
        if !meta.is_file() {
            return Err("ten_ban_sao_luu_khong_hop_le");
        }
        Ok::<_, &'static str>((file, meta.len()))
    })
    .await;

    let (file, len) = match opened {
        Ok(Ok(pair)) => pair,
        Ok(Err(code)) => {
            let status = match code {
                "khong_thay_ban_sao_luu" => StatusCode::NOT_FOUND,
                _ => StatusCode::BAD_REQUEST,
            };
            return error(status, code);
        }
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "loi_sao_luu"),
    };

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.sqlite3"),
    );
    if let Ok(hv) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        resp_headers.insert(header::CONTENT_DISPOSITION, hv);
    }
    resp_headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    (resp_headers, stream_backup_body(file, len)).into_response()
}
