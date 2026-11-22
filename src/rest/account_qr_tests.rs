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
