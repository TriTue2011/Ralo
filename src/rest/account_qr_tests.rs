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
    assert_eq!(send(&app,"POST","/api/qr/new",&cookie,r#"{"client":"pc","add":true}"#).await.2,json!({"ok":true}));
    state(&app,&cookie,"scanned").await;
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),old);
    assert!(!root.0.join("accounts/two/session.json").exists());
    assert_eq!(send(&app,"POST","/api/qr/new?account=one",&cookie,r#"{"client":"pc","add":true}"#).await.0,200);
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
    send(&app,"POST","/api/qr/new",&cookie,r#"{"client":"pc","add":true}"#).await;
    state(&app,&cookie,"scanned").await;confirm.notify_one();state(&app,&cookie,"done").await;
    assert_eq!(SessionStore::new(&root.0.join("accounts/two")).load().unwrap().cookie(),"fake-cookie-two-refreshed");
    assert_eq!(send(&app,"GET","/api/accounts",&cookie,"").await.2["accounts"].as_array().unwrap().len(),2);
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),old);
    *grant.lock().unwrap()=("../escape".into(),"fake-cookie-two-unsafe".into());
    send(&app,"POST","/api/qr/new",&cookie,r#"{"client":"pc","add":true}"#).await;
    state(&app,&cookie,"scanned").await;confirm.notify_one();
    let failed=state(&app,&cookie,"error").await;
    assert!(failed["error"].as_str().unwrap().contains("uid_khong_hop_le"));
    assert_eq!(SessionStore::new(&root.0.join("accounts/two")).load().unwrap().cookie(),"fake-cookie-two-refreshed");
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),old);
    for (path,body,code) in [("/api/accounts/default",json!({"uid":"unknown"}),404),
        ("/api/accounts/default",json!({"uid":".."}),400),("/api/accounts/label",json!({"uid":"two","label":42}),400),
        ("/api/qr/new",json!({"add":"true"}),400),
        ("/api/qr/new",json!({"client":"other"}),400)] {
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
        send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc","add":true}"#).await.2,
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

#[derive(Clone, Debug)]
struct CapturedReq {
    ua: String,
    origin: String,
    cookie: String,
    query: std::collections::HashMap<String, String>,
}

fn capture_req(headers: &HeaderMap, uri: &axum::http::Uri) -> CapturedReq {
    use axum::http::header;
    let header_str = |name: header::HeaderName| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned()
    };
    let url = reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
    CapturedReq {
        ua: header_str(header::USER_AGENT),
        origin: header_str(header::ORIGIN),
        cookie: header_str(header::COOKIE),
        query: url.query_pairs().into_owned().collect(),
    }
}

#[derive(Clone, Debug)]
struct CapturedLoginInfo {
    req: CapturedReq,
    params: Value,
}

fn web_id_zalo_router(
    enk_key: &'static str,
) -> (Router, Arc<AtomicUsize>, Arc<Mutex<Vec<CapturedLoginInfo>>>) {
    let (router, reqqr_hits, _id_reqs, login_info_reqs) = web_id_zalo_router_with_reqs(enk_key);
    (router, reqqr_hits, login_info_reqs)
}

