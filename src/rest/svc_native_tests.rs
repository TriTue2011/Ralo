use super::*;
use std::{
    collections::{HashMap, VecDeque},
    io::Write as _,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use axum::{extract::Request, http::Method};
use flate2::{Compression, write::GzEncoder};
use crate::zalo::crypto;

const NATIVE_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

fn native_envelope(data: Value) -> Value {
    json!({
        "error_code": 0,
        "data": crypto::session_encrypt(NATIVE_KEY, &json!({"error_code": 0, "data": data})).unwrap()
    })
}

fn decode_request_params(q: &HashMap<String, String>, body_bytes: &[u8], is_get: bool) -> Value {
    let encoded = if is_get {
        q["params"].clone()
    } else {
        let form = reqwest::Url::parse(&format!(
            "http://fake.invalid/?{}",
            String::from_utf8(body_bytes.to_vec()).unwrap()
        ))
        .unwrap();
        form.query_pairs()
            .find(|(k, _)| k == "params")
            .unwrap()
            .1
            .into_owned()
    };
    crypto::postlogin(&json!({"data": encoded}), NATIVE_KEY).unwrap()
}

async fn until_cond(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[derive(Clone, Default)]
struct VoiceCallFake {
    calls: Arc<Mutex<Vec<(String, String, Value)>>>,
    polls: Arc<AtomicUsize>,
    incoming_batches: Arc<Mutex<VecDeque<Value>>>,
    alloc_reply: Arc<Mutex<Option<Value>>>,
}

async fn vc_ctrl_poll(State(state): State<VoiceCallFake>, headers: HeaderMap) -> Json<Value> {
    assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
    state.polls.fetch_add(1, Ordering::Relaxed);
    let batch = state
        .incoming_batches
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| json!({"lastActionId": "synthetic-next"}));
    Json(native_envelope(batch))
}

async fn vc_signal(State(state): State<VoiceCallFake>, request: Request) -> Response {
    let method = request.method().to_string();
    let is_get = request.method() == Method::GET;
    let path = request.uri().path().to_owned();
    assert_eq!(request.headers()[header::COOKIE], "zpw_sek=fake-cookie");
    let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
    let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
    let body = decode_request_params(&q, &bytes, is_get);
    state.calls.lock().unwrap().push((method, path.clone(), body));
    let reply = if path == "/api/voicecall/requestcall" {
        state
            .alloc_reply
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| json!({"ok": true}))
    } else {
        json!({"ok": true})
    };
    Json(native_envelope(reply)).into_response()
}

async fn setup_voicecall() -> (Router, Fixture, FakeZalo, VoiceCallFake, String) {
    let vc = VoiceCallFake::default();
    let server = FakeZalo::spawn(
        Router::new()
            .route("/ctrl/", get(vc_ctrl_poll))
            .route("/api/voicecall/{*path}", get(vc_signal))
            .with_state(vc.clone()),
    )
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": NATIVE_KEY,
            "uid": "fake-own",
            "client": "pc",
            "device_id": "fake-device",
            "poll_ctl_urls": [format!("http://{}/ctrl", server.addr)],
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
    );
    let cookie = login_ok(&app).await;
    (app, root, server, vc, cookie)
}

#[tokio::test]
async fn all_48_native_services_are_not_manual_and_require_auth() {
    let (app, _root, _fake, _state, cookie) = setup().await;
    let table: Value = serde_json::from_str(include_str!("svc_catalog.json")).unwrap();
    let mut native_actions: Vec<String> = Vec::new();
    for (action, entry) in table.as_object().unwrap() {
        if entry["native"] == true {
            assert!(
                entry.get("manual").is_none_or(Value::is_null),
                "{action}: native service must not have manual field"
            );
            native_actions.push(action.clone());
        }
    }
    assert_eq!(native_actions.len(), 48, "expected 48 native services in svc_catalog.json");

    for action in &native_actions {
        let unauth = send(&app, "POST", &format!("/api/svc/{action}"), "", "{}").await;
        assert_eq!(
            (unauth.0, unauth.2),
            (401, json!({"error": "chua_dang_nhap_app"})),
            "{action}"
        );
    }

    for action in &native_actions {
        let resp = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_ne!(resp.0, 501, "{action}: must be dispatched");
        if resp.0 == 409 {
            assert_ne!(
                resp.2["status"], "manual",
                "{action}: must not return manual 409 ({})",
                resp.2
            );
        }
    }
    let _ = send(&app, "POST", "/api/svc/cancel_pull_mobile", &cookie, "{}").await;
}

#[tokio::test]
async fn noi_san_messaging_and_group_services_match_existing_behavior() {
    let (app, root, _fake, state, cookie) = setup().await;

    // 1. get_own_id: zero Zalo calls
    let own_res = send(&app, "POST", "/api/svc/get_own_id", &cookie, "{}").await;
    assert_eq!(own_res.0, 200);
    assert_eq!(own_res.2["data"]["uid"], "fake-own");
    assert_eq!(own_res.2["data"]["own_id"], "fake-own");
    assert!(state.calls.lock().unwrap().is_empty());

    // 2. undo: Ralo schema (user) + zca-js schema (group) + local SQLite recalled: true
    let sent_user = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        r#"{"message":"fake-undo-user"}"#,
    )
    .await
    .2;
    let user_msg_id = sent_user["data"]["msgId"].clone();
    let user_cli_id = sent_user["message"]["client_id"].clone();
    let undo_user = send(
        &app,
        "POST",
        "/api/svc/undo",
        &cookie,
        json!({"thread_id": "fake-peer", "msg_id": user_msg_id, "cli_msg_id": user_cli_id})
            .to_string(),
    )
    .await;
    assert_eq!(undo_user.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/undo");
        assert_eq!(body["toid"], "fake-peer");
        assert_eq!(body["msgId"], user_msg_id);
        let expected_user_cli_u64 = user_cli_id.as_str().unwrap().parse::<u64>().unwrap();
        assert_eq!(body["cliMsgIdUndo"], expected_user_cli_u64);
    }
    let user_hist = send(&app, "GET", "/api/thread/fake-peer/history", &cookie, "").await.2;
    assert_eq!(user_hist["messages"][0]["recalled"], true);

    let sent_grp = send(
        &app,
        "POST",
        "/api/thread/fake-group/send",
        &cookie,
        r#"{"type":"group","message":"fake-undo-group"}"#,
    )
    .await
    .2;
    let grp_msg_id = sent_grp["data"]["msgId"].clone();
    let grp_cli_id = sent_grp["message"]["client_id"].clone();
    let undo_grp = send(
        &app,
        "POST",
        "/api/svc/undo",
        &cookie,
        json!({"threadId": "fake-group", "type": 1, "msgId": grp_msg_id, "cliMsgId": grp_cli_id})
            .to_string(),
    )
    .await;
    assert_eq!(undo_grp.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/undomsg");
        assert_eq!(body["grid"], "fake-group");
        assert_eq!(body["msgId"], grp_msg_id);
        let expected_grp_cli_u64 = grp_cli_id.as_str().unwrap().parse::<u64>().unwrap();
        assert_eq!(body["cliMsgIdUndo"], expected_grp_cli_u64);
        assert_eq!(body["visibility"], 0);
        assert_eq!(body["imei"], "fake-device");
    }
    let store = Store::open(&root.0, "fake-own").unwrap();
    let (grp_rows, _) = store.history("group", "fake-group", 10, 0, None).unwrap();
    assert_eq!(grp_rows[0]["recalled"], true);

    // 3. send_seen_event: raw messages array (seenv2 + mark_read) and thread_id+msg_ids (seen v1)
    store
        .record(
            "user",
            "fake-seen-peer",
            &json!({
                "id": "9001",
                "sender_id": "fake-seen-peer",
                "time": 1700000000_i64,
                "direction": "in",
                "is_self": false,
                "raw": {
                    "msgId": "9001",
                    "cliMsgId": "8001",
                    "uidFrom": "fake-seen-peer",
                    "idTo": "fake-own",
                    "msgType": "webchat",
                    "ts": 1700000000000_i64
                }
            }),
        )
        .unwrap();
    let seen_raw = send(
        &app,
        "POST",
        "/api/svc/send_seen_event",
        &cookie,
        json!({
            "messages": [{
                "msgId": "9001",
                "cliMsgId": "8001",
                "uidFrom": "fake-seen-peer",
                "idTo": "fake-own",
                "msgType": "webchat",
                "ts": 1700000000000_i64
            }]
        })
        .to_string(),
    )
    .await;
    assert_eq!(seen_raw.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/seenv2");
        assert_eq!(body["imei"], "fake-device");
        let infos: Value = serde_json::from_str(body["msgInfos"].as_str().unwrap()).unwrap();
        assert_eq!(infos["senderId"], "fake-seen-peer");
        assert_eq!(infos["data"][0]["gmi"], "9001");
        assert_eq!(infos["data"][0]["cmi"], "8001");
    }
    let threads = store.threads().unwrap();
    let seen_thread = threads
        .iter()
        .find(|t| t["thread_id"] == "fake-seen-peer")
        .unwrap();
    assert_eq!(seen_thread["unread"], 0);

    let seen_v1_user = send(
        &app,
        "POST",
        "/api/svc/send_seen_event",
        &cookie,
        json!({"thread_id": "fake-seen-v1-u", "msg_ids": ["111", "222"]}).to_string(),
    )
    .await;
    assert_eq!(seen_v1_user.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/message/seen");
        assert_eq!(body["senderId"], "fake-seen-v1-u");
        assert_eq!(body["msg_ids"], json!([111, 222]));
    }

    let seen_v1_grp = send(
        &app,
        "POST",
        "/api/svc/send_seen_event",
        &cookie,
        json!({"thread_id": "fake-seen-v1-g", "type": "group", "msg_ids": [333]}).to_string(),
    )
    .await;
    assert_eq!(seen_v1_grp.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/group/seen");
        assert_eq!(body["grid"], "fake-seen-v1-g");
        assert_eq!(body["msg_ids"], json!([333]));
    }

    // 4. send_delivered_event: raw messages array + thread_id/msg_ids for user & group
    let deliv_raw_u = send(
        &app,
        "POST",
        "/api/svc/send_delivered_event",
        &cookie,
        json!({
            "messages": [{
                "msgId": "7001",
                "cliMsgId": "7002",
                "uidFrom": "fake-deliv-u",
                "idTo": "fake-own",
                "msgType": "webchat"
            }]
        })
        .to_string(),
    )
    .await;
    assert_eq!(deliv_raw_u.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/deliveredv2");
        let infos: Value = serde_json::from_str(body["msgInfos"].as_str().unwrap()).unwrap();
        assert_eq!(infos["seen"], 0);
        assert_eq!(infos["data"][0]["gmi"], "7001");
        assert_eq!(infos["data"][0]["cmi"], "7002");
    }

    let deliv_ids_g = send(
        &app,
        "POST",
        "/api/svc/send_delivered_event",
        &cookie,
        json!({"thread_id": "fake-deliv-g", "type": "group", "msg_ids": ["7003"]}).to_string(),
    )
    .await;
    assert_eq!(deliv_ids_g.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/deliveredv2");
        assert_eq!(body["imei"], "fake-device");
        let infos: Value = serde_json::from_str(body["msgInfos"].as_str().unwrap()).unwrap();
        assert_eq!(infos["grid"], "fake-deliv-g");
        assert_eq!(infos["seen"], 0);
        assert_eq!(infos["data"][0]["gmi"], "7003");
    }

    let deliv_msgs_alias = send(
        &app,
        "POST",
        "/api/svc/send_delivered_event",
        &cookie,
        json!({"thread_id": "fake-deliv-msgs", "msgs": ["7004"]}).to_string(),
    )
    .await;
    assert_eq!(deliv_msgs_alias.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/deliveredv2");
        let infos: Value = serde_json::from_str(body["msgInfos"].as_str().unwrap()).unwrap();
        assert_eq!(infos["data"][0]["gmi"], "7004");
    }

    // 5. update_pin_conversations: default v2 (pin/unpin) and explicit v1 (version: 7)
    let pin_v2 = send(
        &app,
        "POST",
        "/api/svc/update_pin_conversations",
        &cookie,
        json!({"thread_id": "fake-pin-u"}).to_string(),
    )
    .await;
    assert_eq!(pin_v2.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/pinconvers/updatev2");
        assert_eq!(body, &json!({"actionType": 1, "conversations": ["ufake-pin-u"]}));
    }

    let unpin_v2 = send(
        &app,
        "POST",
        "/api/svc/update_pin_conversations",
        &cookie,
        json!({"thread_ids": ["fake-pin-g"], "type": "group", "pinned": false}).to_string(),
    )
    .await;
    assert_eq!(unpin_v2.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/pinconvers/updatev2");
        assert_eq!(body, &json!({"actionType": 2, "conversations": ["gfake-pin-g"]}));
    }

    let pin_v1 = send(
        &app,
        "POST",
        "/api/svc/update_pin_conversations",
        &cookie,
        json!({"conversations": ["u10", "g20"], "version": 7}).to_string(),
    )
    .await;
    assert_eq!(pin_v1.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/pinconvers/update");
        assert_eq!(
            body,
            &json!({"conversations": ["u10", "g20"], "version": 7, "imei": "fake-device"})
        );
    }

    // 6. get_group_info_v2: missing group_id -> 400, default v2 -> /api/group/getgi/v2, v1: true -> /api/group/getgi
    assert_eq!(
        send(&app, "POST", "/api/svc/get_group_info_v2", &cookie, "{}")
            .await
            .0,
        400
    );
    let gi_v2 = send(
        &app,
        "POST",
        "/api/svc/get_group_info_v2",
        &cookie,
        json!({"group_id": "fake-gi"}).to_string(),
    )
    .await;
    assert_eq!(gi_v2.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/group/getgi/v2");
        assert_eq!(body["grid"], "fake-gi");
        assert_eq!(body["mpage"], 1);
        assert_eq!(body["mcount"], 50);
    }

    let gi_v1 = send(
        &app,
        "POST",
        "/api/svc/get_group_info_v2",
        &cookie,
        json!({"group_id": "fake-gi", "v1": true, "page": 2, "count": 25, "version": 3})
            .to_string(),
    )
    .await;
    assert_eq!(gi_v1.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/group/getgi");
        assert_eq!(body["grid"], "fake-gi");
        assert_eq!(body["mpage"], 2);
        assert_eq!(body["mcount"], 25);
        assert_eq!(body["version"], 3);
    }
}

