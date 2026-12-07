use serde_json::{Value, json};
use crate::{storage::write_private_atomic, test_support::Fixture};
use super::{router, tests::{login_ok, send}};

fn seed(root: &Fixture) {
    write_private_atomic(&root.0.join("session.json"), br#"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"#).unwrap();
    let accounts=crate::accounts::Accounts::open(&root.0,None);
    let dir=accounts.prepare_additional("two").unwrap();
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
        assert_eq!(value.as_object().unwrap().len(),19);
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
    assert!(diag_two["text"].as_str().unwrap().contains("đã đăng nhập Zalo: false"));

    let (code, _, diag_one) = send(&app, "GET", "/api/diagnostics?account=one", &cookie, "").await;
    assert_eq!(code, 200);
    assert!(diag_one["text"].as_str().unwrap().contains("đã đăng nhập Zalo: true"));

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
        r#"{"ten_mien_cong_khai":"ralo.home-labs.io.vn"}"#,
    )
    .await;
    assert_eq!((code, body), (401, json!({"error":"chua_dang_nhap_app"})));

    let cookie = login_ok(&app).await;

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/settings/appearance",
        &cookie,
        r#"{"ten_mien_cong_khai":"  Ralo.Home-Labs.IO.VN "}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(body["ok"], true);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.home-labs.io.vn");

    let restarted = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let (code, _, body) = send(&restarted, "GET", "/api/settings/appearance", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.home-labs.io.vn");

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
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.home-labs.io.vn");

    let (code, _, body) = send(
        &restarted,
        "POST",
        "/api/settings/appearance",
        &cookie,
        r#"{"ten_mien_cong_khai":"https://ralo.home-labs.io.vn"}"#,
    )
    .await;
    assert_eq!((code, body), (400, json!({"error":"ten_mien_khong_hop_le"})));

    let (code, _, body) = send(&restarted, "GET", "/api/settings/appearance", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(body["settings"]["ten_mien_cong_khai"], "ralo.home-labs.io.vn");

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