fn web_id_zalo_router_with_reqs(
    enk_key: &'static str,
) -> (
    Router,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<(&'static str, CapturedReq)>>>,
    Arc<Mutex<Vec<CapturedLoginInfo>>>,
) {
    use axum::{
        http::{StatusCode, Uri, header},
        response::AppendHeaders,
        routing::post,
    };
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
    use md5::{Digest, Md5};

    let reqqr_hits = Arc::new(AtomicUsize::new(0));
    let id_reqs: Arc<Mutex<Vec<(&'static str, CapturedReq)>>> = Arc::new(Mutex::new(Vec::new()));
    let login_info_reqs: Arc<Mutex<Vec<CapturedLoginInfo>>> = Arc::new(Mutex::new(Vec::new()));

    let router = Router::new()
        .route(
            "/api/login/reqqr",
            get({
                let reqqr_hits = reqqr_hits.clone();
                move || {
                    reqqr_hits.fetch_add(1, Ordering::Relaxed);
                    async { (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code": -1}))) }
                }
            }),
        )
        .route(
            "/account",
            get({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs
                            .lock()
                            .unwrap()
                            .push(("/account", capture_req(&headers, &uri)));
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            r##"<!doctype html><html><head><script src="https://stc-zlogin.zdn.vn/main-2.1.4.js"></script></head><body></body></html>"##,
                        )
                    }
                }
            }),
        )
        .route(
            "/account/logininfo",
            post({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs
                            .lock()
                            .unwrap()
                            .push(("/account/logininfo", capture_req(&headers, &uri)));
                        Json(json!({"error_code": 0}))
                    }
                }
            }),
        )
        .route(
            "/account/verify-client",
            post({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs
                            .lock()
                            .unwrap()
                            .push(("/account/verify-client", capture_req(&headers, &uri)));
                        Json(json!({"error_code": 0}))
                    }
                }
            }),
        )
        .route(
            "/account/authen/qr/generate",
            post({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs
                            .lock()
                            .unwrap()
                            .push(("/account/authen/qr/generate", capture_req(&headers, &uri)));
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "code": "fake-qr-code",
                                "image": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII="
                            }
                        }))
                    }
                }
            }),
        )
        .route(
            "/account/authen/qr/waiting-scan",
            post({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs.lock().unwrap().push((
                            "/account/authen/qr/waiting-scan",
                            capture_req(&headers, &uri),
                        ));
                        Json(json!({"error_code": 0, "data": {"display_name": "Web User"}}))
                    }
                }
            }),
        )
        .route(
            "/account/authen/qr/waiting-confirm",
            post({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs.lock().unwrap().push((
                            "/account/authen/qr/waiting-confirm",
                            capture_req(&headers, &uri),
                        ));
                        Json(json!({"error_code": 0, "data": {}}))
                    }
                }
            }),
        )
        .route(
            "/account/checksession",
            get({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs
                            .lock()
                            .unwrap()
                            .push(("/account/checksession", capture_req(&headers, &uri)));
                        (
                            StatusCode::FOUND,
                            AppendHeaders([
                                (
                                    header::SET_COOKIE,
                                    "zpsid=fake-zpsid; Domain=.zalo.me; Path=/; Secure; HttpOnly",
                                ),
                                (
                                    header::SET_COOKIE,
                                    "zpw_sek=fake-web-cookie; Domain=.chat.zalo.me; Path=/; Secure; HttpOnly",
                                ),
                                (header::LOCATION, "/index.html"),
                            ]),
                        )
                    }
                }
            }),
        )
        .route(
            "/index.html",
            get({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs
                            .lock()
                            .unwrap()
                            .push(("/index.html", capture_req(&headers, &uri)));
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            "<html><body>Zalo</body></html>",
                        )
                    }
                }
            }),
        )
        .route(
            "/jr/userinfo",
            get({
                let id_reqs = id_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let id_reqs = id_reqs.clone();
                    async move {
                        id_reqs
                            .lock()
                            .unwrap()
                            .push(("/jr/userinfo", capture_req(&headers, &uri)));
                        Json(json!({
                            "error_code": 0,
                            "data": {"logged": true, "info": {"name": "Web User"}}
                        }))
                    }
                }
            }),
        )
        .route(
            "/api/login/getLoginInfo",
            get({
                let login_info_reqs = login_info_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let login_info_reqs = login_info_reqs.clone();
                    async move {
                        let req = capture_req(&headers, &uri);
                        let zcid_ext = req.query.get("zcid_ext").unwrap();
                        let zcid = req.query.get("zcid").unwrap().as_bytes();
                        let hash = format!("{:X}", Md5::digest(zcid_ext.as_bytes()));
                        let mut key = [0u8; 32];
                        for i in 0..8 {
                            key[i] = hash.as_bytes()[2 * i];
                        }
                        for i in 0..12 {
                            key[8 + i] = zcid[2 * i];
                            key[20 + i] = zcid[zcid.len() - 1 - 2 * i];
                        }
                        let mut buf = STANDARD.decode(req.query.get("params").unwrap()).unwrap();
                        let plain = cbc::Decryptor::<aes::Aes256>::new((&key).into(), (&[0u8; 16]).into())
                            .decrypt_padded_mut::<Pkcs7>(&mut buf)
                            .unwrap();
                        let params: Value = serde_json::from_slice(plain).unwrap();
                        login_info_reqs
                            .lock()
                            .unwrap()
                            .push(CapturedLoginInfo { req: req.clone(), params });
                        let host = headers[header::HOST].to_str().unwrap();
                        let resp_plain = serde_json::to_vec(&json!({
                            "error_code": 0,
                            "data": {
                                "uid": "900000000000001393",
                                "zpw_enk": enk_key,
                                "phone_number": "+84900000000",
                                "zpw_ws": [format!("ws://{host}/ws")],
                                "zpw_chts_new": [format!("http://{host}/99100")],
                            }
                        }))
                        .unwrap();
                        let cipher = cbc::Encryptor::<aes::Aes256>::new((&key).into(), (&[0u8; 16]).into())
                            .encrypt_padded_vec_mut::<Pkcs7>(&resp_plain);
                        Json(json!({"error_code": 0, "data": STANDARD.encode(cipher)}))
                    }
                }
            }),
        );

    (router, reqqr_hits, id_reqs, login_info_reqs)
}