#[tokio::test]
async fn noi_san_sync_services_and_ssrf_checks() {
    let captured: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = captured.clone();

    let plain_payload = json!({"msgs": []}).to_string().into_bytes();
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(
        json!({
            "msgs": [{
                "msgId": "sync-1",
                "cliMsgId": "101",
                "uidFrom": "fake-peer",
                "idTo": "fake-own",
                "msgType": "webchat",
                "content": "hello from transfer sync",
                "ts": 1700000000000_i64
            }]
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    let gz_payload = gz.finish().unwrap();

    let mut tlv = Vec::new();
    for (ty, v) in [
        (2_u32, b"3DDC0E4EC679E73595356445C5EFAED8".to_vec()),
        (3_u32, 256_u32.to_be_bytes().to_vec()),
        (4_u32, 0_u32.to_be_bytes().to_vec()),
    ] {
        tlv.extend_from_slice(&ty.to_be_bytes());
        tlv.extend_from_slice(&(v.len() as u32).to_be_bytes());
        tlv.extend_from_slice(&v);
    }
    let mut extra_backup = vec![7_u8; 96];
    extra_backup.extend_from_slice(&[0_u8; 32]);
    extra_backup.extend_from_slice(&tlv);
    extra_backup.extend_from_slice(&(tlv.len() as u32).to_le_bytes());
    extra_backup.extend_from_slice(&[0_u8; 32]);
    let extra_backup_len = extra_backup.len() as u64;

    let sync_api = move |request: Request| {
        let cap = cap_clone.clone();
        async move {
            let method = request.method().to_string();
            let is_get = request.method() == Method::GET;
            let path = request.uri().path().to_owned();
            let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
            let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let body = decode_request_params(&q, &bytes, is_get);
            cap.lock().unwrap().push((method, path, body));
            Json(native_envelope(json!({"status": "ok"})))
        }
    };

    let sync_fake = FakeZalo::spawn(
        Router::new()
            .route("/api/message/pull_mobile_msg", get(sync_api.clone()))
            .route("/api/message/cancel_pull_mobile_msg", get(sync_api))
            .route("/syncv2/plain", get(move || {
                let plain_payload = plain_payload.clone();
                async move { (StatusCode::OK, plain_payload).into_response() }
            }))
            .route("/syncv2/gzip", get(move || {
                let gz_payload = gz_payload.clone();
                async move { (StatusCode::OK, gz_payload).into_response() }
            }))
            .route("/backup/plain", get(|| async { (StatusCode::OK, vec![5_u8; 64]).into_response() }))
            .route("/backup/extra", get(move || {
                let extra_backup = extra_backup.clone();
                async move { (StatusCode::OK, extra_backup).into_response() }
            })),
    )
    .await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": NATIVE_KEY,
            "uid": "fake-own",
            "client": "pc",
            "device_id": "fake-device",
            "service_map": {"file": [format!("http://{}", sync_fake.addr)]},
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(sync_fake.addr),
    );
    let cookie = login_ok(&app).await;

    // 1. request_sync_from_phone: start -> 200, busy -> 409 dang_dong_bo, cancel, start_full -> 200
    let start1 = send(&app, "POST", "/api/svc/request_sync_from_phone", &cookie, "{}").await;
    assert_eq!(start1.0, 200);
    assert_eq!(start1.2["data"]["busy"], true);
    assert_eq!(start1.2["data"]["stage"], "requesting");
    let busy = send(&app, "POST", "/api/svc/request_sync_from_phone", &cookie, "{}").await;
    assert_eq!((busy.0, busy.2), (409, json!({"error": "dang_dong_bo"})));
    let cancelled = send(&app, "POST", "/api/svc/cancel_pull_mobile", &cookie, "{}").await;
    assert_eq!(cancelled.0, 200);
    assert_eq!(cancelled.2["data"]["busy"], false);

    let start_full = send(
        &app,
        "POST",
        "/api/svc/request_sync_from_phone",
        &cookie,
        r#"{"full":true}"#,
    )
    .await;
    assert_eq!(start_full.0, 200);
    assert_eq!(start_full.2["data"]["busy"], true);
    let _ = send(&app, "POST", "/api/svc/cancel_pull_mobile", &cookie, "{}").await;

    // 2. pull_mobile & cancel_pull_mobile: default + direct (with public_key)
    let pm_def = send(&app, "POST", "/api/svc/pull_mobile", &cookie, "{}").await;
    assert_eq!(pm_def.0, 200);
    assert_eq!(pm_def.2["data"]["busy"], true);
    let cm_def = send(&app, "POST", "/api/svc/cancel_pull_mobile", &cookie, "{}").await;
    assert_eq!(cm_def.0, 200);
    assert_eq!(cm_def.2["data"]["busy"], false);

    let pm_dir = send(
        &app,
        "POST",
        "/api/svc/pull_mobile",
        &cookie,
        json!({"public_key": "fake-pk", "temp_key": "fake-tk", "from_seq_id": 10, "min_seq_id": 5})
            .to_string(),
    )
    .await;
    assert_eq!(pm_dir.0, 200);
    assert_eq!(pm_dir.2["data"]["status"], "ok");
    {
        let calls = captured.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/message/pull_mobile_msg");
        assert_eq!(body["public_key"], "fake-pk");
        assert_eq!(body["temp_key"], "fake-tk");
        assert_eq!(body["from_seq_id"], 10);
        assert_eq!(body["min_seq_id"], 5);
        assert_eq!(body["imei"], "fake-device");
    }

    let cm_dir = send(
        &app,
        "POST",
        "/api/svc/cancel_pull_mobile",
        &cookie,
        json!({"public_key": "fake-pk"}).to_string(),
    )
    .await;
    assert_eq!(cm_dir.0, 200);
    {
        let calls = captured.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/message/cancel_pull_mobile_msg");
        assert_eq!(body["public_key"], "fake-pk");
        assert_eq!(body["imei"], "fake-device");
    }

    // 3. download_transfer_sync & get_sync_data: 400 missing url, 502 SSRF, 200 payloads
    for action in ["download_transfer_sync", "get_sync_data"] {
        assert_eq!(
            send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}")
                .await
                .0,
            400,
            "{action}"
        );
        for blocked in ["https://evil.invalid/x", "http://127.0.0.1/x"] {
            let res = send(
                &app,
                "POST",
                &format!("/api/svc/{action}"),
                &cookie,
                json!({"url": blocked}).to_string(),
            )
            .await;
            assert_eq!(
                (res.0, res.2),
                (502, json!({"error": "url_zalo_bi_chan"})),
                "{action} {blocked}"
            );
        }
    }

    let dl_no_imp = send(
        &app,
        "POST",
        "/api/svc/download_transfer_sync",
        &cookie,
        json!({"url": format!("http://{}/syncv2/plain", sync_fake.addr), "import": false})
            .to_string(),
    )
    .await;
    assert_eq!(dl_no_imp.0, 200);
    assert_eq!(dl_no_imp.2["data"]["imported"], false);
    assert_eq!(dl_no_imp.2["data"]["partitions"], 1);

    let dl_imp = send(
        &app,
        "POST",
        "/api/svc/download_transfer_sync",
        &cookie,
        json!({"url": format!("http://{}/syncv2/gzip", sync_fake.addr), "import": true})
            .to_string(),
    )
    .await;
    assert_eq!(dl_imp.0, 200);
    assert_eq!(dl_imp.2["data"]["imported"], true);
    assert_eq!(dl_imp.2["data"]["added"], 1);
    assert_eq!(dl_imp.2["data"]["threads"], 1);

    let sd_plain = send(
        &app,
        "POST",
        "/api/svc/get_sync_data",
        &cookie,
        json!({"url": format!("http://{}/backup/plain", sync_fake.addr)}).to_string(),
    )
    .await;
    assert_eq!(sd_plain.0, 200);
    assert_eq!(
        sd_plain.2["data"],
        json!({"bytes": 64, "has_extra_info": false, "encrypted_bytes": 64})
    );

    let sd_extra = send(
        &app,
        "POST",
        "/api/svc/get_sync_data",
        &cookie,
        json!({"url": format!("http://{}/backup/extra", sync_fake.addr)}).to_string(),
    )
    .await;
    assert_eq!(sd_extra.0, 200);
    assert_eq!(
        sd_extra.2["data"],
        json!({"bytes": extra_backup_len, "has_extra_info": true, "encrypted_bytes": 96})
    );
}

#[tokio::test]
async fn noi_san_call_services_enforce_params_and_live_call() {
    let (app, _root, _server, vc, cookie) = setup_voicecall().await;

    // Idle checks (no active call)
    for action in ["send_voice_call", "request_voice_call", "send_request_voice_call"] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(res.0, 400, "{action}");
        assert_eq!(res.2["error"], "thieu callee_id", "{action}");
    }
    for action in [
        "ring_ring_voice_call",
        "answer_ack_voice_call",
        "cancel_voice_call",
        "log_end_voice_call",
        "request_audio_to_video_call",
        "update_call_media_state",
        "create_rtc_session",
    ] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!((res.0, res.2), (409, json!({"error": "no_live_call"})), "{action}");
    }
    let ans_idle = send(&app, "POST", "/api/svc/answer_voice_call", &cookie, "{}").await;
    assert_eq!((ans_idle.0, ans_idle.2), (409, json!({"error": "no_incoming_call"})));

    let end_idle = send(&app, "POST", "/api/svc/end_voice_call", &cookie, "{}").await;
    assert_eq!(end_idle.0, 200);
    assert_eq!(
        end_idle.2["data"],
        json!({"ok": true, "ended_call_id": null, "zalo_endcall_ok": false, "zalo_error": "no_live_call"})
    );

    let ctrl = send(&app, "POST", "/api/svc/create_controller", &cookie, "{}").await;
    assert_eq!(ctrl.0, 200);
    assert_eq!(ctrl.2["data"]["ready"], true);
    assert!(ctrl.2["data"]["snapshot"].is_object());

    // Direct stateless voicecall helpers: request_voice_call + send_request_voice_call
    for (call_id, payload, expected_type_req) in [
        (501_u32, json!({"callee_id": "fake-callee", "call_id": 501, "video": true}), 3_i64),
        (502_u32, json!({"callee_id": "fake-callee", "call_id": 502, "type": "audio"}), 1_i64),
        (503_u32, json!({"callee_id": "fake-callee", "call_id": 503, "type": "video"}), 3_i64),
    ] {
        let req_vc = send(
            &app,
            "POST",
            "/api/svc/request_voice_call",
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(req_vc.0, 200);
        let calls = vc.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/voicecall/requestcall");
        assert_eq!(body["calleeId"], "fake-callee");
        assert_eq!(body["callId"], call_id);
        assert_eq!(body["typeRequest"], expected_type_req);
        assert_eq!(body["imei"], "fake-device");
    }

    let send_req_vc = send(
        &app,
        "POST",
        "/api/svc/send_request_voice_call",
        &cookie,
        json!({
            "callee_id": "fake-callee",
            "call_id": 501,
            "session": "sess-501",
            "rtp_address": "127.0.0.1:4400",
            "rtcp_address": "127.0.0.1:4401",
            "sub_command": 3
        })
        .to_string(),
    )
    .await;
    assert_eq!(send_req_vc.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/voicecall/request");
        assert_eq!(body["calleeId"], "fake-callee");
        assert_eq!(body["callId"], 501);
        assert_eq!(body["session"], "sess-501");
        assert_eq!(body["rtpAddress"], "127.0.0.1:4400");
        assert_eq!(body["rtcpAddress"], "127.0.0.1:4401");
        assert_eq!(body["subCommand"], 3);
    }

    // Incoming call 777 via /ctrl/ poll batch
    vc.incoming_batches.lock().unwrap().push_back(json!({
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": json!({
                    "act": "request",
                    "callId": 777,
                    "callerId": "synthetic-peer",
                    "callerName": "Synthetic caller",
                    "session": "012345678901234567890123456789ab",
                    "rtpAddress": "127.0.0.1:4400",
                    "rtcpAddress": "127.0.0.1:4401",
                    "params": {"ts": crate::auth::now() * 1000.0}
                }).to_string()
            }
        }]
    }));
    until_cond(|| {
        vc.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, p, _)| p == "/api/voicecall/ringring")
    })
    .await;
    assert!(vc.polls.load(Ordering::Relaxed) >= 1);

    let rr = send(
        &app,
        "POST",
        "/api/svc/ring_ring_voice_call",
        &cookie,
        json!({"call_id": 777, "status": 0}).to_string(),
    )
    .await;
    assert_eq!(rr.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/ringring");
        assert_eq!(body["callId"], 777);
        assert_eq!(body["callerId"], "synthetic-peer");
        assert_eq!(body["status"], 0);
    }

    let ans = send(
        &app,
        "POST",
        "/api/svc/answer_voice_call",
        &cookie,
        json!({"call_id": 777}).to_string(),
    )
    .await;
    assert_eq!(ans.0, 200, "{}", ans.2);
    assert_eq!(ans.2["data"]["ok"], true);
    assert_eq!(ans.2["data"]["status"], "answered");
    assert_eq!(ans.2["data"]["connected"], false);

    let ack = send(
        &app,
        "POST",
        "/api/svc/answer_ack_voice_call",
        &cookie,
        json!({"call_id": 777}).to_string(),
    )
    .await;
    assert_eq!(ack.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/answerack");
        assert_eq!(body["callId"], 777);
        assert_eq!(body["calleeId"], "synthetic-peer");
        assert_eq!(body["status"], 0);
    }

    let media_state = send(
        &app,
        "POST",
        "/api/svc/update_call_media_state",
        &cookie,
        json!({"call_id": 777, "is_on_cam": true, "is_on_mic": false, "data": "ok"}).to_string(),
    )
    .await;
    assert_eq!(media_state.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/conf");
        assert_eq!(body["callId"], 777);
        assert_eq!(body["isOnCam"], 1);
        assert_eq!(body["isOnMic"], 0);
        assert_eq!(body["data"], "ok");
    }

    let media_alias = send(
        &app,
        "POST",
        "/api/svc/update_call_media_state",
        &cookie,
        json!({"call_id": 777, "camera": false, "mic": true}).to_string(),
    )
    .await;
    assert_eq!(media_alias.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/conf");
        assert_eq!(body["callId"], 777);
        assert_eq!(body["isOnCam"], 0);
        assert_eq!(body["isOnMic"], 1);
    }

    let a2v_accept = send(
        &app,
        "POST",
        "/api/svc/request_audio_to_video_call",
        &cookie,
        json!({"call_id": 777, "accept": true}).to_string(),
    )
    .await;
    assert_eq!(a2v_accept.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/requestaudio2video");
        assert_eq!(body["callId"], 777);
        assert_eq!(body["uidTo"], "synthetic-peer");
        assert_eq!(body["status"], 2);
    }

    let rtc = send(
        &app,
        "POST",
        "/api/svc/create_rtc_session",
        &cookie,
        json!({"call_id": 777}).to_string(),
    )
    .await;
    assert_eq!(rtc.0, 200);
    assert_eq!(rtc.2["data"]["call_id"], 777);
    assert_eq!(rtc.2["data"]["status"], "answered");

    let end_in = send(
        &app,
        "POST",
        "/api/svc/end_voice_call",
        &cookie,
        json!({"call_id": 777}).to_string(),
    )
    .await;
    assert_eq!(end_in.0, 200);
    assert_eq!(end_in.2["data"]["ended_call_id"], 777);
    assert_eq!(end_in.2["data"]["zalo_endcall_ok"], true);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls
            .iter()
            .rev()
            .find(|(_, p, _)| !p.ends_with("/logendcall"))
            .expect("missing endcall");
        assert_eq!(path, "/api/voicecall/endcall");
        assert_eq!(body["callId"], 777);
        assert_eq!(body["status"], 3);
    }

    let log_end = send(
        &app,
        "POST",
        "/api/svc/log_end_voice_call",
        &cookie,
        json!({"call_id": 777}).to_string(),
    )
    .await;
    assert_eq!(log_end.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/logendcall");
        assert_eq!(body["call_id"], 777);
        assert_eq!(body["partner_id"], "synthetic-peer");
        assert_eq!(body["status"], 50);
        assert_eq!(body["role"], false);
    }

    // Outgoing call via send_voice_call -> requestcall + request -> upgrade_video (status 1) -> cancel_voice_call
    *vc.alloc_reply.lock().unwrap() = Some(json!({
        "sessId": "012345678901234567890123456789ab",
        "fromId": 0x11111111_u32,
        "toId": 0x22222222_u32,
        "servers": [{"rtpaddr": "127.0.0.1:4400", "rtcpaddr": "127.0.0.1:4401"}]
    }));
    let out_call = send(
        &app,
        "POST",
        "/api/svc/send_voice_call",
        &cookie,
        json!({"callee_id": "fake-callee-out", "type": "audio"}).to_string(),
    )
    .await;
    assert_eq!(out_call.0, 200, "{}", out_call.2);
    assert_eq!(out_call.2["data"]["request_sent"], true);
    let out_cid = out_call.2["data"]["call_id"].as_u64().unwrap() as u32;
    {
        let calls = vc.calls.lock().unwrap();
        let (_, _, req_body) = calls
            .iter()
            .rev()
            .find(|(_, p, _)| p == "/api/voicecall/requestcall")
            .expect("missing requestcall");
        assert_eq!(req_body["typeRequest"], 1);
    }

    // Cancel while sent -> sends /api/voicecall/cancel
    let cancel_out = send(
        &app,
        "POST",
        "/api/svc/cancel_voice_call",
        &cookie,
        json!({"call_id": out_cid}).to_string(),
    )
    .await;
    assert_eq!(cancel_out.0, 200);
    assert_eq!(cancel_out.2["data"]["ended_call_id"], out_cid);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls
            .iter()
            .rev()
            .find(|(_, p, _)| !p.ends_with("/logendcall"))
            .expect("missing cancel");
        assert_eq!(path, "/api/voicecall/cancel");
        assert_eq!(body["callId"], out_cid);
    }

    // Second outgoing call -> mark answered -> request_audio_to_video_call upgrade (status 1)
    let out_call2 = send(
        &app,
        "POST",
        "/api/svc/send_voice_call",
        &cookie,
        json!({"callee_id": "fake-callee-out"}).to_string(),
    )
    .await;
    assert_eq!(out_call2.0, 200);
    let out_cid2 = out_call2.2["data"]["call_id"].as_u64().unwrap() as u32;
    let ans_api = send(
        &app,
        "POST",
        "/api/call/answered",
        &cookie,
        json!({"call_id": out_cid2}).to_string(),
    )
    .await;
    assert_eq!(ans_api.0, 200);
    until_cond(|| {
        vc.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, p, b)| p == "/api/voicecall/answerack" && b["callId"] == out_cid2)
    })
    .await;
    let a2v_up = send(
        &app,
        "POST",
        "/api/svc/request_audio_to_video_call",
        &cookie,
        json!({"call_id": out_cid2}).to_string(),
    )
    .await;
    assert_eq!(a2v_up.0, 200);
    assert_eq!(a2v_up.2["data"], json!({"call_id": out_cid2, "upgraded": true}));
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls
            .iter()
            .rev()
            .find(|(_, p, b)| {
                p == "/api/voicecall/requestaudio2video" && b["callId"] == out_cid2
            })
            .expect("missing requestaudio2video");
        assert_eq!(path, "/api/voicecall/requestaudio2video");
        assert_eq!(body["callId"], out_cid2);
        assert_eq!(body["uidTo"], "fake-callee-out");
        assert_eq!(body["status"], 1);
    }
    let _ = send(
        &app,
        "POST",
        "/api/svc/end_voice_call",
        &cookie,
        json!({"call_id": out_cid2}).to_string(),
    )
    .await;

    let out_vid = send(
        &app,
        "POST",
        "/api/svc/send_voice_call",
        &cookie,
        json!({"callee_id": "fake-callee-vid", "type": "video"}).to_string(),
    )
    .await;
    assert_eq!(out_vid.0, 200, "{}", out_vid.2);
    let out_vid_cid = out_vid.2["data"]["call_id"].as_u64().unwrap() as u32;
    {
        let calls = vc.calls.lock().unwrap();
        let (_, _, req_body) = calls
            .iter()
            .rev()
            .find(|(_, p, _)| p == "/api/voicecall/requestcall")
            .expect("missing video requestcall");
        assert_eq!(req_body["typeRequest"], 3);
    }
    let _ = send(
        &app,
        "POST",
        "/api/svc/cancel_voice_call",
        &cookie,
        json!({"call_id": out_vid_cid}).to_string(),
    )
    .await;
}

