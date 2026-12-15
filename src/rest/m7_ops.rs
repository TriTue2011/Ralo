use std::sync::Arc;

use axum::{Json, extract::{Request,State}, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::json;

use super::{App, error, m7_account, send};

pub(super) async fn call_answered(State(app):State<Arc<App>>,request:Request)->axum::response::Response {
    let caller = super::call_api::caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let calls=match super::call_api::call_service_traced(&app, &request, caller, &path, None){Ok(calls)=>calls,Err(error)=>return error};
    let body=match super::call_api::body_traced(&app.zalo.trace, request, caller, &path).await{Ok(body)=>body,Err(error)=>return error};
    let requested = match super::call_api::id_traced(&app.zalo.trace, &body, caller, &path) {
        Ok(id) => id,
        Err(error) => return error,
    };
    match calls.mark_answered_api(requested) {
        Some(value)=>{
            let cid = value["call_id"].as_u64().map(|n| n as u32);
            super::call_api::trace_rest_call(&app.zalo.trace, cid, caller, &path, StatusCode::OK, None, "");
            Json(value).into_response()
        }
        None=>{
            let existing = super::call_api::existing_call_id_calls(&calls, requested);
            super::call_api::trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::OK, Some("no_live_call"), "");
            Json(json!({"ok":false,"error":"no_live_call"})).into_response()
        }
    }
}

pub(super) async fn retry_sync(State(app): State<Arc<App>>, request: Request) -> Response {
    let account = match m7_account::account(&app, &request) { Ok(account) => account, Err(error) => return error };
    if account.mode() == crate::accounts::SessionMode::Mobile {
        if !account.is_logged_in() {
            let status = account.mobile.status();
            if status.expired_code.is_some() {
                return Json(json!({
                    "ok": false,
                    "sync": "auth_failed",
                    "sync_error": status.expired_reason.unwrap_or_default(),
                }))
                .into_response();
            }
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
        }
        if let Err(error) = send::body(request).await {
            return error;
        }
        if let Err(wait) = account.sync_retry_cooldown() {
            let st = account.mobile.status();
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "ok": false,
                    "sync": if st.connected { "running" } else { "error" },
                    "sync_error": st.last_error.unwrap_or_default(),
                    "retry_after_seconds": wait,
                })),
            )
                .into_response();
        }
        account.mobile.resume();
        account.start_mobile_local_workers();
        return match account.mobile.ensure_connected().await {
            Ok(()) => Json(json!({"ok": true, "sync": "running", "sync_error": ""})).into_response(),
            Err(crate::mobile::login::MobileError::SessionExpired { message, .. }) => Json(json!({
                "ok": false,
                "sync": "auth_failed",
                "sync_error": message,
            }))
            .into_response(),
            Err(e) => Json(json!({
                "ok": false,
                "sync": "error",
                "sync_error": e.to_string(),
            }))
            .into_response(),
        };
    }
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

    #[tokio::test]
    async fn mobile_retry_sync_handles_auth_error_cooldown_and_reconnect_without_pc_calls() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::rest::{
            mobile_test_harness::{
                seed_mobile_account, session_with_fake_socket_and_http, spawn_fake_mobile_socket,
            },
            mobile_timeline_tests::sample_mobile_session,
        };

        let pc_calls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&pc_calls);
        let upstream = FakeZalo::spawn(Router::new().fallback(move || {
            let count = Arc::clone(&count);
            async move {
                count.fetch_add(1, Ordering::SeqCst);
                StatusCode::BAD_GATEWAY
            }
        }))
        .await;

        // 1. Mobile mode without logged-in mobile session -> 401 chua_dang_nhap
        {
            let root = Fixture::new();
            write_private_atomic(
                &root.0.join("accounts.json"),
                br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#,
            )
            .unwrap();
            let app = router_with_endpoints(
                root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
                ZaloEndpoints::loopback(upstream.addr),
            );
            let cookie = login_ok(&app).await;
            let (code, _, body) =
                send(&app, "POST", "/api/sync/retry?account=100", &cookie, "{}").await;
            assert_eq!((code, body), (401, json!({"error": "chua_dang_nhap"})));
        }

        // 2. Expired mobile session -> 200 {"ok": false, "sync": "auth_failed", ...}
        {
            let root = Fixture::new();
            let mut expired = sample_mobile_session(100);
            expired.mark_expired(-100, "phien_het_han_test");
            seed_mobile_account(&root, expired);
            let app = router_with_endpoints(
                root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
                ZaloEndpoints::loopback(upstream.addr),
            );
            let cookie = login_ok(&app).await;
            let (code, _, body) =
                send(&app, "POST", "/api/sync/retry?account=100", &cookie, "{}").await;
            assert_eq!(
                (code, body),
                (
                    200,
                    json!({"ok": false, "sync": "auth_failed", "sync_error": "phien_het_han_test"})
                )
            );
        }

        // 3. Valid mobile session missing keySet -> ensure_connected fails -> sync="error", then 429 cooldown
        {
            let root = Fixture::new();
            seed_mobile_account(&root, sample_mobile_session(100));
            let app = router_with_endpoints(
                root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
                ZaloEndpoints::loopback(upstream.addr),
            );
            let cookie = login_ok(&app).await;
            let (code, _, body) =
                send(&app, "POST", "/api/sync/retry?account=100", &cookie, "{}").await;
            assert_eq!(code, 200);
            assert_eq!(body["ok"], false);
            assert_eq!(body["sync"], "error");
            assert!(body["sync_error"].as_str().is_some_and(|s| !s.is_empty()));

            let (cd_code, _, cd_body) =
                send(&app, "POST", "/api/sync/retry?account=100", &cookie, "{}").await;
            assert_eq!(cd_code, 429);
            assert_eq!(cd_body["ok"], false);
            assert_eq!(cd_body["sync"], "error");
            assert!(
                cd_body
                    .get("retry_after_seconds")
                    .and_then(Value::as_u64)
                    .is_some_and(|seconds| (1..=30).contains(&seconds))
            );
        }

        // 4. Connected mobile session with fake socket -> sync="running", then 429 cooldown
        {
            let (port, fake_sock) = spawn_fake_mobile_socket(100, vec![]).await;
            let root = Fixture::new();
            let session = session_with_fake_socket_and_http(100, port, None, &[]);
            seed_mobile_account(&root, session);
            let app = router_with_endpoints(
                root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
                ZaloEndpoints::loopback(upstream.addr),
            );
            let cookie = login_ok(&app).await;
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let st = send(&app, "GET", "/api/mobile/status?account=100", &cookie, "")
                        .await
                        .2;
                    if st["connected"] == true {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();

            let (code, _, body) =
                send(&app, "POST", "/api/sync/retry?account=100", &cookie, "{}").await;
            assert_eq!(
                (code, body),
                (200, json!({"ok": true, "sync": "running", "sync_error": ""}))
            );

            let (cd_code, _, cd_body) =
                send(&app, "POST", "/api/sync/retry?account=100", &cookie, "{}").await;
            assert_eq!(cd_code, 429);
            assert_eq!(cd_body["ok"], false);
            assert_eq!(cd_body["sync"], "running");
            assert!(
                cd_body
                    .get("retry_after_seconds")
                    .and_then(Value::as_u64)
                    .is_some_and(|seconds| (1..=30).contains(&seconds))
            );

            let _ = send(&app, "POST", "/api/mobile/logout?account=100", &cookie, "{}").await;
            fake_sock.peer.abort();
        }

        assert_eq!(pc_calls.load(Ordering::SeqCst), 0);
    }
}
