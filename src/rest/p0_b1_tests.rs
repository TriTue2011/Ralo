use std::{collections::HashMap, net::SocketAddr, sync::{Arc, Mutex}, time::Duration};
use axum::{Router, Json, body::Body, extract::ConnectInfo, http::{Request as HttpRequest, Uri, header}, routing::{get, post}};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tower::ServiceExt;

use crate::calls::media::MediaTransport;
use super::{router, router_with_call_transport, router_with_endpoints, tests::{login_ok, send}};
use crate::{storage::write_private_atomic, test_support::{FakeZalo, Fixture}, zalo::{crypto, http::ZaloEndpoints, session::{Session, SessionStore}}};

const CALL_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

fn call_envelope(data: Value) -> Value {
    json!({"error_code":0,"data":crypto::session_encrypt(CALL_KEY,&json!({"error_code":0,"data":data})).unwrap()})
}

fn write_session(root: &Fixture) {
    write_private_atomic(&root.0.join("session.json"), br#"{"zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","uid":"fake-own","client":"pc","device_id":"synthetic-device"}"#).unwrap();
}

async fn raw_send(app: &Router, method: &str, path: &str, cookie: &str, body: impl Into<Body>) -> axum::response::Response {
    let mut req = HttpRequest::builder().method(method).uri(path).header(header::COOKIE, cookie).body(body.into()).unwrap();
    req.extensions_mut().insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    app.clone().oneshot(req).await.unwrap()
}

async fn wait_qr_state(app: &Router, cookie: &str, expected: &str) {
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let st = send(app, "GET", "/api/qr/status", cookie, "").await.2;
            if st["state"] == expected { break; }
            assert_ne!(st["state"], "error", "{st}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
}

async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() { tokio::time::sleep(Duration::from_millis(10)).await; }
    }).await.unwrap();
}