#[tokio::test]
async fn moi_lam_update_active_status() {
    let (app, _root, _fake, state, cookie) = setup().await;
    assert_eq!(
        send(&app, "POST", "/api/svc/update_active_status", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/svc/update_active_status",
            &cookie,
            r#"{"active":"invalid"}"#
        )
        .await
        .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/svc/update_active_status",
            &cookie,
            r#"{"active":2}"#
        )
        .await
        .0,
        400
    );
    assert!(state.calls.lock().unwrap().is_empty());

    let ping = send(
        &app,
        "POST",
        "/api/svc/update_active_status",
        &cookie,
        r#"{"active":true}"#,
    )
    .await;
    assert_eq!(ping.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/social/profile/ping");
        assert_eq!(body, &json!({"status": 1, "imei": "fake-device"}));
    }

    let deactive = send(
        &app,
        "POST",
        "/api/svc/update_active_status",
        &cookie,
        r#"{"active":false}"#,
    )
    .await;
    assert_eq!(deactive.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/social/profile/deactive");
        assert_eq!(body, &json!({"status": 0, "imei": "fake-device"}));
    }

    let ka = send(
        &app,
        "POST",
        "/api/svc/update_active_status",
        &cookie,
        r#"{"mode":"keepalive"}"#,
    )
    .await;
    assert_eq!(ka.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/keepalive");
        assert_eq!(body, &json!({"imei": "fake-device"}));
    }
}

