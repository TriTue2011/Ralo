use std::{sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}, time::Duration};
use axum::{Json, Router, http::HeaderMap, routing::get};
use serde_json::{Value, json};
use tokio::sync::Notify;
use crate::{test_support::{FakeZalo, Fixture}, storage::write_private_atomic, zalo::{http::ZaloEndpoints, session::SessionStore}};
use super::{router_with_endpoints, tests::{login_ok, send}};

async fn state(app: &Router, cookie: &str, expected: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let body=send(app,"GET","/api/qr/status",cookie,"").await.2;
            if body["state"]==expected {break body;}
            assert_ne!(body["state"],"error","{body}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap()
}

#[tokio::test]
async fn add_qr_updates_only_confirmed_uid_deduplicates_and_default_label_logout_restore() {
    let confirm=Arc::new(Notify::new());
    let hits=Arc::new(AtomicUsize::new(0));
    let grant=Arc::new(Mutex::new(("two".to_owned(),"fake-cookie-two".to_owned())));
    let fake=FakeZalo::spawn(Router::new().route("/api/login/reqqr",get({let hits=hits.clone();move |headers:HeaderMap|{
        let hits=hits.clone();async move {hits.fetch_add(1,Ordering::Relaxed);let host=headers["host"].to_str().unwrap();
            Json(json!({"error_code":0,"data":{"base64_qr":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=",
                "chk_wait_scan":format!("http://{host}/scan"),"chk_wait_cfirm":format!("http://{host}/confirm"),"qr_timeout":90,"qr_retry":1}}))}
    }})).route("/scan",get(||async {Json(json!({"error_code":0,"data":{}}))}))
        .route("/confirm",get({let confirm=confirm.clone();let grant=grant.clone();move ||{let confirm=confirm.clone();let grant=grant.clone();async move {
            confirm.notified().await;let (uid,cookie)=grant.lock().unwrap().clone();
            Json(json!({"error_code":0,"data":{"uid":uid,"dkey":"fake-device-key","zpw_sek":cookie,"profile":{"phonenum":"+84900000000"}}}))
        }}})).route("/api/login/getLoginInfo",get(|headers:HeaderMap|async move {
            assert!(headers["cookie"].to_str().unwrap().starts_with("zpw_sek=fake-cookie-two"));
            Json(json!({"error_code":0,"data":{"zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="}}))
        }))).await;
    let root=Fixture::new();
    let old=br#"{"uid":"one","client":"pc","device_id":"fake-root-device","zpw_sek":"fake-root-cookie"}"#;
    write_private_atomic(&root.0.join("session.json"),old).unwrap();
    let endpoints=ZaloEndpoints::loopback(fake.addr);
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),endpoints.clone());
    let cookie=login_ok(&app).await;
    for path in ["/api/accounts","/api/accounts/default","/api/accounts/label"] {
        assert_eq!(send(&app,if path=="/api/accounts"{"GET"}else{"POST"},path,"","{}").await.0,401);
    }
    assert_eq!(send(&app,"POST","/api/qr/new",&cookie,r#"{"add":true}"#).await.2,json!({"ok":true}));
    state(&app,&cookie,"scanned").await;
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),old);
    assert!(!root.0.join("accounts/two/session.json").exists());
    assert_eq!(send(&app,"POST","/api/qr/new?account=one",&cookie,r#"{"add":true}"#).await.0,200);
    confirm.notify_one();
    assert_eq!(state(&app,&cookie,"done").await["uid"],"two");
    assert_eq!(hits.load(Ordering::Relaxed),1);
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),old);
    let added = SessionStore::new(&root.0.join("accounts/two")).load().unwrap();
    assert_eq!(added.uid_text(), "two");
    assert_ne!(added.device_id, "fake-root-device");
    let listed=send(&app,"GET","/api/accounts",&cookie,"").await.2;
    assert_eq!(listed["accounts"].as_array().unwrap().len(),2);assert_eq!(listed["default"],"one");
    let label=send(&app,"POST","/api/accounts/label",&cookie,r#"{"uid":"two","label":"  Việc\n\u202e  "}"#).await;
    assert_eq!(label.2,json!({"ok":true}));
    let default=send(&app,"POST","/api/accounts/default",&cookie,r#"{"uid":"two"}"#).await;
    assert_eq!(default.2,json!({"ok":true}));
    assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.2["uid"],"two");
    let labeled=send(&app,"GET","/api/accounts",&cookie,"").await.2;
    assert_eq!(labeled["accounts"][1]["label"],"Việc");
    assert_eq!(labeled["accounts"][1]["default"],true);
    *grant.lock().unwrap()=("two".into(),"fake-cookie-two-refreshed".into());
    send(&app,"POST","/api/qr/new",&cookie,r#"{"add":true}"#).await;
    state(&app,&cookie,"scanned").await;confirm.notify_one();state(&app,&cookie,"done").await;
    assert_eq!(SessionStore::new(&root.0.join("accounts/two")).load().unwrap().cookie(),"fake-cookie-two-refreshed");
    assert_eq!(send(&app,"GET","/api/accounts",&cookie,"").await.2["accounts"].as_array().unwrap().len(),2);
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),old);
    *grant.lock().unwrap()=("../escape".into(),"fake-cookie-two-unsafe".into());
    send(&app,"POST","/api/qr/new",&cookie,r#"{"add":true}"#).await;
    state(&app,&cookie,"scanned").await;confirm.notify_one();
    let failed=state(&app,&cookie,"error").await;
    assert!(failed["error"].as_str().unwrap().contains("uid_khong_hop_le"));
    assert_eq!(SessionStore::new(&root.0.join("accounts/two")).load().unwrap().cookie(),"fake-cookie-two-refreshed");
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),old);
    for (path,body,code) in [("/api/accounts/default",json!({"uid":"unknown"}),404),
        ("/api/accounts/default",json!({"uid":".."}),400),("/api/accounts/label",json!({"uid":"two","label":42}),400),
        ("/api/qr/new",json!({"add":"true"}),400)] {
        assert_eq!(send(&app,"POST",path,&cookie,body.to_string()).await.0,code);
    }
    let (code,headers,logout)=send(&app,"POST","/api/zalo/logout",&cookie,r#"{"account":"one"}"#).await;
    assert_eq!(code,200);assert!(!headers.contains_key("set-cookie"));assert_eq!(logout,json!({"ok":true}));
    assert!(root.0.join("messages.db").is_file());assert!(root.0.join("accounts/two/messages.db").is_file());
    assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.2["login"],true);
    let restarted=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),endpoints);
    let after=send(&restarted,"GET","/api/accounts",&cookie,"").await.2;
    assert_eq!(after["default"],"two");assert_eq!(after["accounts"][0]["uid"],"one");assert_eq!(after["accounts"][0]["login"],false);
    assert_eq!(after["accounts"][1]["login"],true);assert_eq!(after["accounts"][1]["label"],"Việc");
    assert_eq!(send(&restarted,"GET","/api/calls?account=one",&cookie,"").await.0,401);
    std::fs::write("target/m10-contract.json",serde_json::to_vec(&json!({"listed":listed,"labeled":labeled,"after_logout":after,
        "set_default":default.2,"set_label":label.2,"logout":logout})).unwrap()).unwrap();
    send(&app,"POST","/api/zalo/logout",&cookie,r#"{"account":"two"}"#).await;
    send(&restarted,"POST","/api/zalo/logout",&cookie,r#"{"account":"two"}"#).await;
}

fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn encode_pb_bytes(field: u64, data: &[u8], out: &mut Vec<u8>) {
    encode_varint((field << 3) | 2, out);
    encode_varint(data.len() as u64, out);
    out.extend_from_slice(data);
}

fn encode_pb_varint(field: u64, val: u64, out: &mut Vec<u8>) {
    encode_varint((field << 3) | 0, out);
    encode_varint(val, out);
}

fn build_sub_sync_v2_gzip() -> Vec<u8> {
    use std::io::Write;
    use flate2::{Compression, write::GzEncoder};

    let mut msg_bytes = Vec::new();
    encode_pb_bytes(1, b"peer-sub-1", &mut msg_bytes);
    encode_pb_varint(2, 3001, &mut msg_bytes);
    encode_pb_varint(4, 0, &mut msg_bytes);
    encode_pb_varint(5, 1_700_000_099_000, &mut msg_bytes);
    encode_pb_bytes(6, b"sub-glb-1", &mut msg_bytes);
    encode_pb_bytes(7, b"tin dong bo tai khoan phu", &mut msg_bytes);

    let mut part_bytes = Vec::new();
    encode_pb_bytes(1, b"oneone/peer-sub-1", &mut part_bytes);
    encode_pb_bytes(2, &msg_bytes, &mut part_bytes);

    let mut chunk_bytes = Vec::new();
    encode_pb_bytes(2, &part_bytes, &mut chunk_bytes);

    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(&chunk_bytes).unwrap();
    gz.finish().unwrap()
}

#[tokio::test]
async fn add_secondary_account_qr_receives_ws_601_transfer_after_login_and_syncs_messages() {
    use std::collections::HashMap;
    use axum::{
        body::to_bytes,
        extract::{
            Request,
            ws::{Message, WebSocketUpgrade},
        },
        http::header,
        routing::any,
    };
    use tokio::sync::watch;

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    let confirm = Arc::new(Notify::new());
    let pull_notify = Arc::new(Notify::new());
    let pull_calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let (done_tx, done_rx) = watch::channel(false);
    let v2_sub_bytes = build_sub_sync_v2_gzip();

    let fake = FakeZalo::spawn(
        Router::new()
            .route(
                "/api/login/reqqr",
                get(|headers: HeaderMap| async move {
                    let host = headers[header::HOST].to_str().unwrap();
                    Json(json!({
                        "error_code": 0,
                        "data": {
                            "base64_qr": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=",
                            "chk_wait_scan": format!("http://{host}/scan"),
                            "chk_wait_cfirm": format!("http://{host}/confirm"),
                            "qr_timeout": 90,
                            "qr_retry": 1
                        }
                    }))
                }),
            )
            .route("/scan", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route(
                "/confirm",
                get({
                    let confirm = confirm.clone();
                    move || {
                        let confirm = confirm.clone();
                        async move {
                            confirm.notified().await;
                            Json(json!({
                                "error_code": 0,
                                "data": {
                                    "uid": "9100000000000002936",
                                    "dkey": "fake-device-key",
                                    "zpw_sek": "fake-cookie-sub",
                                    "profile": {"phonenum": "+84900000001"}
                                }
                            }))
                        }
                    }
                }),
            )
            .route(
                "/api/login/getLoginInfo",
                get(|headers: HeaderMap| async move {
                    assert!(headers[header::COOKIE]
                        .to_str()
                        .unwrap()
                        .starts_with("zpw_sek=fake-cookie-sub"));
                    let host = headers[header::HOST].to_str().unwrap();
                    Json(json!({
                        "error_code": 0,
                        "data": {
                            "zpw_enk": KEY,
                            "zpw_ws": [format!("ws://{host}/ws")],
                            "zpw_service_map_new": {
                                "file": [format!("http://{host}")],
                                "convers": [format!("http://{host}")],
                                "cloud_msg": [format!("http://{host}")]
                            }
                        }
                    }))
                }),
            )
            .route(
                "/ws",
                get({
                    let pull_notify = pull_notify.clone();
                    let done_rx = done_rx.clone();
                    move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
                        let pull_notify = pull_notify.clone();
                        let mut done_rx = done_rx.clone();
                        let host = headers[header::HOST].to_str().unwrap().to_owned();
                        async move {
                            upgrade.on_upgrade(move |mut socket| async move {
                                let hello = crate::zalo::ws::encode(1, 1, &json!({"key": KEY}));
                                if socket.send(Message::Binary(hello.into())).await.is_err() {
                                    return;
                                }
                                tokio::time::sleep(Duration::from_millis(150)).await;

                                let pull_wait = pull_notify.notified();
                                tokio::pin!(pull_wait);
                                pull_wait.as_mut().enable();

                                let transfer_payload = json!({
                                    "encrypt": 0,
                                    "data": json!({
                                        "data": {
                                            "controls": [{
                                                "content": {
                                                    "act_type": "transfer_msg",
                                                    "data": "{\"act\":\"transfer_after_login\",\"temp_key\":\"tk-qr-sub-601\"}"
                                                }
                                            }]
                                        }
                                    }).to_string()
                                });
                                let transfer_frame = crate::zalo::ws::encode(601, 0, &transfer_payload);
                                if socket.send(Message::Binary(transfer_frame.into())).await.is_err() {
                                    return;
                                }

                                tokio::select! {
                                    _ = &mut pull_wait => {}
                                    res = done_rx.changed() => {
                                        if res.is_err() || *done_rx.borrow() {
                                            return;
                                        }
                                    }
                                }

                                let batch_payload = json!({
                                    "encrypt": 0,
                                    "data": json!({
                                        "data": {
                                            "controls": [{
                                                "content": {
                                                    "act_type": "transfer_sync2",
                                                    "act": "upload_batch",
                                                    "data": json!({
                                                        "syncId": "sync-sub-1",
                                                        "err": 0,
                                                        "msgUrl": format!("http://{host}/v2-sub.bin"),
                                                        "isLast": 1
                                                    }).to_string()
                                                }
                                            }]
                                        }
                                    }).to_string()
                                });
                                let batch_frame = crate::zalo::ws::encode(601, 0, &batch_payload);
                                if socket.send(Message::Binary(batch_frame.into())).await.is_err() {
                                    return;
                                }

                                loop {
                                    tokio::select! {
                                        res = done_rx.changed() => {
                                            if res.is_err() || *done_rx.borrow() {
                                                break;
                                            }
                                        }
                                        frame = socket.recv() => {
                                            match frame {
                                                Some(Ok(Message::Ping(b))) => {
                                                    let _ = socket.send(Message::Pong(b)).await;
                                                }
                                                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                                                Some(Ok(_)) => {}
                                            }
                                        }
                                    }
                                }
                            })
                        }
                    }
                }),
            )
            .route(
                "/api/message/pull_mobile_msg",
                any({
                    let pull_calls = pull_calls.clone();
                    let pull_notify = pull_notify.clone();
                    move |request: Request| {
                        let pull_calls = pull_calls.clone();
                        let pull_notify = pull_notify.clone();
                        async move {
                            let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
                            let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
                            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
                            let encoded = if let Some(params) = q.get("params") {
                                params.clone()
                            } else {
                                let form_url = reqwest::Url::parse(&format!(
                                    "http://fake.invalid/?{}",
                                    std::str::from_utf8(&bytes).unwrap()
                                ))
                                .unwrap();
                                form_url
                                    .query_pairs()
                                    .find(|(k, _)| k == "params")
                                    .unwrap()
                                    .1
                                    .into_owned()
                            };
                            let body = crate::zalo::crypto::postlogin(&json!({"data": encoded}), KEY).unwrap();
                            let temp_key = body["temp_key"].as_str().unwrap_or("").to_owned();
                            let public_key = body["public_key"].as_str().unwrap_or("").to_owned();
                            pull_calls.lock().unwrap().push((temp_key.clone(), public_key));
                            if temp_key == "tk-qr-sub-601" {
                                pull_notify.notify_waiters();
                            }
                            Json(json!({"error_code": 0, "data": {}}))
                        }
                    }
                }),
            )
            .route(
                "/v2-sub.bin",
                get({
                    let v2_sub_bytes = v2_sub_bytes.clone();
                    move || {
                        let v2_sub_bytes = v2_sub_bytes.clone();
                        async move { v2_sub_bytes }
                    }
                }),
            )
            .route(
                "/api/preloadconvers/get-last-msgs",
                get(|| async { Json(json!({"error_code": 0, "data": {}})) }),
            )
            .route(
                "/api/cm/getrecentv2",
                get(|| async { Json(json!({"error_code": 0, "data": {}})) }),
            ),
    )
    .await;

    let root = Fixture::new();
    let old = br#"{"uid":"one","client":"pc","device_id":"fake-root-device","zpw_sek":"fake-root-cookie"}"#;
    write_private_atomic(&root.0.join("session.json"), old).unwrap();

    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "1")]).unwrap(), endpoints.clone());
    let cookie = login_ok(&app).await;

    assert_eq!(
        send(&app, "POST", "/api/qr/new", &cookie, r#"{"add":true}"#).await.2,
        json!({"ok": true})
    );
    state(&app, &cookie, "scanned").await;
    confirm.notify_one();
    let done = state(&app, &cookie, "done").await;
    assert_eq!(done["uid"], "9100000000000002936");

    let sync_status = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let (code, _, body) = send(
                &app,
                "GET",
                "/api/history-sync/status?account=9100000000000002936",
                &cookie,
                "",
            )
            .await;
            if code == 200 && body["stage"] == "done" && body["busy"] == false {
                break body;
            }
            assert_ne!(body["stage"], "error", "{body}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();

    {
        let calls = pull_calls.lock().unwrap();
        assert!(!calls.is_empty(), "expected pull_mobile_msg to be called");
        for (tk, pk) in calls.iter() {
            assert_eq!(tk, "tk-qr-sub-601", "pull_calls={calls:?}");
            assert!(!pk.is_empty(), "pull_calls={calls:?}");
        }
    }
    assert!(
        sync_status["added_messages"].as_u64().unwrap() >= 1,
        "{sync_status}"
    );

    let (sub_code, _, sub_convs) = send(
        &app,
        "GET",
        "/api/conversations?account=9100000000000002936",
        &cookie,
        "",
    )
    .await;
    assert_eq!(sub_code, 200, "{sub_convs}");
    let sub_threads = sub_convs["threads"].as_array().unwrap();
    let peer_thread = sub_threads
        .iter()
        .find(|t| t["thread_id"] == "peer-sub-1")
        .unwrap_or_else(|| panic!("missing peer-sub-1 in {sub_convs}"));
    assert_eq!(peer_thread["last_text"], "tin dong bo tai khoan phu");

    let (one_code, _, one_convs) =
        send(&app, "GET", "/api/conversations?account=one", &cookie, "").await;
    assert_eq!(one_code, 200, "{one_convs}");
    let one_threads = one_convs["threads"].as_array().unwrap();
    assert!(
        !one_threads.iter().any(|t| t["thread_id"] == "peer-sub-1"),
        "root account leaked peer-sub-1: {one_convs}"
    );

    assert_eq!(
        send(
            &app,
            "POST",
            "/api/zalo/logout",
            &cookie,
            r#"{"account":"9100000000000002936"}"#,
        )
        .await
        .0,
        200
    );
    assert_eq!(
        send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"one"}"#)
            .await
            .0,
        200
    );
    let _ = done_tx.send(true);
}