#[tokio::test]
async fn web_relogin_after_pc_session_generates_fresh_web_imei_computer_name_and_postlogin_identity() {
    use axum::{
        extract::ws::{Message, WebSocketUpgrade},
        http::Uri,
    };
    use tokio::sync::watch;
    use crate::zalo::qr_login::{ClientKind, WEB_USER_AGENT, device_id_matches_client};

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    let (web_router, reqqr_hits, login_info_reqs) = web_id_zalo_router(KEY);
    let ws_reqs: Arc<Mutex<Vec<CapturedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let poll_reqs: Arc<Mutex<Vec<CapturedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let (done_tx, done_rx) = watch::channel(false);

    let fake = FakeZalo::spawn(
        web_router
            .route(
                "/ws",
                get({
                    let ws_reqs = ws_reqs.clone();
                    let done_rx = done_rx.clone();
                    move |headers: HeaderMap, uri: Uri, upgrade: WebSocketUpgrade| {
                        ws_reqs.lock().unwrap().push(capture_req(&headers, &uri));
                        let mut done_rx = done_rx.clone();
                        async move {
                            upgrade.on_upgrade(move |mut socket| async move {
                                let hello = crate::zalo::ws::encode(1, 1, &json!({"key": KEY}));
                                if socket.send(Message::Binary(hello.into())).await.is_err() {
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
                "/99100/",
                get({
                    let poll_reqs = poll_reqs.clone();
                    move |headers: HeaderMap, uri: Uri| {
                        let poll_reqs = poll_reqs.clone();
                        async move {
                            poll_reqs.lock().unwrap().push(capture_req(&headers, &uri));
                            Json(json!({"error_code": 0, "data": {}}))
                        }
                    }
                }),
            ),
    )
    .await;

    let root = Fixture::new();
    let old_pc_device_id = format!(
        "11111111-2222-4333-8444-555555555555-{}",
        crate::zalo::crypto::md5_hex("ZaloPC-win32-24v697")
    );
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "900000000000001393",
            "client": "pc",
            "computer": "DESKTOP-OLDPCPC",
            "device_id": &old_pc_device_id,
            "zpw_sek": "fake-old-pc-cookie",
            "zpw_enk": KEY,
        }))
        .unwrap(),
    )
    .unwrap();

    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "1"), ("ZALO_PC_COMPUTER_NAME", "MY-WINDOWS-PC")])
            .unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    assert_eq!(
        send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"web"}"#)
            .await
            .2,
        json!({"ok": true})
    );
    let done = state(&app, &cookie, "done").await;
    assert_eq!(done["uid"], "900000000000001393");

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !ws_reqs.lock().unwrap().is_empty() && !poll_reqs.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert_eq!(reqqr_hits.load(Ordering::Relaxed), 0);
    let li = login_info_reqs.lock().unwrap().first().unwrap().clone();
    let new_imei = li.params["imei"].as_str().unwrap().to_owned();
    assert_ne!(new_imei, old_pc_device_id);
    assert!(device_id_matches_client(&new_imei, ClientKind::Web, (30, 695)));
    assert_eq!(li.req.ua, WEB_USER_AGENT);
    assert_eq!(li.req.origin, "https://chat.zalo.me");
    assert!(li.req.cookie.contains("zpw_sek=fake-web-cookie"));
    assert!(li.req.cookie.contains("zpsid=fake-zpsid"));
    assert_eq!(li.req.query.get("type").map(String::as_str), Some("30"));
    assert_eq!(li.req.query.get("client_version").map(String::as_str), Some("695"));
    assert_eq!(li.req.query.get("zpw_type").map(String::as_str), Some("30"));
    assert_eq!(li.req.query.get("zpw_ver").map(String::as_str), Some("695"));
    assert_eq!(li.params["computer_name"].as_str(), Some("Web"));

    let saved = SessionStore::new(&root.0).load().unwrap();
    assert_eq!(saved.client(), Some(ClientKind::Web));
    assert_eq!(saved.computer_name(), "Web");
    assert_eq!(saved.device_id, new_imei);

    let ws_req = ws_reqs.lock().unwrap().first().unwrap().clone();
    let poll_req = poll_reqs.lock().unwrap().first().unwrap().clone();
    for req in [&ws_req, &poll_req] {
        assert_eq!(req.query.get("zpw_type").map(String::as_str), Some("30"));
        assert_eq!(req.query.get("zpw_ver").map(String::as_str), Some("695"));
        assert_eq!(req.ua, WEB_USER_AGENT);
        assert_eq!(req.origin, "https://chat.zalo.me");
        assert!(req.cookie.contains("zpw_sek=fake-web-cookie"));
        assert!(req.cookie.contains("zpsid=fake-zpsid"));
    }

    let status = send(&app, "GET", "/api/status", &cookie, "").await.2;
    assert_eq!(status["client"], "web");

    assert_eq!(
        send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await.0,
        200
    );
    let _ = done_tx.send(true);
}