#[tokio::test]
async fn moi_lam_undo_multi_message() {
    let (app, root, _fake, state, cookie) = setup().await;
    for bad_body in [
        "{}",
        r#"{"thread_id":"u1"}"#,
        r#"{"thread_id":"u1","msgs":[]}"#,
        r#"{"thread_id":"u1","msgs":[123]}"#,
        r#"{"thread_id":"u1","msgs":[{}]}"#,
    ] {
        assert_eq!(
            send(&app, "POST", "/api/svc/undo_multi_message", &cookie, bad_body)
                .await
                .0,
            400,
            "{bad_body}"
        );
    }

    // 1-1 user
    let m1 = send(
        &app,
        "POST",
        "/api/thread/fake-mu/send",
        &cookie,
        r#"{"message":"m1"}"#,
    )
    .await
    .2;
    let m2 = send(
        &app,
        "POST",
        "/api/thread/fake-mu/send",
        &cookie,
        r#"{"message":"m2"}"#,
    )
    .await
    .2;
    let u_res = send(
        &app,
        "POST",
        "/api/svc/undo_multi_message",
        &cookie,
        json!({
            "thread_id": "fake-mu",
            "msgs": [
                {"msg_id": m1["data"]["msgId"], "cli_msg_id": m1["message"]["client_id"]},
                {"msg_id": m2["data"]["msgId"], "cli_msg_id": m2["message"]["client_id"]}
            ]
        })
        .to_string(),
    )
    .await;
    assert_eq!(u_res.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/undomulti");
        assert_eq!(body["toid"], "fake-mu");
        assert_eq!(body["msgs"].as_array().unwrap().len(), 2);
        assert!(body["clientId"].is_u64());
        assert_eq!(body["imei"], "fake-device");
    }
    let u_hist = send(&app, "GET", "/api/thread/fake-mu/history", &cookie, "").await.2;
    assert_eq!(u_hist["messages"][0]["recalled"], true);
    assert_eq!(u_hist["messages"][1]["recalled"], true);

    // Group
    let store = Store::open(&root.0, "fake-own").unwrap();
    for (mid, cmi) in [("gm1", 11_u64), ("gm2", 12_u64)] {
        store
            .record(
                "group",
                "fake-mg",
                &json!({
                    "id": mid,
                    "sender_id": "fake-own",
                    "time": 1700000000_i64,
                    "direction": "out",
                    "is_self": true,
                    "raw": {"msgId": mid, "cliMsgId": cmi.to_string(), "idTo": "fake-mg", "msgType": "webchat"}
                }),
            )
            .unwrap();
    }
    let g_res = send(
        &app,
        "POST",
        "/api/svc/undo_multi_message",
        &cookie,
        json!({
            "thread_id": "fake-mg",
            "type": "group",
            "msgs": [
                {"msg_id": "gm1", "cli_msg_id": 11},
                {"msg_id": "gm2", "cli_msg_id": 12}
            ]
        })
        .to_string(),
    )
    .await;
    assert_eq!(g_res.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/undomulti");
        assert_eq!(body["grid"], "fake-mg");
        assert_eq!(body["visibility"], 0);
        assert_eq!(body["imei"], "fake-device");
    }
    let (g_hist, _) = store.history("group", "fake-mg", 10, 0, None).unwrap();
    assert_eq!(g_hist[0]["recalled"], true);
    assert_eq!(g_hist[1]["recalled"], true);
}