#[tokio::test]
async fn p0_5_call_request_accepts_type_video_and_flag_video_true() {
    let requests = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let rec = requests.clone();
    let server = FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}", get(move |uri: Uri| {
        let rec = rec.clone();
        async move {
            let parsed = reqwest::Url::parse(&format!("http://fixture.invalid{uri}")).unwrap();
            let params: HashMap<_, _> = parsed.query_pairs().into_owned().collect();
            let decoded = crypto::postlogin(&json!({"data": params["params"]}), CALL_KEY).unwrap();
            let path = uri.path().to_owned();
            rec.lock().unwrap().push((path.clone(), decoded));
            let payload = if path.ends_with("/requestcall") {
                json!({"status":0,"sessId":"fake-sess","fromId":1,"toId":2,"servers":[{"rtpaddr":"127.0.0.1:4400","rtcpaddr":"127.0.0.1:4401"}]})
            } else {
                json!({"ok":true})
            };
            Json(call_envelope(payload))
        }
    }))).await;

    let root = Fixture::new();
    write_session(&root);
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(server.addr));
    let cookie = login_ok(&app).await;

    assert_eq!(send(&app, "POST", "/api/call/request", "", r#"{"callee_id":"synthetic-peer","type":"video"}"#).await.0, 401);
    assert_eq!(send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","type":"bad"}"#).await.0, 400);

    let (code, _, body) = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","type":"video","srtp":"off"}"#).await;
    assert_eq!(code, 200);
    assert_eq!(body["ok"], true);
    assert_eq!(send(&app, "GET", "/api/calls", &cookie, "").await.2["active"]["type"], "video");

    let (code2, _, body2) = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","video":true,"srtp":"off"}"#).await;
    assert_eq!(code2, 200);
    assert_eq!(body2["ok"], true);

    let reqs = requests.lock().unwrap();
    let rcalls: Vec<_> = reqs.iter().filter(|(p, _)| p.ends_with("/requestcall")).collect();
    assert_eq!(rcalls.len(), 2);
    assert_eq!(rcalls[0].1["typeRequest"], 3);
    assert_eq!(rcalls[1].1["typeRequest"], 3);
}

#[tokio::test]
async fn p0_4_webhooks_test_call_includes_status_sent() {
    let seen = Arc::new(Mutex::new(None::<Value>));
    let cap = seen.clone();
    let ha = FakeZalo::spawn(Router::new().route("/hook", post(move |Json(payload): Json<Value>| {
        let cap = cap.clone();
        async move { *cap.lock().unwrap() = Some(payload); Json(json!({"ok":true})) }
    }))).await;

    let root = Fixture::new();
    write_session(&root);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    assert_eq!(send(&app, "POST", "/api/webhooks/test", "", r#"{"kind":"call"}"#).await.0, 401);
    let hook_url = format!("http://{}/hook", ha.addr);
    assert_eq!(send(&app, "POST", "/api/webhooks", &cookie, json!({"call_webhook_url": hook_url}).to_string()).await.0, 200);
    let (code, _, res) = send(&app, "POST", "/api/webhooks/test", &cookie, r#"{"kind":"call"}"#).await;
    assert_eq!(code, 200);
    assert_eq!(res["ok"], true);

    let payload = seen.lock().unwrap().clone().expect("expected webhook test payload");
    assert_eq!(payload["event"], "call");
    assert_eq!(payload["type"], "call.test");
    assert_eq!(payload["status"], "sent");
    assert_eq!(payload["test"], true);
    assert_eq!(payload["account_id"], "fake-own");
}

#[tokio::test]
async fn p0_4_uid_switch_inherits_webhook_config_without_overwriting_existing() {
    let confirm = Arc::new(Notify::new());
    let grant = Arc::new(Mutex::new(("two".to_owned(), "fake-cookie-two".to_owned())));
    let fake = FakeZalo::spawn(Router::new()
        .route("/api/login/reqqr", get(|headers: axum::http::HeaderMap| async move {
            let host = headers["host"].to_str().unwrap();
            Json(json!({"error_code":0,"data":{"base64_qr":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=",
                "chk_wait_scan":format!("http://{host}/scan"),"chk_wait_cfirm":format!("http://{host}/confirm"),"qr_timeout":90,"qr_retry":1}}))
        }))
        .route("/scan", get(|| async { Json(json!({"error_code":0,"data":{}})) }))
        .route("/confirm", get({
            let confirm = confirm.clone();
            let grant = grant.clone();
            move || {
                let confirm = confirm.clone();
                let grant = grant.clone();
                async move {
                    confirm.notified().await;
                    let (uid, cookie) = grant.lock().unwrap().clone();
                    Json(json!({"error_code":0,"data":{"uid":uid,"dkey":"fake-dkey","zpw_sek":cookie,"profile":{"phonenum":"+84900000001"}}}))
                }
            }
        }))
        .route("/api/login/getLoginInfo", get(|| async { Json(json!({"error_code":0,"data":{"zpw_enk":CALL_KEY}})) }))
    ).await;

    let root = Fixture::new();
    write_private_atomic(&root.0.join("session.json"), br#"{"uid":"one","client":"pc","device_id":"fake-root-dev","zpw_sek":"fake-root-cookie"}"#).unwrap();
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    assert_eq!(send(&app, "GET", "/api/webhooks", "", "").await.0, 401);
    assert_eq!(send(&app, "POST", "/api/webhooks", &cookie, json!({
        "message_webhook_url": "http://127.0.0.1:18123/ha-msg",
        "call_webhook_url": "http://127.0.0.1:18123/ha-call"
    }).to_string()).await.0, 200);

    // Quét QR UID mới (không ?add -> thay tài khoản mặc định sang "two").
    assert_eq!(send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc"}"#).await.0, 200);
    wait_qr_state(&app, &cookie, "scanned").await;
    confirm.notify_one();
    wait_qr_state(&app, &cookie, "done").await;

    let inherited = send(&app, "GET", "/api/webhooks", &cookie, "").await.2;
    assert_eq!(inherited["message_webhook_url"], "http://127.0.0.1:18123/ha-msg");
    assert_eq!(inherited["call_webhook_url"], "http://127.0.0.1:18123/ha-call");

    // Nếu tài khoản "two" tự cấu hình URL riêng, đăng nhập lại không được ghi đè.
    assert_eq!(send(&app, "POST", "/api/webhooks", &cookie, json!({
        "message_webhook_url": "http://127.0.0.1:18123/custom-two"
    }).to_string()).await.0, 200);
    *grant.lock().unwrap() = ("two".into(), "fake-cookie-two-2".into());
    assert_eq!(send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc","add":true}"#).await.0, 200);
    wait_qr_state(&app, &cookie, "scanned").await;
    confirm.notify_one();
    wait_qr_state(&app, &cookie, "done").await;
    let kept = send(&app, "GET", "/api/webhooks?account=two", &cookie, "").await.2;
    assert_eq!(kept["message_webhook_url"], "http://127.0.0.1:18123/custom-two");
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p0_7_gain_audio_in_upgrade_video_and_video_view_cookie_contracts() {
    use crate::calls::udp::{UdpConfig, UdpMedia};
    let relay = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    relay.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let address = relay.local_addr().unwrap().to_string();
    let vectors: Value = serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let allocation = json!({"sessId":vectors["token"],"fromId":0x11111111u32,"toId":0x22222222u32,"servers":[{"rtpaddr":address,"rtcpaddr":address}]});
    let server = FakeZalo::spawn(Router::new()
        .route("/api/voicecall/requestcall", get(move || { let allocation = allocation.clone(); async move { Json(call_envelope(allocation)) } }))
        .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok":true}))) }))
    ).await;

    let root = Fixture::new();
    let accounts = crate::accounts::Accounts::open(&root.0, None);
    let extra_dir = accounts.prepare_additional("two").unwrap();
    let root_session: Session = serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":CALL_KEY,"uid":"one","client":"pc","device_id":"synthetic-device"})).unwrap();
    SessionStore::new(&root.0).save(&root_session).unwrap();
    let two_session: Session = serde_json::from_value(json!({"zpw_sek":"fake-cookie-two","zpw_enk":CALL_KEY,"uid":"two","client":"pc","device_id":"synthetic-device-two"})).unwrap();
    SessionStore::new(&extra_dir).save(&two_session).unwrap();

    let media = Arc::new(UdpMedia::new(UdpConfig { allow_loopback: true, probe_delay: Duration::from_millis(5), ..Default::default() }));
    let app = router_with_call_transport(root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "fake-pin")]).unwrap(), ZaloEndpoints::loopback(server.addr), Some(media.clone()));
    let cookie = login_ok(&app).await;
    assert_eq!(send(&app, "POST", "/api/privacy/unlock", &cookie, r#"{"pin":"fake-pin"}"#).await.0, 200);

    // 1. Gain mặc định hiển thị 100 (không 0) ở cả /api/calls và /api/call/media, vẫn giữ explicit mute 0.
    let req_res = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","srtp":"off"}"#).await.2;
    let id = req_res["call_id"].as_u64().unwrap() as u32;
    let calls = send(&app, "GET", "/api/calls", &cookie, "").await.2;
    assert_eq!(calls["active"]["media"]["gain"], json!({"mic":100,"speaker":100}));
    let media_status = send(&app, "POST", "/api/call/media", &cookie, json!({"call_id":id,"action":"status"}).to_string()).await.2;
    assert_eq!(media_status["gain"], json!({"mic":100,"speaker":100}));

    let muted = send(&app, "POST", "/api/call/media", &cookie, json!({"call_id":id,"action":"gain","target":"mic","level":0}).to_string()).await.2;
    assert_eq!(muted["gain"], json!({"mic":0,"speaker":100}));
    assert_eq!(send(&app, "GET", "/api/calls", &cookie, "").await.2["active"]["media"]["gain"], json!({"mic":0,"speaker":100}));
    let stepped = send(&app, "POST", "/api/call/media", &cookie, json!({"call_id":id,"action":"gain","target":"mic","step":10}).to_string()).await.2;
    assert_eq!(stepped["gain"], json!({"mic":10,"speaker":100}));

    // 2. audio_in cắt theo khung 640 B + giữ phần dư, từ chối body rỗng (400) và thiếu auth (401).
    assert_eq!(raw_send(&app, "POST", &format!("/api/call/audio/in/{id}"), "", vec![0; 640]).await.status(), 401);
    assert_eq!(raw_send(&app, "POST", &format!("/api/call/audio/in/{id}"), &cookie, Vec::<u8>::new()).await.status(), 400);
    let r1 = send(&app, "POST", &format!("/api/call/audio/in/{id}"), &cookie, vec![1u8; 1000]).await;
    assert_eq!(r1.0, 200);
    assert_eq!(r1.2["frames"], 1);
    let r2 = send(&app, "POST", &format!("/api/call/audio/in/{id}"), &cookie, vec![2u8; 280]).await;
    assert_eq!(r2.0, 200);
    assert_eq!(r2.2["frames"], 1);
    assert_eq!(raw_send(&app, "POST", "/api/call/audio/in/999999", &cookie, vec![0; 640]).await.status(), 409);

    // 2b. video_in (webcam trình duyệt): 401 khi chưa đăng nhập, 413 khi khung quá lớn, 409 khi cuộc gọi chưa dùng camera trình duyệt hoặc không tồn tại.
    let jpeg = vec![0xFF, 0xD8, 1, 2, 0xFF, 0xD9];
    assert_eq!(raw_send(&app, "POST", &format!("/api/call/video/in/{id}"), "", jpeg.clone()).await.status(), 401);
    assert_eq!(raw_send(&app, "POST", &format!("/api/call/video/in/{id}"), &cookie, vec![0xFF; 300 * 1024]).await.status(), 413);
    assert_eq!(raw_send(&app, "POST", &format!("/api/call/video/in/{id}"), &cookie, jpeg.clone()).await.status(), 409, "chưa bật camera trình duyệt");
    assert_eq!(raw_send(&app, "POST", "/api/call/video/in/999999", &cookie, jpeg).await.status(), 409);

    // Trước khi có khung hình: /snapshot trả 204.
    let snap_resp = raw_send(&app, "GET", &format!("/api/call/video/snapshot?call_id={id}"), &cookie, "").await;
    assert_eq!(snap_resp.status(), 204);

    // Bắt tay UDP relay & đẩy 4 khung hình H264 giả -> answered + có video frame.
    let mut buf = [0; 4096];
    let (init, client) = loop { let (n, addr) = relay.recv_from(&mut buf).unwrap(); if n > 31 && buf[..2] == [1, 0x7e] { break (buf[..n].to_vec(), addr); } };
    let tail = b"127.0.0.1|9999";
    let mut reply = vec![0; 35];
    reply[..2].copy_from_slice(&[2, 0x7e]); reply[10..14].copy_from_slice(&init[10..14]); reply[18..20].copy_from_slice(&init[18..20]); reply[20] = 2;
    reply[25..29].copy_from_slice(&init[21..25]); reply[29..33].copy_from_slice(&[7; 4]); reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes()); reply.extend(tail);
    relay.send_to(&reply, client).unwrap();

    let frames = crate::calls::video::synthetic_frames();
    let mut seq = 1u16;
    for (i, frame) in frames.iter().enumerate() {
        let chunks: Vec<_> = frame.chunks(700).collect();
        for (j, chunk) in chunks.iter().enumerate() {
            let mut payload = if chunks.len() == 1 { Vec::new() } else { vec![0x1c, if j == 0 { 0x80 } else if j + 1 == chunks.len() { 0x40 } else { 0 }] };
            payload.extend_from_slice(chunk);
            let mut packet = vec![14, 0x80, (if i == 0 { 98 } else { 97 }) | if j + 1 == chunks.len() { 128 } else { 0 }];
            packet.extend(seq.to_be_bytes()); packet.extend(((i as u32 + 1) * 18000).to_be_bytes()); packet.extend(0x22222222u32.to_be_bytes()); packet.extend(payload);
            relay.send_to(&packet, client).unwrap(); seq = seq.wrapping_add(1);
        }
        tokio::time::sleep(Duration::from_millis(240)).await;
    }
    until(|| media.video_snapshot(id).flatten().is_some()).await;

    // 3. upgrade_video báo lỗi khi thiếu camera_url và ưu tiên standby_loi_camera.
    let no_cam = send(&app, "POST", "/api/call/upgrade_video", &cookie, json!({"call_id":id}).to_string()).await.2;
    assert_eq!(no_cam, json!({"ok":false,"error":"chua_co_camera"}));
    assert_eq!(send(&app, "POST", "/api/call/media", &cookie, json!({"call_id":id,"action":"standby","standby_loi_camera":"Camera loi"}).to_string()).await.2["ok"], true);
    let custom_err = send(&app, "POST", "/api/call/upgrade_video", &cookie, json!({"call_id":id}).to_string()).await.2;
    assert_eq!(custom_err, json!({"ok":false,"error":"Camera loi"}));

    // 4. /api/call/video/view?call_id= kiểm auth (401), PIN (423 -> unlock -> 200 MJPEG), validate (400), cách ly tài khoản (404).
    let vpath = format!("/api/call/video/view?call_id={id}");
    assert_eq!(raw_send(&app, "GET", &vpath, "", "").await.status(), 401);
    assert_eq!(raw_send(&app, "GET", "/api/call/video/view?call_id=abc", &cookie, "").await.status(), 400);
    assert_eq!(raw_send(&app, "GET", &format!("{vpath}&account=two"), &cookie, "").await.status(), 404);
    assert_eq!(raw_send(&app, "GET", &format!("{vpath}&account=khong-co"), &cookie, "").await.status(), 404);

    let vtok = send(&app, "GET", "/api/calls", &cookie, "").await.2["active"]["media"]["video_token"].as_str().unwrap().to_owned();
    assert_eq!(send(&app, "POST", "/api/privacy/lock", &cookie, "{}").await.0, 200);
    assert_eq!(raw_send(&app, "GET", &vpath, &cookie, "").await.status(), 423);
    assert_eq!(raw_send(&app, "GET", &format!("/api/call/video/view?token={vtok}"), "", "").await.status(), 200);
    assert_eq!(send(&app, "POST", "/api/privacy/unlock", &cookie, r#"{"pin":"fake-pin"}"#).await.0, 200);

    let view_ok = raw_send(&app, "GET", &vpath, &cookie, "").await;
    assert_eq!(view_ok.status(), 200);
    assert_eq!(view_ok.headers()[header::CONTENT_TYPE], "multipart/x-mixed-replace;boundary=frame");
    let mut stream = view_ok.into_body().into_data_stream();
    let first = tokio::time::timeout(Duration::from_secs(2), stream.next()).await.unwrap().unwrap().unwrap();
    assert!(first.starts_with(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length:"));
    assert!(first.windows(2).any(|p| p == [0xff, 0xd8]));
    drop(stream);

    send(&app, "POST", "/api/call/end", &cookie, json!({"call_id":id}).to_string()).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"one"}"#).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p0_3_warm_contacts_profile_names_sse_and_ha_webhooks_end_to_end() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let warmed = Arc::new(AtomicBool::new(false));
    let events_armed = Arc::new(AtomicBool::new(false));
    let msg_sent = Arc::new(AtomicBool::new(false));
    let ctrl_sent = Arc::new(AtomicBool::new(false));
    let profile_called = Arc::new(AtomicBool::new(false));
    let profile_release = Arc::new(AtomicBool::new(false));
    let profile_gate = Arc::new(Notify::new());
    let profile_wires = Arc::new(Mutex::new(Vec::<Value>::new()));
    let ha_hooks = Arc::new(Mutex::new(Vec::<Value>::new()));

    let ha_cap = ha_hooks.clone();
    let ha = FakeZalo::spawn(Router::new().route("/hook", post(move |Json(payload): Json<Value>| {
        let ha_cap = ha_cap.clone();
        async move {
            ha_cap.lock().unwrap().push(payload);
            Json(json!({"ok": true}))
        }
    }))).await;

    let w_flag = warmed.clone();
    let ea_msg = events_armed.clone();
    let ms_flag = msg_sent.clone();
    let ea_ctrl = events_armed.clone();
    let cs_flag = ctrl_sent.clone();
    let pc_flag = profile_called.clone();
    let pr_flag = profile_release.clone();
    let pg = profile_gate.clone();
    let pw = profile_wires.clone();

    let fake = FakeZalo::spawn(Router::new()
        .route("/api/social/friend/getfriends", get(move || {
            let w_flag = w_flag.clone();
            async move {
                w_flag.store(true, Ordering::Release);
                Json(call_envelope(json!([{"userId": "friend-1", "displayName": "Ban Warm A"}])))
            }
        }))
        .route("/api/group/getlg/v4", get(|| async {
            Json(call_envelope(json!({"gridVerMap": {"grp-1": "1"}})))
        }))
        .route("/api/group/getmg-v2", post(|| async {
            Json(call_envelope(json!({"gridInfoMap": {"grp-1": {"name": "Nhom Warm B", "totalMember": 3, "topMember": []}}})))
        }))
        .route("/api/social/friend/getprofiles/v2", post(move |req: axum::extract::Request| {
            let pc_flag = pc_flag.clone();
            let pr_flag = pr_flag.clone();
            let pg = pg.clone();
            let pw = pw.clone();
            async move {
                let raw = axum::body::to_bytes(req.into_body(), 4096).await.unwrap();
                let form = std::str::from_utf8(&raw).unwrap();
                let fields: HashMap<_, _> = reqwest::Url::parse(&format!("http://fake.invalid/?{form}"))
                    .unwrap().query_pairs().into_owned().collect();
                let wire = crypto::postlogin(&json!({"data": fields["params"]}), CALL_KEY).unwrap();
                pw.lock().unwrap().push(wire);
                pc_flag.store(true, Ordering::Release);
                while !pr_flag.load(Ordering::Acquire) {
                    tokio::select! {
                        _ = pg.notified() => (),
                        _ = tokio::time::sleep(Duration::from_millis(10)) => (),
                    }
                }
                Json(call_envelope(json!({
                    "changed_profiles": {"stranger-9": {"displayName": "Khach La Mau", "userId": "stranger-9"}},
                    "unchanged_profiles": {}
                })))
            }
        }))
        .route("/99100/", get(move || {
            let ea_msg = ea_msg.clone();
            let ms_flag = ms_flag.clone();
            async move {
                if ea_msg.load(Ordering::Acquire) && !ms_flag.swap(true, Ordering::AcqRel) {
                    let ts = crate::auth::now() * 1000.0;
                    Json(call_envelope(json!({
                        "lastActionId": "m-1",
                        "msgs": [
                            {"msgId": "m-f1", "uidFrom": "friend-1", "idTo": "one", "content": "chao ban", "ts": ts},
                            {"msgId": "m-s9", "uidFrom": "stranger-9", "idTo": "one", "content": "chao nguoi la", "ts": ts + 1.0}
                        ],
                        "groupMsgs": [
                            {"msgId": "m-g1", "uidFrom": "friend-1", "idTo": "grp-1", "content": "chao nhom", "ts": ts + 2.0}
                        ]
                    })))
                } else {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    Json(call_envelope(json!({"lastActionId": "m-1"})))
                }
            }
        }))
        .route("/99101/", get(move || {
            let ea_ctrl = ea_ctrl.clone();
            let cs_flag = cs_flag.clone();
            async move {
                if ea_ctrl.load(Ordering::Acquire) && !cs_flag.swap(true, Ordering::AcqRel) {
                    let ts = crate::auth::now() * 1000.0;
                    Json(call_envelope(json!({
                        "lastActionId": "c-1",
                        "controls": [
                            {"content": {"act_type": "voip", "data": json!({
                                "act": "request", "callId": 301, "uidN": "friend-1", "callType": 0,
                                "sessId": "fake-s1", "rtpAddress": "127.0.0.1:4400", "rtcpAddress": "127.0.0.1:4401",
                                "params": {"ts": ts}
                            }).to_string()}},
                            {"content": {"act_type": "voip", "data": json!({
                                "act": "request", "callId": 302, "uidN": "stranger-9", "callType": 0,
                                "sessId": "fake-s2", "rtpAddress": "127.0.0.1:4402", "rtcpAddress": "127.0.0.1:4403",
                                "params": {"ts": ts + 1.0}
                            }).to_string()}}
                        ]
                    })))
                } else {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    Json(call_envelope(json!({"lastActionId": "c-1"})))
                }
            }
        }))
        .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok": true}))) }))
    ).await;

    let root = Fixture::new();
    let extra_dir = crate::accounts::Accounts::open(&root.0, None).prepare_additional("two").unwrap();
    let session_one: Session = serde_json::from_value(json!({
        "uid": "one", "zpw_sek": "fake-cookie-1", "zpw_enk": CALL_KEY, "device_id": "fake-dev-1", "client": "pc",
        "poll_msg_urls": [format!("http://{}/99100", fake.addr)],
        "poll_ctl_urls": [format!("http://{}/99101", fake.addr)]
    })).unwrap();
    SessionStore::new(&root.0).save(&session_one).unwrap();
    let session_two: Session = serde_json::from_value(json!({
        "uid": "two", "zpw_sek": "fake-cookie-2", "zpw_enk": CALL_KEY, "device_id": "fake-dev-2", "client": "pc"
    })).unwrap();
    SessionStore::new(&extra_dir).save(&session_two).unwrap();
    let hook_url = format!("http://{}/hook", ha.addr);
    write_private_atomic(&root.0.join("webhooks.json"), &serde_json::to_vec(&json!({
        "message_webhook_url": hook_url,
        "call_webhook_url": hook_url
    })).unwrap()).unwrap();

    let app = router_with_endpoints(
        root.config(&[
            ("ZALO_PC_WS", "0"),
            ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "20"),
            ("ZALO_PC_PROFILE_LOOKUP_PAUSE_MS", "0"),
        ]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    for path in ["/api/conversations", "/api/calls", "/api/events"] {
        assert_eq!(send(&app, "GET", path, "", "").await.0, 401);
    }

    let sse_resp = app.clone().oneshot(
        HttpRequest::builder().uri("/api/events").header("Cookie", &cookie).body(Body::empty()).unwrap()
    ).await.unwrap();
    assert_eq!(sse_resp.status(), 200);
    let mut sse_stream = sse_resp.into_body().into_data_stream();
    let _ = tokio::time::timeout(Duration::from_secs(2), sse_stream.next()).await.unwrap().unwrap().unwrap();

    // Không gọi GET /api/contacts; chờ vòng nền tự nạp danh bạ cho tài khoản chính
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if send(&app, "GET", "/api/conversations", &cookie, "").await.2["contacts_ready"] == true {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    assert!(warmed.load(Ordering::Acquire));
    events_armed.store(true, Ordering::Release);

    until(|| {
        let hooks = ha_hooks.lock().unwrap();
        let msgs = hooks.iter().filter(|h| h["event"] == "message").count();
        let calls = hooks.iter().filter(|h| h["type"] == "call.incoming").count();
        msgs >= 3 && calls >= 2
    }).await;

    {
        let hooks = ha_hooks.lock().unwrap();
        let m_f = hooks.iter().find(|h| h["event"] == "message" && h["thread_id"] == "friend-1").unwrap();
        assert_eq!(m_f["contact_status"], "friend");
        assert_eq!(m_f["sender_name"], "Ban Warm A");
        assert_eq!(m_f["is_stranger"], false);

        let m_s = hooks.iter().find(|h| h["event"] == "message" && h["thread_id"] == "stranger-9").unwrap();
        assert_eq!(m_s["contact_status"], "stranger");
        assert_eq!(m_s["is_stranger"], true);
        assert_eq!(m_s["sender_name"], "Người lạ");

        let m_g = hooks.iter().find(|h| h["event"] == "message" && h["thread_id"] == "grp-1").unwrap();
        assert_eq!(m_g["contact_status"], "group");
        assert_eq!(m_g["sender_name"], "Ban Warm A");

        let c_f = hooks.iter().find(|h| h["type"] == "call.incoming" && h["call_id"] == "301").unwrap();
        assert_eq!(c_f["contact_status"], "friend");
        assert_eq!(c_f["peer"], "Ban Warm A");

        let c_s = hooks.iter().find(|h| h["type"] == "call.incoming" && h["call_id"] == "302").unwrap();
        assert_eq!(c_s["contact_status"], "stranger");
        assert_eq!(c_s["peer"], "Người lạ");
    }

    // Trước khi getprofiles/v2 trả tên: không bao giờ hiện mã trần stranger-9 vào tên; cô lập ?account=two
    let convs_before = send(&app, "GET", "/api/conversations", &cookie, "").await.2;
    let threads_before = convs_before["threads"].as_array().unwrap();
    assert_eq!(threads_before.iter().find(|t| t["thread_id"] == "friend-1").unwrap()["name"], "Ban Warm A");
    assert_eq!(threads_before.iter().find(|t| t["thread_id"] == "grp-1").unwrap()["name"], "Nhom Warm B");
    assert_eq!(threads_before.iter().find(|t| t["thread_id"] == "stranger-9").unwrap()["name"], "Người lạ");
    assert_eq!(send(&app, "GET", "/api/calls", &cookie, "").await.2["active"]["peer"], "Người lạ");

    let convs_two = send(&app, "GET", "/api/conversations?account=two", &cookie, "").await.2;
    assert_eq!(convs_two["threads"], json!([]));

    // Chờ tra getprofiles/v2 được kích hoạt rồi nhả phản hồi
    until(|| profile_called.load(Ordering::Acquire)).await;
    assert_eq!(profile_wires.lock().unwrap()[0]["friend_pversion_map"], json!(["stranger-9_0"]));
    profile_release.store(true, Ordering::Release);
    profile_gate.notify_waiters();

    // Chờ SSE event: names
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let chunk = sse_stream.next().await.unwrap().unwrap();
            let text = String::from_utf8(chunk.to_vec()).unwrap();
            if text.contains("event: names") {
                break;
            }
        }
    }).await.unwrap();

    let pn_path = root.0.join("profile_names.json");
    until(|| pn_path.exists()).await;
    let pn_raw = std::fs::read_to_string(&pn_path).unwrap();
    assert!(pn_raw.contains("Khach La Mau"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&pn_path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    let convs_after = send(&app, "GET", "/api/conversations", &cookie, "").await.2;
    assert_eq!(
        convs_after["threads"].as_array().unwrap().iter().find(|t| t["thread_id"] == "stranger-9").unwrap()["name"],
        "Khach La Mau"
    );
    let hist_after = send(&app, "GET", "/api/thread/stranger-9/history", &cookie, "").await.2;
    assert_eq!(hist_after["messages"][0]["sender_name"], "Khach La Mau");
    assert_eq!(send(&app, "GET", "/api/calls", &cookie, "").await.2["active"]["peer"], "Khach La Mau");

    drop(sse_stream);
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"one"}"#).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b2_5_poll_ws_recovery_and_get_login_info_endpoint_refresh() {
    use axum::{
        extract::ws::{Message as AxumWsMessage, WebSocketUpgrade},
        http::StatusCode,
        response::IntoResponse,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let login_hits = Arc::new(AtomicUsize::new(0));
    let lh = login_hits.clone();
    let msg_v1_hits = Arc::new(AtomicUsize::new(0));
    let m1 = msg_v1_hits.clone();
    let msg_v2_hits = Arc::new(AtomicUsize::new(0));
    let m2 = msg_v2_hits.clone();
    let ws_attempts = Arc::new(AtomicUsize::new(0));
    let wa = ws_attempts.clone();

    let fake = FakeZalo::spawn(Router::new()
        .route("/api/login/getLoginInfo", get(move |headers: axum::http::HeaderMap| {
            let lh = lh.clone();
            async move {
                let host = headers[header::HOST].to_str().unwrap();
                let n = lh.fetch_add(1, Ordering::Relaxed);
                let msg_url = if n == 0 { format!("http://{host}/msg-v1") } else { format!("http://{host}/msg-v2") };
                Json(json!({"error_code": 0, "data": {
                    "zpw_enk": CALL_KEY,
                    "zpw_chts_new": [msg_url],
                    "zpw_ctrs_new": [format!("http://{host}/ctrl")],
                    "zpw_ws": [format!("ws://{host}/ws")]
                }}))
            }
        }))
        .route("/msg-v1/", get(move || {
            let m1 = m1.clone();
            async move {
                m1.fetch_add(1, Ordering::Relaxed);
                (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code": 500})))
            }
        }))
        .route("/msg-v2/", get(move || {
            let m2 = m2.clone();
            async move {
                let n = m2.fetch_add(1, Ordering::Relaxed);
                let data = if n == 0 {
                    json!({"lastActionId": "v2-1", "msgs": [{"msgId": "m-poll-ok", "uidFrom": "peer-1", "idTo": "fake-own", "content": "tin-poll-hoiphuc", "ts": 1700000002}]})
                } else {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    json!({"lastActionId": "v2-1"})
                };
                Json(call_envelope(data))
            }
        }))
        .route("/ctrl/", get(|| async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            Json(call_envelope(json!({"lastActionId": "c-1"})))
        }))
        .route("/ws", get(move |upgrade: WebSocketUpgrade| {
            let wa = wa.clone();
            async move {
                let n = wa.fetch_add(1, Ordering::Relaxed);
                if n < 9 {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                upgrade.on_upgrade(move |mut socket| async move {
                    let _ = socket.send(AxumWsMessage::Binary(crate::zalo::ws::encode(1, 1, &json!({"key": CALL_KEY})).into())).await;
                    let batch = json!({"data": {"msgs": [{"msgId": "m-ws-ok", "uidFrom": "peer-ws", "idTo": "fake-own", "content": "tin-ws-hoiphuc", "ts": 1700000003}]}});
                    let _ = socket.send(AxumWsMessage::Binary(crate::zalo::ws::encode(501, 1, &json!({"encrypt": 0, "data": batch.to_string()})).into())).await;
                    while let Some(Ok(frame)) = socket.recv().await {
                        if let AxumWsMessage::Ping(p) = frame {
                            let _ = socket.send(AxumWsMessage::Pong(p)).await;
                        }
                    }
                })
            }
        }))
    ).await;

    let root = Fixture::new();
    // Khởi tạo phiên KHÔNG có poll_msg_urls/poll_ctl_urls -> vòng _sync_retry_loop phải tự gọi getLoginInfo.
    write_private_atomic(&root.0.join("session.json"), &serde_json::to_vec(&json!({
        "uid": "fake-own",
        "zpw_sek": "fake-cookie",
        "zpw_enk": CALL_KEY,
        "device_id": "synthetic-device",
        "client": "pc",
        "ws_endpoint": [format!("ws://{}/ws", fake.addr)]
    })).unwrap()).unwrap();

    let app = router_with_endpoints(
        root.config(&[
            ("ZALO_PC_WS", "1"),
            ("ZALO_PC_WS_BACKOFF_MS", "5"),
            ("ZALO_PC_WS_MAX_BACKOFF_MS", "15"),
            ("ZALO_PC_POLL_BACKOFF_MS", "5"),
            ("ZALO_PC_POLL_MAX_BACKOFF_MS", "15"),
            ("ZALO_PC_SYNC_RETRY_CHECK_MS", "20"),
            ("ZALO_PC_SYNC_RETRY_INTERVAL_MS", "20"),
        ]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    until(|| msg_v2_hits.load(Ordering::Relaxed) >= 1 && ws_attempts.load(Ordering::Relaxed) >= 10).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let st = send(&app, "GET", "/api/status", &cookie, "").await.2;
            if st["ws"]["active"] == true && st["sync"] == "running" && st["ctrl"] == "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();

    let (code, _, st) = send(&app, "GET", "/api/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(st.as_object().unwrap().len(), 19);
    assert_eq!(st["login"], true);
    assert_eq!(st["sync"], "running");
    assert_eq!(st["ctrl"], "running");
    assert_eq!(st["ws"]["active"], true);
    assert!(st["ws"]["events"].is_object());
    assert_eq!(st["ws"]["events"]["1"], 1);
    assert!(st["ws"]["events"]["501"].as_u64().unwrap_or(0) >= 1);
    assert!(st["ws"]["routed"]["sync"].as_u64().unwrap_or(0) >= 1);
    assert!(st["ws"]["reconnects"].as_u64().unwrap_or(0) >= 9);
    assert!(login_hits.load(Ordering::Relaxed) >= 2);
    assert!(msg_v1_hits.load(Ordering::Relaxed) >= 5);

    // `events` chỉ là đuôi gần nhất; nhiều lần nối lại đẩy "start" ra khỏi đuôi, nên đếm theo `counts`.
    assert!(st["health"]["counts"]["start"].as_u64().unwrap_or(0) >= 1);
    assert!(st["health"]["counts"]["channel_open"].as_u64().unwrap_or(0) >= 1);

    let hist_poll = send(&app, "GET", "/api/thread/peer-1/history", &cookie, "").await.2;
    assert_eq!(hist_poll["messages"][0]["text"], "tin-poll-hoiphuc");
    let hist_ws = send(&app, "GET", "/api/thread/peer-ws/history", &cookie, "").await.2;
    assert_eq!(hist_ws["messages"][0]["text"], "tin-ws-hoiphuc");

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b2_5_ws_3003_and_auth_revocation_stop_reconnecting_record_health_and_keep_accounts_isolated() {
    use axum::extract::ws::{Message as AxumWsMessage, WebSocketUpgrade};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let ws_one_accepts = Arc::new(AtomicUsize::new(0));
    let w1 = ws_one_accepts.clone();
    let reqqr_hits = Arc::new(AtomicUsize::new(0));
    let qr_h = reqqr_hits.clone();

    let fake = FakeZalo::spawn(Router::new()
        .route("/api/login/reqqr", get(move || {
            let qr_h = qr_h.clone();
            async move {
                qr_h.fetch_add(1, Ordering::Relaxed);
                Json(json!({"error_code": -1}))
            }
        }))
        .route("/ws-one", get(move |upgrade: WebSocketUpgrade| {
            let w1 = w1.clone();
            async move {
                w1.fetch_add(1, Ordering::Relaxed);
                upgrade.on_upgrade(move |mut socket| async move {
                    let _ = socket.send(AxumWsMessage::Binary(crate::zalo::ws::encode(1, 1, &json!({"key": CALL_KEY})).into())).await;
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    let _ = socket.send(AxumWsMessage::Binary(crate::zalo::ws::encode(3003, 1, &json!({})).into())).await;
                })
            }
        }))
        .route("/ws-two", get(|upgrade: WebSocketUpgrade| async move {
            upgrade.on_upgrade(move |mut socket| async move {
                let _ = socket.send(AxumWsMessage::Binary(crate::zalo::ws::encode(1, 1, &json!({"key": CALL_KEY})).into())).await;
                while let Some(Ok(frame)) = socket.recv().await {
                    if let AxumWsMessage::Ping(p) = frame {
                        let _ = socket.send(AxumWsMessage::Pong(p)).await;
                    }
                }
            })
        }))
        .route("/poll-slow/", get(|| async {
            tokio::time::sleep(Duration::from_millis(60)).await;
            Json(call_envelope(json!({"lastActionId": "p1"})))
        }))
    ).await;

    let root = Fixture::new();
    let extra = crate::accounts::Accounts::open(&root.0, None).prepare_additional("two").unwrap();
    let s_one: Session = serde_json::from_value(json!({
        "uid": "one", "zpw_sek": "fake-cookie-one", "zpw_enk": CALL_KEY, "device_id": "dev-1", "client": "pc",
        "ws_endpoint": [format!("ws://{}/ws-one", fake.addr)],
        "poll_msg_urls": [format!("http://{}/poll-slow", fake.addr)]
    })).unwrap();
    SessionStore::new(&root.0).save(&s_one).unwrap();
    let s_two: Session = serde_json::from_value(json!({
        "uid": "two", "zpw_sek": "fake-cookie-two", "zpw_enk": CALL_KEY, "device_id": "dev-2", "client": "pc",
        "ws_endpoint": [format!("ws://{}/ws-two", fake.addr)],
        "poll_msg_urls": [format!("http://{}/poll-slow", fake.addr)]
    })).unwrap();
    SessionStore::new(&extra).save(&s_two).unwrap();

    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "1")]).unwrap(), endpoints.clone());
    let cookie = login_ok(&app).await;

    assert_eq!(send(&app, "GET", "/api/status", "", "").await.0, 401);
    assert_eq!(send(&app, "GET", "/api/status?account=unknown", &cookie, "").await.0, 404);
    assert_eq!(send(&app, "GET", "/api/status?account=..", &cookie, "").await.0, 404);

    until(|| !root.0.join("session.json").exists()).await;
    tokio::time::sleep(Duration::from_millis(80)).await;

    assert_eq!(ws_one_accepts.load(Ordering::Relaxed), 1);
    assert_eq!(reqqr_hits.load(Ordering::Relaxed), 0);

    let st_one = send(&app, "GET", "/api/status?account=one", &cookie, "").await.2;
    assert_eq!(st_one.as_object().unwrap().len(), 19);
    assert_eq!(st_one["login"], false);
    assert_eq!(st_one["sync"], "kicked_out");
    assert_eq!(st_one["ws"]["kicked"], true);
    assert_eq!(st_one["ws"]["active"], false);
    assert_eq!(st_one["ws"]["last_close"]["code"], 3003);
    assert_eq!(st_one["ws"]["last_error"], "ws_bi_da");
    assert_eq!(st_one["keepalive"]["state"], "expired");
    assert_eq!(st_one["health"]["last_session_end"]["detail"], "remote_revoked");

    let qr_one = send(&app, "GET", "/api/qr/status?account=one", &cookie, "").await.2;
    assert_eq!(qr_one["state"], "idle");
    assert!(qr_one["error"].as_str().unwrap_or("").contains("remote_revoked"));

    let st_two = send(&app, "GET", "/api/status?account=two", &cookie, "").await.2;
    assert_eq!(st_two["login"], true);
    assert!(st_two["health"]["last_session_end"].is_null());

    // Đăng xuất cục bộ tài khoản two -> ghi nhận local_logout riêng ở accounts/two/account_health.jsonl.
    assert_eq!(send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await.0, 200);
    let st_two_after = send(&app, "GET", "/api/status?account=two", &cookie, "").await.2;
    assert_eq!(st_two_after["login"], false);
    assert_eq!(st_two_after["health"]["last_session_end"]["detail"], "local_logout");

    let health_one_path = root.0.join("account_health.jsonl");
    assert!(health_one_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&health_one_path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    // Khởi động lại gateway phải giữ nguyên lý do mất phiên remote_revoked cho tài khoản one.
    drop(app);
    let restarted = router_with_endpoints(root.config(&[("ZALO_PC_WS", "1")]).unwrap(), endpoints);
    let st_one_restarted = send(&restarted, "GET", "/api/status?account=one", &cookie, "").await.2;
    assert_eq!(st_one_restarted["login"], false);
    assert_eq!(st_one_restarted["sync"], "kicked_out");
    assert_eq!(st_one_restarted["health"]["last_session_end"]["detail"], "remote_revoked");
    assert_eq!(reqqr_hits.load(Ordering::Relaxed), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b2_5_webhook_queue_retries_500_then_200_and_redacts_error_log_and_test_contract() {
    use axum::http::StatusCode;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let ok_hits = Arc::new(AtomicUsize::new(0));
    let oh = ok_hits.clone();
    let fail_hits = Arc::new(AtomicUsize::new(0));
    let fh = fail_hits.clone();
    let seen_calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sc = seen_calls.clone();

    let ha = FakeZalo::spawn(Router::new()
        .route("/api/webhook/ha-msg-ok", post(move |Json(payload): Json<Value>| {
            let oh = oh.clone();
            let sc = sc.clone();
            async move {
                let n = oh.fetch_add(1, Ordering::Relaxed);
                if n < 2 {
                    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "temporary"})))
                } else {
                    sc.lock().unwrap().push(payload);
                    (StatusCode::OK, Json(json!({"ok": true})))
                }
            }
        }))
        .route("/api/webhook/fake-ha-secret-token-7890", post(move || {
            let fh = fh.clone();
            async move {
                fh.fetch_add(1, Ordering::Relaxed);
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }))
    ).await;

    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let gate = Arc::new(Notify::new());
    let msg_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ms = msg_sent.clone();
    let ma = armed.clone();
    let mg = gate.clone();
    let ctrl_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cs = ctrl_sent.clone();
    let ca = armed.clone();
    let cg = gate.clone();
    let fake = FakeZalo::spawn(Router::new()
        .route("/99100/", get(move || {
            let ms = ms.clone();
            let ma = ma.clone();
            let mg = mg.clone();
            async move {
                while !ma.load(Ordering::Acquire) {
                    tokio::select! {
                        _ = mg.notified() => (),
                        _ = tokio::time::sleep(Duration::from_millis(20)) => (),
                    }
                }
                if !ms.swap(true, Ordering::AcqRel) {
                    Json(call_envelope(json!({
                        "lastActionId": "m-1",
                        "msgs": [{"msgId": "m-wh-1", "uidFrom": "peer-wh", "idTo": "fake-own", "content": "NOI-DUNG-BI-MAT-KHONG-VAO-LOG", "ts": crate::auth::now() * 1000.0}]
                    })))
                } else {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    Json(call_envelope(json!({"lastActionId": "m-1"})))
                }
            }
        }))
        .route("/99101/", get(move || {
            let cs = cs.clone();
            let ca = ca.clone();
            let cg = cg.clone();
            async move {
                while !ca.load(Ordering::Acquire) {
                    tokio::select! {
                        _ = cg.notified() => (),
                        _ = tokio::time::sleep(Duration::from_millis(20)) => (),
                    }
                }
                if !cs.swap(true, Ordering::AcqRel) {
                    Json(call_envelope(json!({
                        "lastActionId": "c-1",
                        "controls": [{"content": {"act_type": "voip", "data": json!({
                            "act": "request", "callId": 401, "uidN": "peer-wh", "callType": 0,
                            "sessId": "fake-s", "rtpAddress": "127.0.0.1:4400", "rtcpAddress": "127.0.0.1:4401",
                            "params": {"ts": crate::auth::now() * 1000.0}
                        }).to_string()}}]
                    })))
                } else {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    Json(call_envelope(json!({"lastActionId": "c-1"})))
                }
            }
        }))
        .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({}))) }))
    ).await;

    let root = Fixture::new();
    let session: Session = serde_json::from_value(json!({
        "uid": "fake-own", "zpw_sek": "fake-cookie", "zpw_enk": CALL_KEY, "device_id": "dev-wh", "client": "pc",
        "poll_msg_urls": [format!("http://{}/99100", fake.addr)],
        "poll_ctl_urls": [format!("http://{}/99101", fake.addr)]
    })).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();

    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    for (method, path) in [("GET", "/api/webhooks"), ("POST", "/api/webhooks"), ("POST", "/api/webhooks/test")] {
        assert_eq!(send(&app, method, path, "", "{}").await.0, 401);
        assert_eq!(send(&app, method, &format!("{path}?account=unknown"), &cookie, "{}").await.0, 404);
    }

    let ok_url = format!("http://{}/api/webhook/ha-msg-ok", ha.addr);
    let fail_url = format!("http://{}/api/webhook/fake-ha-secret-token-7890?key=fake-query-secret", ha.addr);
    assert_eq!(send(&app, "POST", "/api/webhooks", &cookie, json!({
        "message_webhook_url": ok_url,
        "call_webhook_url": fail_url
    }).to_string()).await.0, 200);
    armed.store(true, Ordering::Release);
    gate.notify_waiters();

    until(|| ok_hits.load(Ordering::Relaxed) >= 3 && fail_hits.load(Ordering::Relaxed) >= 3).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let st = send(&app, "GET", "/api/status", &cookie, "").await.2;
            if st["health"]["webhook_delivered"].as_u64().unwrap_or(0) >= 1
                && st["health"]["webhook_failed"].as_u64().unwrap_or(0) >= 1
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();

    assert_eq!(seen_calls.lock().unwrap().len(), 1);
    assert_eq!(seen_calls.lock().unwrap()[0]["content"], "NOI-DUNG-BI-MAT-KHONG-VAO-LOG");

    let err_log_path = root.0.join("webhook_errors.jsonl");
    assert!(err_log_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&err_log_path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let err_raw = std::fs::read_to_string(&err_log_path).unwrap();
    assert!(err_raw.contains("…7890"));
    assert!(!err_raw.contains("fake-ha-secret-token"));
    assert!(!err_raw.contains("fake-query-secret"));
    assert!(!err_raw.contains("NOI-DUNG-BI-MAT"));

    let st = send(&app, "GET", "/api/status", &cookie, "").await.2;
    let last = st["health"]["webhook_last_deliveries"].as_array().unwrap();
    assert!(last.iter().any(|d| d["kind"] == "call" && d["ok"] == false && d["dest"].as_str().unwrap_or("").ends_with("…7890")));
    assert!(!st.to_string().contains("fake-ha-secret-token"));
    assert!(!st.to_string().contains("fake-query-secret"));

    let ge_test = send(&app, "POST", "/api/webhooks/test", &cookie, r#"{"kind":"group_event"}"#).await.2;
    assert_eq!(ge_test["ok"], false);
    assert_eq!(ge_test["dispatched"], false);
    assert_eq!(ge_test["reason"], "no_url");

    let msg_test = send(&app, "POST", "/api/webhooks/test", &cookie, r#"{"kind":"message"}"#).await.2;
    assert_eq!(msg_test["ok"], true);
    assert_eq!(msg_test["dispatched"], true);
    assert_eq!(msg_test["reason"], "sent");
    assert_eq!(msg_test["status"], 200);

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn b4_5_video_call_wire_parameters_cancel_and_account_isolation() {
    let requests = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
    let hooks = Arc::new(Mutex::new(Vec::<Value>::new()));
    let rec = requests.clone();
    let hk = hooks.clone();

    let server = FakeZalo::spawn(Router::new()
        .route("/api/voicecall/{*path}", get(move |headers: axum::http::HeaderMap, uri: Uri| {
            let rec = rec.clone();
            async move {
                let uid = match headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
                    Some("zpw_sek=fake-cookie-one") => "one",
                    Some("zpw_sek=fake-cookie-two") => "two",
                    other => panic!("unexpected cookie: {other:?}"),
                };
                let parsed = reqwest::Url::parse(&format!("http://fixture.invalid{uri}")).unwrap();
                let params: HashMap<_, _> = parsed.query_pairs().into_owned().collect();
                let decoded = crypto::postlogin(&json!({"data": params["params"]}), CALL_KEY).unwrap();
                let path = uri.path().to_owned();
                rec.lock().unwrap().push((uid.to_owned(), path.clone(), decoded));
                let payload = if path.ends_with("/requestcall") {
                    json!({"status": 0, "sessId": "fake-sess-video", "fromId": 11, "toId": 22, "servers": [{"rtpaddr": "127.0.0.1:4400", "rtcpaddr": "127.0.0.1:4401"}]})
                } else {
                    json!({"ok": true})
                };
                Json(call_envelope(payload))
            }
        }))
        .route("/hook", post(move |Json(payload): Json<Value>| {
            let hk = hk.clone();
            async move { hk.lock().unwrap().push(payload); Json(json!({"ok": true})) }
        }))
    ).await;

    let root = Fixture::new();
    let extra = crate::accounts::Accounts::open(&root.0, None).prepare_additional("two").unwrap();
    for (uid, dir) in [("one", &root.0), ("two", &extra)] {
        write_private_atomic(
            &dir.join("session.json"),
            &serde_json::to_vec(&json!({
                "zpw_sek": format!("fake-cookie-{uid}"),
                "zpw_enk": CALL_KEY,
                "uid": uid,
                "client": "pc",
                "device_id": format!("dev-{uid}")
            })).unwrap(),
        ).unwrap();
    }
    write_private_atomic(
        &root.0.join("webhooks.json"),
        &serde_json::to_vec(&json!({"call_webhook_url": format!("http://{}/hook", server.addr)})).unwrap(),
    ).unwrap();

    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(server.addr));
    let cookie = login_ok(&app).await;

    // Auth, validation, IDOR & unsupported group call
    assert_eq!(send(&app, "POST", "/api/call/request", "", r#"{"callee_id":"synthetic-peer","type":"video"}"#).await.0, 401);
    assert_eq!(send(&app, "POST", "/api/call/request?account=unknown", &cookie, r#"{"callee_id":"synthetic-peer","type":"video"}"#).await.0, 404);
    assert_eq!(send(&app, "POST", "/api/call/request?account=..", &cookie, r#"{"callee_id":"synthetic-peer","type":"video"}"#).await.0, 404);
    assert_eq!(send(&app, "POST", "/api/call/request?account=one", &cookie, r#"{"account":"two","callee_id":"synthetic-peer","type":"video"}"#).await.0, 400);
    assert_eq!(send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","type":123}"#).await.0, 400);
    assert_eq!(send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","video":"true"}"#).await.0, 400);
    let grp = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-group","type":"group"}"#).await;
    assert_eq!(grp.0, 200);
    assert_eq!(grp.2["ok"], false);
    assert_eq!(grp.2["error"], "group_call_unsupported");
    assert!(requests.lock().unwrap().is_empty());

    // 1. type="video" + extend_profile="native" + untrusted type_request=99
    let (c1, _, v1) = send(
        &app,
        "POST",
        "/api/call/request?account=one",
        &cookie,
        r#"{"callee_id":"synthetic-peer","type":"video","srtp":"off","extend_profile":"native","type_request":99}"#,
    ).await;
    assert_eq!(c1, 200);
    assert_eq!(v1["ok"], true);
    assert_eq!(v1["request_sent"], true);
    let cid1 = v1["call_id"].as_u64().unwrap();
    assert_eq!(send(&app, "GET", "/api/calls?account=one", &cookie, "").await.2["active"]["type"], "video");
    assert_eq!(send(&app, "GET", "/api/calls?account=two", &cookie, "").await.2, json!({"calls":[],"active":null}));
    until(|| hooks.lock().unwrap().iter().any(|h| h["type"] == "call.sent" && h["call_id"] == cid1.to_string())).await;
    assert_eq!(
        hooks.lock().unwrap().iter().find(|h| h["type"] == "call.sent" && h["call_id"] == cid1.to_string()).unwrap()["call_type"],
        "video"
    );
    assert_eq!(send(&app, "POST", "/api/call/end?account=one", &cookie, json!({"call_id": cid1}).to_string()).await.0, 200);

    // 2. video=true compatibility + extend_profile="pc"
    let (c2, _, v2) = send(
        &app,
        "POST",
        "/api/call/request?account=one",
        &cookie,
        r#"{"callee_id":"synthetic-peer","video":true,"srtp":"off","extend_profile":"pc"}"#,
    ).await;
    assert_eq!(c2, 200);
    assert_eq!(v2["ok"], true);
    let cid2 = v2["call_id"].as_u64().unwrap();
    assert_eq!(send(&app, "GET", "/api/calls?account=one", &cookie, "").await.2["active"]["type"], "video");
    assert_eq!(send(&app, "POST", "/api/call/end?account=one", &cookie, json!({"call_id": cid2}).to_string()).await.0, 200);

    // 3. Contrast type="user"
    let (c3, _, v3) = send(
        &app,
        "POST",
        "/api/call/request?account=one",
        &cookie,
        r#"{"callee_id":"synthetic-peer","type":"user","srtp":"off"}"#,
    ).await;
    assert_eq!(c3, 200);
    assert_eq!(v3["ok"], true);
    let cid3 = v3["call_id"].as_u64().unwrap();
    assert_eq!(send(&app, "GET", "/api/calls?account=one", &cookie, "").await.2["active"]["type"], "user");
    assert_eq!(send(&app, "POST", "/api/call/end?account=one", &cookie, json!({"call_id": cid3}).to_string()).await.0, 200);

    {
        let reqs = requests.lock().unwrap();
        let reqcalls: Vec<_> = reqs.iter().filter(|(_, p, _)| p.ends_with("/requestcall")).collect();
        let step2s: Vec<_> = reqs.iter().filter(|(_, p, _)| p.ends_with("/request")).collect();
        let cancels: Vec<_> = reqs.iter().filter(|(_, p, _)| p.ends_with("/cancel")).collect();
        assert_eq!(reqcalls.len(), 3);
        assert_eq!(step2s.len(), 3);
        assert_eq!(cancels.len(), 3);

        assert_eq!(reqcalls[0].2["typeRequest"], 3);
        assert_eq!(reqcalls[1].2["typeRequest"], 3);
        assert_eq!(reqcalls[2].2["typeRequest"], 1);

        let ext0: Value = serde_json::from_str(step2s[0].2["extendData"].as_str().unwrap()).unwrap();
        assert_eq!(ext0["callType"], 1);
        assert_eq!(ext0["video"]["codec"][0]["name"], "h264");

        let ext1: Value = serde_json::from_str(step2s[1].2["extendData"].as_str().unwrap()).unwrap();
        assert_eq!(ext1["callType"], 1);
        assert_eq!(ext1["video"]["codec"][0]["name"], "h264");

        let ext2: Value = serde_json::from_str(step2s[2].2["extendData"].as_str().unwrap()).unwrap();
        assert_eq!(ext2["callType"], 0);

        assert_eq!((cancels[0].2["callType"].clone(), cancels[0].2["callerId"].clone()), (json!(3), json!("one")));
        assert_eq!((cancels[1].2["callType"].clone(), cancels[1].2["callerId"].clone()), (json!(3), json!("one")));
        assert_eq!((cancels[2].2["callType"].clone(), cancels[2].2["callerId"].clone()), (json!(1), json!("one")));
    }

    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"one"}"#).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
}

async fn send_from(
    app: &Router,
    method: &str,
    path: &str,
    peer: SocketAddr,
    extra_headers: &[(&str, &str)],
    body: impl Into<Body>,
) -> axum::response::Response {
    let mut builder = HttpRequest::builder().method(method).uri(path);
    {
        let headers = builder.headers_mut().unwrap();
        for (name, val) in extra_headers {
            headers.append(
                axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                axum::http::HeaderValue::from_str(val).unwrap(),
            );
        }
    }
    let mut req = builder.body(body.into()).unwrap();
    req.extensions_mut().insert(ConnectInfo(peer));
    app.clone().oneshot(req).await.unwrap()
}

#[tokio::test]
async fn b5_5_ha_ingress_trust_spoofing_rejection_rewriting_csp_pin_and_account_isolation() {
    let sup_v4: SocketAddr = "172.30.32.2:50000".parse().unwrap();
    let sup_v6_mapped: SocketAddr = "[::ffff:172.30.32.2]:50001".parse().unwrap();
    let lan_ip: SocketAddr = "192.168.1.50:50002".parse().unwrap();
    let loop_ip: SocketAddr = "127.0.0.1:50003".parse().unwrap();
    let neighbor_ip: SocketAddr = "172.30.32.3:50004".parse().unwrap();
    let prefix = "/api/hassio_ingress/fake_token-1234";

    let root_off = Fixture::new();
    let off_app = router(root_off.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let off_api = send_from(&off_app, "GET", "/api/calls", sup_v4, &[("X-Ingress-Path", prefix)], "").await;
    assert_eq!(off_api.status(), 401);
    let off_ui = send_from(&off_app, "GET", "/", sup_v4, &[("X-Ingress-Path", prefix)], "").await;
    assert_eq!(off_ui.status(), 302);
    assert_eq!(off_ui.headers()[header::LOCATION], "/login");

    let root = Fixture::new();
    let extra = crate::accounts::Accounts::open(&root.0, None).prepare_additional("two").unwrap();
    for (uid, dir) in [("one", &root.0), ("two", &extra)] {
        write_private_atomic(
            &dir.join("session.json"),
            &serde_json::to_vec(&json!({
                "zpw_sek": format!("fake-cookie-{uid}"),
                "zpw_enk": CALL_KEY,
                "uid": uid,
                "client": "pc",
                "device_id": format!("dev-{uid}")
            })).unwrap(),
        ).unwrap();
    }
    let app = router(root.config(&[("ZALO_PC_INGRESS", "1"), ("ZALO_PC_APP_PIN", "fake-pin"), ("ZALO_PC_WS", "0")]).unwrap());

    let spoof_cases: Vec<(&str, SocketAddr, Vec<(&str, &str)>)> = vec![
        ("lan_ip", lan_ip, vec![("X-Ingress-Path", prefix)]),
        ("loopback_ip", loop_ip, vec![("X-Ingress-Path", prefix)]),
        ("neighbor_ip", neighbor_ip, vec![("X-Ingress-Path", prefix)]),
        ("forwarded_for_spoof", lan_ip, vec![("X-Ingress-Path", prefix), ("X-Forwarded-For", "172.30.32.2"), ("X-Real-IP", "172.30.32.2")]),
        ("bad_prefix_xss", sup_v4, vec![("X-Ingress-Path", "/api/hassio_ingress/';alert(1)")]),
        ("duplicate_ingress_header", sup_v4, vec![("X-Ingress-Path", prefix), ("X-Ingress-Path", "/api/hassio_ingress/other_token-5678")]),
    ];
    for (label, peer, hdrs) in spoof_cases {
        let r_api = send_from(&app, "GET", "/api/calls", peer, &hdrs, "").await;
        assert_eq!(r_api.status(), 401, "{label}");
        let r_ui = send_from(&app, "GET", "/", peer, &hdrs, "").await;
        assert_eq!(r_ui.status(), 302, "{label}");
        assert_eq!(r_ui.headers()[header::LOCATION], "/login", "{label}");
    }

    let valid_hdrs = [("X-Ingress-Path", "/api/hassio_ingress/fake_token-1234/")];
    let st_resp = send_from(&app, "GET", "/api/app/status", sup_v4, &valid_hdrs, "").await;
    assert_eq!(st_resp.status(), 200);
    let st_json: Value = serde_json::from_slice(&axum::body::to_bytes(st_resp.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(st_json["logged_in"], true);

    let expected_hash = format!("'sha256-{}'", crate::ha_ingress::shim_csp_hash(prefix));
    for peer in [sup_v4, sup_v6_mapped] {
        let html_resp = send_from(&app, "GET", "/", peer, &valid_hdrs, "").await;
        assert_eq!(html_resp.status(), 200);
        assert!(!html_resp.headers().contains_key(header::X_FRAME_OPTIONS));
        let csp = html_resp.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned();
        assert!(csp.contains("frame-ancestors 'self'"), "{csp}");
        assert!(csp.contains(&expected_hash), "{csp}");
        let html = String::from_utf8(axum::body::to_bytes(html_resp.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
        assert!(html.contains(&format!("var P='{prefix}';window.__zIng=P")));
        assert!(html.contains(&format!("href=\"{prefix}/ui/app.css\"")));
        assert!(html.contains(&format!("src=\"{prefix}/ui/app.js\"")));
        assert!(!html.contains("href=\"/ui/app.css\""));
    }

    let css_resp = send_from(&app, "GET", "/ui/app.css", sup_v4, &valid_hdrs, "").await;
    assert_eq!(css_resp.status(), 200);
    assert!(!css_resp.headers().contains_key(header::X_FRAME_OPTIONS));
    let css = String::from_utf8(axum::body::to_bytes(css_resp.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
    assert!(css.contains(&format!("url(\"{prefix}/fonts/")));
    assert!(!css.contains("url(\"/fonts/"));

    let login_redir = send_from(&app, "GET", "/login", sup_v4, &valid_hdrs, "").await;
    assert_eq!(login_redir.status(), 302);
    assert_eq!(login_redir.headers()[header::LOCATION], format!("{prefix}/"));

    // Privacy PIN + account isolation qua Ingress
    let locked_resp = send_from(&app, "GET", "/api/conversations", sup_v4, &valid_hdrs, "").await;
    assert_eq!(locked_resp.status(), 423);
    let calls_while_locked = send_from(&app, "GET", "/api/calls", sup_v4, &valid_hdrs, "").await;
    assert_eq!(calls_while_locked.status(), 200);
    let wrong_pin = send_from(&app, "POST", "/api/privacy/unlock", sup_v4, &valid_hdrs, r#"{"pin":"wrong"}"#).await;
    assert_eq!(wrong_pin.status(), 401);
    let unlock_ok = send_from(&app, "POST", "/api/privacy/unlock", sup_v4, &valid_hdrs, r#"{"pin":"fake-pin"}"#).await;
    assert_eq!(unlock_ok.status(), 200);
    let acct_two = send_from(&app, "GET", "/api/conversations?account=two", sup_v4, &valid_hdrs, "").await;
    assert_eq!(acct_two.status(), 200);
    let acct_unknown = send_from(&app, "GET", "/api/conversations?account=unknown", sup_v4, &valid_hdrs, "").await;
    assert_eq!(acct_unknown.status(), 404);
    let mismatch = send_from(&app, "POST", "/api/call/media?account=one", sup_v4, &valid_hdrs, r#"{"account":"two","action":"status"}"#).await;
    assert_eq!(mismatch.status(), 400);
    let relock = send_from(&app, "POST", "/api/privacy/lock", sup_v4, &valid_hdrs, "").await;
    assert_eq!(relock.status(), 200);
    assert_eq!(send_from(&app, "GET", "/api/conversations", sup_v4, &valid_hdrs, "").await.status(), 423);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b5_5_audio_in_unheld_before_session_ingress_call_routes_and_loopback_config() {
    use crate::calls::udp::{UdpConfig, UdpMedia};
    let sup_v4: SocketAddr = "172.30.32.2:50010".parse().unwrap();
    let lan_ip: SocketAddr = "192.168.1.50:50011".parse().unwrap();
    let ing_hdrs = [("X-Ingress-Path", "/api/hassio_ingress/fake_token-1234")];

    let relay = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    relay.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let address = relay.local_addr().unwrap().to_string();
    let vectors: Value = serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let allocation = json!({"sessId":vectors["token"],"fromId":0x11111111u32,"toId":0x22222222u32,"servers":[{"rtpaddr":address,"rtcpaddr":address}]});
    let server = FakeZalo::spawn(Router::new()
        .route("/api/voicecall/requestcall", get(move || { let allocation = allocation.clone(); async move { Json(call_envelope(allocation)) } }))
        .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok":true}))) }))
    ).await;

    let root = Fixture::new();
    write_session(&root);
    let cfg = root.config(&[("ZALO_PC_INGRESS", "1"), ("ZALO_PC_ALLOW_LOOPBACK", "1"), ("ZALO_PC_WS", "0")]).unwrap();
    assert!(cfg.ingress);
    assert!(cfg.media.allow_loopback);
    let media = Arc::new(UdpMedia::new(UdpConfig { allow_loopback_relays: true, probe_delay: Duration::from_millis(5), ..cfg.media.clone() }));
    let app = router_with_call_transport(cfg, ZaloEndpoints::loopback(server.addr), Some(media.clone()));

    let req_resp = send_from(&app, "POST", "/api/call/request", sup_v4, &ing_hdrs, r#"{"callee_id":"synthetic-peer","srtp":"off"}"#).await;
    assert_eq!(req_resp.status(), 200);
    let req_json: Value = serde_json::from_slice(&axum::body::to_bytes(req_resp.into_body(), usize::MAX).await.unwrap()).unwrap();
    let id = req_json["call_id"].as_u64().unwrap() as u32;

    // 1. Chưa trả lời UDP relay (session == None, hold == false): xả pcm_tx liên tục không 409, gộp mảnh lẻ 1000+280 -> 2 khung.
    for _ in 0..4 {
        let r = send_from(&app, "POST", &format!("/api/call/audio/in/{id}"), sup_v4, &ing_hdrs, vec![3u8; 640 * 40]).await;
        assert_eq!(r.status(), 200);
        let j: Value = serde_json::from_slice(&axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!((j["ok"].as_bool(), j["frames"].as_u64(), j["errors"].as_u64(), j["last_error"].as_str()), (Some(true), Some(40), Some(0), Some("")));
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let odd1 = send_from(&app, "POST", &format!("/api/call/audio/in/{id}"), sup_v4, &ing_hdrs, vec![1u8; 1000]).await;
    assert_eq!(odd1.status(), 200);
    let j1: Value = serde_json::from_slice(&axum::body::to_bytes(odd1.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!((j1["frames"].as_u64(), j1["errors"].as_u64(), j1["last_error"].as_str()), (Some(1), Some(0), Some("")));
    let odd2 = send_from(&app, "POST", &format!("/api/call/audio/in/{id}"), sup_v4, &ing_hdrs, vec![2u8; 280]).await;
    assert_eq!(odd2.status(), 200);
    let j2: Value = serde_json::from_slice(&axum::body::to_bytes(odd2.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!((j2["frames"].as_u64(), j2["errors"].as_u64(), j2["last_error"].as_str()), (Some(1), Some(0), Some("")));

    // 2. /snapshot trả 204 + Cache-Control: no-store trước khi có hình; /view qua Ingress kiểm auth và mở luồng MJPEG 200 chờ hình khi đã có transport (khớp Python calls/video.py:456-475).
    let snap_resp = send_from(&app, "GET", &format!("/api/call/video/snapshot?call_id={id}"), sup_v4, &ing_hdrs, "").await;
    assert_eq!(snap_resp.status(), 204);
    assert_eq!(snap_resp.headers()[header::CACHE_CONTROL], "no-store");

    assert_eq!(raw_send(&app, "GET", &format!("/api/call/video/view?call_id={id}"), "", "").await.status(), 401);
    assert_eq!(send_from(&app, "GET", &format!("/api/call/video/view?call_id={id}"), lan_ip, &ing_hdrs, "").await.status(), 401);
    let pre_view = send_from(&app, "GET", &format!("/api/call/video/view?call_id={id}"), sup_v4, &ing_hdrs, "").await;
    assert_eq!(pre_view.status(), 200);
    assert_eq!(pre_view.headers()[header::CONTENT_TYPE], "multipart/x-mixed-replace;boundary=frame");
    assert_eq!(pre_view.headers()[header::CACHE_CONTROL], "no-store");
    drop(pre_view);

    // 3. Bắt tay relay & gửi khung hình giả -> /video/view?call_id= qua Ingress trả 200 MJPEG không cần cookie.
    let mut buf = [0; 4096];
    let (init, client) = loop { let (n, addr) = relay.recv_from(&mut buf).unwrap(); if n > 31 && buf[..2] == [1, 0x7e] { break (buf[..n].to_vec(), addr); } };
    let tail = b"127.0.0.1|9999";
    let mut reply = vec![0; 35];
    reply[..2].copy_from_slice(&[2, 0x7e]); reply[10..14].copy_from_slice(&init[10..14]); reply[18..20].copy_from_slice(&init[18..20]); reply[20] = 2;
    reply[25..29].copy_from_slice(&init[21..25]); reply[29..33].copy_from_slice(&[7; 4]); reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes()); reply.extend(tail);
    relay.send_to(&reply, client).unwrap();

    let frames = crate::calls::video::synthetic_frames();
    let mut seq = 1u16;
    for (i, frame) in frames.iter().enumerate() {
        let chunks: Vec<_> = frame.chunks(700).collect();
        for (j, chunk) in chunks.iter().enumerate() {
            let mut payload = if chunks.len() == 1 { Vec::new() } else { vec![0x1c, if j == 0 { 0x80 } else if j + 1 == chunks.len() { 0x40 } else { 0 }] };
            payload.extend_from_slice(chunk);
            let mut packet = vec![14, 0x80, (if i == 0 { 98 } else { 97 }) | if j + 1 == chunks.len() { 128 } else { 0 }];
            packet.extend(seq.to_be_bytes()); packet.extend(((i as u32 + 1) * 18000).to_be_bytes()); packet.extend(0x22222222u32.to_be_bytes()); packet.extend(payload);
            relay.send_to(&packet, client).unwrap(); seq = seq.wrapping_add(1);
        }
        tokio::time::sleep(Duration::from_millis(240)).await;
    }
    until(|| media.video_snapshot(id).flatten().is_some()).await;

    let live_view = send_from(&app, "GET", &format!("/api/call/video/view?call_id={id}"), sup_v4, &ing_hdrs, "").await;
    assert_eq!(live_view.status(), 200);
    assert!(live_view.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("multipart/x-mixed-replace"));

    // 4. Gain mute 0 giữ nguyên qua start mic với mic_url loopback nhờ ZALO_PC_ALLOW_LOOPBACK=1.
    let mute_resp = send_from(&app, "POST", "/api/call/media", sup_v4, &ing_hdrs, json!({"call_id": id, "action": "gain", "target": "mic", "level": 0}).to_string()).await;
    assert_eq!(mute_resp.status(), 200);
    let mute_json: Value = serde_json::from_slice(&axum::body::to_bytes(mute_resp.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(mute_json["gain"], json!({"mic": 0, "speaker": 100}));

    let start_resp = send_from(&app, "POST", "/api/call/media", sup_v4, &ing_hdrs, json!({"call_id": id, "action": "start", "target": "mic", "mic_url": "http://127.0.0.1:9999/mic", "mic_gain": 0}).to_string()).await;
    assert_eq!(start_resp.status(), 200);
    let start_json: Value = serde_json::from_slice(&axum::body::to_bytes(start_resp.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(start_json["gain"], json!({"mic": 0, "speaker": 100}));

    assert_eq!(send_from(&app, "POST", "/api/call/end", sup_v4, &ing_hdrs, json!({"call_id": id}).to_string()).await.status(), 200);
}