async fn run_web_qr_with_body_and_capture(
    seeded_session: Option<Value>,
    qr_body: &str,
) -> (
    Vec<(&'static str, CapturedReq)>,
    CapturedLoginInfo,
    crate::zalo::session::Session,
    usize,
) {
    let (router, reqqr_hits, id_reqs, login_info_reqs) =
        web_id_zalo_router_with_reqs("MDEyMzQ1Njc4OWFiY2RlZg==");
    let fake = FakeZalo::spawn(router).await;

    let root = Fixture::new();
    if let Some(session) = seeded_session {
        write_private_atomic(
            &root.0.join("session.json"),
            &serde_json::to_vec(&session).unwrap(),
        )
        .unwrap();
    }
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;
    assert_eq!(
        send(&app, "POST", "/api/qr/new", &cookie, qr_body.to_owned())
            .await
            .2,
        json!({"ok": true})
    );
    state(&app, &cookie, "done").await;
    let saved = SessionStore::new(&root.0).load().unwrap();
    assert_eq!(
        send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await.0,
        200
    );
    let captured_id = id_reqs.lock().unwrap().clone();
    let captured_li = login_info_reqs.lock().unwrap().first().unwrap().clone();
    (
        captured_id,
        captured_li,
        saved,
        reqqr_hits.load(Ordering::Relaxed),
    )
}

async fn run_web_qr_and_capture(
    seeded_session: Option<Value>,
) -> (CapturedLoginInfo, crate::zalo::session::Session, usize) {
    let (_id_reqs, captured, saved, reqqr_hits) =
        run_web_qr_with_body_and_capture(seeded_session, r#"{"client":"web"}"#).await;
    (captured, saved, reqqr_hits)
}

async fn run_qr_and_capture_reqqr(seeded_session: Option<Value>, qr_body: &str) -> CapturedReq {
    use axum::http::{Uri, header};

    let reqqr_req: Arc<Mutex<Option<CapturedReq>>> = Arc::new(Mutex::new(None));
    let fake = FakeZalo::spawn(
        Router::new()
            .route(
                "/api/login/getServerInfo",
                get(|| async { Json(json!({"error_code": 0, "data": {}})) }),
            )
            .route(
                "/api/login/reqqr",
                get({
                    let reqqr_req = reqqr_req.clone();
                    move |headers: HeaderMap, uri: Uri| {
                        let reqqr_req = reqqr_req.clone();
                        async move {
                            *reqqr_req.lock().unwrap() = Some(capture_req(&headers, &uri));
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
                        }
                    }
                }),
            )
            .route("/scan", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route("/confirm", get(|| async {
                Json(json!({
                    "error_code": 0,
                    "data": {
                        "uid": "900000000000001393",
                        "dkey": "fake-device-key",
                        "zpw_sek": "fake-cookie",
                        "profile": {"phonenum": "+84900000000"}
                    }
                }))
            }))
            .route(
                "/api/login/getLoginInfo",
                get(|| async {
                    Json(json!({"error_code": 0, "data": {"zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg=="}}))
                }),
            ),
    )
    .await;

    let root = Fixture::new();
    if let Some(session) = seeded_session {
        write_private_atomic(
            &root.0.join("session.json"),
            &serde_json::to_vec(&session).unwrap(),
        )
        .unwrap();
    }
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;
    assert_eq!(
        send(&app, "POST", "/api/qr/new", &cookie, qr_body.to_owned()).await.2,
        json!({"ok": true})
    );
    state(&app, &cookie, "done").await;
    assert_eq!(
        send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await.0,
        200
    );
    reqqr_req.lock().unwrap().take().unwrap()
}

#[tokio::test]
async fn web_relogin_reuses_valid_web_imei_and_rotates_legacy_or_pc_imei() {
    use crate::zalo::qr_login::{ClientKind, device_id_matches_client, new_device_id_for};

    // Part A: valid Web session reuses the same device_id and computer_name == "Web".
    let valid_web_device_id = new_device_id_for(ClientKind::Web, (30, 695)).unwrap();
    let (li_a, saved_a, reqqr_a) = run_web_qr_and_capture(Some(json!({
        "uid": "900000000000001393",
        "client": "web",
        "computer": "Web",
        "device_id": valid_web_device_id,
        "zpw_sek": "fake-web-cookie",
        "zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg==",
    })))
    .await;
    assert_eq!(reqqr_a, 0);
    assert_eq!(
        li_a.params["imei"].as_str(),
        Some(valid_web_device_id.as_str())
    );
    assert_eq!(li_a.params["computer_name"].as_str(), Some("Web"));
    assert_eq!(saved_a.device_id, valid_web_device_id);
    assert_eq!(saved_a.computer_name(), "Web");

    // Part B: legacy Web session rotates to a new Web device_id.
    let legacy_web_device_id = format!(
        "11111111-2222-4333-8444-555555555555-{}",
        crate::zalo::crypto::md5_hex("zalo-pc-qr/1.0")
    );
    let (li_b, saved_b, reqqr_b) = run_web_qr_and_capture(Some(json!({
        "uid": "900000000000001393",
        "client": "web",
        "computer": "Web",
        "device_id": legacy_web_device_id,
        "zpw_sek": "fake-legacy-web-cookie",
        "zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg==",
    })))
    .await;
    assert_eq!(reqqr_b, 0);
    let new_web_imei = li_b.params["imei"].as_str().unwrap();
    assert_ne!(new_web_imei, &legacy_web_device_id);
    assert!(device_id_matches_client(
        new_web_imei,
        ClientKind::Web,
        (30, 695)
    ));
    assert_eq!(li_b.params["computer_name"].as_str(), Some("Web"));
    assert_eq!(saved_b.device_id, new_web_imei);
    assert_eq!(saved_b.computer_name(), "Web");

    // Part C: PC login on fresh fixture uses PC UA, identity (24, 697), DESKTOP-* name, and PC imei.
    let req_c = run_qr_and_capture_reqqr(None, r#"{"client":"pc"}"#).await;
    let pc_imei = req_c.query.get("imei").unwrap();
    assert_eq!(req_c.ua, "ZaloPC-win32-24v697");
    assert_eq!(req_c.query.get("type").map(String::as_str), Some("24"));
    assert_eq!(
        req_c.query.get("client_version").map(String::as_str),
        Some("697")
    );
    assert!(
        req_c
            .query
            .get("computer_name")
            .is_some_and(|c| c.starts_with("DESKTOP-"))
    );
    assert!(device_id_matches_client(
        pc_imei,
        ClientKind::Pc,
        (24, 697)
    ));
}

#[tokio::test]
async fn qr_new_rejects_missing_or_invalid_client_and_switching_replaces_worker() {
    use axum::{http::{StatusCode, Uri, header}, routing::post};
    use crate::zalo::qr_login::ClientKind;

    let web_confirm = Arc::new(Notify::new());
    let pc_confirm = Arc::new(Notify::new());
    let web_confirm_hits = Arc::new(AtomicUsize::new(0));
    let fake = FakeZalo::spawn(
        Router::new()
            .route("/api/login/getServerInfo", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route("/api/login/reqqr", get(|headers: HeaderMap, uri: Uri| async move {
                let host = headers[header::HOST].to_str().unwrap();
                let req = capture_req(&headers, &uri);
                assert_eq!(req.query.get("type").map(String::as_str), Some("24"));
                Json(json!({
                    "error_code": 0,
                    "data": {
                        "base64_qr": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=",
                        "chk_wait_scan": format!("http://{host}/scan-pc"),
                        "chk_wait_cfirm": format!("http://{host}/confirm-pc"),
                        "qr_timeout": 90,
                        "qr_retry": 1
                    }
                }))
            }))
            .route("/account", get(|| async {
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    r##"<!doctype html><html><head><script src="https://stc-zlogin.zdn.vn/main-2.1.4.js"></script></head><body></body></html>"##,
                )
            }))
            .route("/account/logininfo", post(|| async { Json(json!({"error_code": 0})) }))
            .route("/account/verify-client", post(|| async { Json(json!({"error_code": 0})) }))
            .route("/account/authen/qr/generate", post(|| async {
                Json(json!({
                    "error_code": 0,
                    "data": {
                        "code": "fake-web-qr",
                        "image": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII="
                    }
                }))
            }))
            .route("/account/authen/qr/waiting-scan", post(|| async {
                Json(json!({"error_code": 0, "data": {"display_name": "Web User"}}))
            }))
            .route("/account/authen/qr/waiting-confirm", post({
                let web_confirm = web_confirm.clone();
                let web_confirm_hits = web_confirm_hits.clone();
                move || {
                    let web_confirm = web_confirm.clone();
                    let web_confirm_hits = web_confirm_hits.clone();
                    async move {
                        web_confirm_hits.fetch_add(1, Ordering::Relaxed);
                        web_confirm.notified().await;
                        Json(json!({"error_code": 0, "data": {}}))
                    }
                }
            }))
            .route("/scan-pc", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route("/confirm-pc", get({
                let pc_confirm = pc_confirm.clone();
                move || {
                    let pc_confirm = pc_confirm.clone();
                    async move {
                        pc_confirm.notified().await;
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "uid": "pc-uid",
                                "dkey": "fake-device-key",
                                "zpw_sek": "fake-pc-cookie",
                                "profile": {"phonenum": "+84900000012"}
                            }
                        }))
                    }
                }
            }))
            .route("/api/login/getLoginInfo", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-pc-cookie");
                Json(json!({"error_code": 0, "data": {"zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg=="}}))
            })),
    ).await;

    let root = Fixture::new();
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    for bad in [r#"{"client":"desktop"}"#, r#"{"client":24}"#] {
        let (status, _, body) = send(&app, "POST", "/api/qr/new", &cookie, bad).await;
        assert_eq!((status, body), (400, json!({"error": "client_khong_hop_le"})), "bad={bad}");
        assert_eq!(send(&app, "GET", "/api/qr/status", &cookie, "").await.2["state"], "idle");
    }

    let (status, _, body) = send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"web"}"#).await;
    assert_eq!((status, body), (200, json!({"ok": true})));
    let scanned_web = state(&app, &cookie, "scanned").await;
    assert_eq!(scanned_web["client"], "web");
    tokio::time::timeout(Duration::from_secs(2), async {
        while web_confirm_hits.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();

    let (status, _, body) = send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc"}"#).await;
    assert_eq!((status, body), (200, json!({"ok": true})));
    assert_eq!(send(&app, "GET", "/api/qr/status", &cookie, "").await.2["client"], "pc");

    let scanned_pc = state(&app, &cookie, "scanned").await;
    assert_eq!(scanned_pc["client"], "pc");
    pc_confirm.notify_one();

    let done = state(&app, &cookie, "done").await;
    assert_eq!(done["client"], "pc");
    assert_eq!(done["uid"], "pc-uid");

    let saved = SessionStore::new(&root.0).load().unwrap();
    assert_eq!(saved.client(), Some(ClientKind::Pc));
    assert_eq!(saved.uid_text(), "pc-uid");
    assert_eq!(send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await.0, 200);
}

#[tokio::test]
async fn pc_qr_auto_renewal_on_minus_20_preserves_pc_client_and_health_log() {
    use axum::http::{Uri, header};
    use crate::zalo::qr_login::{ClientKind, device_id_matches_client};

    let reqqr_reqs: Arc<Mutex<Vec<CapturedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let login_info_reqs: Arc<Mutex<Vec<CapturedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let fake = FakeZalo::spawn(
        Router::new()
            .route("/api/login/getServerInfo", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route("/api/login/reqqr", get({
                let reqqr_reqs = reqqr_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let reqqr_reqs = reqqr_reqs.clone();
                    async move {
                        reqqr_reqs.lock().unwrap().push(capture_req(&headers, &uri));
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
                    }
                }
            }))
            .route("/scan", get(|headers: HeaderMap| async move {
                let host = headers[header::HOST].to_str().unwrap();
                Json(json!({
                    "error_code": -20,
                    "data": {
                        "base64_qr": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=",
                        "chk_wait_scan": format!("http://{host}/scan-2"),
                        "chk_wait_cfirm": format!("http://{host}/confirm-2"),
                        "qr_timeout": 90,
                        "qr_retry": 1
                    }
                }))
            }))
            .route("/scan-2", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route("/confirm-2", get(|| async {
                Json(json!({
                    "error_code": 0,
                    "data": {
                        "uid": "900000000000001394",
                        "dkey": "fake-device-key",
                        "zpw_sek": "fake-pc-cookie",
                        "profile": {"phonenum": "+84900000002"}
                    }
                }))
            }))
            .route("/api/login/getLoginInfo", get({
                let login_info_reqs = login_info_reqs.clone();
                move |headers: HeaderMap, uri: Uri| {
                    let login_info_reqs = login_info_reqs.clone();
                    async move {
                        login_info_reqs.lock().unwrap().push(capture_req(&headers, &uri));
                        Json(json!({"error_code": 0, "data": {"zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg=="}}))
                    }
                }
            })),
    ).await;

    let root = Fixture::new();
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    let (status, _, body) = send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc"}"#).await;
    assert_eq!((status, body), (200, json!({"ok": true})));

    let done = state(&app, &cookie, "done").await;
    assert_eq!(done["client"], "pc");

    let rq = reqqr_reqs.lock().unwrap().first().unwrap().clone();
    let li = login_info_reqs.lock().unwrap().first().unwrap().clone();
    for req in [&rq, &li] {
        assert_eq!(req.ua, "ZaloPC-win32-24v697");
        assert_eq!(req.query.get("type").map(String::as_str), Some("24"));
        assert_eq!(req.query.get("client_version").map(String::as_str), Some("697"));
        assert!(req.query.get("computer_name").is_some_and(|c| c.starts_with("DESKTOP-")));
    }

    let saved = SessionStore::new(&root.0).load().unwrap();
    assert_eq!(saved.client(), Some(ClientKind::Pc));
    assert!(device_id_matches_client(&saved.device_id, ClientKind::Pc, (24, 697)));

    let st = send(&app, "GET", "/api/status", &cookie, "").await.2;
    assert_eq!(st["client"], "pc");

    let accounts = send(&app, "GET", "/api/accounts", &cookie, "").await.2;
    let row = accounts["accounts"].as_array().unwrap().iter().find(|r| r["uid"] == "900000000000001394").unwrap();
    assert_eq!(row["client"], "pc");

    let health_raw = std::fs::read_to_string(root.0.join("account_health.jsonl")).unwrap();
    let has_pc_login = health_raw.lines().filter(|l| !l.trim().is_empty()).any(|line| {
        let ev: Value = serde_json::from_str(line).unwrap();
        ev["kind"] == "login" && ev["detail"] == "pc"
    });
    assert!(has_pc_login, "missing login/pc in {health_raw}");

    assert_eq!(send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await.0, 200);
}

#[tokio::test]
async fn second_account_relogin_with_pc_saves_pc_even_when_default_is_web() {
    use axum::http::header;
    use crate::zalo::qr_login::{ClientKind, device_id_matches_client};

    let fake = FakeZalo::spawn(
        Router::new()
            .route("/api/login/getServerInfo", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route("/api/login/reqqr", get(|headers: HeaderMap| async move {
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
            }))
            .route("/scan", get(|headers: HeaderMap| async move {
                let host = headers[header::HOST].to_str().unwrap();
                Json(json!({
                    "error_code": -20,
                    "data": {
                        "base64_qr": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=",
                        "chk_wait_scan": format!("http://{host}/scan-2"),
                        "chk_wait_cfirm": format!("http://{host}/confirm-2"),
                        "qr_timeout": 90,
                        "qr_retry": 1
                    }
                }))
            }))
            .route("/scan-2", get(|| async { Json(json!({"error_code": 0, "data": {}})) }))
            .route("/confirm-2", get(|| async {
                Json(json!({
                    "error_code": 0,
                    "data": {
                        "uid": "two",
                        "dkey": "fake-device-key",
                        "zpw_sek": "fake-cookie-two",
                        "profile": {"phonenum": "+84900000002"}
                    }
                }))
            }))
            .route("/api/login/getLoginInfo", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie-two");
                Json(json!({"error_code": 0, "data": {"zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg=="}}))
            })),
    ).await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br#"{"uid":"one","client":"web","computer":"Web","device_id":"fake-web-device","zpw_sek":"fake-root-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg=="}"#,
    ).unwrap();
    let root_session = SessionStore::new(&root.0).load();
    let accounts_meta = crate::accounts::Accounts::open(&root.0, root_session.as_ref());
    accounts_meta.prepare_additional("two").unwrap();

    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    let (bad_code, _, bad_body) = send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"desktop","add":true}"#).await;
    assert_eq!((bad_code, bad_body), (400, json!({"error": "client_khong_hop_le"})));

    let (ok_code, _, ok_body) = send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc","add":true}"#).await;
    assert_eq!((ok_code, ok_body), (200, json!({"ok": true})));

    let done = state(&app, &cookie, "done").await;
    assert_eq!(done["uid"], "two");
    assert_eq!(done["client"], "pc");

    let two_saved = SessionStore::new(&root.0.join("accounts/two")).load().unwrap();
    assert_eq!(two_saved.uid_text(), "two");
    assert_eq!(two_saved.client(), Some(ClientKind::Pc));
    assert!(device_id_matches_client(&two_saved.device_id, ClientKind::Pc, (24, 697)));
    assert!(two_saved.computer_name().starts_with("DESKTOP-"));

    let two_health = std::fs::read_to_string(root.0.join("accounts/two/account_health.jsonl")).unwrap();
    let has_pc_login = two_health.lines().filter(|l| !l.trim().is_empty()).any(|line| {
        let ev: Value = serde_json::from_str(line).unwrap();
        ev["kind"] == "login" && ev["detail"] == "pc"
    });
    assert!(has_pc_login, "missing login/pc in {two_health}");

    let one_saved = SessionStore::new(&root.0).load().unwrap();
    assert_eq!(one_saved.client(), Some(ClientKind::Web));

    let listed = send(&app, "GET", "/api/accounts", &cookie, "").await.2;
    let rows = listed["accounts"].as_array().unwrap();
    let row_one = rows.iter().find(|r| r["uid"] == "one").unwrap();
    let row_two = rows.iter().find(|r| r["uid"] == "two").unwrap();
    assert_eq!(row_one["login"], true);
    assert_eq!(row_one["client"], "web");
    assert_eq!(row_two["login"], true);
    assert_eq!(row_two["client"], "pc");

    let st_one = send(&app, "GET", "/api/status", &cookie, "").await.2;
    assert_eq!(st_one["client"], "web");
    let st_two = send(&app, "GET", "/api/status?account=two", &cookie, "").await.2;
    assert_eq!(st_two["client"], "pc");

    assert_eq!(send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await.0, 200);
    assert_eq!(send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"one"}"#).await.0, 200);
}