#[tokio::test]
async fn moi_lam_send_report() {
    let (app, _root, _fake, state, cookie) = setup().await;
    for bad_body in [
        "{}",
        r#"{"thread_id":"u1"}"#,
        r#"{"thread_id":"u1","reason":99}"#,
        r#"{"thread_id":"u1","reason":0,"content":"   "}"#,
    ] {
        assert_eq!(
            send(&app, "POST", "/api/svc/send_report", &cookie, bad_body)
                .await
                .0,
            400,
            "{bad_body}"
        );
    }

    let rep_u = send(
        &app,
        "POST",
        "/api/svc/send_report",
        &cookie,
        json!({"thread_id": "bad-user", "reason": 3, "content": "spam"}).to_string(),
    )
    .await;
    assert_eq!(rep_u.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/report/abuse-v2");
        assert_eq!(
            body,
            &json!({"idTo": "bad-user", "objId": "person.profile", "reason": "3", "content": "spam"})
        );
    }

    let rep_g = send(
        &app,
        "POST",
        "/api/svc/send_report",
        &cookie,
        json!({"thread_id": "bad-grp", "type": "group", "reason": 0, "content": "other"}).to_string(),
    )
    .await;
    assert_eq!(rep_g.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/report/abuse-v2");
        assert_eq!(
            body,
            &json!({"idTo": "bad-grp", "objId": "group.profile", "reason": "0", "content": "other"})
        );
    }
}

#[tokio::test]
async fn moi_lam_get_o_a_profile() {
    let (app, _root, _fake, state, cookie) = setup().await;
    assert_eq!(
        send(&app, "POST", "/api/svc/get_o_a_profile", &cookie, "{}")
            .await
            .0,
        400
    );

    let profile_reply = json!({
        "changed_profiles": {
            "oa-123": {
                "displayName": "Fake Official",
                "avatar": "https://ava.invalid/oa.png",
                "isOA": 1,
                "isVerified": 1,
                "oaInfo": {"id": "oa-123", "description": "Official OA"}
            }
        }
    });
    *state.reply.lock().unwrap() = Some((200, native_envelope(profile_reply)));

    let res = send(
        &app,
        "POST",
        "/api/svc/get_o_a_profile",
        &cookie,
        r#"{"oa_id":"oa-123"}"#,
    )
    .await;
    assert_eq!(res.0, 200);
    assert_eq!(res.2["data"]["oa_id"], "oa-123");
    assert_eq!(res.2["data"]["display_name"], "Fake Official");
    assert_eq!(res.2["data"]["avatar"], "https://ava.invalid/oa.png");
    assert_eq!(res.2["data"]["is_oa"], true);
    assert_eq!(res.2["data"]["is_verified"], true);
    assert_eq!(res.2["data"]["description"], "Official OA");
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/social/friend/getprofiles/v2");
        assert_eq!(body["friend_pversion_map"], json!(["oa-123_0"]));
        assert_eq!(body["imei"], "fake-device");
    }
}

