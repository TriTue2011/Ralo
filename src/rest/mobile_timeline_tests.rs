use std::collections::BTreeMap;

use serde_json::json;

use super::{
    router,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        constants::*,
        session::{MobileSession, MobileSessionStore, MobileStateFile},
        timeline::PostPrivacy,
    },
    storage::write_private_atomic,
    test_support::Fixture,
};

fn sample_mobile_session(uid: i64) -> MobileSession {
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
        socket_servers: vec![],
        key_set_id: None,
        key_set_value: None,
        aes_public_id: None,
        aes_private_id: None,
        access_token: None,
        login_phone: None,
        expired_code: None,
        expired_reason: None,
    }
}

#[tokio::test]
async fn unauthenticated_and_no_mobile_session_gates_and_status_19_keys() {
    let root = Fixture::new();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

    for path in ["/api/mobile/status", "/api/timeline/feed"] {
        let (code, _, body) = send(&app, "GET", path, "", "").await;
        assert_eq!((code, body), (401, json!({"error": "chua_dang_nhap_app"})));
    }

    let cookie = login_ok(&app).await;

    let (code, _, mob_status) = send(&app, "GET", "/api/mobile/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(mob_status["logged_in"], false);

    let (code, _, feed_err) = send(&app, "GET", "/api/timeline/feed", &cookie, "").await;
    assert_eq!((code, feed_err), (401, json!({"error": "chua_dang_nhap_mobile"})));

    let (code, _, status) = send(&app, "GET", "/api/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(status.as_object().unwrap().len(), 19);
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
        std::sync::Arc::new(crate::ai::AiStore::new(&root.0, config.port, config.ingress)),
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