#[tokio::test]
async fn web_qr_custom_firefox_macos_ua_persists_across_restart_and_garbage_falls_back() {
    use axum::{
        extract::ws::{Message, WebSocketUpgrade},
        http::Uri,
    };
    use tokio::sync::watch;
    use crate::zalo::qr_login::{WEB_USER_AGENT, device_id_matches_ua};

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
    const FIREFOX_MACOS_UA: &str =
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:136.0) Gecko/20100101 Firefox/136.0";
    let expected_steps = [
        "/account",
        "/account/logininfo",
        "/account/verify-client",
        "/account/authen/qr/generate",
        "/account/authen/qr/waiting-scan",
        "/account/authen/qr/waiting-confirm",
        "/account/checksession",
        "/index.html",
        "/jr/userinfo",
    ];

    let (web_router, reqqr_hits, id_reqs, login_info_reqs) = web_id_zalo_router_with_reqs(KEY);
    let ws_reqs: Arc<Mutex<Vec<CapturedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let poll_reqs: Arc<Mutex<Vec<CapturedReq>>> = Arc::new(Mutex::new(Vec::new()));
    let (done_tx, done_rx) = watch::channel(false);

    let fake = FakeZalo::spawn(
        web_router
            .route(
                "/ws",
                get({
                    let ws_reqs = ws_reqs.clone();
                    let done_rx = done_rx.clone();
                    move |headers: HeaderMap, uri: Uri, upgrade: WebSocketUpgrade| {
                        ws_reqs.lock().unwrap().push(capture_req(&headers, &uri));
                        let mut done_rx = done_rx.clone();
                        async move {
                            upgrade.on_upgrade(move |mut socket| async move {
                                let hello = crate::zalo::ws::encode(1, 1, &json!({"key": KEY}));
                                if socket.send(Message::Binary(hello.into())).await.is_err() {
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
                "/99100/",
                get({
                    let poll_reqs = poll_reqs.clone();
                    move |headers: HeaderMap, uri: Uri| {
                        let poll_reqs = poll_reqs.clone();
                        async move {
                            poll_reqs.lock().unwrap().push(capture_req(&headers, &uri));
                            Json(json!({"error_code": 0, "data": {}}))
                        }
                    }
                }),
            ),
    )
    .await;

    let root = Fixture::new();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "1")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let qr_body = serde_json::to_string(&json!({
        "client": "web",
        "user_agent": FIREFOX_MACOS_UA,
    }))
    .unwrap();
    assert_eq!(
        send(&app, "POST", "/api/qr/new", &cookie, qr_body)
            .await
            .2,
        json!({"ok": true})
    );
    let done = state(&app, &cookie, "done").await;
    assert_eq!(done["uid"], "900000000000001393");

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !ws_reqs.lock().unwrap().is_empty() && !poll_reqs.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert_eq!(reqqr_hits.load(Ordering::Relaxed), 0);
    let captured_id = id_reqs.lock().unwrap().clone();
    let seen_steps: Vec<&'static str> = captured_id.iter().map(|(step, _)| *step).collect();
    assert_eq!(seen_steps, expected_steps);
    for (step, req) in &captured_id {
        assert_eq!(req.ua, FIREFOX_MACOS_UA, "step={step}");
    }

    let li = login_info_reqs.lock().unwrap().first().unwrap().clone();
    let new_imei = li.params["imei"].as_str().unwrap().to_owned();
    assert!(device_id_matches_ua(&new_imei, FIREFOX_MACOS_UA));
    assert_eq!(li.req.ua, FIREFOX_MACOS_UA);
    for req in ws_reqs.lock().unwrap().iter() {
        assert_eq!(req.ua, FIREFOX_MACOS_UA);
    }
    for req in poll_reqs.lock().unwrap().iter() {
        assert_eq!(req.ua, FIREFOX_MACOS_UA);
    }

    let saved = SessionStore::new(&root.0).load().unwrap();
    assert_eq!(saved.user_agent((30, 695)), FIREFOX_MACOS_UA);
    assert_eq!(saved.saved_user_agent(), Some(FIREFOX_MACOS_UA));
    let session_raw = std::fs::read(root.0.join("session.json")).unwrap();
    let session_json: Value = serde_json::from_slice(&session_raw).unwrap();
    assert_eq!(session_json["user_agent"], FIREFOX_MACOS_UA);

    assert_eq!(
        send(&app, "POST", "/api/zalo/logout", &cookie, "{}")
            .await
            .0,
        200
    );
    write_private_atomic(&root.0.join("session.json"), &session_raw).unwrap();
    ws_reqs.lock().unwrap().clear();
    poll_reqs.lock().unwrap().clear();

    let restarted = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "1")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !ws_reqs.lock().unwrap().is_empty() && !poll_reqs.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    for req in ws_reqs.lock().unwrap().iter() {
        assert_eq!(req.ua, FIREFOX_MACOS_UA);
    }
    for req in poll_reqs.lock().unwrap().iter() {
        assert_eq!(req.ua, FIREFOX_MACOS_UA);
    }
    assert_eq!(
        send(&restarted, "POST", "/api/zalo/logout", &cookie, "{}")
            .await
            .0,
        200
    );
    let _ = done_tx.send(true);

    let crlf_body = serde_json::to_string(&json!({
        "client": "web",
        "user_agent": "curl/8.0\r\nEvil: 1",
    }))
    .unwrap();
    let too_long_ua = format!("Mozilla/5.0 {}", "a".repeat(501));
    assert_eq!(too_long_ua.len(), 513);
    let long_body = serde_json::to_string(&json!({
        "client": "web",
        "user_agent": too_long_ua,
    }))
    .unwrap();
    for bad_body in [crlf_body, long_body] {
        let (id_reqs, li, saved, reqqr_hits) =
            run_web_qr_with_body_and_capture(None, &bad_body).await;
        assert_eq!(reqqr_hits, 0);
        let seen_steps: Vec<&'static str> = id_reqs.iter().map(|(step, _)| *step).collect();
        assert_eq!(seen_steps, expected_steps);
        for (step, req) in &id_reqs {
            assert_eq!(req.ua, WEB_USER_AGENT, "step={step}");
        }
        assert_eq!(li.req.ua, WEB_USER_AGENT);
        assert_eq!(saved.user_agent((30, 695)), WEB_USER_AGENT);
    }

    let pc_body = serde_json::to_string(&json!({
        "client": "pc",
        "user_agent": FIREFOX_MACOS_UA,
    }))
    .unwrap();
    let req_pc = run_qr_and_capture_reqqr(None, &pc_body).await;
    assert_eq!(req_pc.ua, "ZaloPC-win32-24v697");
}