#[tokio::test]
async fn sync_profiles_syncs_explicit_ids_throttles_then_records_change_on_force() {
    let (app, root, _fake, state, cookie) = setup().await;

    // Danh bạ chưa sẵn trong app test: đồng bộ {} trả 0, không gọi Zalo thêm, không chặn lần sau.
    // (setup/login có thể đã gọi Zalo nền nên chỉ so số lượt gọi tăng thêm, không đòi rỗng.)
    let calls_before = state.calls.lock().unwrap().len();
    let res = send(&app, "POST", "/api/svc/sync_profiles", &cookie, "{}").await;
    assert_eq!(res.0, 200);
    assert_eq!(res.2["data"]["synced"], 0);
    assert_eq!(res.2["data"]["contacts_ready"], false);
    assert_eq!(res.2["data"]["throttled"], false);
    assert_eq!(state.calls.lock().unwrap().len(), calls_before);

    // Lần 1 (uid lạ): lưu ảnh chụp, chưa ghi dòng thay đổi.
    let first = json!({"phonebook_version": 9, "changed_profiles": {"12345_0": {"userId": "12345", "displayName": "An", "avatar": "a.png", "isActive": 1}}});
    *state.reply.lock().unwrap() = Some((200, native_envelope(first)));
    let calls_before = state.calls.lock().unwrap().len();
    let res = send(&app, "POST", "/api/svc/sync_profiles", &cookie, r#"{"user_ids":"12345"}"#).await;
    assert_eq!(res.0, 200, "{}", res.2);
    assert_eq!(state.calls.lock().unwrap().len(), calls_before + 1);
    assert_eq!(res.2["data"]["synced"], 1);
    assert_eq!(res.2["data"]["changed"], 1);
    assert_eq!(res.2["data"]["unchanged"], 0);
    assert_eq!(res.2["data"]["changes"], json!([]));
    assert_eq!(res.2["data"]["phonebook_version"], 9);
    assert_eq!(res.2["data"]["changed_profiles"]["12345_0"]["displayName"], "An");
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/social/friend/getprofiles/v2");
        assert_eq!(body["friend_pversion_map"], json!(["12345_0"]));
        assert_eq!(body["phonebook_version"], 0);
        assert_eq!(body["imei"], "fake-device");
    }

    // Lần 2 không force trong 5 phút: bị chặn, KHÔNG gọi Zalo thêm.
    let calls_before = state.calls.lock().unwrap().len();
    let res = send(&app, "POST", "/api/svc/sync_profiles", &cookie, r#"{"user_ids":"12345"}"#).await;
    assert_eq!(res.0, 200);
    assert_eq!(res.2["data"]["throttled"], true);
    assert!(res.2["data"]["retry_after_seconds"].as_u64().unwrap() > 0);
    assert_eq!(res.2["data"]["synced"], 0);
    assert_eq!(state.calls.lock().unwrap().len(), calls_before);

    // Lần 3 force: server báo đổi tên → một dòng thay đổi, đúng trước/sau.
    let second = json!({"phonebook_version": 10, "changed_profiles": {"12345_1": {"userId": "12345", "displayName": "An Moi", "avatar": "a.png", "isActive": 1}}});
    *state.reply.lock().unwrap() = Some((200, native_envelope(second)));
    let res = send(&app, "POST", "/api/svc/sync_profiles", &cookie, r#"{"user_ids":"12345","force":true}"#).await;
    assert_eq!(res.0, 200, "{}", res.2);
    assert_eq!(res.2["data"]["synced"], 1);
    assert_eq!(res.2["data"]["changed"], 1);
    assert_eq!(res.2["data"]["changes"].as_array().unwrap().len(), 1);
    assert_eq!(res.2["data"]["changes"][0]["changed_fields"], json!(["displayName"]));
    assert_eq!(res.2["data"]["changes"][0]["before"]["displayName"], "An");
    assert_eq!(res.2["data"]["changes"][0]["after"]["displayName"], "An Moi");
    {
        let calls = state.calls.lock().unwrap();
        let body = &calls.last().unwrap().2;
        assert_eq!(body["friend_pversion_map"], json!(["12345_0"]));
    }

    // Trạng thái bền 0600 trong thư mục dữ liệu của app test.
    let file_path = root.0.join("profile_sync.json");
    assert!(file_path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file_path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test]
async fn moi_lam_get_cloud_viewer_key_and_cache() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let fake = FakeZalo::spawn(Router::new().fallback(move |request: Request| {
        let hits = hits_clone.clone();
        async move {
            assert_eq!(request.method(), Method::GET);
            assert_eq!(request.uri().path(), "/api/getCloudViewerKey");
            let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
            let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
            let body = decode_request_params(&q, &[], true);
            assert_eq!(body, json!({}));
            let n = hits.fetch_add(1, Ordering::Relaxed) + 1;
            Json(native_envelope(json!({"key": format!("cloud-v{n}")})))
        }
    }))
    .await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": NATIVE_KEY,
            "uid": "fake-own-cloud",
            "client": "pc",
            "device_id": "fake-device",
            "service_map": {"zcloud": [format!("http://{}", fake.addr)]},
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let r1 = send(&app, "POST", "/api/svc/get_cloud_viewer_key", &cookie, "{}").await;
    assert_eq!(r1.0, 200);
    assert_eq!(r1.2["data"], json!({"key": "cloud-v1"}));
    assert_eq!(hits.load(Ordering::Relaxed), 1);

    let r2 = send(&app, "POST", "/api/svc/get_cloud_viewer_key", &cookie, "{}").await;
    assert_eq!(r2.0, 200);
    assert_eq!(r2.2["data"], json!({"key": "cloud-v1"}));
    assert_eq!(hits.load(Ordering::Relaxed), 1);

    let r3 = send(
        &app,
        "POST",
        "/api/svc/get_cloud_viewer_key",
        &cookie,
        r#"{"force_refresh":true}"#,
    )
    .await;
    assert_eq!(r3.0, 200);
    assert_eq!(r3.2["data"], json!({"key": "cloud-v2"}));
    assert_eq!(hits.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn moi_lam_get_family_viewer_key_and_cache() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let fake = FakeZalo::spawn(Router::new().fallback(move |request: Request| {
        let hits = hits_clone.clone();
        async move {
            assert_eq!(request.method(), Method::GET);
            assert_eq!(request.uri().path(), "/api/getFamilyViewerKey");
            let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
            let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
            let body = decode_request_params(&q, &[], true);
            assert_eq!(body, json!({}));
            let n = hits.fetch_add(1, Ordering::Relaxed) + 1;
            Json(native_envelope(json!({"key": format!("family-v{n}")})))
        }
    }))
    .await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": NATIVE_KEY,
            "uid": "fake-own-family",
            "client": "pc",
            "device_id": "fake-device",
            "service_map": {"zfamily": [format!("http://{}", fake.addr)]},
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let r1 = send(&app, "POST", "/api/svc/get_family_viewer_key", &cookie, "{}").await;
    assert_eq!(r1.0, 200);
    assert_eq!(r1.2["data"], json!({"key": "family-v1"}));
    assert_eq!(hits.load(Ordering::Relaxed), 1);

    let r2 = send(&app, "POST", "/api/svc/get_family_viewer_key", &cookie, "{}").await;
    assert_eq!(r2.0, 200);
    assert_eq!(r2.2["data"], json!({"key": "family-v1"}));
    assert_eq!(hits.load(Ordering::Relaxed), 1);

    let r3 = send(
        &app,
        "POST",
        "/api/svc/get_family_viewer_key",
        &cookie,
        r#"{"force_refresh":true}"#,
    )
    .await;
    assert_eq!(r3.0, 200);
    assert_eq!(r3.2["data"], json!({"key": "family-v2"}));
    assert_eq!(hits.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn moi_lam_hold_unhold_and_share_screen_voice_call() {
    let (app, _root, _server, vc, cookie) = setup_voicecall().await;

    for action in ["hold_voice_call", "unhold_voice_call", "request_share_screen_call"] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!((res.0, res.2), (409, json!({"error": "no_live_call"})), "{action}");
    }

    *vc.alloc_reply.lock().unwrap() = Some(json!({
        "sessId": "012345678901234567890123456789ab",
        "fromId": 0x11111111_u32,
        "toId": 0x22222222_u32,
        "servers": [{"rtpaddr": "127.0.0.1:4400", "rtcpaddr": "127.0.0.1:4401"}]
    }));
    let call = send(
        &app,
        "POST",
        "/api/svc/send_voice_call",
        &cookie,
        r#"{"callee_id":"fake-peer"}"#,
    )
    .await;
    assert_eq!(call.0, 200);
    let cid = call.2["data"]["call_id"].as_u64().unwrap() as u32;

    for (action, payload, expected_path, expected_status) in [
        ("hold_voice_call", json!({}), "/api/voicecall/holdreq", 0_i64),
        (
            "hold_voice_call",
            json!({"is_response": true, "status": 1}),
            "/api/voicecall/holdresp",
            1_i64,
        ),
        ("unhold_voice_call", json!({}), "/api/voicecall/unholdreq", 0_i64),
        (
            "unhold_voice_call",
            json!({"is_response": true, "status": 1}),
            "/api/voicecall/unholdresp",
            1_i64,
        ),
    ] {
        let res = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(res.0, 200, "{action}");
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, expected_path);
        assert_eq!(
            body,
            &json!({"uidTo": "fake-peer", "callId": cid, "status": expected_status, "imei": "fake-device"})
        );
    }

    assert_eq!(
        send(
            &app,
            "POST",
            "/api/svc/request_share_screen_call",
            &cookie,
            r#"{"status":2}"#
        )
        .await
        .0,
        400
    );
    for (payload, expected_status) in [
        (json!({}), 1_i64),
        (json!({"enable": false}), 0_i64),
        (json!({"active": false}), 0_i64),
    ] {
        let res = send(
            &app,
            "POST",
            "/api/svc/request_share_screen_call",
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(res.0, 200);
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/requestsharescreen");
        assert_eq!(
            body,
            &json!({"uidTo": "fake-peer", "callId": cid, "status": expected_status, "imei": "fake-device"})
        );
    }

    let _ = send(
        &app,
        "POST",
        "/api/svc/end_voice_call",
        &cookie,
        json!({"call_id": cid}).to_string(),
    )
    .await;
}

#[tokio::test]
async fn moi_lam_all_14_group_call_services() {
    let (app, _root, _server, vc, cookie) = setup_voicecall().await;

    // 1. get_group_call_state
    assert_eq!(
        send(&app, "POST", "/api/svc/get_group_call_state", &cookie, "{}")
            .await
            .0,
        400
    );
    let r = send(
        &app,
        "POST",
        "/api/svc/get_group_call_state",
        &cookie,
        r#"{"call_id":101,"group_id":"grp-1"}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/state");
        assert_eq!(body, &json!({"callId": 101, "groupId": "grp-1", "imei": "fake-device"}));
    }

    // 2. request_group_call — schema PC {groupId,callId,typeRequest,data,partners} (cmd 12433)
    // DEFAULT_CODEC o svc_native.rs la private (khong dung truc tiep duoc) — khoa dung
    // chuoi mac dinh o day de test do neu mac dinh doi.
    let default_codec = "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]";
    assert_eq!(
        send(&app, "POST", "/api/svc/request_group_call", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/request_group_call", &cookie, r#"{"group_id":"grp-1"}"#)
            .await
            .0,
        400
    );
    // video:true -> typeRequest 6 (PC makeCall: nhom+video=6), data mac dinh mang codec
    let r = send(
        &app,
        "POST",
        "/api/svc/request_group_call",
        &cookie,
        r#"{"group_id":"grp-1","member_ids":["u1","u2"],"call_id":102,"video":true}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/requestcall");
        assert_eq!(
            body,
            &json!({"groupId": "grp-1", "callId": 102, "typeRequest": 6, "data": {"codec": default_codec}, "partners": ["u1", "u2"]})
        );
    }
    // khong video -> typeRequest 5 (PC makeCall: nhom+voice=5)
    let r = send(
        &app,
        "POST",
        "/api/svc/request_group_call",
        &cookie,
        r#"{"group_id":"grp-1","member_ids":["u1"],"call_id":103}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/requestcall");
        assert_eq!(body["typeRequest"], 5);
        assert_eq!(body["partners"], json!(["u1"]));
        assert_eq!(body["data"], json!({"codec": default_codec}));
    }
    // type_request tuong minh thang video mac dinh; data caller truyen thang qua
    let r = send(
        &app,
        "POST",
        "/api/svc/request_group_call",
        &cookie,
        r#"{"group_id":"grp-1","member_ids":["u1"],"call_id":104,"video":true,"type_request":5,"data":{"codec":"custom","x":1}}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/requestcall");
        assert_eq!(body["typeRequest"], 5);
        assert_eq!(body["data"], json!({"codec": "custom", "x": 1}));
    }
    // type_request kieu 1-1 (1/3) bi tu choi o endpoint nhom
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/svc/request_group_call",
            &cookie,
            r#"{"group_id":"grp-1","member_ids":["u1"],"call_id":105,"type_request":3}"#,
        )
        .await
        .0,
        400
    );

    // 3. send_request_group_call
    for bad in [
        "{}",
        r#"{"group_id":"grp-1"}"#,
        r#"{"group_id":"grp-1","call_id":103}"#,
    ] {
        assert_eq!(
            send(&app, "POST", "/api/svc/send_request_group_call", &cookie, bad)
                .await
                .0,
            400
        );
    }
    let r = send(
        &app,
        "POST",
        "/api/svc/send_request_group_call",
        &cookie,
        r#"{"group_id":"grp-1","call_id":103,"member_ids":["u1"],"session":"sess-g","rtp_address":"127.0.0.1:5000","rtcp_address":"127.0.0.1:5001","extend_data":"{}"}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/request");
        assert_eq!(body["groupId"], "grp-1");
        assert_eq!(body["callId"], 103);
        assert_eq!(body["memberIds"], json!(["u1"]));
        assert_eq!(body["session"], "sess-g");
        assert_eq!(body["rtpAddress"], "127.0.0.1:5000");
        assert_eq!(body["rtcpAddress"], "127.0.0.1:5001");
        assert_eq!(body["extendData"], "{}");
    }

    // 4. add_user_group_call
    for bad in [
        "{}",
        r#"{"group_id":"grp-1"}"#,
        r#"{"group_id":"grp-1","call_id":104}"#,
    ] {
        assert_eq!(
            send(&app, "POST", "/api/svc/add_user_group_call", &cookie, bad)
                .await
                .0,
            400
        );
    }
    let r = send(
        &app,
        "POST",
        "/api/svc/add_user_group_call",
        &cookie,
        r#"{"group_id":"grp-1","call_id":104,"member_ids":["u3","u4"]}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/adduser");
        assert_eq!(
            body,
            &json!({"groupId": "grp-1", "callId": 104, "memberIds": ["u3", "u4"], "imei": "fake-device"})
        );
    }

    // 5-9. answer, cancel, end, ring_ring, finish group_call
    for (action, subpath, call_id, default_status) in [
        ("answer_group_call", "/api/voicecall/group/answer", 105_u32, 1_i64),
        ("cancel_group_call", "/api/voicecall/group/cancel", 106_u32, 0_i64),
        ("end_group_call", "/api/voicecall/group/endcall", 107_u32, 3_i64),
        ("ring_ring_group_call", "/api/voicecall/group/ringring", 108_u32, 0_i64),
        ("finish_group_call", "/api/voicecall/group/finish", 109_u32, 0_i64),
    ] {
        let idle = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!((idle.0, idle.2), (409, json!({"error": "no_live_call"})), "{action}");
        let no_gid = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            json!({"call_id": call_id}).to_string(),
        )
        .await;
        assert_eq!(no_gid.0, 400, "{action}");

        let ok = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            json!({"call_id": call_id, "group_id": "grp-1"}).to_string(),
        )
        .await;
        assert_eq!(ok.0, 200, "{action}");
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, subpath);
        assert_eq!(
            body,
            &json!({"groupId": "grp-1", "callId": call_id, "status": default_status, "imei": "fake-device"})
        );
    }

    // 10. notify_group_call
    assert_eq!(
        send(&app, "POST", "/api/svc/notify_group_call", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/notify_group_call", &cookie, r#"{"call_id":110}"#)
            .await
            .0,
        400
    );
    let r = send(
        &app,
        "POST",
        "/api/svc/notify_group_call",
        &cookie,
        r#"{"call_id":110,"group_id":"grp-1","status":2,"type":"mute","data":{"u":"u1"}}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/notify");
        assert_eq!(body["groupId"], "grp-1");
        assert_eq!(body["callId"], 110);
        assert_eq!(body["status"], 2);
        assert_eq!(body["type"], "mute");
        assert_eq!(body["data"], json!({"u": "u1"}));
    }

    // 11. join_group_call
    assert_eq!(
        send(&app, "POST", "/api/svc/join_group_call", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/join_group_call", &cookie, r#"{"call_id":111}"#)
            .await
            .0,
        400
    );
    let r = send(
        &app,
        "POST",
        "/api/svc/join_group_call",
        &cookie,
        r#"{"call_id":111,"group_id":"grp-1","call_type":3,"codec":"opus"}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/join");
        assert_eq!(body["groupId"], "grp-1");
        assert_eq!(body["callId"], 111);
        assert_eq!(body["callType"], 3);
        assert_eq!(body["codec"], "opus");
    }

    // 12. share_screen_group_call
    assert_eq!(
        send(&app, "POST", "/api/svc/share_screen_group_call", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/svc/share_screen_group_call",
            &cookie,
            r#"{"call_id":112,"group_id":"grp-1","status":9}"#
        )
        .await
        .0,
        400
    );
    for (payload, expected_status) in [
        (json!({"call_id": 112, "group_id": "grp-1", "enable": true}), 1_i64),
        (json!({"call_id": 112, "group_id": "grp-1", "active": false}), 0_i64),
    ] {
        let r = send(
            &app,
            "POST",
            "/api/svc/share_screen_group_call",
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(r.0, 200);
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/sharescreen");
        assert_eq!(
            body,
            &json!({"groupId": "grp-1", "callId": 112, "status": expected_status, "imei": "fake-device"})
        );
    }

    // 13. ping_group_call
    assert_eq!(
        send(&app, "POST", "/api/svc/ping_group_call", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/ping_group_call", &cookie, r#"{"call_id":113}"#)
            .await
            .0,
        400
    );
    let r = send(
        &app,
        "POST",
        "/api/svc/ping_group_call",
        &cookie,
        r#"{"call_id":113,"group_id":"grp-1"}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/ping");
        assert_eq!(
            body,
            &json!({"groupId": "grp-1", "callId": 113, "status": 0, "imei": "fake-device"})
        );
    }

    // 14. broadcast_group_call_state
    assert_eq!(
        send(&app, "POST", "/api/svc/broadcast_group_call_state", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/svc/broadcast_group_call_state",
            &cookie,
            r#"{"call_id":114,"group_id":"grp-1","is_on_mic":9}"#
        )
        .await
        .0,
        400
    );
    let r = send(
        &app,
        "POST",
        "/api/svc/broadcast_group_call_state",
        &cookie,
        r#"{"call_id":114,"group_id":"grp-1","is_on_cam":false,"is_on_mic":true,"is_share_screen":1,"data":{"k":"v"}}"#,
    )
    .await;
    assert_eq!(r.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/broadcast");
        assert_eq!(body["groupId"], "grp-1");
        assert_eq!(body["callId"], 114);
        assert_eq!(body["isOnCam"], 0);
        assert_eq!(body["isOnMic"], 1);
        assert_eq!(body["isShareScreen"], 1);
        assert_eq!(body["data"], r#"{"k":"v"}"#);
        assert_eq!(body["imei"], "fake-device");
    }

    let r_alias = send(
        &app,
        "POST",
        "/api/svc/broadcast_group_call_state",
        &cookie,
        r#"{"call_id":114,"group_id":"grp-1","camera":true,"mic":false,"screen":true}"#,
    )
    .await;
    assert_eq!(r_alias.0, 200);
    {
        let calls = vc.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/voicecall/group/broadcast");
        assert_eq!(body["groupId"], "grp-1");
        assert_eq!(body["callId"], 114);
        assert_eq!(body["isOnCam"], 1);
        assert_eq!(body["isOnMic"], 0);
        assert_eq!(body["isShareScreen"], 1);
    }
}

#[tokio::test]
async fn m10_svc_answer_voice_call_rejects_non_string_codec_without_sending_11303() {
    let (app, _root, _server, vc, cookie) = setup_voicecall().await;
    vc.incoming_batches.lock().unwrap().push_back(json!({
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": json!({
                    "act": "request",
                    "callId": 777,
                    "callerId": "synthetic-peer",
                    "callerName": "Synthetic caller",
                    "session": "012345678901234567890123456789ab",
                    "codec": r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#,
                    "rtpAddress": "127.0.0.1:4400",
                    "rtcpAddress": "127.0.0.1:4401",
                    "params": {"ts": crate::auth::now() * 1000.0}
                }).to_string()
            }
        }]
    }));
    until_cond(|| {
        vc.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, p, _)| p == "/api/voicecall/ringring")
    })
    .await;

    for bad in [
        json!([]),
        json!([{"name": "opus/16000/1", "payload": 112, "frmPtime": 20}]),
        json!(123),
        json!({}),
        json!(true),
    ] {
        let res = send(
            &app,
            "POST",
            "/api/svc/answer_voice_call",
            &cookie,
            json!({"call_id": 777, "codec": bad}).to_string(),
        )
        .await;
        assert_eq!((res.0, res.2), (400, json!({"error": "codec phai la chuoi"})));
        assert!(
            !vc.calls
                .lock()
                .unwrap()
                .iter()
                .any(|(_, p, _)| p == "/api/voicecall/answer" || p == "/api/voicecall/requestcall")
        );
    }

    let ctrl = send(&app, "POST", "/api/svc/create_controller", &cookie, "{}").await;
    assert_eq!(ctrl.0, 200);
    assert_eq!(ctrl.2["data"]["snapshot"]["active"]["call_id"], "777");
    assert_eq!(ctrl.2["data"]["snapshot"]["active"]["status"], "incoming");

    let empty_arr = send(
        &app,
        "POST",
        "/api/svc/answer_voice_call",
        &cookie,
        json!({"call_id": 777, "codec": "[]"}).to_string(),
    )
    .await;
    assert_eq!(
        (empty_arr.0, empty_arr.2),
        (400, json!({"error": "unsupported_codec"}))
    );
    assert!(
        !vc.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(_, p, _)| p == "/api/voicecall/answer" || p == "/api/voicecall/requestcall")
    );
}

