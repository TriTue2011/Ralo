use super::*;

#[tokio::test]
async fn quick_message_missing_map_bad_map_and_invalid_input_do_not_send() {
    let (app, _root, _fake, state, cookie) = setup().await;
    let response = send(&app, "POST", "/api/svc/get_quick_message", &cookie, "{}").await;
    assert_eq!(response.0, 409);
    assert_eq!(response.2["status"], "unsupported");
    assert_eq!(response.2["service"], "get_quick_message");
    for (action, body) in [
        ("add_quick_message", json!({"keyword": [], "title": "fake"})),
        ("remove_quick_message", json!({"item_ids": {}})),
        ("update_quick_message", json!({"item_id": true})),
        ("update_auto_delete_chat", json!({"thread_id": "fake", "ttl": {}})),
    ] {
        assert_eq!(send(&app, "POST", &format!("/api/svc/{action}"), &cookie, body.to_string()).await.0, 400, "{action}");
    }
    assert!(state.calls.lock().unwrap().is_empty());
    for host in ["https://evil.invalid", "https://127.0.0.1", "https://169.254.169.254", "https://wpa.zalo.me/path", "https://user:fake@wpa.zalo.me", "https://wpa.zalo.me/?fake=1"] {
        let fake = FakeZalo::spawn(Router::new().fallback(|| async { panic!("unexpected network"); #[allow(unreachable_code)] Json(json!({})) })).await;
        let root = Fixture::new();
        write_private_atomic(&root.0.join("session.json"), &serde_json::to_vec(&json!({"zpw_sek":"fake-cookie", "uid":"fake-own", "client":"pc", "service_map":{"quick_message":[host]}})).unwrap()).unwrap();
        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let response = send(&app, "POST", "/api/svc/get_quick_message", &cookie, "{}").await;
        assert_eq!((response.0, response.2), (502, json!({"error":"url_zalo_bi_chan"})), "{host}");
    }
}

#[tokio::test]
async fn dynamic_zca_domains_require_map_and_validate_raw_input_first() {
    let (app, _root, _fake, state, cookie) = setup().await;
    let table: Value = serde_json::from_str(include_str!("svc_catalog.json")).unwrap();
    let mut count = 0;
    for (action, entry) in table.as_object().unwrap() {
        let spec = &entry["zca"];
        if !spec["endpoint"][1]["service"].is_string() || !spec["endpoint"][1]["fallback"].is_null() { continue; }
        let input = entry["cases"][0]["input"].to_string();
        let response = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, input).await;
        assert_eq!(response.0, 409, "{action}");
        assert_eq!(response.2["status"], "unsupported");
        assert_eq!(response.2["service"], entry["python_name"]);
        count += 1;
    }
    assert!(count > 30);
    assert!(state.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn service_map_precedence_query_and_logout_use_existing_transport_policy() {
    use crate::zalo::{chat::Chat, session::Session, http::ZaloHttp, svc_transport::{self, Host, Method}};
    use std::{collections::BTreeMap, sync::atomic::{AtomicBool, Ordering}};
    let fake = FakeZalo::spawn(Router::new().fallback(|request: axum::extract::Request| async move {
        let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
        let query: BTreeMap<_,_> = url.query_pairs().into_owned().collect();
        assert_eq!(query.get("fake-query").map(String::as_str), Some("a & +/Tiếng Việt"));
        assert_eq!(request.method(), axum::http::Method::GET);
        assert_eq!(request.headers()[header::COOKIE], "zpw_sek=fake-cookie");
        Json(json!({"error_code":0,"data":{"fake":"reply"}}))
    })).await;
    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let mut http = ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
    http.session_cookie("zpw_sek", "fake-cookie").unwrap();
    let session: Session = serde_json::from_value(json!({"service_map":{"custom":[format!("http://{}",fake.addr)],"profile":["https://evil.invalid"],"bad":"https://evil.invalid"}})).unwrap();
    let valid = Arc::new(AtomicBool::new(true));
    let chat = Chat::new(Arc::new(http), endpoints, session, (24,697), valid.clone(), Arc::new(Default::default()));
    let host: Host = serde_json::from_value(json!({"service":"custom","fallback":"https://evil.invalid"})).unwrap();
    assert_eq!(host.resolve(&chat).unwrap(), Some(format!("http://{}",fake.addr)));
    let pc: Host = serde_json::from_value(json!("profile")).unwrap();
    assert_eq!(pc.resolve(&chat).unwrap().as_deref(), Some("https://profile-wpa.zalo.me"));
    let bad: Host = serde_json::from_value(json!({"service":"bad","fallback":null})).unwrap();
    assert!(bad.resolve(&chat).is_err());
    let query = BTreeMap::from([("fake-query".into(), json!("a & +/Tiếng Việt"))]);
    assert_eq!(svc_transport::request(&chat, Method::Get, &host.resolve(&chat).unwrap().unwrap(), "/fake", None, true, &query).await.unwrap(), json!({"fake":"reply"}));
    valid.store(false, Ordering::Release);
    assert!(matches!(svc_transport::request(&chat, Method::Get, "https://wpa.zalo.me", "/fake", None, true, &query).await, Err(crate::zalo::chat::Error::LoggedOut)));
}
