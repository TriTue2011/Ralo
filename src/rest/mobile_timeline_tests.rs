use std::collections::BTreeMap;

use serde_json::json;

use super::{
    router,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        constants::*,
        session::{
            DeviceProfile, MobileDeviceIdentity, MobileSession, MobileSessionStore, MobileStateFile,
        },
        timeline::PostPrivacy,
    },
    storage::write_private_atomic,
    test_support::Fixture,
};

pub(super) fn sample_mobile_session(uid: i64) -> MobileSession {
    MobileSession {
        uid,
        session_key: "sk_isolated_secret".into(),
        crypt_key: vec![0x22; 16],
        zcid: "1_ABCDEF0123456789ABCDEF0123456789".into(),
        zcid_is_native: true,
        api_key: DEFAULT_API_KEY.into(),
        api_secret: DEFAULT_API_SECRET.into(),
        display_name: "Account Two".into(),
        avatar_url: String::new(),
        femc_host: DEFAULT_FEMC_HOST.into(),
        mfetch_host: DEFAULT_MFETCH_HOST.into(),
        group_api_host: DEFAULT_GROUP_API_HOST.into(),
        tapi_host: DEFAULT_TAPI_HOST.into(),
        friend_host: DEFAULT_FRIEND_HOST.into(),
        failover_url: DEFAULT_FAILOVER_HOST.into(),
        failover_url_e2ee: DEFAULT_FAILOVER_URL_E2EE.into(),
        send_to_me_id: DEFAULT_SEND_TO_ME_ID,
        group_ids: vec![],
        session_box_tokens: BTreeMap::new(),
        service_hosts: BTreeMap::new(),
        service_host_lists: BTreeMap::new(),
        service_map_synced_at_ms: 0,
        socket_servers: vec![],
        key_set_id: None,
        key_set_value: None,
        aes_public_id: None,
        aes_private_id: None,
        access_token: None,
        login_phone: None,
        expired_code: None,
        expired_reason: None,
        feed_reactions_json: None,
    }
}

