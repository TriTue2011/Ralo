use serde_json::{Value, json};
use crate::{storage::write_private_atomic, test_support::Fixture, store::Store, zalo::cursor::{Channel, Cursor, CursorStore}};
use super::{router, tests::{login_ok, send}};

#[tokio::test]
async fn legacy_data_directory_restores_messages_cursor_devices_without_migration() {
    let root=Fixture::new();
    let session=br#"{"uid":"legacy-one","client":"pc","zpw_sek":"fake-legacy-cookie"}"#;
    write_private_atomic(&root.0.join("session.json"),session).unwrap();
    {
        let store=Store::open(&root.0,"legacy-one").unwrap();
        store.record("user","old-peer",&json!({"id":"old-message","sender_id":"old-peer","text":"synthetic old history","time":1700000000})).unwrap();
    }
    CursorStore::open(&root.0).save(Channel::Msg,"legacy-one",&Cursor::from_value(&json!({"lastActionId":"41"}))).unwrap();
    let cursor=std::fs::read(root.0.join("sync_cursor.json")).unwrap();
    crate::calls::devices::Devices::open(&root.0).update("pc",&json!({"mic_url":"test"})).unwrap();
    let app=router(root.config(&[("ZALO_PC_WS","0")]).unwrap());
    let cookie=login_ok(&app).await;
    let listed=send(&app,"GET","/api/accounts",&cookie,"").await.2;
    assert_eq!(listed["default"],"legacy-one");assert_eq!(listed["accounts"].as_array().unwrap().len(),1);
    let history=send(&app,"GET","/api/thread/old-peer/history",&cookie,"").await.2;
    assert_eq!(history["returned"],1);assert_eq!(history["messages"][0]["text"],"synthetic old history");
    assert_eq!(send(&app,"GET","/api/settings/devices",&cookie,"").await.2["devices"]["mic_url"],"test");
    assert_eq!(std::fs::read(root.0.join("session.json")).unwrap(),session);
    assert_eq!(std::fs::read(root.0.join("sync_cursor.json")).unwrap(),cursor);
    assert!(!root.0.join("accounts").exists());
    assert!(!std::fs::read_dir(&root.0).unwrap().filter_map(Result::ok).any(|entry|entry.file_name().to_string_lossy().starts_with("messages-")));
    assert_eq!(send(&app,"POST","/api/zalo/logout",&cookie,"{}").await.0,200);
    assert!(root.0.join("messages.db").is_file());
    assert_eq!(Store::open(&root.0,"legacy-one").unwrap().usage().unwrap()["messages"],1);
    let app=router(root.config(&[("ZALO_PC_WS","0")]).unwrap());
    let listed=send(&app,"GET","/api/accounts",&cookie,"").await.2;
    assert_eq!(listed["accounts"][0]["uid"],"legacy-one");assert_eq!(listed["accounts"][0]["login"],Value::Bool(false));
    assert_eq!(send(&app,"GET","/api/calls",&cookie,"").await.0,401);
}

#[tokio::test]
async fn mismatched_saved_uid_never_opens_another_accounts_database() {
    let root=Fixture::new();
    write_private_atomic(&root.0.join("session.json"),br#"{"uid":"one","client":"pc","zpw_sek":"fake-one"}"#).unwrap();
    let dir=crate::accounts::Accounts::open(&root.0,None).prepare_additional("two").unwrap();
    let bad=br#"{"uid":"one","client":"pc","zpw_sek":"fake-two"}"#;
    write_private_atomic(&dir.join("session.json"),bad).unwrap();
    let app=router(root.config(&[("ZALO_PC_WS","0")]).unwrap());
    let cookie=login_ok(&app).await;
    assert_eq!(send(&app,"GET","/api/status?account=two",&cookie,"").await.2["login"],false);
    assert_eq!(send(&app,"GET","/api/thread/old-peer/history?account=two",&cookie,"").await.2,json!({"error":"chua_dang_nhap"}));
    assert!(!dir.join("messages.db").exists());
    assert_eq!(std::fs::read(dir.join("session.json")).unwrap(),bad);
    assert_eq!(send(&app,"GET","/api/status?account=one",&cookie,"").await.2["login"],true);
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[tokio::test]
async fn legacy_root_uid_survives_upstream_revocation_and_restart() {
    use axum::{Json, Router, routing::get};
    use std::time::Duration;
    use crate::{test_support::FakeZalo, zalo::http::ZaloEndpoints};

    let upstream = FakeZalo::spawn(Router::new().route("/poll/", get(|| async {
        Json(json!({"error_code":-69}))
    }))).await;
    let root = Fixture::new();
    let path = root.0.join("session.json");
    write_private_atomic(&path, &serde_json::to_vec(&json!({
        "uid":"legacy-one", "client":"pc", "zpw_sek":"fake-legacy-cookie",
        "poll_msg_urls":[format!("http://{}/poll", upstream.addr)]
    })).unwrap()).unwrap();
    let endpoints = ZaloEndpoints::loopback(upstream.addr);
    let config = || root.config(&[("ZALO_PC_WS", "0")]).unwrap();
    let app = super::router_with_endpoints(config(), endpoints.clone());
    let cookie = login_ok(&app).await;
    tokio::time::timeout(Duration::from_secs(4), async {
        while path.exists() { tokio::time::sleep(Duration::from_millis(10)).await; }
    }).await.unwrap();
    drop(app);

    let restarted = super::router_with_endpoints(config(), endpoints);
    let listed = send(&restarted, "GET", "/api/accounts", &cookie, "").await.2;
    assert_eq!(listed["default"], "legacy-one");
    assert_eq!(listed["accounts"][0]["login"], false);
    assert_eq!(send(&restarted, "GET", "/api/calls?account=legacy-one", &cookie, "").await.2,
        json!({"error":"chua_dang_nhap"}));
    assert!(root.0.join("messages.db").exists());
}


#[tokio::test]
async fn status_exposes_only_business_categories_for_selected_account() {
    let root = Fixture::new();
    write_private_atomic(&root.0.join("session.json"), &serde_json::to_vec(&json!({
        "uid":"one", "client":"pc", "zpw_sek":"fake-secret-cookie",
        "business_categories":[{"id":42,"vi":"Mua sắm & Bán lẻ"}]
    })).unwrap()).unwrap();
    let dir = crate::accounts::Accounts::open(&root.0, None).prepare_additional("two").unwrap();
    write_private_atomic(&dir.join("session.json"), br#"{"uid":"two","client":"pc","zpw_sek":"fake-two"}"#).unwrap();
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    assert_eq!(send(&app,"GET","/api/status?account=one","","").await.0, 401);
    let (code, _, status) = send(&app,"GET","/api/status?account=one",&cookie,"").await;
    assert_eq!(code, 200);
    assert_eq!(status["business_categories"], json!([{"id":42,"vi":"Mua sắm & Bán lẻ"}]));
    let encoded = status.to_string();
    assert!(!encoded.contains("fake-secret"));
    assert!(status.get("features").is_none());
    assert!(send(&app,"GET","/api/status?account=two",&cookie,"").await.2.get("business_categories").is_none());
    send(&app,"POST","/api/zalo/logout?account=one",&cookie,"{}").await;
    assert!(send(&app,"GET","/api/status?account=one",&cookie,"").await.2.get("business_categories").is_none());
}
