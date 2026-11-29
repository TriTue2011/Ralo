use std::sync::Arc;

use axum::{Json, extract::{Request,State}, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::json;

use super::{App, error, m7_account, send};

pub(super) async fn call_answered(State(app):State<Arc<App>>,request:Request)->axum::response::Response {
    let caller = super::call_api::caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let receive=match super::call_api::receiving_traced(&app, &request, caller, &path, None){Ok(receive)=>receive,Err(error)=>return error};
    if let Err(resp) = super::call_api::check_pc_session(&app, &receive, caller, &path) { return resp; }
    let body=match super::call_api::body_traced(&app.zalo.trace, request, caller, &path).await{Ok(body)=>body,Err(error)=>return error};
    let requested = match super::call_api::id_traced(&app.zalo.trace, &body, caller, &path) {
        Ok(id) => id,
        Err(error) => return error,
    };
    match receive.calls.mark_answered_api(requested) {
        Some(value)=>{
            let cid = value["call_id"].as_u64().map(|n| n as u32);
            super::call_api::trace_rest_call(&app.zalo.trace, cid, caller, &path, StatusCode::OK, None, "");
            Json(value).into_response()
        }
        None=>{
            let existing = super::call_api::existing_call_id(&receive, requested);
            super::call_api::trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::OK, Some("no_live_call"), "");
            Json(json!({"ok":false,"error":"no_live_call"})).into_response()
        }
    }
}

pub(super) async fn retry_sync(State(app): State<Arc<App>>, request: Request) -> Response {
    let account = match m7_account::account(&app, &request) { Ok(account) => account, Err(error) => return error };
    if !account.has_session() {
        let status = account.receive_status();
        let sync = status["sync"].as_str().unwrap_or("");
        let ctrl = status["ctrl"].as_str().unwrap_or("");
        if matches!(sync, "auth_failed" | "kicked_out") || matches!(ctrl, "auth_failed" | "kicked_out") {
            let reported = if sync == "auth_failed" || ctrl == "auth_failed" { "auth_failed" } else { "kicked_out" };
            return Json(json!({"ok":false,"sync":reported,"sync_error":status["sync_error"]})).into_response();
        }
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    }
    let Some(receive) = account.receive() else {
        let status = account.receive_status();
        let sync = status["sync"].as_str().unwrap_or("");
        let ctrl = status["ctrl"].as_str().unwrap_or("");
        if matches!(sync, "auth_failed" | "kicked_out") || matches!(ctrl, "auth_failed" | "kicked_out") {
            let reported = if sync == "auth_failed" || ctrl == "auth_failed" { "auth_failed" } else { "kicked_out" };
            return Json(json!({"ok":false,"sync":reported,"sync_error":status["sync_error"]})).into_response();
        }
        return error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang");
    };
    if let Err(error) = send::body(request).await { return error; }
    if let Err(wait) = account.sync_retry_cooldown() {
        let status = receive.status();
        return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"ok":false,"sync":status["sync"],
            "sync_error":status["sync_error"],"retry_after_seconds":wait}))).into_response();
    }
    Json(receive.retry_sync_with_refresh().await).into_response()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::{Router, routing::get};
    use serde_json::Value;

    use super::*;
    use crate::{rest::{router_with_endpoints, tests::{login_ok, send}}, storage::write_private_atomic,
        test_support::{FakeZalo, Fixture}, zalo::http::ZaloEndpoints};

    #[tokio::test]
    async fn answered_marks_incoming_call_and_retry_is_scoped_to_the_account() {
        let batch = || async {
            Json(json!({"error_code":0,"data":{"controls":[{"content":{"act_type":"voip","data":json!({
                "act":"request","callId":777,"callerId":"fake-peer","callerName":"Fake caller",
                "params":{"ts":crate::auth::now()*1000.0}
            }).to_string()}}]}}))
        };
        let upstream = FakeZalo::spawn(Router::new().route("/ctrl/", get(batch))
            .route("/msg/", get(|| async { Json(json!({"error_code":0,"data":{}})) }))
            .route("/api/voicecall/{*path}", get(|| async { Json(json!({"error_code":0,"data":{}})) }))).await;
        let root = Fixture::new();
        write_private_atomic(&root.0.join("session.json"), &serde_json::to_vec(&json!({"uid":"fake-own",
            "zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","device_id":"fake-device","client":"pc",
            "poll_ctl_urls":[format!("http://{}/ctrl",upstream.addr)],"poll_msg_urls":[format!("http://{}/msg",upstream.addr)]
        })).unwrap()).unwrap();
        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(), ZaloEndpoints::loopback(upstream.addr));
        let cookie = login_ok(&app).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let calls = send(&app, "GET", "/api/calls?account=fake-own", &cookie, "").await.2;
                if calls["active"]["status"] == "incoming" { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        for path in ["/api/call/answered", "/api/sync/retry"] {
            assert_eq!(send(&app, "POST", path, "", "{}").await.0, 401);
            assert_eq!(send(&app, "POST", &format!("{path}?account=unknown"), &cookie, "{}").await.0, 404);
        }
        let path = "/api/call/answered?account=fake-own";
        assert_eq!(send(&app, "POST", path, &cookie, r#"{"call_id":"abc"}"#).await.0, 400);
        assert_eq!(send(&app, "POST", path, &cookie, r#"{"call_id":0}"#).await.0, 400);
        let (code, _, answered) = send(&app, "POST", path, &cookie, r#"{"call_id":"777"}"#).await;
        assert_eq!(code, 200);
        assert_eq!(answered, json!({"ok":true,"call_id":777,"status":"answered",
            "answered_at":answered["answered_at"],"answer_source":"api"}));
        assert!(answered["answered_at"].is_number());
        assert_eq!(send(&app, "POST", path, &cookie, r#"{"call_id":777}"#).await.2, answered);

        let path = "/api/sync/retry?account=fake-own";
        let (code, _, retried) = send(&app, "POST", path, &cookie, "{}").await;
        assert_eq!((code,retried), (200, json!({"ok":true,"sync":"running","sync_error":""})));
        let (code, _, cooldown) = send(&app, "POST", path, &cookie, "{}").await;
        assert_eq!(code, 429);
        assert_eq!(cooldown["ok"], false);
        assert!(cooldown.get("retry_after_seconds").and_then(Value::as_u64).is_some_and(|seconds| (1..=30).contains(&seconds)));
    }
}