#[tokio::test]
async fn unauthenticated_and_no_mobile_session_gates_and_status_19_keys() {
    let root = Fixture::new();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

    for path in ["/api/mobile/status", "/api/timeline/feed", "/api/timeline/post_options"] {
        let (code, _, body) = send(&app, "GET", path, "", "").await;
        assert_eq!((code, body), (401, json!({"error": "chua_dang_nhap_app"})));
    }

    let cookie = login_ok(&app).await;

    let (code, _, mob_status) = send(&app, "GET", "/api/mobile/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(mob_status["logged_in"], false);

    let (code, _, feed_err) = send(&app, "GET", "/api/timeline/feed", &cookie, "").await;
    assert_eq!(code, 501);
    assert_eq!(feed_err["error"], "chi_che_do_dien_thoai");

    let (code, _, options) = send(&app, "GET", "/api/timeline/post_options", &cookie, "").await;
    assert_eq!(code, 501);
    assert_eq!(options["error"], "chi_che_do_dien_thoai");

    let (code, _, status) = send(&app, "GET", "/api/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(status.as_object().unwrap().len(), 21);
}

#[tokio::test]
async fn account_query_isolates_root_and_additional_mobile_runtimes() {
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br#"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"#,
    )
    .unwrap();
    let accounts = crate::accounts::Accounts::open(&root.0, None);
    let dir_two = accounts.prepare_additional("two").unwrap();
    write_private_atomic(
        &dir_two.join("session.json"),
        br#"{"uid":"two","zpw_sek":"fake-cookie-two","client":"web"}"#,
    )
    .unwrap();

    let store_two = MobileSessionStore::new(&dir_two);
    store_two
        .save(&MobileStateFile {
            device: None,
            session: Some(sample_mobile_session(200_000_202)),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c1, _, st_root) = send(&app, "GET", "/api/mobile/status?account=one", &cookie, "").await;
    assert_eq!(c1, 200);
    assert_eq!(st_root["logged_in"], false);

    let (c2, _, st_two) = send(&app, "GET", "/api/mobile/status?account=two", &cookie, "").await;
    assert_eq!(c2, 200);
    assert_eq!(st_two["logged_in"], true);
    assert_eq!(st_two["uid"], 200_000_202_i64);
    assert!(st_two.get("session_key").is_none());
    assert!(st_two.get("crypt_key").is_none());

    let (c_unk, _, unk_body) =
        send(&app, "GET", "/api/mobile/status?account=unknown", &cookie, "").await;
    assert_eq!((c_unk, unk_body), (404, json!({"error": "khong_ro_tai_khoan"})));

    let (c_mis, _, mis_body) = send(
        &app,
        "POST",
        "/api/mobile/login?account=one",
        &cookie,
        r#"{"account":"two","phone":"0912345678","password":"pw"}"#,
    )
    .await;
    assert_eq!((c_mis, mis_body), (400, json!({"error": "account_khong_khop"})));
}

#[tokio::test]
async fn timeline_image_proxy_blocks_ssrf_urls_with_403() {
    let root = Fixture::new();
    write_private_atomic(&root.0.join("accounts.json"), br#"{"root_uid":"1001","modes":{"1001":"mobile"},"mobile_uids":{"1001":1001}}"#).unwrap();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for bad_url in [
        "http://127.0.0.1/x.jpg",
        "https://evil.example/x.jpg",
        "file:///etc/passwd",
        "https://zadn.vn.evil.example/x.jpg",
        "https://user:pass@zpsocial.zadn.vn/x.jpg",
    ] {
        let encoded = bad_url.replace(':', "%3A").replace('/', "%2F");
        let path = format!("/api/timeline/image?url={encoded}");
        let (code, _, _) = send(&app, "GET", &path, &cookie, "").await;
        assert_eq!(code, 403, "expected 403 for {bad_url}");
    }
}

#[test]
fn post_privacy_default_is_only_me() {
    assert_eq!(PostPrivacy::from_str_or_default(None), PostPrivacy::OnlyMe);
    assert_eq!(PostPrivacy::from_str_or_default(Some("friends")), PostPrivacy::Friends);
}

#[tokio::test]
async fn fresh_install_qr_attach_updates_mobile_sse_routing_uid() {
    let root = Fixture::new();
    let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
    let events = std::sync::Arc::new(crate::events::EventHub::default());
    let runtime = super::zalo_login::AccountRuntime::load(
        &config,
        &root.0,
        None,
        crate::zalo::http::ZaloEndpoints::default(),
        None,
        std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
        events.clone(),
    );

    let sub = events.subscribe(Some("111111".into())).unwrap();

    let session: crate::zalo::session::Session = serde_json::from_value(json!({
        "uid": "111111",
        "zpw_sek": "fake-cookie-111111",
        "zpw_enk": "MDEyMzQ1Njc4OWFiY2RlZg==",
        "device_id": "device-111111",
        "client": "pc"
    }))
    .unwrap();
    runtime
        .install(session, crate::zalo::qr_login::ClientKind::Pc.identity())
        .unwrap();

    runtime
        .mobile
        .push_notification(json!({"id": 77, "body": "hello qr"}), None);

    let ev = tokio::time::timeout(std::time::Duration::from_secs(2), sub.next())
        .await
        .unwrap();
    assert_eq!(ev["type"], "mobile_notification");
    assert_eq!(ev["account"], "111111");
    assert_eq!(ev["data"]["id"], 77);
}

#[tokio::test]
async fn mobile_only_status_exposes_account_uid_and_sse_events_accepts_routing_uid() {
    let root = Fixture::new();
    write_private_atomic(&root.0.join("accounts.json"), br#"{"root_uid":"1001","modes":{"1001":"mobile"},"mobile_uids":{"1001":1001}}"#).unwrap();
    let store = MobileSessionStore::new(&root.0);
    store
        .save(&MobileStateFile {
            device: None,
            session: Some(sample_mobile_session(1001)),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, st) = send(&app, "GET", "/api/mobile/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(st["logged_in"], true);
    assert_eq!(st["uid"], 1001_i64);
    assert_eq!(st["account_uid"], "1001");

    use tower::ServiceExt as _;
    let sse_ok = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/events?account=1001")
                .header(axum::http::header::COOKIE, &cookie)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse_ok.status().as_u16(), 200);

    let (code_404, _, body_404) = send(&app, "GET", "/api/events?account=2002", &cookie, "").await;
    assert_eq!((code_404, body_404), (404, json!({"error": "khong_ro_tai_khoan"})));
}

#[tokio::test]
async fn root_mobile_session_survives_web_revocation_and_records_mobile_uid_in_accounts_json() {
    use base64::Engine as _;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("accounts.json"),
        br#"{"root_uid":"710000000000001393","modes":{"710000000000001393":"mobile"},"mobile_uids":{"710000000000001393":900005311}}"#,
    )
    .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv_task = tokio::spawn(async move {
        let mut sockets = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            sockets.push(socket);
        }
    });

    let mut session = sample_mobile_session(900_005_311);
    session.key_set_id = Some("ks_ha200_live_16".into());
    session.key_set_value = Some(base64::engine::general_purpose::STANDARD.encode([0x55_u8; 32]));
    session.access_token = Some("tok_ha200".into());
    session.socket_servers = vec![crate::mobile::session::SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: addr.port(),
        key: 5,
        pub_key: base64::engine::general_purpose::STANDARD.encode([0x11_u8; 32]),
        tag_name: String::new(),
        aes_key: String::new(),
    }];

    let store = MobileSessionStore::new(&root.0);
    store
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, st) = send(&app, "GET", "/api/mobile/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(st["logged_in"], true);
    assert_eq!(st["has_key_set"], true);
    assert_eq!(st["uid"], 900_005_311_i64);
    assert_eq!(st["account_uid"], "710000000000001393");
    // Máy chủ socket giả chỉ nhận kết nối, không bắt tay ⇒ lần nối lại có thể ghi lỗi mạng.
    // Điều cần chứng minh: chốt UID KHÔNG bỏ phiên (không có lý do «không khớp»).
    assert!(!st["last_error"].as_str().unwrap_or("").contains("không khớp"), "{st}");

    assert_eq!(
        crate::accounts::Accounts::open(&root.0, None).mobile_uid("710000000000001393"),
        Some(900_005_311)
    );

    drop(app);

    store
        .save(&MobileStateFile {
            device: None,
            session: Some(sample_mobile_session(999_888_777)),
            updated_at_ms: 1_700_000_000_001,
        })
        .unwrap();
    let wrong_bytes = std::fs::read(root.0.join("mobile_session.json")).unwrap();

    let app2 = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie2 = login_ok(&app2).await;

    let (code2, _, st2) = send(&app2, "GET", "/api/mobile/status", &cookie2, "").await;
    assert_eq!(code2, 200);
    assert_eq!(st2["logged_in"], false);
    assert!(st2["last_error"].as_str().is_some_and(|s| s.contains("không khớp")));
    assert_eq!(
        std::fs::read(root.0.join("mobile_session.json")).unwrap(),
        wrong_bytes
    );

    srv_task.abort();
}

#[tokio::test]
async fn new_timeline_endpoints_gate_unauthenticated_and_pc_mode() {
    let root = Fixture::new();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

    for (method, path, body) in [
        ("POST", "/api/timeline/link_preview", r#"{"url":"https://example.com"}"#),
        ("GET", "/api/timeline/stickers", ""),
        ("GET", "/api/timeline/music", ""),
        ("GET", "/api/timeline/friends", ""),
        ("GET", "/api/timeline/places", ""),
    ] {
        let (code, _, resp) = send(&app, method, path, "", body).await;
        assert_eq!(
            (code, resp),
            (401, json!({"error": "chua_dang_nhap_app"})),
            "{method} {path}"
        );
    }

    let cookie = login_ok(&app).await;

    for (method, path, body) in [
        ("POST", "/api/timeline/link_preview", r#"{"url":"https://example.com"}"#),
        ("GET", "/api/timeline/stickers", ""),
        ("GET", "/api/timeline/music", ""),
        ("GET", "/api/timeline/friends", ""),
        ("GET", "/api/timeline/places", ""),
    ] {
        let (code, _, resp) = send(&app, method, path, &cookie, body).await;
        assert_eq!(code, 501, "{method} {path}");
        assert_eq!(resp["error"], "chi_che_do_dien_thoai", "{method} {path}");
    }
}

#[tokio::test]
async fn timeline_typo_font_route_requires_auth_and_serves_cached_font_per_account() {
    use tower::ServiceExt as _;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("accounts.json"),
        br#"{"root_uid":"1001","modes":{"1001":"mobile","2002":"mobile"},"mobile_uids":{"1001":1001,"2002":2002}}"#,
    )
    .unwrap();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(sample_mobile_session(1001)),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();

    let accounts = crate::accounts::Accounts::open(&root.0, None);
    let dir_two = accounts.prepare_additional("2002").unwrap();
    MobileSessionStore::new(&dir_two)
        .save(&MobileStateFile {
            device: None,
            session: Some(sample_mobile_session(2002)),
            updated_at_ms: 1_700_000_000_001,
        })
        .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

    let (code_unauth, _, body_unauth) =
        send(&app, "GET", "/api/timeline/typo_font/123/1", "", "").await;
    assert_eq!(
        (code_unauth, body_unauth),
        (401, json!({"error": "chua_dang_nhap_app"}))
    );

    let cookie = login_ok(&app).await;

    for bad_path in [
        "/api/timeline/typo_font/0/1",
        "/api/timeline/typo_font/-5/1",
        "/api/timeline/typo_font/abc/1",
        "/api/timeline/typo_font/123/-1",
    ] {
        let (code, _, body) = send(&app, "GET", bad_path, &cookie, "").await;
        assert_eq!(
            (code, body),
            (400, json!({"error": "ma_mau_nen_khong_hop_le"})),
            "{bad_path}"
        );
    }

    let (code_miss, _, body_miss) =
        send(&app, "GET", "/api/timeline/typo_font/123/1", &cookie, "").await;
    assert_eq!(
        (code_miss, body_miss),
        (404, json!({"error": "khong_tim_thay_phong_chu"}))
    );

    let mut font_bytes = b"\x00\x01\x00\x00".to_vec();
    font_bytes.extend_from_slice(&[0x44_u8; 24]);
    let meta = super::typo_pack::TypoPackMeta {
        font_file: Some("SeedFont.ttf".into()),
        ..Default::default()
    };
    super::typo_pack::save_pack_to_cache(
        &root.0,
        123,
        1,
        &meta,
        Some(&("SeedFont.ttf".into(), font_bytes.clone())),
    )
    .await
    .unwrap();

    let resp = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/timeline/typo_font/123/1")
                .header(axum::http::header::COOKIE, &cookie)
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("font/ttf")
    );
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        Some("inline")
    );
    assert_eq!(
        resp.headers()
            .get(axum::http::header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        resp.headers()
            .get(axum::http::header::REFERRER_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("private, max-age=86400, immutable")
    );
    let served = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(served.as_ref(), font_bytes.as_slice());

    let (code_other, _, body_other) = send(
        &app,
        "GET",
        "/api/timeline/typo_font/123/1?account=2002",
        &cookie,
        "",
    )
    .await;
    assert_eq!(
        (code_other, body_other),
        (404, json!({"error": "khong_tim_thay_phong_chu"}))
    );
}


#[tokio::test]
async fn mobile_login_rejects_invalid_device_profile_and_status_reports_profile() {
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br#"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"#,
    )
    .unwrap();
    let mut accounts = crate::accounts::Accounts::open(&root.0, None);
    accounts
        .set_mode("one", crate::accounts::SessionMode::Mobile)
        .unwrap();
    let dir_two = accounts.prepare_additional("two").unwrap();
    write_private_atomic(
        &dir_two.join("session.json"),
        br#"{"uid":"two","zpw_sek":"fake-cookie-two","client":"web"}"#,
    )
    .unwrap();

    let iphone_dev = MobileDeviceIdentity::generate_new().unwrap();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: Some(iphone_dev),
            session: None,
            updated_at_ms: 1_700_000_000_000_i64,
        })
        .unwrap();

    let mut ipad_dev = MobileDeviceIdentity::generate_new().unwrap();
    assert!(
        ipad_dev
            .apply_profile(DeviceProfile::Ipad, 1_700_000_000_000_i64)
            .unwrap()
    );
    MobileSessionStore::new(&dir_two)
        .save(&MobileStateFile {
            device: Some(ipad_dev),
            session: Some(sample_mobile_session(200_000_202)),
            updated_at_ms: 1_700_000_000_000_i64,
        })
        .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c1, _, st_one) = send(&app, "GET", "/api/mobile/status?account=one", &cookie, "").await;
    assert_eq!(c1, 200);
    assert_eq!(st_one["device_profile"], "iphone");

    let (c2, _, st_two) = send(&app, "GET", "/api/mobile/status?account=two", &cookie, "").await;
    assert_eq!(c2, 200);
    assert_eq!(st_two["device_profile"], "ipad");

    for payload in [
        r#"{"risk_ack":true,"phone":"0912345678","password":"pw","device_profile":"android"}"#,
        r#"{"risk_ack":true,"phone":"0912345678","password":"pw","device_profile":123}"#,
    ] {
        let (code, _, body) = send(
            &app,
            "POST",
            "/api/mobile/login?account=one",
            &cookie,
            payload,
        )
        .await;
        assert_eq!(
            (code, body),
            (400, json!({"error": "device_profile_khong_hop_le"}))
        );
    }
}