#[tokio::test]
async fn ha_standby_then_rejection_routes_send_only_one_status_three() {
    async fn post_ha(app: &Router, cookie: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(path)
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::USER_AGENT, "HomeAssistant/aiohttp")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    for (path, body) in [
        ("/api/call/answer", json!({"call_id":777,"status":3})),
        ("/api/call/answer", json!({"call_id":777,"status":"3"})),
        ("/api/svc/answer_voice_call", json!({"call_id":777,"status":3})),
        ("/api/call/reject", json!({"call_id":777})),
    ] {
        let (app, root, _server, vc, cookie) = setup_voicecall().await;
        vc.incoming_batches.lock().unwrap().push_back(json!({"controls":[{"content":{
            "act_type":"voip", "data":json!({"act":"request", "callId":777,
                "callerId":"synthetic-peer", "session":"anonymous-session-0123456789abcdef",
                "codec":r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#,
                "rtpAddress":"127.0.0.1:4400", "rtcpAddress":"127.0.0.1:4401",
                "params":{"ts":crate::auth::now()*1000.0}}).to_string()}}]}));
        until_cond(|| vc.calls.lock().unwrap().iter().any(|(_,p,_)|p.ends_with("/ringring"))).await;
        let standby = post_ha(
            &app,
            &cookie,
            "/api/call/media",
            json!({"call_id":777,"action":"standby","standby_mic_url":"test"}),
        ).await;
        assert_eq!(standby.0, StatusCode::OK);
        assert_eq!(standby.1["ok"], true);
        let trace_path = root.0.join("calltrace/777.log");
        let observe_until = tokio::time::Instant::now() + Duration::from_millis(3100);
        let (status, result) = if path == "/api/call/reject" {
            // HA starts answering and then declines while the answer is waiting to signal.
            let answer = post_ha(&app, &cookie, "/api/call/answer", json!({"call_id":777}));
            let reject = async {
                until_cond(|| {
                    std::fs::read_to_string(&trace_path).is_ok_and(|log| {
                        log.contains("stage=answer_request") && log.contains("stage=min_ring_wait")
                    })
                }).await;
                post_ha(&app, &cookie, path, body).await
            };
            let (answer, reject) = tokio::join!(biased; answer, reject);
            assert_eq!(answer, (StatusCode::OK, json!({"ok":false,"error":"no_incoming_call"})));
            reject
        } else {
            post_ha(&app, &cookie, path, body).await
        };
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["ok"], true, "{result}");
        tokio::time::sleep_until(observe_until).await;
        let calls = vc.calls.lock().unwrap();
        let answers: Vec<_> = calls.iter().filter(|(_, p, _)| p == "/api/voicecall/answer").collect();
        assert_eq!(answers.len(), 1, "{calls:?}");
        assert_eq!(answers[0].2["status"], 3);
        assert_eq!(answers[0].2["callId"], 777);
        assert_eq!(answers[0].0, "GET");
        assert!(!calls.iter().any(|(_,p,_)|p.ends_with("/requestcall") || p.ends_with("/endcall")));
        drop(calls);
        let log = std::fs::read_to_string(trace_path).unwrap();
        assert!(log.contains("stage=reject_request"), "{log}");
        if path == "/api/call/reject" {
            assert!(log.contains("stage=rest_call caller=ha path=/api/call/media"), "{log}");
            assert!(log.contains("stage=rest_call caller=ha path=/api/call/answer"), "{log}");
            assert!(log.contains("caller=ha path=/api/call/reject"), "{log}");
        }
    }
}

