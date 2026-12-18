use serde_json::{Value, json};
use crate::{storage::write_private_atomic, test_support::Fixture};
use super::{router, tests::{login_ok, send}};

fn seed(root: &Fixture) {
    write_private_atomic(&root.0.join("session.json"), br#"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"#).unwrap();
    let mut accounts=crate::accounts::Accounts::open(&root.0,None);
    let dir=accounts.prepare_additional("two").unwrap();
    accounts.set_mode("two", crate::accounts::SessionMode::Web).unwrap();
    write_private_atomic(&dir.join("session.json"), br#"{"uid":"two","zpw_sek":"fake-cookie-two","client":"web"}"#).unwrap();
}

#[tokio::test]
async fn legacy_root_and_added_account_route_status_settings_and_logout_independently() {
    let root=Fixture::new();seed(&root);
    let app=router(root.config(&[("ZALO_PC_WS","0")]).unwrap());
    let cookie=login_ok(&app).await;
    for (path,uid,client) in [("/api/status","one","pc"),("/api/status?account=one","one","pc"),("/api/status?account=two","two","web")] {
        let (code,_,value)=send(&app,"GET",path,&cookie,"").await;
        assert_eq!(code,200);assert_eq!(value["uid"],uid);assert_eq!(value["client"],client);
        assert_eq!(value.as_object().unwrap().len(),21);
    }
    let (code,_,_)=send(&app,"POST","/api/settings/devices",&cookie,r#"{"account":"two","mic_url":"test"}"#).await;
    assert_eq!(code,200);
    assert_eq!(send(&app,"GET","/api/settings/devices?account=two",&cookie,"").await.2["devices"]["mic_url"],"test");
    assert_eq!(send(&app,"GET","/api/settings/devices",&cookie,"").await.2["devices"]["mic_url"],"");
    assert_eq!(send(&app,"POST","/api/settings/devices?account=two",&cookie,r#"{"account":"one"}"#).await.0,400);
    assert!(root.0.join("messages.db").is_file());
    assert!(root.0.join("accounts/two/messages.db").is_file());
    assert_eq!(send(&app,"POST","/api/zalo/logout",&cookie,r#"{"account":"two"}"#).await.2,json!({"ok":true}));
    assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.2["login"],true);
    assert_eq!(send(&app,"GET","/api/status?account=two",&cookie,"").await.2["login"],false);
    assert_eq!(send(&app,"GET","/api/calls?account=two",&cookie,"").await.2,json!({"error":"chua_dang_nhap"}));
    assert!(root.0.join("accounts/two/messages.db").is_file());
    assert!(root.0.join("session.json").is_file());
    assert!(!root.0.join("accounts/two/session.json").exists());
    for uid in ["", "..", "%2F", "unknown", &"x".repeat(65)] {
        let path=format!("/api/status?account={uid}");
        let (code,_,body)=send(&app,"GET",&path,&cookie,"").await;
        assert_eq!((code,body),(404,json!({"error":"khong_ro_tai_khoan"})));
        assert_eq!(send(&app,"GET",&path,"","").await.0,401);
    }
    let restarted=router(root.config(&[("ZALO_PC_WS","0")]).unwrap());
    assert_eq!(send(&restarted,"GET","/api/status?account=two",&cookie,"").await.2["login"],Value::Bool(false));
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[tokio::test]
async fn m7_post_routes_and_info_endpoints_respect_body_account_and_mismatch() {
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br#"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"#,
    ).unwrap();
    let accounts = crate::accounts::Accounts::open(&root.0, None);
    accounts.prepare_additional("two").unwrap();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for path in [
        "/api/sync/retry",
        "/api/file/forward",
        "/api/file/redownload",
        "/api/group/123/remove_members",
        "/api/group/123/poll_non_voters",
    ] {
        let (code, _, body) = send(&app, "POST", path, &cookie, r#"{"account":"two"}"#).await;
        assert_eq!((code, body), (401, json!({"error":"chua_dang_nhap"})), "{path}");
        let (code, _, body) = send(&app, "POST", &format!("{path}?account=one"), &cookie, r#"{"account":"two"}"#).await;
        assert_eq!((code, body), (400, json!({"error":"account_khong_khop"})), "{path}");
    }

    let (code, _, diag_two) = send(&app, "GET", "/api/diagnostics?account=two", &cookie, "").await;
    assert_eq!(code, 200);
    assert!(diag_two["text"].as_str().unwrap().contains("đã đăng nhập máy chủ: false"));

    let (code, _, diag_one) = send(&app, "GET", "/api/diagnostics?account=one", &cookie, "").await;
    assert_eq!(code, 200);
    assert!(diag_one["text"].as_str().unwrap().contains("đã đăng nhập máy chủ: true"));

    let (code, _, body) = send(&app, "GET", "/api/engine/status?account=unknown", &cookie, "").await;
    assert_eq!((code, body), (404, json!({"error":"khong_ro_tai_khoan"})));

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn appearance_and_wallpapers_persist_per_account_with_query_or_body_and_reject_unknown_account() {
    let root = Fixture::new();
    seed(&root);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for account in ["one", "two"] {
        let path = format!("/api/settings/appearance?account={account}");
        let (code, headers, body) = send(&app, "GET", &path, &cookie, "").await;
        assert_eq!(code, 200);
        assert_eq!(body["settings"], json!({}));
        assert_eq!(headers[axum::http::header::CACHE_CONTROL], "no-store");
    }

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/settings/appearance?account=two",
        &cookie,
        r#"{"accent":"green","theme":"dark","rv":1}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["accent"], "green");
    assert!(root.0.join("accounts/two/appearance.json").is_file());
    assert!(!root.0.join("appearance.json").exists());
    assert_eq!(
        send(&app, "GET", "/api/settings/appearance?account=one", &cookie, "").await.2["settings"],
        json!({})
    );

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/settings/appearance",
        &cookie,
        r#"{"account":"two","accent":"teal","rv":1}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["accent"], "teal");

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/settings/appearance?account=one",
        &cookie,
        r#"{"account":"two","accent":"pink"}"#,
    )
    .await;
    assert_eq!(code, 400);
    assert_eq!(body["error"], "account_khong_khop");

    for path in ["/api/settings/appearance?account=unknown", "/api/settings/wallpapers?account=unknown"] {
        let (code, _, body) = send(&app, "GET", path, &cookie, "").await;
        assert_eq!((code, body), (404, json!({"error":"khong_ro_tai_khoan"})), "GET {path}");
        let (code, _, body) = send(&app, "POST", path, &cookie, "{}").await;
        assert_eq!((code, body), (404, json!({"error":"khong_ro_tai_khoan"})), "POST {path}");
    }

    let (code, _, _) = send(
        &app,
        "POST",
        "/api/settings/wallpapers?account=two",
        &cookie,
        r##"{"chat":"default","wallpaper":{"kind":"color","color":"#123456"}}"##,
    )
    .await;
    assert_eq!(code, 200);
    assert!(root.0.join("accounts/two/wallpapers.json").is_file());
    assert!(!root.0.join("wallpapers.json").exists());

    let (code, headers, body) = send(&app, "GET", "/api/settings/wallpapers?account=two", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(headers[axum::http::header::CACHE_CONTROL], "no-store");
    assert_eq!(body["settings"]["default"]["color"], "#123456");

    let (code, _, body) = send(&app, "GET", "/api/settings/wallpapers?account=one", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["default"], Value::Null);

    let restarted = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let (code, _, body) = send(&restarted, "GET", "/api/settings/appearance?account=two", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["accent"], "teal");
    let (code, _, body) = send(&restarted, "GET", "/api/settings/appearance?account=one", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"], json!({}));
    let (code, _, body) = send(&restarted, "GET", "/api/settings/wallpapers?account=two", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["default"]["color"], "#123456");

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
    send(&restarted, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&restarted, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
}

#[tokio::test]
async fn public_domain_saved_validated_cleared_and_requires_auth() {
    let root = Fixture::new();
    seed(&root);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/settings/appearance",
        "",
        r#"{"ten_mien_cong_khai":"ralo.example.net"}"#,
    )
    .await;
    assert_eq!((code, body), (401, json!({"error":"chua_dang_nhap_app"})));

    let cookie = login_ok(&app).await;

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/settings/appearance",
        &cookie,
        r#"{"ten_mien_cong_khai":"  Ralo.Example.NET "}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(body["ok"], true);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.example.net");

    let restarted = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let (code, _, body) = send(&restarted, "GET", "/api/settings/appearance", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.example.net");

    let (code, _, body) = send(
        &restarted,
        "POST",
        "/api/settings/appearance",
        &cookie,
        r#"{"accent":"green"}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["accent"], "green");
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.example.net");

    let (code, _, body) = send(
        &restarted,
        "POST",
        "/api/settings/appearance",
        &cookie,
        r#"{"ten_mien_cong_khai":"https://ralo.example.net"}"#,
    )
    .await;
    assert_eq!((code, body), (400, json!({"error":"ten_mien_khong_hop_le"})));

    let (code, _, body) = send(&restarted, "GET", "/api/settings/appearance", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.example.net");

    let (code, _, body) = send(
        &restarted,
        "POST",
        "/api/settings/appearance",
        &cookie,
        r#"{"ten_mien_cong_khai":""}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "");

    let (code, _, body) = send(&restarted, "GET", "/api/settings/appearance", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "");

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
    send(&restarted, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&restarted, "POST", "/api/zalo/logout", &cookie, r#"{"account":"two"}"#).await;
}

#[tokio::test]
async fn login_mode_is_inferred_and_cannot_relabel_existing_sessions() {
    let root = Fixture::new(); seed(&root);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    assert_eq!(send(&app, "GET", "/api/account/one/mode", "", "").await.0, 401);
    let cookie = login_ok(&app).await;
    assert_eq!(send(&app, "GET", "/api/account/one/mode", &cookie, "").await.2["mode"], "pc");
    assert_eq!(send(&app, "POST", "/api/account/one/mode", &cookie, r#"{"mode":"both"}"#).await.0, 400);
    assert_eq!(send(&app, "POST", "/api/account/one/mode", &cookie, r#"{"mode":"both","risk_ack":true}"#).await.0, 400);
    assert_eq!(send(&app, "GET", "/api/account/two/mode", &cookie, "").await.2["mode"], "web");
    assert_eq!(send(&app, "GET", "/api/status?account=one", &cookie, "").await.2["login"], true);
    assert_eq!(send(&app, "POST", "/api/mobile/login?account=one", &cookie, r#"{"phone":"0","password":"x"}"#).await.0, 501);
    assert_eq!(send(&app, "GET", "/api/thread/a?account=one&backend=mobile", &cookie, "").await.0, 501);
    drop(app);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    assert_eq!(send(&app, "GET", "/api/account/one/mode", &cookie, "").await.2["mode"], "pc");
}

#[tokio::test]
async fn prepare_mobile_account_is_explicit_and_persists_expected_uid() {
    let root = Fixture::new();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    assert_eq!(send(&app, "POST", "/api/accounts/mobile", &cookie, r#"{"uid":"101"}"#).await.0, 400);
    assert_eq!(send(&app, "POST", "/api/accounts/mobile", &cookie, r#"{"uid":"../101","risk_ack":true}"#).await.0, 400);
    assert_eq!(send(&app, "POST", "/api/accounts/mobile", &cookie, r#"{"uid":"101","risk_ack":true}"#).await.0, 200);
    assert_eq!(send(&app, "GET", "/api/status?account=101", &cookie, "").await.2["uid"], "101");
    assert_eq!(send(&app, "GET", "/api/status?account=101", &cookie, "").await.2["session_mode"], "mobile");
    assert_eq!(send(&app, "POST", "/api/accounts/mobile", &cookie, r#"{"uid":"101","risk_ack":true}"#).await.0, 409);
    assert!(!root.0.join("accounts/101/mobile_session.json").exists());
    drop(app);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    assert_eq!(send(&app, "GET", "/api/status?account=101", &cookie, "").await.2["uid"], "101");
}

#[tokio::test]
async fn mobile_add_requires_app_auth_ack_credentials_and_valid_pending_selector() {
    let root = Fixture::new();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    assert_eq!(send(&app, "POST", "/api/accounts/mobile/login", "", "{}").await.0, 401);
    let cookie = login_ok(&app).await;
    assert_eq!(send(&app, "POST", "/api/accounts/mobile/login", &cookie, r#"{"phone":"0900000002","password":"x"}"#).await.0, 400);
    assert_eq!(send(&app, "POST", "/api/accounts/mobile/login", &cookie, r#"{"risk_ack":true}"#).await.0, 400);
    assert_eq!(send(&app, "GET", "/api/mobile/status?login_id=unknown", &cookie, "").await.0, 404);
    assert_eq!(send(&app, "GET", "/api/mobile/status?login_id=unknown&account=one", &cookie, "").await.0, 400);
}

#[tokio::test]
async fn exclusive_mode_blocks_remote_paths_and_switches_only_one_session() {
    let root = Fixture::new(); seed(&root);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    let pc = send(&app, "GET", "/api/timeline/feed?account=one", &cookie, "").await;
    assert_eq!(pc.0, 501);
    assert_eq!(pc.2["error"], "chi_che_do_dien_thoai");
    assert_eq!(send(&app, "POST", "/api/account/one/mode", &cookie, r#"{"mode":"mobile"}"#).await.0, 400);
    assert_eq!(send(&app, "POST", "/api/account/one/mode", &cookie, r#"{"mode":"mobile","risk_ack":true}"#).await.0, 200);
    assert_eq!(send(&app, "GET", "/api/status?account=one", &cookie, "").await.2["login"], false);
    let qr_r = send(&app, "GET", "/api/qr/status?account=one", &cookie, "").await;
    assert_eq!(qr_r.0, 501);
    assert_eq!(qr_r.2["error"], "khong_ap_dung_dien_thoai");
    assert_eq!(qr_r.2["action"], "qr_login");
    assert!(!qr_r.2["message"].as_str().unwrap_or("").is_empty());
    let svc_r = send(&app, "GET", "/api/svc/send_message?account=one", &cookie, "").await;
    assert_eq!(svc_r.0, 501);
    assert_eq!(svc_r.2["error"], "chua_ho_tro_dien_thoai");
    assert!(svc_r.2["action"].is_string());
    assert_eq!(send(&app, "GET", "/api/thread/fake?account=one", &cookie, "").await.0, 404);
    assert!(!root.0.join("session.json").exists());
    assert_eq!(send(&app, "POST", "/api/account/one/mode", &cookie, r#"{"mode":"pc"}"#).await.0, 200);
    assert_eq!(send(&app, "GET", "/api/account/one/mode", &cookie, "").await.2["mode"], "pc");
}

#[test]
    fn migrates_legacy_modes_only_with_a_valid_matching_mobile_session() {
        use base64::Engine;
        let root = Fixture::new();
        let dir = root.0.join("accounts/123");
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = super::mobile_timeline_tests::sample_mobile_session(123);
        session.key_set_id = Some("fixture".into());
        session.key_set_value = Some(base64::engine::general_purpose::STANDARD.encode([1u8; 32]));
        crate::mobile::session::MobileSessionStore::new(&dir).save(&crate::mobile::session::MobileStateFile {
            device: None, session: Some(session), updated_at_ms: 1,
        }).unwrap();
        std::fs::write(root.0.join("accounts.json"), br#"{"modes":{"123":"both","456":"both","789":"web"}}"#).unwrap();
        let accounts = crate::accounts::Accounts::open(&root.0, None);
        assert_eq!(accounts.mode("123"), crate::accounts::SessionMode::Mobile);
        assert_eq!(accounts.mode("456"), crate::accounts::SessionMode::Pc);
        assert_eq!(accounts.mode("789"), crate::accounts::SessionMode::Web);
        let saved = std::fs::read_to_string(root.0.join("accounts.json")).unwrap();
        assert!(!saved.contains("both"));
        assert!(saved.contains("web"));
        assert!(serde_json::from_str::<crate::accounts::SessionMode>("\"both\"").is_err());
    }

#[tokio::test]
async fn account_modes_disable_other_runtime_and_pause_preserves_mobile_file() {
    let root = Fixture::new(); seed(&root);
    let mobile_store = crate::mobile::session::MobileSessionStore::new(&root.0);
    mobile_store.save(&crate::mobile::session::MobileStateFile {
        device: None, session: Some(super::mobile_timeline_tests::sample_mobile_session(321)), updated_at_ms: 1,
    }).unwrap();
    let config = root.config(&[("ZALO_PC_WS", "0")]).unwrap();
    let load = || super::AccountRuntime::load(&config, &root.0, Some("one"),
        crate::zalo::http::ZaloEndpoints::default(), None,
        std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
        std::sync::Arc::new(crate::events::EventHub::default()));
    let pc = load();
    pc.mobile.start_background();
    assert_eq!(pc.mobile.background_task_count(), 0);
    assert!(pc.pc_enabled());
    let mut metadata = crate::accounts::Accounts::open(&root.0, None);
    metadata.set_mode("one", crate::accounts::SessionMode::Mobile).unwrap();
    let mobile = std::sync::Arc::new(load());
    mobile.start_receiving(Default::default());
    assert!(!mobile.summary().0);
    assert!(mobile.receive().is_none());
    let bytes = std::fs::read(mobile_store.path()).unwrap();
    mobile.mobile.pause().await;
    assert_eq!(mobile.mobile.background_task_count(), 0);
    assert_eq!(std::fs::read(mobile_store.path()).unwrap(), bytes);
}

#[tokio::test]
async fn pc_web_restore_requires_exact_client_and_reports_mismatch() {
    for (mode, client) in [("pc", "web"), ("web", "pc")] {
        let root = Fixture::new();
        write_private_atomic(&root.0.join("session.json"), serde_json::to_string(&json!({"uid":"one","client":client,"zpw_sek":"fixture"})).unwrap().as_bytes()).unwrap();
        write_private_atomic(&root.0.join("accounts.json"), serde_json::to_string(&json!({"root_uid":"one","modes":{"one":mode}})).unwrap().as_bytes()).unwrap();
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;
        let status = send(&app,"GET","/api/status?account=one",&cookie,"").await.2;
        assert_eq!(status["login"], false);
        assert_eq!(status["session_mode"], mode);
        assert_eq!(status["client"], mode);
        assert_eq!(status["session_notice"], format!("Phiên đã lưu là kiểu {client}, tài khoản đang ở chế độ {mode}"));
        let wrong = serde_json::to_string(&json!({"client":client})).unwrap();
        assert_eq!(send(&app,"POST","/api/qr/new?account=one",&cookie,wrong).await.0,409);
        assert_eq!(send(&app,"GET","/api/timeline/feed?account=one",&cookie,"").await.2["error"],"chi_che_do_dien_thoai");
    }
}

#[tokio::test]
async fn unchosen_mode_does_not_lock_login_screen_and_qr_records_chosen_kind() {
    // Sự cố 12/12 23:12: tài khoản chưa từng chọn chế độ, phiên PC hết hạn ⇒ màn đăng nhập bị khoá vào QR PC.
    let root = Fixture::new();
    write_private_atomic(&root.0.join("accounts.json"), serde_json::to_string(&json!({"root_uid":"one","modes":{}})).unwrap().as_bytes()).unwrap();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    let status = send(&app,"GET","/api/status",&cookie,"").await.2;
    assert_eq!(status["login"], false);
    assert!(status["session_mode"].is_null(), "{status}");
    for client in ["web", "pc"] {
        let body = serde_json::to_string(&json!({"client":client})).unwrap();
        assert_eq!(send(&app,"POST","/api/qr/new",&cookie,body).await.0, 200, "{client}");
    }
}

#[tokio::test]
async fn switching_all_six_mode_pairs_stops_previous_path() {
    for from in ["pc", "web", "mobile"] {
        for to in ["pc", "web", "mobile"] {
            if from == to { continue; }
            let root = Fixture::new(); seed(&root);
            let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
            let cookie = login_ok(&app).await;
            for mode in [from, to] {
                let body = serde_json::to_string(&json!({"mode":mode,"risk_ack":true})).unwrap();
                assert_eq!(send(&app,"POST","/api/account/one/mode",&cookie,body).await.0,200);
            }
            let status = send(&app,"GET","/api/status?account=one",&cookie,"").await.2;
            assert_eq!(status["login"], false);
            assert_eq!(status["session_mode"],to);
            assert!(!root.0.join("session.json").exists());
        }
    }
}

#[test]
fn both_without_mobile_follows_saved_web_client_and_persists() {
    let root = Fixture::new();
    write_private_atomic(&root.0.join("session.json"), br#"{"uid":"one","client":"web","zpw_sek":"fixture"}"#).unwrap();
    write_private_atomic(&root.0.join("accounts.json"), br#"{"root_uid":"one","modes":{"one":"both"}}"#).unwrap();
    let accounts = crate::accounts::Accounts::open(&root.0,None);
    assert_eq!(accounts.mode("one"),crate::accounts::SessionMode::Web);
    let saved: Value = serde_json::from_slice(&std::fs::read(root.0.join("accounts.json")).unwrap()).unwrap();
    assert_eq!(saved["modes"]["one"],"web");
}

#[tokio::test]
async fn mobile_routes_make_zero_pc_network_requests() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let fake = crate::test_support::FakeZalo::spawn(axum::Router::new().fallback(move || {
        let count = count.clone();
        async move { count.fetch_add(1,Ordering::SeqCst); axum::http::StatusCode::BAD_GATEWAY }
    })).await;
    let root = Fixture::new();
    write_private_atomic(&root.0.join("session.json"), br#"{"uid":"one","client":"pc","zpw_sek":"fixture"}"#).unwrap();
    let mut metadata = crate::accounts::Accounts::open(&root.0,None);
    metadata.set_mode("one",crate::accounts::SessionMode::Mobile).unwrap();
    let app = super::router_with_endpoints(root.config(&[]).unwrap(),crate::zalo::http::ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;
    let qr_resp = send(&app, "POST", "/api/qr/new?account=one", &cookie, r#"{"text":"fixture"}"#).await;
    assert_eq!(qr_resp.0, 501, "/api/qr/new?account=one");
    assert_eq!(qr_resp.2["error"], "khong_ap_dung_dien_thoai");
    for path in ["/api/svc/send_message?account=one"] {
        let response = send(&app,"POST",path,&cookie,r#"{"text":"fixture"}"#).await;
        assert_eq!(response.0,501,"{path}");
        assert_eq!(response.2["error"],"chua_ho_tro_dien_thoai");
    }
    for path in ["/api/svc/notify_group_call?account=one", "/api/svc/request_share_screen_call?account=one"] {
        let notify_resp = send(&app,"POST",path,&cookie,"{}").await;
        assert_eq!(notify_resp.0,501,"{path}");
        assert_eq!(notify_resp.2["error"],"khong_ap_dung_dien_thoai");
    }
    let call_resp = send(&app,"POST","/api/call/request?account=one",&cookie,r#"{"callee_id":"200"}"#).await;
    assert_eq!(call_resp.0,401);
    assert_eq!(calls.load(Ordering::SeqCst),0);
}

#[tokio::test]
async fn mobile_text_routes_validate_and_read_shared_store_without_pc() {
    let root=Fixture::new();
    write_private_atomic(&root.0.join("session.json"),br#"{"uid":"100","client":"pc","zpw_sek":"fake"}"#).unwrap();
    let mut metadata=crate::accounts::Accounts::open(&root.0,None);
    metadata.set_mode("100",crate::accounts::SessionMode::Mobile).unwrap();
    let mobile=super::mobile_timeline_tests::sample_mobile_session(100);
    crate::mobile::session::MobileSessionStore::new(&root.0).save(&crate::mobile::session::MobileStateFile{device:None,session:Some(mobile),updated_at_ms:1}).unwrap();
    let store=crate::store::Store::open(&root.0,"100").unwrap();
    store.record("user","42",&json!({"id":"456","client_id":"123","sender_id":"42","text":"fixture","time":1730538722,"kind":"text","direction":"in","raw":{"msgId":"456","cliMsgId":"123","uidFrom":"42"}})).unwrap();
    let app=router(root.config(&[]).unwrap());let cookie=login_ok(&app).await;
    assert_eq!(send(&app,"POST","/api/thread/42/send",&cookie,r#"{"message":"hello","quote":{"msg":"x"}}"#).await.0,400);
    let mentions_resp = send(&app,"POST","/api/thread/42/send",&cookie,r#"{"message":"hello","mentions":[{"uid":"42","name":"A"}]}"#).await;
    assert_eq!(mentions_resp.0,501);
    assert_eq!(mentions_resp.2["error"],"khong_ap_dung_dien_thoai");
    assert_eq!(send(&app,"POST","/api/thread/42/send",&cookie,r#"{"message":""}"#).await.0,400);
    assert_ne!(send(&app,"POST","/api/thread/42/send",&cookie,r#"{"message":"hello","ttl":1000}"#).await.0,501);
    let history=send(&app,"GET","/api/thread/42/history?type=user",&cookie,"").await;
    assert_eq!(history.0,200);assert_eq!(history.2["messages"][0]["text"],"fixture");
    let caps=send(&app,"GET","/api/account/100/mode",&cookie,"").await.2;
    assert!(caps["capabilities"].as_array().unwrap().iter().any(|v|v["action"]=="send_text_1to1"&&v["mobile"]==true));
    assert!(caps["capabilities"].as_array().unwrap().iter().any(|v|v["action"]=="send_text_group"&&v["mobile"]==true));
    assert!(caps["capabilities"].as_array().unwrap().iter().any(|v|v["action"]=="change_account_avatar"&&v["mobile"]==false));
}

/// Full old HTTP API -> mobile runtime -> encrypted socket -> local history.
#[tokio::test]
async fn mobile_text_http_sends_once_and_records_ack() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tokio::io::{AsyncReadExt,AsyncWriteExt};
    use crate::mobile::{crypto::*,constants::*};
    let root=Fixture::new();
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr=listener.local_addr().unwrap();
    let mut session=super::mobile_timeline_tests::sample_mobile_session(100);
    session.key_set_id=Some("ks_test_00000001".into());
    session.key_set_value=Some(STANDARD.encode([0x61;32]));
    session.socket_servers=vec![crate::mobile::session::SocketServerEntry {
        host_name:"127.0.0.1".into(),host_port:addr.port(),key:5,
        pub_key:STANDARD.encode(crate::mobile::x25519::x25519_public_key([0x42;32])),
        tag_name:String::new(),aes_key:String::new(),
    }];
    write_private_atomic(&root.0.join("accounts.json"),br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#).unwrap();
    crate::mobile::session::MobileSessionStore::new(&root.0).save(&crate::mobile::session::MobileStateFile{device:None,session:Some(session),updated_at_ms:1}).unwrap();
    let cfg=root.config(&[("ZALO_PC_WS","0")]).unwrap();
    let peer=tokio::spawn(async move {
        let (mut socket,_)=tokio::time::timeout(std::time::Duration::from_secs(30), listener.accept()).await.unwrap().unwrap();
        // Read preamble without consuming the following binary authentication frame.
        let bytes=tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let mut preamble=Vec::new();
            while !preamble.ends_with(b"\r\n\r\n") {preamble.push(socket.read_u8().await.unwrap());}
            let size=socket.read_u32_le().await.unwrap() as usize;
            assert!(size >= 4);
            let mut bytes=vec![0;size];bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            socket.read_exact(&mut bytes[4..]).await.unwrap();
            bytes
        }).await.unwrap();
        let (auth,_,_)=SocketCrypto::open_authen_frame(&bytes,[0x42;32],|_|Some([0x61;32])).unwrap();
        let auth=unpack_chat_element_frame(&auth,SOCKET_KEY_DATA).unwrap();
        let crypto=SocketCrypto::new("ks_test_00000001",&STANDARD.encode([0x61;32])).unwrap();
        let ack=pack_chat_element_frame(b"",100,3,3,1,5,auth.seq_id,0,0,0,0,0,CHAT_ELEMENT_VERSION,SOCKET_KEY_DATA);
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        socket.write_all(&crypto.seal_data_frame(&ack).unwrap()).await.unwrap();
        let frame=loop {
            let size=tokio::time::timeout(std::time::Duration::from_secs(30),socket.read_u32_le()).await.unwrap().unwrap() as usize;
            assert!(size >= 4);
            let mut bytes=vec![0;size];bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            tokio::time::timeout(std::time::Duration::from_secs(10),socket.read_exact(&mut bytes[4..])).await.unwrap().unwrap();
            let frame=unpack_chat_element_frame(&crypto.open_data_frame(&bytes).unwrap(),SOCKET_KEY_DATA).unwrap();
            if matches!(frame.cmd, 2 | 121 | 122 | 224) {continue;}
            break frame;
        };
        assert_eq!((frame.cmd,frame.sub_cmd,frame.msg_type,frame.des_id),(113,41,2,42));
        assert_eq!(&frame.decoded_body_data[..3],&[41,0,2]);
        let ack=pack_chat_element_frame(b"",100,3,4,113,41,frame.seq_id,0,0,0,789,0,CHAT_ELEMENT_VERSION,SOCKET_KEY_DATA);
        socket.write_all(&crypto.seal_data_frame(&ack).unwrap()).await.unwrap();
        // Keep connection alive until test cancels; no second chat command is permitted.
        // Initial offline requests (121/224) can race with send; they are not resends.
        let end=tokio::time::Instant::now()+std::time::Duration::from_millis(300);
        loop {
            let Ok(size)=tokio::time::timeout_at(end,socket.read_u32_le()).await else {break;};
            let size=size.unwrap() as usize;
            assert!(size >= 4);
            let mut bytes=vec![0;size];bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            tokio::time::timeout(std::time::Duration::from_secs(10),socket.read_exact(&mut bytes[4..])).await.unwrap().unwrap();
            let extra=unpack_chat_element_frame(&crypto.open_data_frame(&bytes).unwrap(),SOCKET_KEY_DATA).unwrap();
            assert!(matches!(extra.cmd, 2 | 121 | 122 | 224), "unexpected repeated send: {}", extra.cmd);
        }
    });
    let app=router(cfg);
    let cookie=login_ok(&app).await;
    let (status,_,sent)=send(&app,"POST","/api/thread/42/send",&cookie,r#"{"message":"Xin chào","type":"user"}"#).await;
    assert_eq!(status,200,"{sent}");assert_eq!(sent["delivery"],"accepted");
    // Empty msgType=4 ACK carries no server ID; await echo for that ID.
    assert_eq!(sent["data"]["msgId"],"");
    let history=send(&app,"GET","/api/thread/42/history?type=user",&cookie,"").await;
    assert_eq!(history.0,200);assert_eq!(history.2["messages"][0]["text"],"Xin chào");
    assert_eq!(history.2["messages"].as_array().unwrap().len(),1);
    tokio::time::timeout(std::time::Duration::from_secs(30),peer).await.unwrap().unwrap();
    send(&app,"POST","/api/mobile/logout",&cookie,"{}").await;
}

#[tokio::test]
async fn mobile_local_routes_work_without_pc_session() {
    let root = Fixture::new();
    write_private_atomic(&root.0.join("accounts.json"), br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#).unwrap();
    let mobile = super::mobile_timeline_tests::sample_mobile_session(100);
    crate::mobile::session::MobileSessionStore::new(&root.0)
        .save(&crate::mobile::session::MobileStateFile { device: None, session: Some(mobile), updated_at_ms: 1 })
        .unwrap();
    let store = crate::store::Store::open(&root.0, "100").unwrap();
    store.record("user", "42", &json!({
        "id": "456", "client_id": "123", "sender_id": "42", "text": "hello local",
        "time": 1730538722, "kind": "text", "direction": "in",
        "raw": {"msgId": "456", "cliMsgId": "123", "uidFrom": "42"}
    })).unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for path in [
        "/api/webhooks",
        "/api/retention",
        "/api/settings/theme_sync",
        "/api/settings/devices",
        "/api/reaction/list?thread_id=42",
        "/api/thread/42/export?format=json",
        "/api/history/search?q=hello",
        "/api/conversations",
    ] {
        let (code, _, body) = send(&app, "GET", path, &cookie, "").await;
        assert_eq!(code, 200, "{path} -> {body}");
    }
    assert_eq!(send(&app, "POST", "/api/settings/theme_sync", &cookie, r#"{"enabled":true}"#).await.0, 200);
    assert_eq!(send(&app, "POST", "/api/retention/preview", &cookie, "{}").await.0, 200);
    assert_eq!(send(&app, "POST", "/api/backup/run", &cookie, "{}").await.0, 200);
}

#[tokio::test]
async fn mobile_group_send_signals_reactions_and_pc_isolation() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use crate::mobile::{constants::*, crypto::*};

    let root = Fixture::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut session = super::mobile_timeline_tests::sample_mobile_session(100);
    session.key_set_id = Some("ks_test_00000001".into());
    session.key_set_value = Some(STANDARD.encode([0x61_u8; 32]));
    session.socket_servers = vec![crate::mobile::session::SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: addr.port(),
        key: 5,
        pub_key: STANDARD.encode(crate::mobile::x25519::x25519_public_key([0x42_u8; 32])),
        tag_name: String::new(),
        aes_key: String::new(),
    }];
    write_private_atomic(&root.0.join("accounts.json"), br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#).unwrap();
    crate::mobile::session::MobileSessionStore::new(&root.0)
        .save(&crate::mobile::session::MobileStateFile { device: None, session: Some(session), updated_at_ms: 1 })
        .unwrap();
    let store = crate::store::Store::open(&root.0, "100").unwrap();
    store.record("group", "88", &json!({
        "id": "9001", "client_id": "8001", "sender_id": "55", "text": "tin nhom",
        "time": 1730538722, "kind": "text", "direction": "in",
        "raw": {"msgId": "9001", "cliMsgId": "8001", "uidFrom": "55", "idTo": "88", "msgType": "webchat", "ts": 1730538722000_i64}
    })).unwrap();

    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let peer = tokio::spawn(async move {
        let crypto = SocketCrypto::new("ks_test_00000001", &STANDARD.encode([0x61_u8; 32])).unwrap();
        let mut seen_cmds = Vec::new();
        'accept: loop {
            let (mut socket, _) = tokio::select! {
                _ = &mut stop_rx => break,
                res = tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept()) => match res {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(_)) | Err(_) => break,
                },
            };
            let Ok(Some(bytes)) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                let mut preamble = Vec::new();
                while !preamble.ends_with(b"\r\n\r\n") {
                    let Ok(b) = socket.read_u8().await else { return None; };
                    preamble.push(b);
                }
                let Ok(size) = socket.read_u32_le().await else { return None; };
                let size = size as usize;
                if size < 4 { return None; }
                let mut bytes = vec![0_u8; size];
                bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
                if socket.read_exact(&mut bytes[4..]).await.is_err() { return None; }
                Some(bytes)
            }).await else { continue 'accept; };
            let (auth, _, _) = SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32])).unwrap();
            let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
            let auth_ack = pack_chat_element_frame(b"", 100, 3, 3, 1, 5, auth.seq_id, 0, 0, 0, 0, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
            if socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.is_err() { continue 'accept; }
            if socket.write_all(&crypto.seal_data_frame(&auth_ack).unwrap()).await.is_err() { continue 'accept; }

            loop {
                let sz = tokio::select! {
                    _ = &mut stop_rx => break 'accept,
                    res = tokio::time::timeout(std::time::Duration::from_secs(10), socket.read_u32_le()) => match res {
                        Ok(Ok(sz)) => sz as usize,
                        Ok(Err(_)) => continue 'accept,
                        Err(_) => break 'accept,
                    },
                };
                if sz < 4 { continue 'accept; }
                let mut buf = vec![0_u8; sz];
                buf[..4].copy_from_slice(&(sz as u32).to_le_bytes());
                let Ok(Ok(_)) = tokio::time::timeout(std::time::Duration::from_secs(5), socket.read_exact(&mut buf[4..])).await else { continue 'accept; };
                let frame = unpack_chat_element_frame(&crypto.open_data_frame(&buf).unwrap(), SOCKET_KEY_DATA).unwrap();
                seen_cmds.push((frame.cmd, frame.sub_cmd, frame.des_type));
                match frame.cmd {
                    121 | 224 => {}
                    201 | 207 | 1785 | 113 => {
                        let ack = pack_chat_element_frame(b"", 100, 3, 4, frame.cmd, frame.sub_cmd, frame.seq_id, 0, 0, 0, 9901, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
                        if socket.write_all(&crypto.seal_data_frame(&ack).unwrap()).await.is_err() { continue 'accept; }
                    }
                    204 => {
                        // Send empty receipt first (must be ignored by send_binary_json_command), then JSON error_code: 0.
                        let empty = pack_chat_element_frame(b"", 100, 3, 4, 204, 2, frame.seq_id, 0, 0, 0, 0, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
                        if socket.write_all(&crypto.seal_data_frame(&empty).unwrap()).await.is_err() { continue 'accept; }
                        let ok = pack_chat_element_frame(br#"{"error_code":0}"#, 100, 3, 3, 204, 2, frame.seq_id, 0, 0, 0, 0, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
                        if socket.write_all(&crypto.seal_data_frame(&ok).unwrap()).await.is_err() { continue 'accept; }
                    }
                    205 => {
                        let ok = pack_chat_element_frame(br#"{"error_code":0,"data":{"action":1}}"#, 100, 3, 3, 205, 3, frame.seq_id, 0, 0, 0, 0, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
                        if socket.write_all(&crypto.seal_data_frame(&ok).unwrap()).await.is_err() { continue 'accept; }
                    }
                    _ => {}
                }
                if seen_cmds.iter().any(|(c, _, _)| *c == 113) {
                    let _ = socket.flush().await;
                    break 'accept;
                }
            }
        }
        seen_cmds
    });

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let gsend = send(&app, "POST", "/api/thread/88/send", &cookie, r#"{"message":"@An chao","type":"group","mentions":[{"uid":"55","pos":0,"len":3}]}"#).await;
    assert_eq!(gsend.0, 200, "{:?}", gsend.2);

    let seen_res = send(&app, "POST", "/api/thread/88/seen", &cookie, r#"{"type":"group"}"#).await;
    assert_eq!(seen_res.0, 200, "{:?}", seen_res.2);

    let typ_res = send(&app, "POST", "/api/svc/send_typing_event", &cookie, r#"{"thread_id":"88","type":"group"}"#).await;
    assert_eq!(typ_res.0, 200, "{:?}", typ_res.2);

    let undo_res = send(&app, "POST", "/api/svc/undo_message", &cookie, r#"{"thread_id":"88","type":"group","msg_id":"9001","cli_msg_id":"8001"}"#).await;
    assert_eq!(undo_res.0, 200, "{:?}", undo_res.2);

    let del_res = send(&app, "POST", "/api/svc/delete_message", &cookie, r#"{"thread_id":"88","type":"group","msg_id":"9001","cli_msg_id":"8001","only_me":true}"#).await;
    assert_eq!(del_res.0, 200, "{:?}", del_res.2);

    let react_res = send(&app, "POST", "/api/svc/add_reaction", &cookie, r#"{"thread_id":"88","type":"group","msg_id":"9001","cli_msg_id":"8001","icon":"heart"}"#).await;
    assert_eq!(react_res.0, 200, "{:?}", react_res.2);
    let rlist = send(&app, "GET", "/api/reaction/list?thread_type=group&thread_id=88", &cookie, "").await;
    assert_eq!(rlist.0, 200);
    assert_eq!(rlist.2["reactions"]["9001"]["100"], "/-heart");

    let stk_res = send(&app, "POST", "/api/svc/send_sticker", &cookie, r#"{"thread_id":"42","type":"user","sticker_id":101,"cate_id":12}"#).await;
    assert_eq!(stk_res.0, 200, "{:?}", stk_res.2);

    assert_eq!(send(&app, "POST", "/api/svc/change_account_avatar", &cookie, r#"{"avatar":"a"}"#).await.0, 501);

    let cmds = tokio::time::timeout(std::time::Duration::from_secs(10), peer).await.unwrap().unwrap();
    assert!(cmds.iter().any(|&(c, s, dt)| c == 207 && s == 1 && dt == 4), "{cmds:?}");
    assert!(cmds.iter().any(|&(c, s, _)| c == 202 && s == 3), "{cmds:?}");
    assert!(cmds.iter().any(|&(c, s, _)| c == 206 && s == 1), "{cmds:?}");
    assert!(cmds.iter().any(|&(c, s, dt)| c == 204 && s == 2 && dt == 4), "{cmds:?}");
    assert!(cmds.iter().any(|&(c, s, _)| c == 205 && s == 3), "{cmds:?}");
    assert!(cmds.iter().any(|&(c, s, dt)| c == 1785 && s == 55 && dt == 4), "{cmds:?}");
    assert!(cmds.iter().any(|&(c, s, dt)| c == 113 && s == 36 && dt == 3), "{cmds:?}");

    send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    drop(stop_tx);
}

#[tokio::test]
async fn mobile_status_reflects_phone_path_webhooks_and_omits_pc_notice() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use crate::mobile::{constants::*, crypto::*};

    let root = Fixture::new();
    crate::zalo::health::AccountHealth::open(&root.0)
        .record("session_end", crate::zalo::health::REASON_SESSION_REJECTED);

    let delivered: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let delivered_sink = delivered.clone();
    let sink = crate::test_support::FakeZalo::spawn(axum::Router::new().route(
        "/hook",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let delivered_sink = delivered_sink.clone();
            async move {
                delivered_sink.lock().unwrap().push(body);
                axum::Json(json!({"ok": true}))
            }
        }),
    ))
    .await;
    let _ = crate::webhooks::Webhooks::open(
        &root.0,
        &json!({"message_webhook_url": format!("http://{}/hook", sink.addr)}),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut session = super::mobile_timeline_tests::sample_mobile_session(100);
    session.login_phone = Some("0900000099".into());
    session.key_set_id = Some("ks_test_00000001".into());
    session.key_set_value = Some(STANDARD.encode([0x61_u8; 32]));
    session.socket_servers = vec![crate::mobile::session::SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: addr.port(),
        key: 5,
        pub_key: STANDARD.encode(crate::mobile::x25519::x25519_public_key([0x42_u8; 32])),
        tag_name: String::new(),
        aes_key: String::new(),
    }];
    write_private_atomic(
        &root.0.join("accounts.json"),
        br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#,
    )
    .unwrap();
    crate::mobile::session::MobileSessionStore::new(&root.0)
        .save(&crate::mobile::session::MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1,
        })
        .unwrap();

    let done_notify = Arc::new(tokio::sync::Notify::new());
    let done_peer = done_notify.clone();
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut preamble = Vec::new();
        while !preamble.ends_with(b"\r\n\r\n") {
            preamble.push(socket.read_u8().await.unwrap());
        }
        let size = socket.read_u32_le().await.unwrap() as usize;
        let mut bytes = vec![0_u8; size];
        bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
        socket.read_exact(&mut bytes[4..]).await.unwrap();
        let (auth, _, _) =
            SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32])).unwrap();
        let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
        let crypto =
            SocketCrypto::new("ks_test_00000001", &STANDARD.encode([0x61_u8; 32])).unwrap();
        let ack = pack_chat_element_frame(
            b"",
            100,
            3,
            3,
            1,
            5,
            auth.seq_id,
            0,
            0,
            0,
            0,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        socket
            .write_all(&crypto.seal_data_frame(&ack).unwrap())
            .await
            .unwrap();

        let mut seen_121 = false;
        let mut seen_224 = false;
        while !(seen_121 && seen_224) {
            let sz = socket.read_u32_le().await.unwrap() as usize;
            let mut buf = vec![0_u8; sz];
            buf[..4].copy_from_slice(&(sz as u32).to_le_bytes());
            socket.read_exact(&mut buf[4..]).await.unwrap();
            let frame =
                unpack_chat_element_frame(&crypto.open_data_frame(&buf).unwrap(), SOCKET_KEY_DATA)
                    .unwrap();
            if frame.cmd == 121 {
                seen_121 = true;
                let empty_121 = pack_chat_element_frame(
                    br#"{"more":0,"msgs":[]}"#,
                    100,
                    3,
                    3,
                    121,
                    1,
                    frame.seq_id,
                    0,
                    100,
                    3,
                    0,
                    0,
                    CHAT_ELEMENT_VERSION,
                    SOCKET_KEY_DATA,
                );
                socket
                    .write_all(&crypto.seal_data_frame(&empty_121).unwrap())
                    .await
                    .unwrap();
            } else if frame.cmd == 224 {
                seen_224 = true;
                let empty_224 = pack_chat_element_frame(
                    br#"{"more":0,"groupMsgs":[]}"#,
                    100,
                    3,
                    3,
                    224,
                    1,
                    frame.seq_id,
                    0,
                    100,
                    3,
                    0,
                    0,
                    CHAT_ELEMENT_VERSION,
                    SOCKET_KEY_DATA,
                );
                socket
                    .write_all(&crypto.seal_data_frame(&empty_224).unwrap())
                    .await
                    .unwrap();
            }
        }

        let live_body = br#"{"id":456,"cliMsgId":123,"fromU":42,"to":100,"ts":1730538722000,"msgType":"webchat","msg":"Alo mobile status"}"#;
        let live = pack_chat_element_frame(
            live_body,
            42,
            3,
            3,
            101,
            0,
            10,
            1,
            100,
            3,
            456,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        socket
            .write_all(&crypto.seal_data_frame(&live).unwrap())
            .await
            .unwrap();

        loop {
            let sz = socket.read_u32_le().await.unwrap() as usize;
            let mut buf = vec![0_u8; sz];
            buf[..4].copy_from_slice(&(sz as u32).to_le_bytes());
            socket.read_exact(&mut buf[4..]).await.unwrap();
            let frame =
                unpack_chat_element_frame(&crypto.open_data_frame(&buf).unwrap(), SOCKET_KEY_DATA)
                    .unwrap();
            if frame.cmd == 102 && frame.sub_cmd == 3 {
                break;
            }
        }

        loop {
            tokio::select! {
                _ = done_peer.notified() => break,
                res = socket.read_u32_le() => {
                    let Ok(sz) = res else { break; };
                    if sz < 4 { break; }
                    let mut buf = vec![0_u8; sz as usize];
                    buf[..4].copy_from_slice(&sz.to_le_bytes());
                    if socket.read_exact(&mut buf[4..]).await.is_err() { break; }
                }
            }
        }
    });

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let status = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let has_hook = !delivered.lock().unwrap().is_empty();
            let (code, _, body) = send(&app, "GET", "/api/status", &cookie, "").await;
            assert_eq!(code, 200);
            if has_hook
                && body["sessions"]["phone"]["connected"] == true
                && body["health"]["webhook_delivered"].as_u64().unwrap_or(0) >= 1
                && body["health"]["chat_frames_ingested"].as_u64().unwrap_or(0) >= 1
            {
                break body;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    assert_eq!(status["login"], true, "{status}");
    assert_eq!(status["uid"], "100");
    assert_eq!(status["phonenum"], "0900000099");
    assert_eq!(status["client"], "mobile");
    assert_eq!(status["session_mode"], "mobile");
    assert_eq!(status["sync"], "running");
    assert_eq!(status["sync_error"], "");
    assert_eq!(status["ctrl"], "running");
    assert_eq!(status["ws"]["state"], "connected");
    assert_eq!(status["ws"]["active"], true);
    assert!(status["ws"]["events_total"].as_u64().unwrap() >= 1, "{status}");
    assert!(status["ws"]["last_event_ago"].is_u64(), "{status}");
    assert_eq!(status["health"]["session_type"], "mobile");
    assert_eq!(status["health"]["receive_valid"], true);
    assert!(status["health"]["webhook_delivered"].as_u64().unwrap() >= 1, "{status}");
    assert!(status["health"]["chat_frames_received"].as_u64().unwrap() >= 1, "{status}");
    assert!(status["health"]["chat_frames_ingested"].as_u64().unwrap() >= 1, "{status}");
    assert!(status["health"]["offline_pages_pulled"].as_u64().unwrap() >= 2, "{status}");
    assert_eq!(status["keepalive"]["state"], "connected");
    assert_eq!(status["keepalive"]["opened"], 1);
    assert!(status.get("session_notice").is_none(), "{status}");
    assert!(status.get("business_categories").is_none(), "{status}");
    assert_eq!(status["send2me_id"], DEFAULT_SEND_TO_ME_ID.to_string());
    assert_eq!(status["sessions"]["pc_web"]["logged_in"], false);
    assert_eq!(status["sessions"]["pc_web"]["session_end_notice"], "");
    assert_eq!(status.as_object().unwrap().len(), 22, "{status}");

    let (acode, _, accounts) = send(&app, "GET", "/api/accounts", &cookie, "").await;
    assert_eq!(acode, 200);
    assert_eq!(accounts["accounts"][0]["uid"], "100");
    assert_eq!(accounts["accounts"][0]["mode"], "mobile");
    assert_eq!(accounts["accounts"][0]["mobile"]["connected"], true);
    assert_eq!(accounts["accounts"][0]["login"], true);
    assert_eq!(accounts["accounts"][0]["session_ok"], true);
    assert_eq!(accounts["accounts"][0]["session_kind"], "mobile");
    assert_eq!(accounts["accounts"][0]["client"], "mobile");

    done_notify.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), peer)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn pc_status_remains_unchanged_with_session_rejected_notice() {
    let root = Fixture::new();
    crate::zalo::health::AccountHealth::open(&root.0)
        .record("session_end", crate::zalo::health::REASON_SESSION_REJECTED);
    write_private_atomic(
        &root.0.join("accounts.json"),
        br#"{"root_uid":"200","modes":{"200":"pc"}}"#,
    )
    .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    let (code, _, status) = send(&app, "GET", "/api/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(status["login"], false, "{status}");
    assert_eq!(status["sync"], "auth_failed");
    assert_eq!(status["sync_error"], "session_rejected");
    assert_eq!(status["ctrl"], "auth_failed");
    assert_eq!(status["keepalive"]["state"], "expired");
    assert_eq!(status["health"]["session_type"], "pc_web");
    assert_eq!(status["health"]["receive_valid"], false);
    assert!(status["session_notice"].as_str().unwrap().contains("Phiên PC"), "{status}");
}

#[tokio::test]
async fn mobile_history_sync_routes_return_not_applicable_with_reason() {
    assert!(super::account_mode::mobile_not_applicable_reason("/api/history-sync/status").is_some());
    assert!(super::account_mode::mobile_not_applicable_reason("history_sync").is_some());

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("accounts.json"),
        br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#,
    )
    .unwrap();
    let mobile = super::mobile_timeline_tests::sample_mobile_session(100);
    crate::mobile::session::MobileSessionStore::new(&root.0)
        .save(&crate::mobile::session::MobileStateFile {
            device: None,
            session: Some(mobile),
            updated_at_ms: 1,
        })
        .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (method, path, body) in [
        ("GET", "/api/history-sync/status", ""),
        ("POST", "/api/history-sync/start", "{}"),
        ("POST", "/api/history-sync/cancel", "{}"),
        ("POST", "/api/history-sync/retry", "{}"),
        ("POST", "/api/history-sync/import", "{}"),
    ] {
        let (code, _, resp) = send(&app, method, path, &cookie, body).await;
        assert_eq!(code, 501, "{method} {path} -> {resp}");
        assert_eq!(resp["error"], "khong_ap_dung_dien_thoai", "{method} {path}");
        assert_eq!(resp["action"], path, "{method} {path}");
        let msg = resp["message"].as_str().unwrap_or("");
        assert!(!msg.is_empty(), "{method} {path} empty message: {resp}");
    }

    send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
}

#[test]
fn mobile_route_gate_invariant_covers_all_rest_routes() {
    fn replace_path_params(template: &str) -> String {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            if let Some(end) = rest[start..].find('}') {
                out.push_str("123");
                rest = &rest[start + end + 1..];
            } else {
                out.push_str(rest);
                rest = "";
                break;
            }
        }
        out.push_str(rest);
        out
    }

    const REST_MOBILE_ACTIONS: &[&str] = &[
        "call",
        "timeline",
        "mobile",
        "send_text_1to1",
        "send_media",
        "send_voice",
        "send_link",
        "send_contact",
        "send_location",
        "voice2text",
        "contacts",
        "contacts_profiles",
        "receive_media",
        "sync_retry",
    ];

    // Chỉ lấy phần mã sản xuất trước `pub(crate) mod tests` (đầu `rest.rs` cũng có `#[cfg(test)] mod ...`).
    let rest_src = include_str!("../rest.rs")
        .split("pub(crate) mod tests")
        .next()
        .unwrap();
    let mut routes: Vec<&str> = Vec::new();
    for part in rest_src.split(".route(").skip(1) {
        let trimmed = part.trim_start();
        if let Some(after_quote) = trimmed.strip_prefix('"') {
            if let Some(end) = after_quote.find('"') {
                let path = &after_quote[..end];
                if path.starts_with("/api/") {
                    routes.push(path);
                }
            }
        }
    }

    assert!(routes.len() >= 160, "expected >= 160 routes, got {}", routes.len());
    for expected in [
        "/api/svc/catalog",
        "/api/svc/status",
        "/api/svc/status/trace",
        "/api/stickers/search",
        "/api/feed",
        "/api/group/{id}/polls",
        "/api/thread/{id}/sendlink",
        "/api/qr/new",
        "/api/history-sync/status",
    ] {
        assert!(routes.contains(&expected), "missing route {expected}");
    }

    for template in routes {
        if template == "/api/svc/{action}" {
            for action in include_str!("svc_actions.txt").split_whitespace() {
                let svc_path = format!("/api/svc/{action}");
                assert_eq!(
                    super::account_registry::gate_action(&svc_path, false),
                    Some(action),
                    "gate_action mismatch for {svc_path}"
                );
                if super::account_mode::supports(crate::accounts::SessionMode::Mobile, action) {
                    assert!(
                        super::svc::has_mobile_handler(action),
                        "svc action {action} is mobile-supported without mobile handler"
                    );
                }
            }
        } else {
            let mut samples = vec![replace_path_params(template)];
            if template == "/api/auto-delete/{action}" {
                samples.push("/api/auto-delete/hen".to_owned());
                samples.push("/api/auto-delete/huy".to_owned());
            }
            for sample in samples {
                let gated = super::account_registry::gate_action(&sample, false);
                if let Some(action) = gated {
                    assert!(
                        !action.starts_with("/api/") || action.starts_with("/api/history-sync/"),
                        "route {template} ({sample}) gated to raw path {action}"
                    );
                    let supported = super::account_mode::supports(crate::accounts::SessionMode::Mobile, action);
                    let not_app = super::account_mode::mobile_not_applicable_reason(action).is_some();
                    assert!(
                        supported || not_app,
                        "route {template} -> action {action} falls into generic unsupported branch"
                    );
                    if supported {
                        assert!(
                            super::svc::has_mobile_handler(action) || REST_MOBILE_ACTIONS.contains(&action),
                            "route {template} -> supported action {action} has no mobile handler"
                        );
                    }
                }
            }
        }
    }

    assert_eq!(super::account_registry::gate_action("/api/svc/catalog", false), None);
    assert_eq!(super::account_registry::gate_action("/api/svc/status", false), None);
    assert_eq!(super::account_registry::gate_action("/api/svc/status/trace", false), None);
}

#[tokio::test]
async fn mobile_svc_meta_routes_return_200() {
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br#"{"uid":"100","client":"pc","zpw_sek":"fake"}"#,
    )
    .unwrap();
    let mut metadata = crate::accounts::Accounts::open(&root.0, None);
    metadata.set_mode("100", crate::accounts::SessionMode::Mobile).unwrap();
    let mobile = super::mobile_timeline_tests::sample_mobile_session(100);
    crate::mobile::session::MobileSessionStore::new(&root.0)
        .save(&crate::mobile::session::MobileStateFile {
            device: None,
            session: Some(mobile),
            updated_at_ms: 1,
        })
        .unwrap();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    for path in ["/api/svc/catalog", "/api/svc/status", "/api/svc/status/trace"] {
        let (code, _, _) = send(&app, "GET", path, &cookie, "").await;
        assert_eq!(code, 200, "{path}");
    }
}

#[tokio::test]
async fn mobile_qr_and_history_sync_routes_return_not_applicable_with_reason() {
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br#"{"uid":"100","client":"pc","zpw_sek":"fake"}"#,
    )
    .unwrap();
    let mut metadata = crate::accounts::Accounts::open(&root.0, None);
    metadata.set_mode("100", crate::accounts::SessionMode::Mobile).unwrap();
    let mobile = super::mobile_timeline_tests::sample_mobile_session(100);
    crate::mobile::session::MobileSessionStore::new(&root.0)
        .save(&crate::mobile::session::MobileStateFile {
            device: None,
            session: Some(mobile),
            updated_at_ms: 1,
        })
        .unwrap();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (method, path, body) in [
        ("POST", "/api/qr/new", "{}"),
        ("GET", "/api/qr/status", ""),
    ] {
        let (code, _, resp) = send(&app, method, path, &cookie, body).await;
        assert_eq!(code, 501, "{method} {path}");
        assert_eq!(resp["error"], "khong_ap_dung_dien_thoai", "{method} {path}");
        assert_eq!(resp["action"], "qr_login", "{method} {path}");
        assert!(
            !resp["message"].as_str().unwrap_or("").is_empty(),
            "{method} {path} expected non-empty message"
        );
    }

    for (method, path, body) in [
        ("GET", "/api/history-sync/status", ""),
        ("POST", "/api/history-sync/start", "{}"),
        ("POST", "/api/history-sync/cancel", "{}"),
        ("POST", "/api/history-sync/retry", "{}"),
        ("POST", "/api/history-sync/import", "{}"),
    ] {
        let (code, _, resp) = send(&app, method, path, &cookie, body).await;
        assert_eq!(code, 501, "{method} {path}");
        assert_eq!(resp["error"], "khong_ap_dung_dien_thoai", "{method} {path}");
        assert_eq!(resp["action"], path, "{method} {path}");
        assert!(
            !resp["message"].as_str().unwrap_or("").is_empty(),
            "{method} {path} expected non-empty message"
        );
    }
}

#[tokio::test]
async fn accounts_list_reports_mode_aware_login_for_mobile_active_expired_and_pc() {
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br#"{"uid":"100","zpw_sek":"fake-cookie-100","client":"pc"}"#,
    )
    .unwrap();
    let mut accounts = crate::accounts::Accounts::open(&root.0, None);
    accounts.remember_root("100").unwrap();
    accounts.set_mode("100", crate::accounts::SessionMode::Pc).unwrap();

    let dir_200 = accounts.prepare_additional("200").unwrap();
    accounts.set_mode("200", crate::accounts::SessionMode::Mobile).unwrap();
    accounts.set_mobile_uid("200", 200).unwrap();
    accounts.set_label("200", "mob-ok").unwrap();
    let mut mob_200 = super::mobile_timeline_tests::sample_mobile_session(200);
    mob_200.login_phone = Some("0900000200".into());
    crate::mobile::session::MobileSessionStore::new(&dir_200)
        .save(&crate::mobile::session::MobileStateFile {
            device: None,
            session: Some(mob_200),
            updated_at_ms: 1,
        })
        .unwrap();

    let dir_300 = accounts.prepare_additional("300").unwrap();
    accounts.set_mode("300", crate::accounts::SessionMode::Mobile).unwrap();
    accounts.set_mobile_uid("300", 300).unwrap();
    accounts.set_label("300", "mob-exp").unwrap();
    let mut mob_300 = super::mobile_timeline_tests::sample_mobile_session(300);
    mob_300.expired_code = Some(102_i32);
    crate::mobile::session::MobileSessionStore::new(&dir_300)
        .save(&crate::mobile::session::MobileStateFile {
            device: None,
            session: Some(mob_300),
            updated_at_ms: 1,
        })
        .unwrap();

    accounts.prepare_additional("400").unwrap();
    accounts.set_mode("400", crate::accounts::SessionMode::Pc).unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, listed) = send(&app, "GET", "/api/accounts", &cookie, "").await;
    assert_eq!(code, 200);
    let items = listed["accounts"].as_array().unwrap();
    assert_eq!(items.len(), 4);

    let a100 = items.iter().find(|a| a["uid"] == "100").unwrap();
    assert_eq!(a100["login"], true);
    assert_eq!(a100["session_ok"], true);
    assert_eq!(a100["session_kind"], "pc");
    assert_eq!(a100["client"], "pc");

    let a200 = items.iter().find(|a| a["uid"] == "200").unwrap();
    assert_eq!(a200["login"], true);
    assert_eq!(a200["session_ok"], true);
    assert_eq!(a200["session_kind"], "mobile");
    assert_eq!(a200["client"], "mobile");
    assert_eq!(a200["phonenum"], "0900000200");

    let a300 = items.iter().find(|a| a["uid"] == "300").unwrap();
    assert_eq!(a300["login"], false);
    assert_eq!(a300["session_ok"], false);
    assert_eq!(a300["session_kind"], "mobile");
    assert!(a300.get("client").is_none());

    let a400 = items.iter().find(|a| a["uid"] == "400").unwrap();
    assert_eq!(a400["login"], false);
    assert_eq!(a400["session_ok"], false);
    assert_eq!(a400["session_kind"], "pc");
    assert!(a400.get("client").is_none());

    let (dcode, _, diag) = send(&app, "GET", "/api/diagnostics?account=200", &cookie, "").await;
    assert_eq!(dcode, 200);
    assert!(diag["text"].as_str().unwrap().contains("đã đăng nhập máy chủ: true"));

    let (scode, _, svc_st) = send(&app, "GET", "/api/svc/status?account=200", &cookie, "").await;
    assert_eq!(scode, 200);
    assert_eq!(svc_st["da_dang_nhap_zalo"], true);
    let rows = svc_st["tai_khoan"].as_array().unwrap();
    let row_200 = rows.iter().find(|r| r["nhan"] == "mob-ok").unwrap();
    assert_eq!(row_200["da_dang_nhap"], true);
    assert_eq!(row_200["may_chu"], "mobile");
    let row_300 = rows.iter().find(|r| r["nhan"] == "mob-exp").unwrap();
    assert_eq!(row_300["da_dang_nhap"], false);
    assert_eq!(row_300["may_chu"], "");
}

#[tokio::test]
async fn mobile_default_account_allows_qr_add_new_and_status_while_blocking_non_add_qr() {
    let (tx, rx) = tokio::sync::watch::channel(false);
    let fake = crate::test_support::FakeZalo::spawn(axum::Router::new().fallback(move || {
        let mut rx = rx.clone();
        async move {
            let _ = rx.wait_for(|v| *v).await;
            axum::http::StatusCode::BAD_GATEWAY
        }
    }))
    .await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("accounts.json"),
        br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#,
    )
    .unwrap();
    let mobile = super::mobile_timeline_tests::sample_mobile_session(100);
    crate::mobile::session::MobileSessionStore::new(&root.0)
        .save(&crate::mobile::session::MobileStateFile {
            device: None,
            session: Some(mobile),
            updated_at_ms: 1,
        })
        .unwrap();

    let app = super::router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        crate::zalo::http::ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let (code_new_idle, _, err_new_idle) = send(&app, "POST", "/api/qr/new", &cookie, "{}").await;
    assert_eq!(code_new_idle, 501);
    assert_eq!(err_new_idle["error"], "khong_ap_dung_dien_thoai");

    let (code_st_idle, _, err_st_idle) = send(&app, "GET", "/api/qr/status", &cookie, "").await;
    assert_eq!(code_st_idle, 501);
    assert_eq!(err_st_idle["error"], "khong_ap_dung_dien_thoai");

    let (code_add_new, _, ok_add_new) = send(
        &app,
        "POST",
        "/api/qr/new",
        &cookie,
        r##"{"client":"web","add":true}"##,
    )
    .await;
    assert_eq!(code_add_new, 200);
    assert_eq!(ok_add_new, json!({"ok": true}));

    let (code_add_st, _, st_no_q) = send(&app, "GET", "/api/qr/status", &cookie, "").await;
    assert_eq!(code_add_st, 200);
    assert_eq!(st_no_q["state"], "waiting");

    let (code_add_q, _, st_with_q) = send(&app, "GET", "/api/qr/status?add=1", &cookie, "").await;
    assert_eq!(code_add_q, 200);
    assert_eq!(st_with_q["state"], "waiting");

    let _ = tx.send(true);
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let (code, _, body) = send(&app, "GET", "/api/qr/status?add=1", &cookie, "").await;
            assert_eq!(code, 200);
            if body["state"] == "error" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let (code_after_end, _, err_after_end) = send(&app, "GET", "/api/qr/status", &cookie, "").await;
    assert_eq!(code_after_end, 501);
    assert_eq!(err_after_end["error"], "khong_ap_dung_dien_thoai");
}