#[tokio::test]
async fn timeline_places_sends_cmd_813_and_filters_or_requests_location() {
    use super::mobile_test_harness::{
        FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
        spawn_fake_mobile_socket,
    };

    let replies = vec![
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "srcType": 3,
                "current_location": {
                    "title": "Quán Cà Phê",
                    "address": "10 Đường Nguyễn Huệ",
                    "srcId": "cur_1",
                    "distance": 0,
                    "location": {"lat": 10.7769, "lon": 106.7009}
                },
                "entries": [
                    {
                        "title": "Công Viên",
                        "address": "2 Đường Lê Lợi",
                        "srcId": "ent_1",
                        "distance": 250,
                        "location": {"lat": 10.777, "lon": 106.701}
                    }
                ]
            }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "srcType": 3,
                "current_location": {
                    "title": "Quán Cà Phê",
                    "address": "10 Đường Nguyễn Huệ",
                    "srcId": "cur_1",
                    "distance": 0,
                    "location": {"lat": 10.7769, "lon": 106.7009}
                },
                "entries": [
                    {
                        "title": "Công Viên",
                        "address": "2 Đường Lê Lợi",
                        "srcId": "ent_1",
                        "distance": 250,
                        "location": {"lat": 10.777, "lon": 106.701}
                    }
                ]
            }
        })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(1001, replies).await;
    let session = session_with_fake_socket_and_http(1001, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // Missing both lat and lng -> needs_location: true, no socket command
    let (c_empty, _, body_empty) = send(&app, "GET", "/api/timeline/places", &cookie, "").await;
    assert_eq!(c_empty, 200);
    assert_eq!(body_empty["ok"], true);
    assert_eq!(body_empty["needs_location"], true);
    assert_eq!(body_empty["keyword_search_supported"], false);
    assert_eq!(body_empty["places"], json!([]));
    assert!(fake_sock.recorded.lock().unwrap().is_empty());

    // Only lat provided -> 400, no socket command
    let (c_half, _, body_half) =
        send(&app, "GET", "/api/timeline/places?lat=10.7769", &cookie, "").await;
    assert_eq!((c_half, body_half), (400, json!({"error": "toa_do_khong_hop_le"})));
    assert!(fake_sock.recorded.lock().unwrap().is_empty());

    // Valid coords with Vietnamese ASCII-folded filter `q`
    let (c_ok, _, body_ok) = send(
        &app,
        "GET",
        "/api/timeline/places?lat=10.7769&lng=106.7009&page=2&limit=15&src_type=3&q=nguyen%20hue",
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_ok, 200);
    assert_eq!(body_ok["ok"], true);
    assert_eq!(body_ok["needs_location"], false);
    assert_eq!(body_ok["keyword_search_supported"], false);
    assert_eq!(body_ok["src_type"], 3);
    assert_eq!(body_ok["has_more"], false);
    let places = body_ok["places"].as_array().unwrap();
    assert_eq!(places.len(), 1);
    assert_eq!(places[0]["name"], "Quán Cà Phê");
    assert_eq!(places[0]["is_current"], true);

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        let call = &recorded[0];
        assert_eq!(call.cmd, 813_i16);
        assert_eq!(call.sub_cmd, 0_i8);
        assert_eq!(call.body.len(), 25);
        assert_eq!(&call.body[0..8], &106.7009_f64.to_le_bytes());
        assert_eq!(&call.body[8..16], &10.7769_f64.to_le_bytes());
        assert_eq!(&call.body[16..20], &2_i32.to_le_bytes());
        assert_eq!(&call.body[20..24], &15_i32.to_le_bytes());
        assert_eq!(call.body[24], 3_u8);
    }

    // limit=1 with 1 entry -> has_more: true, and NFD-decomposed q matches NFC address
    let (c_nfd, _, body_nfd) = send(
        &app,
        "GET",
        "/api/timeline/places?lat=10.7769&lng=106.7009&limit=1&q=nguye%CC%82%CC%83n%20hue%CC%A3%CC%82",
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_nfd, 200);
    assert_eq!(body_nfd["has_more"], true);
    let nfd_places = body_nfd["places"].as_array().unwrap();
    assert_eq!(nfd_places.len(), 1);
    assert_eq!(nfd_places[0]["name"], "Quán Cà Phê");

    // Reject self UID in privacy_ids
    let (c_self, _, body_self) = send(
        &app,
        "POST",
        "/api/timeline/post",
        &cookie,
        r#"{"text":"hi","privacy":"some","privacy_ids":[1001]}"#,
    )
    .await;
    assert_eq!(
        (c_self, body_self),
        (400, json!({"error": "privacy_ids_khong_hop_le"}))
    );

    fake_sock.peer.abort();
}