#[tokio::test]
async fn pc_group_management_settings_pending_rename_and_permission_err() {
    let calls: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);

    let fake = FakeZalo::spawn(Router::new().fallback(move |request: Request| {
        let calls_srv = Arc::clone(&calls_srv);
        async move {
            let method = request.method().to_string();
            let path = request.uri().path().to_owned();
            if path == "/api/social/friend/getfriends" {
                return Json(native_envelope(json!([]))).into_response();
            }
            if path == "/api/group/getlg/v4" {
                return Json(native_envelope(json!({"gridVerMap": {"g1": "1"}}))).into_response();
            }
            if path == "/api/group/getmg-v2" {
                return Json(native_envelope(json!({
                    "gridInfoMap": {
                        "g1": {
                            "name": "Ten Cu",
                            "totalMember": 3,
                            "topMember": [],
                            "memVerList": []
                        }
                    }
                })))
                .into_response();
            }
            let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
            let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let encoded = if let Some(p) = q.get("params") {
                p.clone()
            } else {
                let form = reqwest::Url::parse(&format!(
                    "http://fake.invalid/?{}",
                    String::from_utf8(bytes.to_vec()).unwrap()
                ))
                .unwrap();
                form.query_pairs()
                    .find(|(k, _)| k == "params")
                    .unwrap()
                    .1
                    .into_owned()
            };
            let body = crypto::postlogin(&json!({"data": encoded}), NATIVE_KEY).unwrap();
            let grids_has_g2 = body["grids"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == "g2"));
            calls_srv.lock().unwrap().push((method, path.clone(), body));
            let reply = match path.as_str() {
                "/api/group/getmg" => {
                    if grids_has_g2 {
                        native_envelope(json!({
                            "gridInfoMap": {
                                "g2": {
                                    "setting": {
                                        "blockName": true,
                                        "signAdminMsg": false,
                                        "lockCreatePoll": true,
                                        "banDuration": 0,
                                        "lockSendMsg": false
                                    }
                                }
                            }
                        }))
                    } else {
                        native_envelope(json!({
                            "gridInfoMap": {
                                "g1": {
                                    "setting": "{\"blockName\":0,\"signAdminMsg\":0,\"addMemberOnly\":0,\"setTopicOnly\":0,\"enableMsgHistory\":0,\"lockCreatePost\":0,\"lockCreatePoll\":1,\"joinAppr\":0,\"bannFeature\":0,\"dirtyMedia\":0,\"banDuration\":0,\"lockSendMsg\":0,\"lockViewMember\":0}"
                                }
                            }
                        }))
                    }
                }
                "/api/group/admins/add" | "/api/group/disperse" => json!({
                    "error_code": 0,
                    "data": crypto::session_encrypt(
                        NATIVE_KEY,
                        &json!({"error_code": 17013, "error_message": "permission denied", "data": null}),
                    )
                    .unwrap()
                }),
                _ => native_envelope(json!({"ok": true})),
            };
            Json(reply).into_response()
        }
    }))
    .await;

    let root = Fixture::new();
    let store = Store::open(&root.0, "fake-own").unwrap();
    store
        .record(
            "group",
            "g1",
            &json!({
                "id": "m-g1-1",
                "sender_id": "fake-peer",
                "sender_name": "Peer",
                "text": "xin chao",
                "time": 1700000000.0,
                "is_self": false
            }),
        )
        .unwrap();
    drop(store);

    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": NATIVE_KEY,
            "uid": "fake-own",
            "client": "pc",
            "device_id": "fake-device",
            "service_map": {"group": [format!("http://{}", fake.addr)]},
        }))
        .unwrap(),
    )
    .unwrap();

    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000")])
            .unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    // 1. update_group_settings with JSON bool and stringified setting from /api/group/getmg
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_group_settings",
        &cookie,
        r#"{"thread_id":"g1","type":"group","lockSendMsg":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/setting/update");
        assert_eq!(body["grid"], "g1");
        assert_eq!(body["lockSendMsg"], 1);
        assert_eq!(body["lockCreatePoll"], 1);
        assert_eq!(body["blockName"], 0);
    }

    // 1b. update_group_settings when /api/group/getmg returns boolean values inside setting
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_group_settings",
        &cookie,
        r#"{"thread_id":"g2","type":"group","lockSendMsg":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/setting/update");
        assert_eq!(body["grid"], "g2");
        assert_eq!(body["blockName"], 1);
        assert_eq!(body["signAdminMsg"], 0);
        assert_eq!(body["lockCreatePoll"], 1);
        assert_eq!(body["lockSendMsg"], 1);
    }

    // 2. review_pending_member_request with thread_id fallback (approve & reject)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/review_pending_member_request",
        &cookie,
        r#"{"thread_id":"g1","payload":{"members":[{"uid":"u101"},"u102"],"isApprove":true}}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/group/pending-mems/review");
        assert_eq!(body["grid"], "g1");
        assert_eq!(body["members"], json!(["u101", "u102"]));
        assert_eq!(body["isApprove"], 1);
    }

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/review_pending_member_request",
        &cookie,
        r#"{"thread_id":"g1","payload":{"members":["u103"],"isApprove":false}}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/group/pending-mems/review");
        assert_eq!(body["grid"], "g1");
        assert_eq!(body["members"], json!(["u103"]));
        assert_eq!(body["isApprove"], 0);
    }

    // 3. change_group_name updates ContactBook so /api/conversations reflects the new name
    assert_eq!(send(&app, "GET", "/api/contacts", &cookie, "").await.0, 200);
    let convs_before = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(convs_before.0, 200, "{}", convs_before.2);
    let g1_before = convs_before.2["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread_id"] == "g1")
        .unwrap();
    assert_eq!(g1_before["name"], "Ten Cu");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/change_group_name",
        &cookie,
        r#"{"thread_id":"g1","type":"group","name":"Ten Nhom Moi"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/updateinfo");
        assert_eq!(body["grid"], "g1");
        assert_eq!(body["gname"], "Ten Nhom Moi");
    }

    let convs_after = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(convs_after.0, 200, "{}", convs_after.2);
    let g1_after = convs_after.2["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread_id"] == "g1")
        .unwrap();
    assert_eq!(g1_after["name"], "Ten Nhom Moi");

    // 4. Upstream permission error on add_group_deputy & disperse_group returns 502 without crashing
    for (action, payload) in [
        ("add_group_deputy", r#"{"thread_id":"g1","type":"group","member_id":"u201"}"#),
        ("disperse_group", r#"{"thread_id":"g1","type":"group"}"#),
    ] {
        let (c, _, r) = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            payload,
        )
        .await;
        assert_eq!(c, 502, "{action}: {r}");
        assert!(
            r["error"].as_str().unwrap_or("").contains("17013"),
            "{action}: {r}"
        );
    }

    // Session remains healthy after upstream permission errors
    let own = send(&app, "POST", "/api/svc/get_own_id", &cookie, "{}").await;
    assert_eq!(own.0, 200, "{}", own.2);
}

#[tokio::test]
async fn viewer_key_cache_does_not_reuse_across_relogin_same_uid_device() {
    let cloud_hits = Arc::new(AtomicUsize::new(0));
    let family_hits = Arc::new(AtomicUsize::new(0));
    let cloud_hits_srv = cloud_hits.clone();
    let family_hits_srv = family_hits.clone();
    let fake = FakeZalo::spawn(
        Router::new()
            .route(
                "/api/getCloudViewerKey",
                get(move |request: Request| {
                    let hits = cloud_hits_srv.clone();
                    async move {
                        let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
                        let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
                        let body = decode_request_params(&q, &[], true);
                        assert_eq!(body, json!({}));
                        let n = hits.fetch_add(1, Ordering::Relaxed) + 1;
                        Json(native_envelope(json!({"key": format!("cloud-v{n}")})))
                    }
                }),
            )
            .route(
                "/api/getFamilyViewerKey",
                get(move |request: Request| {
                    let hits = family_hits_srv.clone();
                    async move {
                        let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
                        let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
                        let body = decode_request_params(&q, &[], true);
                        assert_eq!(body, json!({}));
                        let n = hits.fetch_add(1, Ordering::Relaxed) + 1;
                        Json(native_envelope(json!({"key": format!("fam-v{n}")})))
                    }
                }),
            ),
    )
    .await;

    let root1 = Fixture::new();
    write_private_atomic(
        &root1.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "cookie-session-1",
            "zpw_enk": NATIVE_KEY,
            "uid": "relogin-same-uid-native",
            "client": "pc",
            "device_id": "relogin-same-dev",
        }))
        .unwrap(),
    )
    .unwrap();
    let app1 = router_with_endpoints(
        root1.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie1 = login_ok(&app1).await;

    let c1 = send(&app1, "POST", "/api/svc/get_cloud_viewer_key", &cookie1, "{}").await;
    assert_eq!(c1.0, 200, "{}", c1.2);
    assert_eq!(c1.2["data"], json!({"key": "cloud-v1"}));
    assert_eq!(cloud_hits.load(Ordering::Relaxed), 1);

    let f1 = send(&app1, "POST", "/api/svc/get_family_viewer_key", &cookie1, "{}").await;
    assert_eq!(f1.0, 200, "{}", f1.2);
    assert_eq!(f1.2["data"], json!({"key": "fam-v1"}));
    assert_eq!(family_hits.load(Ordering::Relaxed), 1);

    // Đăng nhập lại cùng uid và device_id nhưng cookie/phiên mới -> không dùng lại cache cũ.
    let root2 = Fixture::new();
    write_private_atomic(
        &root2.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "cookie-session-2",
            "zpw_enk": NATIVE_KEY,
            "uid": "relogin-same-uid-native",
            "client": "pc",
            "device_id": "relogin-same-dev",
        }))
        .unwrap(),
    )
    .unwrap();
    let app2 = router_with_endpoints(
        root2.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie2 = login_ok(&app2).await;

    let c2 = send(&app2, "POST", "/api/svc/get_cloud_viewer_key", &cookie2, "{}").await;
    assert_eq!(c2.0, 200, "{}", c2.2);
    assert_eq!(c2.2["data"], json!({"key": "cloud-v2"}));
    assert_eq!(cloud_hits.load(Ordering::Relaxed), 2);

    let f2 = send(&app2, "POST", "/api/svc/get_family_viewer_key", &cookie2, "{}").await;
    assert_eq!(f2.0, 200, "{}", f2.2);
    assert_eq!(f2.2["data"], json!({"key": "fam-v2"}));
    assert_eq!(family_hits.load(Ordering::Relaxed), 2);

    super::super::svc::clear_viewer_caches_for_uid("relogin-same-uid-native");
}
