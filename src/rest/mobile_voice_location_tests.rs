use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Json, Router, http::StatusCode, routing::post};
use serde_json::{Value, json};

use super::{
    account_mode,
    mobile_test_harness::{
        FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
        spawn_fake_mobile_http, spawn_fake_mobile_socket,
    },
    router,
    tests::{login_ok, send},
};
use crate::{
    accounts::SessionMode,
    mobile::{
        chat::parse_location_bubble_body,
        constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS},
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
};

#[tokio::test]
async fn mobile_voice2text_sends_cmd_760_and_caches_for_get() {
    let replies = vec![FakeSocketReply::Json(json!({
        "error_code": 0,
        "data": {
            "cliFileId": 12345_i64,
            "text": "  hello world  ",
            "asr": { "confidence": 0.95 }
        }
    }))];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    assert_eq!(
        send(&app, "GET", "/api/voice2text/12345", "", "")
            .await
            .0,
        401
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/voice2text",
            "",
            r#"{"url":"https://example.invalid/a.aac"}"#,
        )
        .await
        .0,
        401
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/voice2text",
            &cookie,
            r#"{"url":"file:///tmp/a.aac"}"#,
        )
        .await
        .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/voice2text",
            &cookie,
            r#"{"url":"https://example.invalid/a.aac","file_id":0}"#,
        )
        .await
        .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/voice2text",
            &cookie,
            r#"{"url":"https://example.invalid/a.aac","lang":"jp"}"#,
        )
        .await
        .0,
        400
    );

    let (status, _, body) = send(
        &app,
        "POST",
        "/api/voice2text",
        &cookie,
        r#"{"url":"https://example.invalid/a.aac","file_id":12345,"lang":"en","wait":5}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["done"], true);
    assert_eq!(body["req_id"], "12345");
    assert_eq!(body["text"], "hello world");
    assert_eq!(body["error"], Value::Null);
    assert_eq!(body["asr"]["confidence"], 0.95);

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        let call = &recorded[0];
        assert_eq!(call.cmd, 760);
        assert_eq!(call.sub_cmd, 0);
        assert_eq!(call.body[0], CLIENT_TYPE_IOS);
        assert_eq!(&call.body[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&call.body[5..9], &0_i32.to_le_bytes());
        assert_eq!(call.body[9], 1);
        assert_eq!(call.body[10], 0);
        let json_len = i32::from_le_bytes(call.body[11..15].try_into().unwrap()) as usize;
        assert_eq!(call.body.len(), 15 + json_len);
        let wire_payload: Value = serde_json::from_slice(&call.body[15..]).unwrap();
        assert_eq!(
            wire_payload,
            json!({
                "url": "https://example.invalid/a.aac",
                "fileId": 12345_i64,
            })
        );
    }

    let (get_status, _, get_body) =
        send(&app, "GET", "/api/voice2text/12345", &cookie, "").await;
    assert_eq!(get_status, 200, "{get_body}");
    assert_eq!(get_body["ok"], true);
    assert_eq!(get_body["done"], true);
    assert_eq!(get_body["text"], "hello world");
    assert_eq!(get_body["error"], Value::Null);

    let (miss_status, _, miss_body) =
        send(&app, "GET", "/api/voice2text/missing", &cookie, "").await;
    assert_eq!(miss_status, 200, "{miss_body}");
    assert_eq!(miss_body, json!({"ok": true, "done": false}));

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_voice2text_rejects_mismatched_cli_file_id() {
    let replies = vec![
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "cliFileId": 88_i64,
                "text": "wrong reply"
            }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "text": "missing cliFileId"
            }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "cliFileId": null,
                "text": "null cliFileId"
            }
        })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for file_id in [77_i64, 78_i64, 79_i64] {
        let payload = json!({
            "url": "https://example.invalid/a.aac",
            "file_id": file_id,
            "wait": 5,
        })
        .to_string();
        let (status, _, body) = send(&app, "POST", "/api/voice2text", &cookie, payload).await;
        assert_eq!(status, 502, "file_id={file_id}: {body}");
        assert_eq!(body["ok"], false, "file_id={file_id}: {body}");
    }

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_voice2text_wait_zero_returns_immediately_and_emits_webhook() {
    let hooks: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let hooks_cap = Arc::clone(&hooks);
    let hook_srv = FakeZalo::spawn(Router::new().route(
        "/ha",
        post(move |Json(payload): Json<Value>| {
            let hooks_cap = Arc::clone(&hooks_cap);
            async move {
                hooks_cap.lock().unwrap().push(payload);
                StatusCode::OK
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("webhooks.json"),
        &serde_json::to_vec(&json!({
            "message_webhook_url": format!("http://{}/ha", hook_srv.addr),
        }))
        .unwrap(),
    )
    .unwrap();

    let replies = vec![FakeSocketReply::DelayedJson(
        Duration::from_millis(200),
        json!({
            "error_code": 0,
            "data": {
                "cliFileId": 321_i64,
                "text": "late text"
            }
        }),
    )];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let started = std::time::Instant::now();
    let (status, _, body) = send(
        &app,
        "POST",
        "/api/voice2text",
        &cookie,
        r#"{"url":"https://example.invalid/a.aac","file_id":321,"wait":0}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["done"], false);
    assert_eq!(body["req_id"], "321");
    assert!(started.elapsed() < Duration::from_secs(2));

    let mut polled = Value::Null;
    for _ in 0..30 {
        let (get_status, _, get_body) =
            send(&app, "GET", "/api/voice2text/321", &cookie, "").await;
        assert_eq!(get_status, 200, "{get_body}");
        if get_body["done"] == true {
            polled = get_body;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(polled["ok"], true, "{polled}");
    assert_eq!(polled["done"], true, "{polled}");
    assert_eq!(polled["text"], "late text", "{polled}");

    let mut captured_hook: Option<Value> = None;
    for _ in 0..30 {
        if let Some(first) = hooks.lock().unwrap().first().cloned() {
            captured_hook = Some(first);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let hook = captured_hook.expect("expected voice2text webhook delivery");
    assert_eq!(hook["event"], "voice2text", "{hook}");
    assert_eq!(hook["type"], "voice2text.result", "{hook}");
    assert_eq!(hook["req_id"], "321", "{hook}");
    assert_eq!(hook["text"], "late text", "{hook}");
    assert_eq!(hook["error"], Value::Null, "{hook}");

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_voice2text_falls_back_to_http_when_socket_unavailable() {
    let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);

    let zcid = super::mobile_timeline_tests::sample_mobile_session(100).zcid;
    let (fake_http, http_calls) = spawn_fake_mobile_http(&zcid, |_path, _query, _post| {
        (
            StatusCode::OK,
            json!({
                "error_code": 0,
                "data": {
                    "cliFileId": 555_i64,
                    "text": "from http"
                }
            }),
        )
    })
    .await;
    let session = session_with_fake_socket_and_http(
        100,
        closed_port,
        Some(&format!("http://{}", fake_http.addr)),
        &["voice2text"],
    );
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (status, _, body) = send(
        &app,
        "POST",
        "/api/voice2text",
        &cookie,
        r#"{"url":"https://example.invalid/a.aac","file_id":555,"lang":"vi","wait":5}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["done"], true);
    assert_eq!(body["req_id"], "555");
    assert_eq!(body["text"], "from http");

    let calls = http_calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "POST");
    assert_eq!(calls[0].path, "/api/v1/recognize/url");
    // Thân đã giải mã còn kèm tham số chung của mọi POST mã hoá (api_key, call_id, client_type…, xem
    // build_encrypted_post_request) ⇒ chỉ kiểm phần riêng của voice2text.
    let post = &calls[0].decrypted_post;
    assert_eq!(post["url"], "https://example.invalid/a.aac");
    assert_eq!(post["fileId"], 555_i64);
    assert_eq!(post["lang"], 0);
}

#[tokio::test]
async fn mobile_voice2text_falls_back_to_http_when_missing_keyset_without_refresh() {
    let (port, fake_sock) = spawn_fake_mobile_socket(100, vec![]).await;

    let zcid = super::mobile_timeline_tests::sample_mobile_session(100).zcid;
    let (fake_http, http_calls) = spawn_fake_mobile_http(&zcid, |_path, _query, _post| {
        (
            StatusCode::OK,
            json!({
                "error_code": 0,
                "data": {
                    "cliFileId": 666_i64,
                    "text": "from http no keyset"
                }
            }),
        )
    })
    .await;
    let mut session = session_with_fake_socket_and_http(
        100,
        port,
        Some(&format!("http://{}", fake_http.addr)),
        &["voice2text"],
    );
    session.key_set_id = None;
    session.key_set_value = None;
    session.access_token = None;
    session.login_phone = None;
    assert!(!session.has_valid_key_set());
    assert!(!session.can_refresh_key_set());

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (status, _, body) = send(
        &app,
        "POST",
        "/api/voice2text",
        &cookie,
        r#"{"url":"https://example.invalid/a.aac","file_id":666,"lang":"vi","wait":5}"#,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["done"], true);
    assert_eq!(body["req_id"], "666");
    assert_eq!(body["text"], "from http no keyset");

    assert!(fake_sock.recorded.lock().unwrap().is_empty());
    {
        let calls = http_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "POST");
        assert_eq!(calls[0].path, "/api/v1/recognize/url");
        // Thân đã giải mã còn kèm tham số chung của mọi POST mã hoá (api_key, call_id, client_type…, xem
        // build_encrypted_post_request) ⇒ chỉ kiểm phần riêng của voice2text.
        let post = &calls[0].decrypted_post;
        assert_eq!(post["url"], "https://example.invalid/a.aac");
        assert_eq!(post["fileId"], 666_i64);
        assert_eq!(post["lang"], 0);
    }

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_voice2text_records_error_and_emits_webhook_on_instant_failure() {
    let hooks: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let hooks_cap = Arc::clone(&hooks);
    let hook_srv = FakeZalo::spawn(Router::new().route(
        "/ha",
        post(move |Json(payload): Json<Value>| {
            let hooks_cap = Arc::clone(&hooks_cap);
            async move {
                hooks_cap.lock().unwrap().push(payload);
                StatusCode::OK
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("webhooks.json"),
        &serde_json::to_vec(&json!({
            "message_webhook_url": format!("http://{}/ha", hook_srv.addr),
        }))
        .unwrap(),
    )
    .unwrap();

    let mut session = super::mobile_timeline_tests::sample_mobile_session(100);
    session.key_set_id = None;
    session.key_set_value = None;
    session.access_token = None;
    session.login_phone = None;
    session.service_hosts.clear();
    session.socket_servers.clear();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (status1, _, body1) = send(
        &app,
        "POST",
        "/api/voice2text",
        &cookie,
        r#"{"url":"https://example.invalid/a.aac","file_id":654,"wait":5}"#,
    )
    .await;
    assert_eq!(status1, 403, "{body1}");
    assert!(body1["error"].is_string(), "{body1}");

    let (get_status1, _, get_body1) =
        send(&app, "GET", "/api/voice2text/654", &cookie, "").await;
    assert_eq!(get_status1, 200, "{get_body1}");
    assert_eq!(get_body1["done"], true, "{get_body1}");
    assert_eq!(get_body1["text"], "", "{get_body1}");
    assert!(
        get_body1["error"].as_str().is_some_and(|s| !s.is_empty()),
        "{get_body1}"
    );

    let (status2, _, body2) = send(
        &app,
        "POST",
        "/api/voice2text",
        &cookie,
        r#"{"url":"https://example.invalid/a.aac","file_id":655,"wait":0}"#,
    )
    .await;
    assert_eq!(status2, 200, "{body2}");
    assert_eq!(body2["ok"], true, "{body2}");
    assert_eq!(body2["req_id"], "655", "{body2}");

    let mut polled = Value::Null;
    for _ in 0..30 {
        let (get_status, _, get_body) =
            send(&app, "GET", "/api/voice2text/655", &cookie, "").await;
        assert_eq!(get_status, 200, "{get_body}");
        if get_body["done"] == true {
            polled = get_body;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(polled["done"], true, "{polled}");
    assert_eq!(polled["text"], "", "{polled}");
    assert!(
        polled["error"].as_str().is_some_and(|s| !s.is_empty()),
        "{polled}"
    );

    let mut hook_654: Option<Value> = None;
    let mut hook_655: Option<Value> = None;
    for _ in 0..30 {
        {
            let guard = hooks.lock().unwrap();
            if hook_654.is_none() {
                hook_654 = guard.iter().find(|h| h["req_id"] == "654").cloned();
            }
            if hook_655.is_none() {
                hook_655 = guard.iter().find(|h| h["req_id"] == "655").cloned();
            }
        }
        if hook_654.is_some() && hook_655.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for (req_id, hook_opt) in [("654", hook_654), ("655", hook_655)] {
        let hook = hook_opt
            .unwrap_or_else(|| panic!("expected voice2text webhook delivery for req_id={req_id}"));
        assert_eq!(hook["event"], "voice2text", "{hook}");
        assert_eq!(hook["type"], "voice2text.result", "{hook}");
        assert_eq!(hook["req_id"], req_id, "{hook}");
        assert_eq!(hook["text"], "", "{hook}");
        assert!(
            hook["error"].as_str().is_some_and(|s| !s.is_empty()),
            "{hook}"
        );
    }
}

#[tokio::test]
async fn mobile_voice2text_get_and_post_return_401_when_mobile_session_expired() {
    let mut session = super::mobile_timeline_tests::sample_mobile_session(100);
    session.mark_expired(102, "expired");
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (get_status, _, get_body) =
        send(&app, "GET", "/api/voice2text/12345", &cookie, "").await;
    assert_eq!(get_status, 401, "{get_body}");
    assert_eq!(get_body["error"], "chua_dang_nhap");

    let (post_status, _, post_body) = send(
        &app,
        "POST",
        "/api/voice2text",
        &cookie,
        r#"{"url":"https://example.invalid/a.aac"}"#,
    )
    .await;
    assert_eq!(post_status, 401, "{post_body}");
    assert_eq!(post_body["error"], "chua_dang_nhap");
}

#[tokio::test]
async fn mobile_send_location_1to1_and_group_frames() {
    let replies = vec![FakeSocketReply::send_ack(), FakeSocketReply::send_ack()];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    assert_eq!(
        send(
            &app,
            "POST",
            "/api/thread/42/sendlocation",
            &cookie,
            r#"{"lat":95,"lon":106}"#,
        )
        .await
        .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/thread/42/sendlocation",
            &cookie,
            r#"{"lat":10,"lon":200}"#,
        )
        .await
        .0,
        400
    );

    let (status_1to1, _, body_1to1) = send(
        &app,
        "POST",
        "/api/thread/42/sendlocation",
        &cookie,
        r#"{"lat":10.772,"lon":106.698,"title":"Ben Thanh","desc":"Quan 1"}"#,
    )
    .await;
    assert_eq!(status_1to1, 200, "{body_1to1}");
    assert_eq!(body_1to1["ok"], true);

    let (status_grp, _, body_grp) = send(
        &app,
        "POST",
        "/api/thread/99/sendlocation",
        &cookie,
        r#"{"type":"group","lat":21.0285,"lon":105.8542,"title":"Ho Guom"}"#,
    )
    .await;
    assert_eq!(status_grp, 200, "{body_grp}");
    assert_eq!(body_grp["ok"], true);

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);

        let f1 = &recorded[0];
        assert_eq!(f1.cmd, 113);
        assert_eq!(f1.sub_cmd, 43);
        assert_eq!(f1.destination, 42);
        assert_eq!(f1.destination_type, 3);
        let decoded = parse_location_bubble_body(&f1.body).unwrap();
        assert_eq!(decoded["action"], "chat.location.new");
        assert_eq!(decoded["title"], "Ben Thanh");
        assert_eq!(decoded["desc"], "Quan 1");
        assert_eq!(decoded["params"]["lat"], 10.772);
        assert_eq!(decoded["params"]["lon"], 106.698);
        assert_eq!(decoded["params"]["locationName"], "Ben Thanh");
        assert_eq!(decoded["params"]["address"], "Quan 1");

        let f2 = &recorded[1];
        assert_eq!(f2.cmd, 207);
        assert_eq!(f2.sub_cmd, 43);
        assert_eq!(f2.destination, 99);
        assert_eq!(f2.destination_type, 4);
        let decoded_grp = parse_location_bubble_body(&f2.body).unwrap();
        assert_eq!(decoded_grp["action"], "chat.location.new");
        assert_eq!(decoded_grp["params"]["lat"], 21.0285);
        assert_eq!(decoded_grp["params"]["lon"], 105.8542);
        assert_eq!(decoded_grp["params"]["locationName"], "Ho Guom");
    }

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_send_location_via_svc_and_catalog() {
    let replies = vec![FakeSocketReply::send_ack(), FakeSocketReply::send_ack()];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (cat_status, _, cat_body) = send(&app, "GET", "/api/svc/catalog", &cookie, "").await;
    assert_eq!(cat_status, 200, "{cat_body}");
    let services = cat_body["services"].as_array().unwrap();
    let loc_entry = services
        .iter()
        .find(|svc| svc["action"] == "send_location")
        .expect("expected send_location in /api/svc/catalog");
    assert_eq!(loc_entry["status"], "supported", "{loc_entry}");
    assert_eq!(loc_entry["mobile_only"], true, "{loc_entry}");
    assert_eq!(loc_entry["reason"], "", "{loc_entry}");
    assert_eq!(
        cat_body["counts"]["supported"].as_u64(),
        Some(10_u64),
        "{cat_body}"
    );

    let (bad_status, _, bad_body) = send(
        &app,
        "POST",
        "/api/svc/send_location",
        &cookie,
        r#"{"lat":10.772,"lon":106.698}"#,
    )
    .await;
    assert_eq!(bad_status, 400, "{bad_body}");

    let (status_1to1, _, body_1to1) = send(
        &app,
        "POST",
        "/api/svc/send_location",
        &cookie,
        r#"{"thread_id":"42","lat":10.772,"lon":106.698,"title":"Ben Thanh"}"#,
    )
    .await;
    assert_eq!(status_1to1, 200, "{body_1to1}");
    assert_eq!(body_1to1["ok"], true);
    assert_eq!(body_1to1["action"], "send_location");

    let (status_grp, _, body_grp) = send(
        &app,
        "POST",
        "/api/svc/send_location",
        &cookie,
        r#"{"thread_id":"99","type":"group","lat":21.0285,"lon":105.8542,"title":"Ho Guom"}"#,
    )
    .await;
    assert_eq!(status_grp, 200, "{body_grp}");
    assert_eq!(body_grp["ok"], true);
    assert_eq!(body_grp["action"], "send_location");

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);

        let f1 = &recorded[0];
        assert_eq!(f1.cmd, 113);
        assert_eq!(f1.sub_cmd, 43);
        assert_eq!(f1.destination, 42);
        assert_eq!(f1.destination_type, 3);
        let decoded = parse_location_bubble_body(&f1.body).unwrap();
        assert_eq!(decoded["params"]["lat"], 10.772);
        assert_eq!(decoded["params"]["lon"], 106.698);
        assert_eq!(decoded["params"]["locationName"], "Ben Thanh");

        let f2 = &recorded[1];
        assert_eq!(f2.cmd, 207);
        assert_eq!(f2.sub_cmd, 43);
        assert_eq!(f2.destination, 99);
        assert_eq!(f2.destination_type, 4);
        let decoded_grp = parse_location_bubble_body(&f2.body).unwrap();
        assert_eq!(decoded_grp["params"]["lat"], 21.0285);
        assert_eq!(decoded_grp["params"]["lon"], 105.8542);
        assert_eq!(decoded_grp["params"]["locationName"], "Ho Guom");
    }

    fake_sock.peer.abort();
}

#[tokio::test]
async fn pc_send_location_returns_501_chi_che_do_dien_thoai() {
    let loc_err = account_mode::require(SessionMode::Pc, "send_location").unwrap_err();
    assert_eq!(loc_err.status(), StatusCode::NOT_IMPLEMENTED);
    let loc_bytes = axum::body::to_bytes(loc_err.into_body(), 16 * 1024)
        .await
        .unwrap();
    let loc_json: Value = serde_json::from_slice(&loc_bytes).unwrap();
    assert_eq!(loc_json["error"], "chi_che_do_dien_thoai");
    assert_ne!(loc_json["message"], "Tường nhà chỉ có ở chế độ Điện thoại");

    let tl_err = account_mode::require(SessionMode::Pc, "timeline").unwrap_err();
    assert_eq!(tl_err.status(), StatusCode::NOT_IMPLEMENTED);
    let tl_bytes = axum::body::to_bytes(tl_err.into_body(), 16 * 1024)
        .await
        .unwrap();
    let tl_json: Value = serde_json::from_slice(&tl_bytes).unwrap();
    assert_eq!(tl_json["error"], "chi_che_do_dien_thoai");
    assert_eq!(tl_json["message"], "Tường nhà chỉ có ở chế độ Điện thoại");

    let root = Fixture::new();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (cat_status, _, cat_body) = send(&app, "GET", "/api/svc/catalog", &cookie, "").await;
    assert_eq!(cat_status, 200, "{cat_body}");
    let services = cat_body["services"].as_array().unwrap();
    let loc_entry = services
        .iter()
        .find(|svc| svc["action"] == "send_location")
        .expect("expected send_location in /api/svc/catalog");
    assert_eq!(loc_entry["status"], "manual", "{loc_entry}");
    assert_eq!(loc_entry["mobile_only"], true, "{loc_entry}");
    assert_eq!(
        loc_entry["reason"],
        "Tính năng này chỉ có ở chế độ Điện thoại.",
        "{loc_entry}"
    );
    assert_eq!(
        cat_body["counts"]["supported"].as_u64(),
        Some(9_u64),
        "{cat_body}"
    );

    let (status, _, body) = send(
        &app,
        "POST",
        "/api/thread/42/sendlocation",
        &cookie,
        r#"{"lat":10.772,"lon":106.698}"#,
    )
    .await;
    assert_eq!(status, 501, "{body}");
    assert_eq!(body["error"], "chi_che_do_dien_thoai");
    assert_ne!(body["message"], "Tường nhà chỉ có ở chế độ Điện thoại");

    let (svc_status, _, svc_body) = send(
        &app,
        "POST",
        "/api/svc/send_location",
        &cookie,
        r#"{"thread_id":"42","lat":10.772,"lon":106.698}"#,
    )
    .await;
    assert_eq!(svc_status, 501, "{svc_body}");
    assert_eq!(svc_body["error"], "chi_che_do_dien_thoai");
}
