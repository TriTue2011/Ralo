use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{
    mobile_test_harness::{
        FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
        spawn_fake_mobile_socket,
    },
    mobile_timeline_tests::sample_mobile_session,
    router,
    tests::{login_ok, send},
};
use crate::{
    accounts::SessionMode,
    mobile::{
        crypto::decrypt_zcid_params,
        id_map::{IdKind, IdMapStore},
    },
    store::Store,
    test_support::{FakeZalo, Fixture},
};

#[tokio::test]
async fn mobile_conv_capabilities_and_not_applicable_matrix() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, caps) = send(&app, "GET", "/api/account/100/mode", &cookie, "").await;
    assert_eq!(code, 200, "{caps}");
    assert_eq!(caps["uid"], "100");
    assert_eq!(caps["mode"], "mobile");

    let list = caps["capabilities"].as_array().unwrap();
    let enabled_42 = [
        "get_auto_delete_chat",
        "get_hidden_conversations",
        "get_mute",
        "get_pin_conversations",
        "get_unread_mark",
        "get_labels",
        "get_block_sharing_conversations",
        "get_recent_search_list",
        "get_suggested_conversations",
        "get_last_seen",
        "get_last_seen_reaction",
        "preload_conversations",
        "get_translate_setting",
        "get_emoji_status_config",
        "get_friends_emoji_status",
        "get_archived_chat_list",
        "add_unread_mark",
        "remove_unread_mark",
        "delete_chat",
        "reset_hidden_convers_pin",
        "set_mute",
        "set_hidden_conversations",
        "update_hidden_convers_pin",
        "set_pinned_conversation",
        "set_pinned_conversations",
        "update_pin_conversations",
        "update_archived_chat_list",
        "update_auto_delete_chat",
        "update_block_sharing_conversation",
        "update_recent_search",
        "update_label",
        "add_conversation_label",
        "delete_conversation_label",
        "reorder_conversation_labels",
        "update_conversation_label_item",
        "mark_sub_tab_seen",
        "update_translate_setting",
        "translate_message_auto",
        "translate_message",
        "translate_message_suggest",
        "clear_unread_friend_requests",
        "ack_cloud_onboarding",
    ];
    assert_eq!(enabled_42.len(), 42);
    for action in enabled_42 {
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == true),
            "expected {action} to have mobile == true in {caps}"
        );
    }

    let not_applicable_3 = [
        "convert_o_a_ids",
        "lost_focus",
        "disable_limit_search_phone_reminder",
    ];
    assert_eq!(not_applicable_3.len(), 3);
    for action in not_applicable_3 {
        assert!(
            !super::account_mode::supports(SessionMode::Mobile, action),
            "expected {action} to be unsupported in mobile mode"
        );
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_ne!(c, 200, "{action} should not succeed on mobile");
        assert_eq!(
            body["error"], "khong_ap_dung_dien_thoai",
            "expected khong_ap_dung_dien_thoai for {action}, got {body}"
        );
    }
}

#[derive(Clone)]
struct RecordedHttpReq {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    body: Value,
}

#[derive(Clone)]
struct ConvHttpCapture {
    zcid: String,
    calls: Arc<Mutex<Vec<RecordedHttpReq>>>,
}

async fn fake_conv_http_handler(
    State(state): State<ConvHttpCapture>,
    request: Request,
) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let parsed_url =
        reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
    let query: BTreeMap<String, String> = parsed_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let mut headers = BTreeMap::new();
    for (k, v) in request.headers() {
        if let Ok(s) = v.to_str() {
            headers.insert(k.as_str().to_ascii_lowercase(), s.to_owned());
        }
    }

    let body = if request.method() == Method::POST {
        let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        if path == "/language/translate/v2" {
            serde_json::from_slice(&bytes).unwrap()
        } else {
            let body_str = String::from_utf8(bytes.to_vec()).unwrap();
            let form_url =
                reqwest::Url::parse(&format!("http://fake.invalid/?{body_str}")).unwrap();
            let form: BTreeMap<String, String> = form_url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            assert_eq!(form.get("encryptParams").map(String::as_str), Some("1"));
            let enc_data = form.get("data").expect("missing encrypted data form field");
            decrypt_zcid_params(enc_data, &state.zcid).unwrap()
        }
    } else {
        Value::Null
    };

    state.calls.lock().unwrap().push(RecordedHttpReq {
        method,
        path: path.clone(),
        query: query.clone(),
        headers: headers.clone(),
        body,
    });

    match path.as_str() {
        "/api/setting/hidden/getAll" => Json(json!({
            "error_code": 0,
            "data": { "threads": ["201", "202"] }
        }))
        .into_response(),
        "/api/preload" => Json(json!({
            "error_code": 0,
            "data": { "group": [], "single": [{ "uid": "201" }] }
        }))
        .into_response(),
        "/cloudmedia/keys/v1/authenticate" => Json(json!({
            "error_code": 0,
            "data": { "viewer_key": "vk_fetched_123" }
        }))
        .into_response(),
        "/cloudmedia/onboarding/ack/v1" => Json(json!({
            "error_code": 0,
            "data": { "acked": true, "type": query.get("type").cloned().unwrap_or_default() }
        }))
        .into_response(),
        "/language/translate/v2" => Json(json!({
            "data": { "translations": [{ "translatedText": "Hello world" }] }
        }))
        .into_response(),
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error_code": -1, "unexpected_path": path })),
        )
            .into_response(),
    }
}

#[tokio::test]
async fn mobile_conv_http_and_local_actions_end_to_end() {
    let mut session = sample_mobile_session(100);
    let capture = ConvHttpCapture {
        zcid: session.zcid.clone(),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(fake_conv_http_handler)
            .with_state(capture.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    session.mfetch_host = base.clone();
    for key in [
        "system_setting_s",
        "fe_gr",
        "zcloud",
        "google_translation",
    ] {
        session.service_hosts.insert(key.into(), base.clone());
    }

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_hidden_conversations
    let (c, _, hidden) = send(
        &app,
        "POST",
        "/api/svc/get_hidden_conversations",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{hidden}");
    assert_eq!(hidden["data"]["threads"][0], "201");

    // 2. preload_conversations
    let (c, _, preload) = send(
        &app,
        "POST",
        "/api/svc/preload_conversations",
        &cookie,
        r#"{"group":["901"],"single":["201"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{preload}");
    assert_eq!(preload["data"]["single"][0]["uid"], "201");

    // 3. get_recent_search_list (missing) -> update_recent_search -> get_recent_search_list -> clear
    let (c, _, rs0) = send(
        &app,
        "POST",
        "/api/svc/get_recent_search_list",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{rs0}");
    assert_eq!(rs0["data"], json!({"items": [], "version": 0}));

    let (c, _, rs_up) = send(
        &app,
        "POST",
        "/api/svc/update_recent_search",
        &cookie,
        r#"{"items":[{"id":"202","name":"Alice"}],"listKeyword":["Alice"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{rs_up}");
    assert_eq!(rs_up["data"]["version"], 1);
    assert_eq!(rs_up["data"]["items"][0]["id"], "202");

    let (c, _, rs1) = send(
        &app,
        "POST",
        "/api/svc/get_recent_search_list",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{rs1}");
    assert_eq!(rs1["data"]["version"], 1);
    assert_eq!(rs1["data"]["items"][0]["name"], "Alice");

    let (c, _, rs_clr) = send(
        &app,
        "POST",
        "/api/svc/update_recent_search",
        &cookie,
        r#"{"clear":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{rs_clr}");
    assert_eq!(rs_clr["data"]["items"], json!([]));

    // 4a. ack_cloud_onboarding without viewer_key -> authenticates first
    let (c, _, ack1) = send(&app, "POST", "/api/svc/ack_cloud_onboarding", &cookie, "{}").await;
    assert_eq!(c, 200, "{ack1}");
    assert_eq!(ack1["data"]["acked"], true);
    assert_eq!(ack1["data"]["type"], "onboarding");

    // 4b. ack_cloud_onboarding with explicit viewer_key and custom type
    let (c, _, ack2) = send(
        &app,
        "POST",
        "/api/svc/ack_cloud_onboarding",
        &cookie,
        r#"{"viewer_key":"vk_direct_999","type":"verify"}"#,
    )
    .await;
    assert_eq!(c, 200, "{ack2}");
    assert_eq!(ack2["data"]["type"], "verify");

    // 5. translate_message with caller-supplied api_key -> Google Translation v2 endpoint
    let (c, _, tr) = send(
        &app,
        "POST",
        "/api/svc/translate_message",
        &cookie,
        r#"{"api_key":"fake-test-google-key","text":"Xin chao","src":"vi","des":"en"}"#,
    )
    .await;
    assert_eq!(c, 200, "{tr}");
    assert_eq!(
        tr["data"]["data"]["translations"][0]["translatedText"],
        "Hello world"
    );

    let calls = capture.calls.lock().unwrap();
    let paths: Vec<&str> = calls.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/api/setting/hidden/getAll",
            "/api/preload",
            "/cloudmedia/keys/v1/authenticate",
            "/cloudmedia/onboarding/ack/v1",
            "/cloudmedia/onboarding/ack/v1",
            "/language/translate/v2",
        ]
    );
    assert!(calls[0].query.contains_key("sig"));
    let preload_inner: Value =
        serde_json::from_str(calls[1].body["data"].as_str().unwrap()).unwrap();
    assert_eq!(preload_inner["loadType"], 0);
    assert_eq!(preload_inner["group"], json!(["901"]));
    assert_eq!(preload_inner["single"], json!(["201"]));
    assert_eq!(
        calls[3].headers.get("cloud-viewer-key").map(String::as_str),
        Some("vk_fetched_123")
    );
    assert_eq!(calls[3].query.get("type").map(String::as_str), Some("onboarding"));
    assert_eq!(
        calls[4].headers.get("cloud-viewer-key").map(String::as_str),
        Some("vk_direct_999")
    );
    assert_eq!(calls[4].query.get("type").map(String::as_str), Some("verify"));
    assert_eq!(calls[5].method, "POST");
    assert_eq!(
        calls[5].query.get("key").map(String::as_str),
        Some("fake-test-google-key")
    );
    assert_eq!(calls[5].body["q"], "Xin chao");
    assert_eq!(calls[5].body["target"], "en");
    assert_eq!(calls[5].body["source"], "vi");
}

#[tokio::test]
async fn mobile_conv_translate_message_api_key_fails_over_on_connect_error() {
    let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);

    let mut session = sample_mobile_session(100);
    let capture = ConvHttpCapture {
        zcid: session.zcid.clone(),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let fake_server = FakeZalo::spawn(
        Router::new()
            .fallback(fake_conv_http_handler)
            .with_state(capture.clone()),
    )
    .await;

    let closed_base = format!("http://{closed_addr}");
    let fake_base = format!("http://{}", fake_server.addr);
    session
        .service_hosts
        .insert("google_translation".into(), closed_base.clone());
    session.service_host_lists.insert(
        "google_translation".into(),
        vec![closed_base, fake_base],
    );

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, tr) = send(
        &app,
        "POST",
        "/api/svc/translate_message",
        &cookie,
        r#"{"api_key":"fake-key","text":"Xin chao","src":"vi","des":"en"}"#,
    )
    .await;
    assert_eq!(code, 200, "{tr}");
    assert_eq!(
        tr["data"]["data"]["translations"][0]["translatedText"],
        "Hello world"
    );

    let calls = capture.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "POST");
    assert_eq!(calls[0].path, "/language/translate/v2");
    assert_eq!(
        calls[0].query.get("key").map(String::as_str),
        Some("fake-key")
    );
}

#[tokio::test]
async fn mobile_conv_socket_actions_end_to_end() {
    let ok = || FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}}));
    let replies = vec![
        ok(), // 1. get_auto_delete_chat (2061/0)
        ok(), // 2. get_mute (620/0)
        ok(), // 3. get_pin_conversations (1715/0)
        ok(), // 4. get_unread_mark (133/0)
        ok(), // 5. get_labels (2140/0)
        ok(), // 6. get_block_sharing_conversations (2076/0)
        ok(), // 7. get_suggested_conversations (1588/1)
        ok(), // 8. get_last_seen (2130/0)
        ok(), // 9. get_translate_setting (2007/0)
        ok(), // 10. get_emoji_status_config (3875/0)
        ok(), // 11. get_friends_emoji_status (3878/1)
        ok(), // 12. add_unread_mark (131/0)
        ok(), // 13. remove_unread_mark (131/0)
        ok(), // 14a. delete_chat 1-1 via local_ingress (118/3)
        ok(), // 14b. delete_chat group explicit (205/3)
        ok(), // 15. reset_hidden_convers_pin (625/1)
        ok(), // 16a. set_hidden_conversations hidden=true (626/2)
        ok(), // 16b. set_hidden_conversations hidden=false (627/2)
        ok(), // 17. update_hidden_convers_pin (626/2)
        ok(), // 18. set_pinned_conversation (1718/1)
        ok(), // 19a. set_pinned_conversations #1 (1718/1)
        ok(), // 19b. set_pinned_conversations #2 (1718/1)
        ok(), // 20a. update_auto_delete_chat ttl (2060/0)
        ok(), // 20b. update_auto_delete_chat ngay (2060/0)
        ok(), // 21. update_block_sharing_conversation (2071/0)
        ok(), // 22. update_label (2141/0)
        ok(), // 23. add_conversation_label (2170/0)
        ok(), // 24. delete_conversation_label (2172/0)
        ok(), // 25a. reorder_conversation_labels #1 (2171/0)
        ok(), // 25b. reorder_conversation_labels #2 (2171/0)
        ok(), // 26. update_conversation_label_item (2171/0)
        ok(), // 27. mark_sub_tab_seen (135/1)
        ok(), // 28. update_translate_setting (2006/0)
        ok(), // 29. translate_message_auto (20005/0)
        ok(), // 30. translate_message socket (20005/0)
        ok(), // 31. clear_unread_friend_requests (363/0)
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    // Seed a stored message for ("user", "202") so delete_chat picks up its msg ids from local_ingress.
    {
        let store = Store::open(&root.0, "100").unwrap();
        store
            .record(
                "user",
                "202",
                &json!({
                    "id": "9001",
                    "client_id": "8001",
                    "global_msg_id": "9001",
                    "sender_id": "202",
                    "kind": "photo",
                    "time": 1700000000.0,
                    "raw": {
                        "msgId": "9001",
                        "cliMsgId": "8001",
                        "globalMsgId": "9001",
                        "uidFrom": "202",
                        "msgType": "chat.photo"
                    }
                }),
            )
            .unwrap();
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let cases: &[(&str, &'static str)] = &[
        ("get_auto_delete_chat", "{}"),
        ("get_mute", "{}"),
        ("get_pin_conversations", "{}"),
        ("get_unread_mark", "{}"),
        ("get_labels", r#"{"version":5,"loaded_ids":[1,2]}"#),
        ("get_block_sharing_conversations", "{}"),
        ("get_suggested_conversations", r#"{"flag":1}"#),
        ("get_last_seen", r#"{"user_ids":[201],"group_ids":[901]}"#),
        ("get_translate_setting", r#"{"version":3}"#),
        ("get_emoji_status_config", "{}"),
        (
            "get_friends_emoji_status",
            r#"{"version":1,"max_id":99,"page":2,"from_uid":55}"#,
        ),
        ("add_unread_mark", r#"{"thread_id":"201","type":"user","ts":1700000000000}"#),
        ("remove_unread_mark", r#"{"thread_id":"901","type":"group","ts":1700000000001}"#),
        ("delete_chat", r#"{"thread_id":"202","type":"user"}"#),
        (
            "delete_chat",
            r#"{"thread_id":"902","type":"group","cli_msg_id":"77","global_msg_id":"88","sender_id":"203","msg_type":"chat.sticker"}"#,
        ),
        ("reset_hidden_convers_pin", r#"{"confirm":true}"#),
        (
            "set_hidden_conversations",
            r#"{"thread_id":"301","type":"user","hidden":true,"pin":"1234"}"#,
        ),
        (
            "set_hidden_conversations",
            r#"{"thread_id":"903","type":"group","hidden":false}"#,
        ),
        ("update_hidden_convers_pin", r#"{"pin":"4321","confirm":true}"#),
        (
            "set_pinned_conversation",
            r#"{"thread_id":"302","type":"group","pinned":true}"#,
        ),
        (
            "set_pinned_conversations",
            r#"{"thread_ids":["303","304"],"type":"user","pinned":false}"#,
        ),
        (
            "update_auto_delete_chat",
            r#"{"thread_id":"305","type":"user","ttl":86400000}"#,
        ),
        (
            "update_auto_delete_chat",
            r#"{"thread_id":"905","type":"group","ngay":7}"#,
        ),
        (
            "update_block_sharing_conversation",
            r#"{"thread_id":"906","type":"group","is_block":true}"#,
        ),
        (
            "update_label",
            r#"{"thread_id":"306","type":"group","add_ids":[1,2],"remove_ids":[3]}"#,
        ),
        (
            "add_conversation_label",
            r#"{"text":"Khach VIP","color":3900150,"emoji":"⭐","offset":1}"#,
        ),
        ("delete_conversation_label", r#"{"label_ids":[10,11]}"#),
        (
            "reorder_conversation_labels",
            r#"{"items":[{"id":1,"offset":0},{"id":2,"offset":1}]}"#,
        ),
        (
            "update_conversation_label_item",
            r#"{"id":1,"text":"Updated","color":123,"offset":2}"#,
        ),
        ("mark_sub_tab_seen", r#"{"seens":[{"id":"tab1"}]}"#),
        (
            "update_translate_setting",
            r#"{"thread_id":"307","type":"group","settings":{"auto":true,"suggest":false,"srcLang":"en","desLang":"vi"}}"#,
        ),
        (
            "translate_message_auto",
            r#"{"req_id":12345,"thread_id":"308","type":"group","src":"vi","des":"en","msgs":[{"gmi":11,"cmi":22,"meta":"{}","text":"Chao"}]}"#,
        ),
        (
            "translate_message",
            r#"{"req_id":12346,"thread_id":"309","type":"user","src":"en","des":"vi","gmi":33,"cmi":44,"text":"Hello"}"#,
        ),
        ("clear_unread_friend_requests", r#"{"uids":[501,502]}"#),
    ];

    for &(action, payload) in cases {
        let (code, _, resp) =
            send(&app, "POST", &format!("/api/svc/{action}"), &cookie, payload).await;
        assert_eq!(code, 200, "{action} failed: {resp}");
        assert_eq!(resp["ok"], true, "{action}: {resp}");
    }

    let recorded = fake_sock.recorded.lock().unwrap();
    let cmd_pairs: Vec<(i16, i8)> = recorded.iter().map(|c| (c.cmd, c.sub_cmd)).collect();
    assert_eq!(
        cmd_pairs,
        vec![
            (2061, 0),
            (620, 0),
            (1715, 0),
            (133, 0),
            (2140, 0),
            (2076, 0),
            (1588, 1),
            (2130, 0),
            (2007, 0),
            (3875, 0),
            (3878, 1),
            (131, 0),
            (131, 0),
            (118, 3),
            (205, 3),
            (625, 1),
            (626, 2),
            (627, 2),
            (626, 2),
            (1718, 1),
            (1718, 1),
            (1718, 1),
            (2060, 0),
            (2060, 0),
            (2071, 0),
            (2141, 0),
            (2170, 0),
            (2172, 0),
            (2171, 0),
            (2171, 0),
            (2171, 0),
            (135, 1),
            (2006, 0),
            (20005, 0),
            (20005, 0),
            (363, 0),
        ]
    );

    // Spot-check delete_chat 1-1 JSON payload built from local_ingress store (#13)
    let del_1to1: Value = serde_json::from_slice(&recorded[13].body).unwrap();
    assert_eq!(del_1to1["cmi"], 8001);
    assert_eq!(del_1to1["il"], 1);
    assert_eq!(del_1to1["data"][0]["t"], 1);
    assert_eq!(del_1to1["data"][0]["ti"], 202);
    assert_eq!(del_1to1["data"][0]["si"], 202);
    assert_eq!(del_1to1["data"][0]["gmi"], 9001);
    assert_eq!(del_1to1["data"][0]["mt"], 32);

    // Spot-check delete_chat group JSON payload (#14)
    let del_grp: Value = serde_json::from_slice(&recorded[14].body).unwrap();
    assert_eq!(del_grp["data"][0]["t"], 2);
    assert_eq!(del_grp["data"][0]["ti"], 902);
    assert_eq!(del_grp["data"][0]["cmi"], 77);
    assert_eq!(del_grp["data"][0]["gmi"], 88);
    assert_eq!(del_grp["data"][0]["mt"], 36);

    // Spot-check hidden chat MD5 PIN bytes in 626/2 (#16 hide & #18 update PIN)
    assert_eq!(recorded[16].body.len(), 55);
    assert_eq!(&recorded[16].body[11..13], &32_u16.to_le_bytes());
    assert_eq!(&recorded[16].body[13..45], b"81dc9bdb52d04dc20036dbd8313ed055");
    assert_eq!(recorded[18].body.len(), 55);
    assert_eq!(&recorded[18].body[11..13], &32_u16.to_le_bytes());
    assert_eq!(&recorded[18].body[13..45], b"d93591bdf7860e1e4ee2fca799911215");

    // Spot-check update_auto_delete_chat ttl=86400000ms (#22) and ngay=7 -> 604800000ms (#23)
    assert_eq!(
        &recorded[22].body[16..24],
        &86_400_000_i64.to_le_bytes()
    );
    assert_eq!(
        &recorded[23].body[16..24],
        &604_800_000_i64.to_le_bytes()
    );

    drop(recorded);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_conv_set_mute_socket_end_to_end() {
    let ok = || FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}}));
    let replies = vec![ok(), ok(), ok(), ok()];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let cases: &[&str] = &[
        r#"{"thread_id":"201","type":"user","duration":3600,"startTime":1700000000}"#,
        r#"{"thread_id":"901","type":"group","duration":-1,"mute_exceptions":5}"#,
        r#"{"thread_id":"201","type":"user","duration":0}"#,
        r#"{"thread_id":"901","type":"group","action":3}"#,
    ];
    for &payload in cases {
        let (code, _, resp) = send(&app, "POST", "/api/svc/set_mute", &cookie, payload).await;
        assert_eq!(code, 200, "set_mute failed for {payload}: {resp}");
        assert_eq!(resp["ok"], true, "{resp}");
    }

    let recorded = fake_sock.recorded.lock().unwrap();
    assert_eq!(recorded.len(), 4);

    // 1. User mute (cmd=623, sub_cmd=2)
    assert_eq!((recorded[0].cmd, recorded[0].sub_cmd), (623, 2));
    assert_eq!(recorded[0].body.len(), 35);
    assert_eq!(recorded[0].body[0], 1);
    assert_eq!(&recorded[0].body[1..5], &201_i32.to_le_bytes());
    assert_eq!(&recorded[0].body[5..9], &1_700_000_000_i32.to_le_bytes());
    assert_eq!(&recorded[0].body[9..13], &3600_i32.to_le_bytes());
    assert_eq!(recorded[0].body[31], 0); // lang=0
    assert_eq!(recorded[0].body[32], 1); // exc_count=1
    assert_eq!(&recorded[0].body[33..35], &[2, 1]);

    // 2. Group mute permanent with mute_exceptions=5 (cmd=623, sub_cmd=2)
    assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (623, 2));
    assert_eq!(recorded[1].body.len(), 37);
    assert_eq!(recorded[1].body[0], 2);
    assert_eq!(&recorded[1].body[1..5], &901_i32.to_le_bytes());
    assert_eq!(&recorded[1].body[9..13], &(-1_i32).to_le_bytes());
    assert_eq!(recorded[1].body[31], 0); // lang=0
    assert_eq!(recorded[1].body[32], 2); // exc_count=2
    assert_eq!(&recorded[1].body[33..37], &[1, 2, 2, 2]);

    // 3a. Unmute via duration=0 (cmd=624, sub_cmd=1)
    assert_eq!((recorded[2].cmd, recorded[2].sub_cmd), (624, 1));
    assert_eq!(recorded[2].body.len(), 23);
    assert_eq!(recorded[2].body[0], 1);
    assert_eq!(&recorded[2].body[1..5], &201_i32.to_le_bytes());

    // 3b. Unmute via action=3 (cmd=624, sub_cmd=1)
    assert_eq!((recorded[3].cmd, recorded[3].sub_cmd), (624, 1));
    assert_eq!(recorded[3].body.len(), 23);
    assert_eq!(recorded[3].body[0], 2);
    assert_eq!(&recorded[3].body[1..5], &901_i32.to_le_bytes());

    drop(recorded);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_conv_validation_rejects_bad_inputs_without_network() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // update_auto_delete_chat: ttl + ngay conflict, and invalid ttl/ngay
    for bad_body in [
        r#"{"thread_id":"201","ttl":86400000,"ngay":1}"#,
        r#"{"thread_id":"201","ttl":12345}"#,
        r#"{"thread_id":"201","ngay":3}"#,
    ] {
        let (c, _, _) = send(
            &app,
            "POST",
            "/api/svc/update_auto_delete_chat",
            &cookie,
            bad_body,
        )
        .await;
        assert_eq!(c, 400, "{bad_body}");
    }

    // update_hidden_convers_pin: requires confirm and 4 ASCII digits without leaking bad pin
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/update_hidden_convers_pin",
        &cookie,
        r#"{"pin":"1234"}"#,
    )
    .await;
    assert_eq!(c, 400);

    for bad_pin in ["123", "12345", "abcd"] {
        let (c, _, body) = send(
            &app,
            "POST",
            "/api/svc/update_hidden_convers_pin",
            &cookie,
            json!({"pin": bad_pin, "confirm": true}).to_string(),
        )
        .await;
        assert_eq!(c, 400, "{bad_pin}");
        assert!(!body.to_string().contains(bad_pin));
    }

    // reset_hidden_convers_pin: requires confirm
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/reset_hidden_convers_pin",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 400);

    // set_pinned_conversation: requires pinned
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/set_pinned_conversation",
        &cookie,
        r#"{"thread_id":"201"}"#,
    )
    .await;
    assert_eq!(c, 400);

    // update_translate_setting: requires non-empty settings
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/update_translate_setting",
        &cookie,
        r#"{"thread_id":"201"}"#,
    )
    .await;
    assert_eq!(c, 400);

    // translate_message_auto: requires non-empty msgs
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/translate_message_auto",
        &cookie,
        r#"{"thread_id":"201","src":"vi","des":"en","msgs":[]}"#,
    )
    .await;
    assert_eq!(c, 400);

    // get_last_seen: requires at least one id list
    let (c, _, _) = send(&app, "POST", "/api/svc/get_last_seen", &cookie, "{}").await;
    assert_eq!(c, 400);

    // translate_message_suggest: empty text, >= 3000 chars, missing src
    let long_text = "a".repeat(3000);
    for bad_body in [
        json!({"thread_id": "309", "src": "vi", "des": "en", "text": ""}).to_string(),
        json!({"thread_id": "309", "src": "vi", "des": "en", "text": long_text}).to_string(),
        json!({"thread_id": "309", "des": "en", "text": "hello"}).to_string(),
    ] {
        let (c, _, _) = send(
            &app,
            "POST",
            "/api/svc/translate_message_suggest",
            &cookie,
            bad_body.clone(),
        )
        .await;
        assert_eq!(c, 400, "{bad_body}");
    }

    // update_archived_chat_list & update_pin_conversations: missing targets or invalid action type
    for (act, bad_body) in [
        ("update_archived_chat_list", "{}"),
        ("update_archived_chat_list", r#"{"ids":["u201"],"actionType":9}"#),
        ("update_pin_conversations", "{}"),
        ("update_pin_conversations", r#"{"conversations":["u201"],"action_type":3}"#),
    ] {
        let (c, _, _) = send(&app, "POST", &format!("/api/svc/{act}"), &cookie, bad_body).await;
        assert_eq!(c, 400, "{act}: {bad_body}");
    }
}

#[tokio::test]
async fn mobile_conv_archived_pin_and_translate_suggest_end_to_end() {
    let ok = || FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}}));
    let replies = vec![
        // 1. get_archived_chat_list: 2072/1 + 2073/1 page 1 + 2073/1 page 2
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"labels": [{"id": 7}]}})),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {"conversations": [{"id": "u201"}], "cursor": "c1", "version": 10}
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {"conversations": [{"id": "g901"}], "cursor": "", "version": 11}
        })),
        // 2. update_archived_chat_list archive with explicit label_id=7 -> 2074/0
        ok(),
        // 3. update_archived_chat_list unarchive (2072/1 empty labels -> fallback 1, then 2075/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"labels": []}})),
        ok(),
        // 4. translate_message_suggest user (20003/0)
        ok(),
        // 5. translate_message_suggest send2me (20003/0)
        ok(),
        // 6. translate_message_suggest group (20003/0)
        ok(),
        // 7. update_pin_conversations v2 x2 (1718/1)
        ok(),
        ok(),
        // 8. update_pin_conversations v1 overwrite: 1715/0 + unpin g901 (1718/1) + pin g902 (1718/1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {"conversations": ["u201", "g901"]}
        })),
        ok(),
        ok(),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_archived_chat_list
    let (c, _, arch) = send(
        &app,
        "POST",
        "/api/svc/get_archived_chat_list",
        &cookie,
        r#"{"version":5}"#,
    )
    .await;
    assert_eq!(c, 200, "{arch}");
    assert_eq!(arch["data"]["labelId"], 7);
    assert_eq!(arch["data"]["version"], 11);
    assert_eq!(arch["data"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(arch["data"]["conversations"].as_array().unwrap().len(), 2);

    // 2. update_archived_chat_list archive
    let (c, _, res) = send(
        &app,
        "POST",
        "/api/svc/update_archived_chat_list",
        &cookie,
        r#"{"label_id":7,"is_archived":true,"conversations":["u201","g901"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{res}");

    // 3. update_archived_chat_list unarchive
    let (c, _, res) = send(
        &app,
        "POST",
        "/api/svc/update_archived_chat_list",
        &cookie,
        r#"{"actionType":1,"ids":[{"id":"202","type":"user"}]}"#,
    )
    .await;
    assert_eq!(c, 200, "{res}");

    // 4-6. translate_message_suggest (user, send2me, group)
    for payload in [
        r#"{"session_id":777,"ts":888,"thread_id":"309","type":"user","src":"vi","des":"en","text":"Xin chao","immutableItems":[{"value":"@An"}]}"#.to_owned(),
        json!({
            "session_id": 778,
            "ts": 889,
            "thread_id": crate::mobile::constants::DEFAULT_SEND_TO_ME_ID,
            "type": "user",
            "src": "vi",
            "des": "en",
            "msg": {"text": "Ghi chu"}
        })
        .to_string(),
        r#"{"session_id":779,"ts":890,"thread_id":"909","type":"group","src":"en","des":"vi","text":"Hello"}"#.to_owned(),
    ] {
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/svc/translate_message_suggest",
            &cookie,
            payload.clone(),
        )
        .await;
        assert_eq!(c, 200, "{res}");
    }

    // 7. update_pin_conversations v2
    let (c, _, pin_v2) = send(
        &app,
        "POST",
        "/api/svc/update_pin_conversations",
        &cookie,
        r#"{"conversations":["u201","g901"],"pinned":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{pin_v2}");
    assert_eq!(pin_v2["data"]["pinned"], true);
    assert_eq!(pin_v2["data"]["action_type"], 1);
    assert_eq!(pin_v2["data"]["conversations"], json!(["u201", "g901"]));
    assert_eq!(pin_v2["data"]["results"].as_array().unwrap().len(), 2);

    // 8. update_pin_conversations v1 overwrite
    let (c, _, pin_v1) = send(
        &app,
        "POST",
        "/api/svc/update_pin_conversations",
        &cookie,
        r#"{"conversations":["u201","g902"],"version":3}"#,
    )
    .await;
    assert_eq!(c, 200, "{pin_v1}");
    assert_eq!(pin_v1["data"]["unpinned"], json!(["g901"]));
    assert_eq!(pin_v1["data"]["pinned_added"], json!(["g902"]));
    assert_eq!(pin_v1["data"]["results"].as_array().unwrap().len(), 2);

    let recorded = fake_sock.recorded.lock().unwrap();
    let cmd_pairs: Vec<(i16, i8)> = recorded.iter().map(|c| (c.cmd, c.sub_cmd)).collect();
    assert_eq!(
        cmd_pairs,
        vec![
            (2072, 1),
            (2073, 1),
            (2073, 1),
            (2074, 0),
            (2072, 1),
            (2075, 0),
            (20003, 0),
            (20003, 0),
            (20003, 0),
            (1718, 1),
            (1718, 1),
            (1715, 0),
            (1718, 1),
            (1718, 1),
        ]
    );

    // Check 2073/1 page 1 (label=7, cursor="", version=5) & page 2 (label=7, cursor="c1", version=0)
    assert_eq!(&recorded[1].body[11..15], &7_i32.to_le_bytes());
    assert_eq!(&recorded[1].body[15..19], &0_i32.to_le_bytes());
    assert_eq!(&recorded[1].body[19..27], &5_i64.to_le_bytes());
    assert_eq!(&recorded[2].body[11..15], &7_i32.to_le_bytes());
    assert_eq!(&recorded[2].body[15..19], &2_i32.to_le_bytes());
    assert_eq!(&recorded[2].body[19..21], b"c1");
    assert_eq!(&recorded[2].body[21..29], &0_i64.to_le_bytes());

    // Check 2074/0 (label=7, count=2, u201, g901) & 2075/0 (fallback label=1, count=1, u202)
    assert_eq!(&recorded[3].body[11..15], &7_i32.to_le_bytes());
    assert_eq!(&recorded[3].body[15..19], &2_i32.to_le_bytes());
    assert_eq!(recorded[3].body[19], 0);
    assert_eq!(&recorded[3].body[20..24], &201_i32.to_le_bytes());
    assert_eq!(recorded[3].body[24], 1);
    assert_eq!(&recorded[3].body[25..29], &901_i32.to_le_bytes());

    assert_eq!(&recorded[5].body[11..15], &1_i32.to_le_bytes());
    assert_eq!(recorded[5].body[19], 0);
    assert_eq!(&recorded[5].body[20..24], &202_i32.to_le_bytes());

    // Check 20003/0 mobile_thread_type (user=1, send2me=4, group=2)
    assert_eq!(recorded[6].body[27], 1);
    assert_eq!(&recorded[6].body[28..32], &309_i32.to_le_bytes());
    assert_eq!(recorded[7].body[27], 4);
    assert_eq!(
        &recorded[7].body[28..32],
        &(crate::mobile::constants::DEFAULT_SEND_TO_ME_ID as i32).to_le_bytes()
    );
    assert_eq!(recorded[8].body[27], 2);
    assert_eq!(&recorded[8].body[28..32], &909_i32.to_le_bytes());

    // Check v1 overwrite unpin g901 (2, 2, 901) and pin g902 (1, 2, 902)
    assert_eq!(recorded[12].body[0], 2);
    assert_eq!(recorded[12].body[1], 2);
    assert_eq!(&recorded[12].body[2..10], &901_i64.to_le_bytes());
    assert_eq!(recorded[13].body[0], 1);
    assert_eq!(recorded[13].body[1], 2);
    assert_eq!(&recorded[13].body[2..10], &902_i64.to_le_bytes());

    drop(recorded);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn get_labels_and_pin_conversations_handle_1001_empty_and_preserve_errors() {
    let replies = vec![
        FakeSocketReply::Json(json!({"error_code": 1001, "error_message": "Item not found"})),
        FakeSocketReply::Json(json!({"error_code": 1001, "error_message": "Item not found"})),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "expireTime": 86400,
                "listMsg": ["u1001", "g2002"],
                "listMsgTabOther": ["u3003", "u1001"]
            }
        })),
        FakeSocketReply::Json(json!({"error_code": -69, "error_message": "Unchanged"})),
        FakeSocketReply::Json(json!({"error_code": 500, "error_message": "Internal error"})),
        FakeSocketReply::Json(json!({"error_code": 500, "error_message": "Internal error"})),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1) error_code 1001 -> 200 empty normalized payloads
    let (code, _, pin_empty) = send(&app, "POST", "/api/svc/get_pin_conversations", &cookie, "{}").await;
    assert_eq!(code, 200, "{pin_empty}");
    assert_eq!(pin_empty["data"]["conversations"], json!([]));
    assert_eq!(pin_empty["data"]["listMsg"], json!([]));
    assert_eq!(pin_empty["data"]["listMsgTabOther"], json!([]));

    let (code, _, labels_empty) = send(&app, "POST", "/api/svc/get_labels", &cookie, "{}").await;
    assert_eq!(code, 200, "{labels_empty}");
    assert_eq!(labels_empty["data"]["items"], json!([]));
    assert_eq!(labels_empty["data"]["version"], 0);
    assert_eq!(labels_empty["data"]["hasMore"], false);

    // 2) listMsg + listMsgTabOther normalized into deduplicated conversations while keeping original fields
    let (code, _, pin_ok) = send(&app, "POST", "/api/svc/get_pin_conversations", &cookie, "{}").await;
    assert_eq!(code, 200, "{pin_ok}");
    assert_eq!(pin_ok["data"]["conversations"], json!(["u1001", "g2002", "u3003"]));
    assert_eq!(pin_ok["data"]["listMsg"], json!(["u1001", "g2002"]));
    assert_eq!(pin_ok["data"]["listMsgTabOther"], json!(["u3003", "u1001"]));
    assert_eq!(pin_ok["data"]["expireTime"], 86400);

    // 3) error_code -69 with version > 0 -> 200 unchanged
    let (code, _, labels_unchanged) = send(
        &app,
        "POST",
        "/api/svc/get_labels",
        &cookie,
        r#"{"version": 7}"#,
    )
    .await;
    assert_eq!(code, 200, "{labels_unchanged}");
    assert_eq!(labels_unchanged["data"]["items"], json!([]));
    assert_eq!(labels_unchanged["data"]["version"], 7);
    assert_eq!(labels_unchanged["data"]["hasMore"], false);
    assert_eq!(labels_unchanged["data"]["unchanged"], true);

    // 4) error_code 500 -> still 502
    let (code, _, pin_err) = send(&app, "POST", "/api/svc/get_pin_conversations", &cookie, "{}").await;
    assert_eq!(code, 502, "{pin_err}");
    assert_eq!(pin_err["code"], 500);

    let (code, _, labels_err) = send(&app, "POST", "/api/svc/get_labels", &cookie, "{}").await;
    assert_eq!(code, 502, "{labels_err}");
    assert_eq!(labels_err["code"], 500);

    let recorded = fake_sock.recorded.lock().unwrap();
    let cmd_pairs: Vec<(i16, i8)> = recorded.iter().map(|c| (c.cmd, c.sub_cmd)).collect();
    assert_eq!(
        cmd_pairs,
        vec![
            (1715, 0),
            (2140, 0),
            (1715, 0),
            (2140, 0),
            (1715, 0),
            (2140, 0),
        ]
    );
    drop(recorded);
    fake_sock.peer.abort();
}

async fn spawn_push_mobile_socket(
    uid: i32,
) -> (
    u16,
    tokio::sync::mpsc::UnboundedSender<(i16, Value)>,
    Arc<tokio::sync::Notify>,
    Arc<std::sync::atomic::AtomicBool>,
    tokio::task::JoinHandle<()>,
) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;
    use tokio::sync::{Notify, mpsc};
    use crate::mobile::{
        constants::{CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA},
        crypto::{SocketCrypto, pack_chat_element_frame, unpack_chat_element_frame},
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (push_tx, mut push_rx) = mpsc::unbounded_channel::<(i16, Value)>();
    let connected_notify = Arc::new(Notify::new());
    let connected_flag = Arc::new(AtomicBool::new(false));
    let notify_srv = Arc::clone(&connected_notify);
    let flag_srv = Arc::clone(&connected_flag);

    let task = tokio::spawn(async move {
        let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(Duration::from_secs(15), listener.accept()).await
        else {
            return;
        };
        let Ok(Some(bytes)) = tokio::time::timeout(Duration::from_secs(15), async {
            let mut preamble = Vec::new();
            while !preamble.ends_with(b"\r\n\r\n") {
                let b = socket.read_u8().await.ok()?;
                preamble.push(b);
            }
            let size = socket.read_u32_le().await.ok()? as usize;
            if size < 4 {
                return None;
            }
            let mut buf = vec![0_u8; size];
            buf[..4].copy_from_slice(&(size as u32).to_le_bytes());
            socket.read_exact(&mut buf[4..]).await.ok()?;
            Some(buf)
        })
        .await
        else {
            return;
        };

        let (auth_bytes, _, _) =
            SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32]))
                .unwrap();
        let auth = unpack_chat_element_frame(&auth_bytes, SOCKET_KEY_DATA).unwrap();
        let crypto = Arc::new(
            SocketCrypto::new("ks_test_00000001", &STANDARD.encode([0x61_u8; 32])).unwrap(),
        );
        let ack = pack_chat_element_frame(
            b"",
            uid,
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
        if socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.is_err() {
            return;
        }
        if socket
            .write_all(&crypto.seal_data_frame(&ack).unwrap())
            .await
            .is_err()
        {
            return;
        }
        flag_srv.store(true, Ordering::SeqCst);
        notify_srv.notify_waiters();

        let (mut read_half, mut write_half) = socket.into_split();
        let writer_crypto = Arc::clone(&crypto);
        let writer_handle = tokio::spawn(async move {
            while let Some((cmd, payload)) = push_rx.recv().await {
                let body = payload.to_string().into_bytes();
                let ce = pack_chat_element_frame(
                    &body,
                    uid,
                    3,
                    2,
                    cmd,
                    0,
                    9001,
                    0,
                    0,
                    0,
                    0,
                    0,
                    CHAT_ELEMENT_VERSION,
                    SOCKET_KEY_DATA,
                );
                if let Ok(wire) = writer_crypto.seal_data_frame(&ce) {
                    if write_half.write_all(&wire).await.is_err() {
                        break;
                    }
                    let _ = write_half.flush().await;
                }
            }
        });

        loop {
            let Ok(Ok(size_u32)) =
                tokio::time::timeout(Duration::from_secs(15), read_half.read_u32_le()).await
            else {
                break;
            };
            let size = size_u32 as usize;
            if size < 4 {
                break;
            }
            let mut frame_bytes = vec![0_u8; size];
            frame_bytes[..4].copy_from_slice(&size_u32.to_le_bytes());
            let Ok(Ok(_)) = tokio::time::timeout(
                Duration::from_secs(5),
                read_half.read_exact(&mut frame_bytes[4..]),
            )
            .await
            else {
                break;
            };
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&frame_bytes).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if matches!(frame.cmd, 2 | 121 | 122 | 224) {
                continue;
            }
        }
        writer_handle.abort();
    });

    (port, push_tx, connected_notify, connected_flag, task)
}

#[tokio::test]
async fn mobile_conv_get_last_seen_reaction_syncs_push_137_for_user_and_group() {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let (port, push_tx, connected_notify, connected_flag, socket_task) =
        spawn_push_mobile_socket(100).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let notified = connected_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if connected_flag.load(Ordering::SeqCst) {
                break;
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    })
    .await
    .expect("timed out waiting for fake push mobile socket");

    let (code, _, empty_resp) =
        send(&app, "POST", "/api/svc/get_last_seen_reaction", &cookie, "{}").await;
    assert_eq!(code, 200, "{empty_resp}");
    assert_eq!(empty_resp["data"]["oneone"], json!({}));
    assert_eq!(empty_resp["data"]["group"], json!({}));
    assert_eq!(empty_resp["data"]["items"], json!([]));

    push_tx
        .send((137, json!({"id": "201", "msgId": "5001"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "group_901", "msgId": "6001"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "201", "msgId": "5009"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "201", "msgId": "5002"})))
        .unwrap();

    let synced = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (c, _, resp) =
                send(&app, "POST", "/api/svc/get_last_seen_reaction", &cookie, "{}").await;
            assert_eq!(c, 200, "{resp}");
            if resp["data"]["oneone"]["201"] == "5009"
                && resp["data"]["group"]["901"] == "6001"
            {
                break resp;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("timed out waiting for push 137 last_seen_reaction");

    tokio::time::sleep(Duration::from_millis(30)).await;
    let (code, _, after_stale) =
        send(&app, "POST", "/api/svc/get_last_seen_reaction", &cookie, "{}").await;
    assert_eq!(code, 200, "{after_stale}");
    assert_eq!(after_stale["data"]["oneone"]["201"], "5009");
    assert_eq!(after_stale["data"]["group"]["901"], "6001");
    assert_eq!(synced["data"]["users"]["201"], "5009");
    assert_eq!(synced["data"]["groups"]["901"], "6001");

    let (code, _, user_only) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        r#"{"user_ids":["201"]}"#,
    )
    .await;
    assert_eq!(code, 200, "{user_only}");
    assert_eq!(user_only["data"]["oneone"], json!({"201": "5009"}));
    assert_eq!(user_only["data"]["group"], json!({}));
    assert_eq!(
        user_only["data"]["items"],
        json!([{"thread_type": "user", "id": "201", "msg_id": "5009"}])
    );

    let (code, _, group_only) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        r#"{"group_ids":["901"]}"#,
    )
    .await;
    assert_eq!(code, 200, "{group_only}");
    assert_eq!(group_only["data"]["oneone"], json!({}));
    assert_eq!(group_only["data"]["group"], json!({"901": "6001"}));
    assert_eq!(
        group_only["data"]["items"],
        json!([{"thread_type": "group", "id": "901", "msg_id": "6001"}])
    );

    let (code, _, thread_group) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        r#"{"thread_id":"901","type":"group"}"#,
    )
    .await;
    assert_eq!(code, 200, "{thread_group}");
    assert_eq!(thread_group["data"]["oneone"], json!({}));
    assert_eq!(thread_group["data"]["group"], json!({"901": "6001"}));

    let _ = send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    socket_task.abort();
}

#[tokio::test]
async fn mobile_conv_get_last_seen_reaction_filters_params_param_and_ignores_non_numeric_push() {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let (port, push_tx, connected_notify, connected_flag, socket_task) =
        spawn_push_mobile_socket(100).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let notified = connected_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if connected_flag.load(Ordering::SeqCst) {
                break;
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    })
    .await
    .expect("timed out waiting for fake push mobile socket");

    push_tx
        .send((137, json!({"id": "201", "msgId": "5009"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "201", "msgId": "abc"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "201", "msgId": "5002"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "202", "msgId": "5020"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "group_901", "msgId": "6001"})))
        .unwrap();
    push_tx
        .send((137, json!({"id": "group_902", "msgId": "6002"})))
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (c, _, resp) =
                send(&app, "POST", "/api/svc/get_last_seen_reaction", &cookie, "{}").await;
            assert_eq!(c, 200, "{resp}");
            if resp["data"]["oneone"]["201"] == "5009"
                && resp["data"]["oneone"]["202"] == "5020"
                && resp["data"]["group"]["901"] == "6001"
                && resp["data"]["group"]["902"] == "6002"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("timed out waiting for push 137 last_seen_reaction");

    tokio::time::sleep(Duration::from_millis(30)).await;
    let (code, _, after_stale) =
        send(&app, "POST", "/api/svc/get_last_seen_reaction", &cookie, "{}").await;
    assert_eq!(code, 200, "{after_stale}");
    assert_eq!(after_stale["data"]["oneone"]["201"], "5009");

    let body_user = json!({
        "params": {
            "param": json!({"group": [], "oneone": ["201"]}).to_string()
        }
    })
    .to_string();
    let (code, _, user_only) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        body_user.clone(),
    )
    .await;
    assert_eq!(code, 200, "{user_only}");
    assert_eq!(user_only["data"]["oneone"], json!({"201": "5009"}));
    assert_eq!(user_only["data"]["group"], json!({}));
    assert_eq!(
        user_only["data"]["items"],
        json!([{"thread_type": "user", "id": "201", "msg_id": "5009"}])
    );

    let body_group = json!({
        "params": {
            "param": json!({"group": ["901"], "oneone": []}).to_string()
        }
    })
    .to_string();
    let (code, _, group_only) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        body_group.clone(),
    )
    .await;
    assert_eq!(code, 200, "{group_only}");
    assert_eq!(group_only["data"]["oneone"], json!({}));
    assert_eq!(group_only["data"]["group"], json!({"901": "6001"}));
    assert_eq!(
        group_only["data"]["items"],
        json!([{"thread_type": "group", "id": "901", "msg_id": "6001"}])
    );

    let body_both = json!({
        "params": {
            "param": json!({"group": ["group_902"], "oneone": ["202"]}).to_string()
        }
    })
    .to_string();
    let (code, _, both) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        body_both.clone(),
    )
    .await;
    assert_eq!(code, 200, "{both}");
    assert_eq!(both["data"]["oneone"], json!({"202": "5020"}));
    assert_eq!(both["data"]["group"], json!({"902": "6002"}));

    let body_empty = json!({
        "params": {
            "param": json!({"group": [], "oneone": []}).to_string()
        }
    })
    .to_string();
    let (code, _, empty_filter) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        body_empty.clone(),
    )
    .await;
    assert_eq!(code, 200, "{empty_filter}");
    assert_eq!(empty_filter["data"]["oneone"], json!({}));
    assert_eq!(empty_filter["data"]["group"], json!({}));
    assert_eq!(empty_filter["data"]["items"], json!([]));

    let body_obj = json!({
        "params": {
            "param": {"group": ["901"], "oneone": []}
        }
    })
    .to_string();
    let (code, _, obj_filter) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        body_obj.clone(),
    )
    .await;
    assert_eq!(code, 200, "{obj_filter}");
    assert_eq!(obj_filter["data"]["oneone"], json!({}));
    assert_eq!(obj_filter["data"]["group"], json!({"901": "6001"}));

    let body_bad_str = json!({"params": {"param": "not-json"}}).to_string();
    let (code, _, bad_str) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        body_bad_str.clone(),
    )
    .await;
    assert_eq!(code, 400, "{bad_str}");

    let body_bad_arr = json!({"params": {"param": "[1,2]"}}).to_string();
    let (code, _, bad_arr) = send(
        &app,
        "POST",
        "/api/svc/get_last_seen_reaction",
        &cookie,
        body_bad_arr.clone(),
    )
    .await;
    assert_eq!(code, 400, "{bad_arr}");

    let _ = send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    socket_task.abort();
}

#[tokio::test]
async fn mobile_conv_update_auto_delete_chat_uses_ms_and_unwrapped_msginfo_ts() {
    let replies = vec![FakeSocketReply::Json(json!({
        "error_code": 0,
        "data": {
            "ts": 1_730_538_900_000_i64,
            "msgInfo": {
                "msg": { "vi": "%s đặt thời gian tự xóa là %s" },
                "highLightsV2": [
                    { "uid": 100, "dpn": "Tôi", "type": 0 },
                    { "uid": "", "dpn": "1 ngày", "type": 0 }
                ],
                "actions": [
                    { "actionType": "action.open.setting.disappear.msg", "actionLabel": "Thay đổi" }
                ]
            }
        }
    }))];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let payload = json!({
        "thread_id": "901",
        "type": "group",
        "ngay": 1
    })
    .to_string();
    let (code, _, resp) = send(
        &app,
        "POST",
        "/api/svc/update_auto_delete_chat",
        &cookie,
        payload.clone(),
    )
    .await;
    assert_eq!(code, 200, "update_auto_delete_chat failed: {resp}");
    assert_eq!(resp["ok"], true, "{resp}");

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(&recorded[0].body[16..24], &86_400_000_i64.to_le_bytes());
    }

    let store = Store::open(&root.0, "100").unwrap();
    assert_eq!(
        store.get_conversation_ttl("group", "901"),
        Ok(Some(86_400_000))
    );
    let (hist, _) = store.history("group", "901", 10, 0, None).unwrap();
    assert_eq!(hist.len(), 1, "{hist:?}");
    assert_eq!(hist[0]["id"], "ttl_1730538900000");
    assert_eq!(hist[0]["kind"], "system");
    assert_eq!(hist[0]["text"], "Bạn đặt thời gian tự xóa là 1 ngày");
    assert!((hist[0]["time"].as_f64().unwrap() - 1_730_538_900.002).abs() < 0.01);
    assert_eq!(
        hist[0]["system_event"]["section_header"],
        "TIN NHẮN TỰ XÓA"
    );
    assert_eq!(hist[0]["system_event"]["action"]["label"], "Thay đổi");

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_conv_get_auto_delete_chat_maps_ids_and_syncs_store() {
    let root = Fixture::new();
    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(
            IdKind::Group,
            "8156436988918976359",
            "901",
            None,
            1_700_000_000.0,
        )
        .unwrap();
    id_map
        .upsert_manual(
            IdKind::User,
            "7156436988918976359",
            "201",
            None,
            1_700_000_000.0,
        )
        .unwrap();

    let replies = vec![FakeSocketReply::Json(json!({
        "error_code": 0,
        "data": {
            "group": { "901": 86_400_000 },
            "oneone": { "201": { "ttl": 604_800_000, "ts": 1_730_538_900_000_i64 } }
        }
    }))];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, resp) = send(
        &app,
        "POST",
        "/api/svc/get_auto_delete_chat",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(code, 200, "get_auto_delete_chat failed: {resp}");
    assert_eq!(resp["ok"], true, "{resp}");
    assert_eq!(resp["data"]["group"]["8156436988918976359"], 86_400_000);
    assert!(resp["data"]["group"].get("901").is_none(), "{resp}");
    assert_eq!(
        resp["data"]["oneone"]["7156436988918976359"]["ttl"],
        604_800_000
    );

    let store = Store::open(&root.0, "100").unwrap();
    assert_eq!(
        store.get_conversation_ttl("group", "8156436988918976359"),
        Ok(Some(86_400_000))
    );
    assert_eq!(
        store.get_conversation_ttl("user", "7156436988918976359"),
        Ok(Some(604_800_000))
    );

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_conv_auto_delete_30_days_2061_convers_and_hidden_pin_normalization() {
    use crate::mobile::id_map::{IdKind, IdMapStore};

    let replies = vec![
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "oneone": {"201": 86_400_000_u64},
                "group": {"901": 2_592_000_000_u64}
            }
        })),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;

    let fake_http = FakeZalo::spawn(Router::new().route(
        "/api/setting/hidden/getAll",
        axum::routing::get(|| async {
            Json(json!({
                "error_code": 0,
                "data": {
                    "hiddens": [
                        {"sourceId": 201, "type": 1},
                        {"sourceId": "901", "type": 2}
                    ],
                    "pin": "81DC9BDB52D04DC20036DBD8313ED055"
                }
            }))
        }),
    ))
    .await;
    let http_base = format!("http://{}", fake_http.addr);
    let session = session_with_fake_socket_and_http(
        100,
        port,
        Some(&http_base),
        &["system_setting_s", "fe_gr"],
    );

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    const PC_UID: &str = "7156436988918976359";
    const PC_GID: &str = "8156436988918976359";
    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(IdKind::User, PC_UID, "201", None, 1_700_000_000.0)
        .unwrap();
    id_map
        .upsert_manual(IdKind::Group, PC_GID, "901", None, 1_700_000_000.0)
        .unwrap();

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. 2061/0 get_auto_delete_chat keeps oneone/group and normalizes canonical convers
    let (c, _, ad_get) = send(&app, "POST", "/api/svc/get_auto_delete_chat", &cookie, "{}").await;
    assert_eq!(c, 200, "{ad_get}");
    assert_eq!(ad_get["data"]["oneone"][PC_UID], 86_400_000_u64);
    assert_eq!(ad_get["data"]["group"][PC_GID], 2_592_000_000_u64);
    let convers = ad_get["data"]["convers"].as_array().unwrap();
    assert_eq!(convers.len(), 2, "{ad_get}");
    assert!(convers.contains(&json!({
        "destId": PC_UID,
        "isGroup": 0,
        "ttl": 86_400_000_u64
    })));
    assert!(convers.contains(&json!({
        "destId": PC_GID,
        "isGroup": 1,
        "ttl": 2_592_000_000_u64
    })));

    // 2. 2060/0 update_auto_delete_chat supports ngay=30 and ttl=2592000000 in ms
    let (c, _, ad_30) = send(
        &app,
        "POST",
        "/api/svc/update_auto_delete_chat",
        &cookie,
        json!({"thread_id": PC_GID, "type": "group", "ngay": 30}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{ad_30}");
    let (c, _, ad_30_ttl) = send(
        &app,
        "POST",
        "/api/svc/update_auto_delete_chat",
        &cookie,
        json!({"thread_id": PC_UID, "type": "user", "ttl": 2_592_000_000_u64}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{ad_30_ttl}");

    // 3. get_hidden_conversations normalizes hiddens + pin_hash + has_pin + threads
    let (c, _, hidden) = send(
        &app,
        "POST",
        "/api/svc/get_hidden_conversations",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{hidden}");
    assert_eq!(
        hidden["data"]["pin_hash"],
        "81dc9bdb52d04dc20036dbd8313ed055"
    );
    assert_eq!(hidden["data"]["has_pin"], true);
    assert_eq!(
        hidden["data"]["hidden_items"],
        json!([
            {"thread_id": PC_UID, "type": "user"},
            {"thread_id": PC_GID, "type": "group"}
        ])
    );
    assert_eq!(hidden["data"]["threads"], json!([PC_UID, PC_GID]));

    let recorded = fake_sock.recorded.lock().unwrap();
    assert_eq!(recorded.len(), 3);
    assert_eq!((recorded[0].cmd, recorded[0].sub_cmd), (2061, 0));
    assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (2060, 0));
    assert_eq!(&recorded[1].body[16..24], &(2_592_000_000_i64).to_le_bytes());
    assert_eq!((recorded[2].cmd, recorded[2].sub_cmd), (2060, 0));
    assert_eq!(&recorded[2].body[16..24], &(2_592_000_000_i64).to_le_bytes());

    drop(recorded);
    fake_sock.peer.abort();
}

async fn next_sse_event<S, B, E>(stream: &mut S, buf: &mut String, event_name: &str) -> Value
where
    S: futures_util::Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Debug,
{
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            while let Some(pos) = buf.find("\n\n") {
                let block = buf[..pos].to_owned();
                buf.drain(..pos + 2);
                if block
                    .lines()
                    .any(|l| l.trim() == format!("event: {event_name}"))
                {
                    if let Some(data_line) = block.lines().find_map(|l| l.strip_prefix("data: ")) {
                        return serde_json::from_str::<Value>(data_line).unwrap();
                    }
                }
            }
            let chunk = stream.next().await.unwrap().unwrap();
            buf.push_str(&String::from_utf8_lossy(chunk.as_ref()));
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for SSE event `{event_name}`"))
}

#[tokio::test]
async fn mobile_conv_get_auto_delete_chat_clears_absent_threads_to_zero_and_emits_sse() {
    const PC_GID: &str = "8156436988918976359";
    const PC_UID: &str = "7156436988918976359";

    let root = Fixture::new();
    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(IdKind::Group, PC_GID, "901", None, 1_700_000_000.0)
        .unwrap();
    id_map
        .upsert_manual(IdKind::User, PC_UID, "201", None, 1_700_000_000.0)
        .unwrap();

    {
        let store = Store::open(&root.0, "100").unwrap();
        store
            .set_conversation_ttl("group", PC_GID, 86_400_000_i64, 1_730_538_000.0)
            .unwrap();
        store
            .set_conversation_ttl("user", PC_UID, 604_800_000_i64, 1_730_538_000.0)
            .unwrap();
        store
            .record(
                "group",
                PC_GID,
                &json!({
                    "id": "m_grp_1",
                    "sender_id": PC_UID,
                    "kind": "text",
                    "text": "Tin nhom",
                    "time": 1_730_538_000.0
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                PC_UID,
                &json!({
                    "id": "m_usr_1",
                    "sender_id": PC_UID,
                    "sender_name": "Ban 201",
                    "kind": "text",
                    "text": "Tin rieng",
                    "time": 1_730_538_001.0
                }),
            )
            .unwrap();
    }

    let replies = vec![
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "group": {},
                "oneone": { "201": 604_800_000_i64 }
            }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "group": {},
                "oneone": {}
            }
        })),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let sse = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/events?account=100")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse.status(), StatusCode::OK);
    let mut sse_stream = sse.into_body().into_data_stream();
    let mut sse_buf = String::new();
    let first_chunk = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first_text = String::from_utf8_lossy(first_chunk.as_ref());
    assert!(first_text.contains("retry: 2000"), "{first_text}");
    sse_buf.push_str(&first_text);

    // Lần 1: máy chủ chỉ còn giữ 1-1 "201", bỏ nhóm "901" -> nhóm reset về 0 và phát SSE.
    let (code1, _, resp1) = send(
        &app,
        "POST",
        "/api/svc/get_auto_delete_chat",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(code1, 200, "get_auto_delete_chat #1 failed: {resp1}");
    assert_eq!(resp1["ok"], true, "{resp1}");
    assert_eq!(resp1["data"]["oneone"][PC_UID], 604_800_000_i64);

    let store = Store::open(&root.0, "100").unwrap();
    assert_eq!(store.get_conversation_ttl("group", PC_GID), Ok(Some(0)));
    assert_eq!(
        store.get_conversation_ttl("user", PC_UID),
        Ok(Some(604_800_000))
    );

    let ev1 = next_sse_event(&mut sse_stream, &mut sse_buf, "auto_delete_ttl").await;
    assert_eq!(ev1["thread_type"], "group", "{ev1}");
    assert_eq!(ev1["thread_id"], PC_GID, "{ev1}");
    assert_eq!(ev1["ttl"], 0, "{ev1}");

    let (conv_code1, _, conv1) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(conv_code1, 200, "{conv1}");
    let threads1 = conv1["threads"].as_array().unwrap();
    let grp1 = threads1
        .iter()
        .find(|t| t["thread_type"] == "group" && t["thread_id"] == PC_GID)
        .expect("missing group thread in /api/conversations");
    assert!(grp1.get("auto_delete_ttl").is_none(), "{grp1}");
    let usr1 = threads1
        .iter()
        .find(|t| t["thread_type"] == "user" && t["thread_id"] == PC_UID)
        .expect("missing user thread in /api/conversations");
    assert_eq!(usr1["auto_delete_ttl"], 604_800_000_i64, "{usr1}");

    // Lần 2: cả "group" và "oneone" đều rỗng -> 1-1 cũng reset về 0 và phát SSE.
    let (code2, _, resp2) = send(
        &app,
        "POST",
        "/api/svc/get_auto_delete_chat",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(code2, 200, "get_auto_delete_chat #2 failed: {resp2}");
    assert_eq!(resp2["ok"], true, "{resp2}");

    assert_eq!(store.get_conversation_ttl("group", PC_GID), Ok(Some(0)));
    assert_eq!(store.get_conversation_ttl("user", PC_UID), Ok(Some(0)));

    let ev2 = next_sse_event(&mut sse_stream, &mut sse_buf, "auto_delete_ttl").await;
    assert_eq!(ev2["thread_type"], "user", "{ev2}");
    assert_eq!(ev2["thread_id"], PC_UID, "{ev2}");
    assert_eq!(ev2["ttl"], 0, "{ev2}");

    let (conv_code2, _, conv2) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(conv_code2, 200, "{conv2}");
    let threads2 = conv2["threads"].as_array().unwrap();
    let grp2 = threads2
        .iter()
        .find(|t| t["thread_type"] == "group" && t["thread_id"] == PC_GID)
        .expect("missing group thread in /api/conversations after reset");
    assert!(grp2.get("auto_delete_ttl").is_none(), "{grp2}");
    let usr2 = threads2
        .iter()
        .find(|t| t["thread_type"] == "user" && t["thread_id"] == PC_UID)
        .expect("missing user thread in /api/conversations after reset");
    assert!(usr2.get("auto_delete_ttl").is_none(), "{usr2}");

    let recorded = fake_sock.recorded.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!((recorded[0].cmd, recorded[0].sub_cmd), (2061, 0));
    assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (2061, 0));
    drop(recorded);

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_conv_auto_delete_sync_startup_12h_window_and_logout_reset() {
    use crate::{
        events::EventHub,
        mobile::{
            MobileRuntime,
            constants::AUTO_DELETE_SYNC_TTL_MS,
            conv_ops::build_get_auto_delete_chat_params,
            session::{MobileSessionStore, MobileStateFile},
        },
        webhooks::Webhooks,
    };

    const PC_GID: &str = "8156436988918976359";
    const PC_UID: &str = "7156436988918976359";

    let root = Fixture::new();
    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(IdKind::Group, PC_GID, "901", None, 1_700_000_000.0)
        .unwrap();
    id_map
        .upsert_manual(IdKind::User, PC_UID, "201", None, 1_700_000_000.0)
        .unwrap();

    let replies = vec![
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "group": { "901": 86_400_000_i64 },
                "oneone": { "201": { "ttl": 604_800_000_i64, "ts": 1_730_538_900_000_i64 } }
            }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "group": {},
                "oneone": { "201": 604_800_000_i64 }
            }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "group": {},
                "oneone": { "201": 604_800_000_i64 }
            }
        })),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();

    let events = Arc::new(EventHub::default());
    let sub = events.subscribe(Some("100".to_owned())).unwrap();
    let rt = MobileRuntime::new(
        root.0.clone(),
        root.0.join("proxy.json"),
        Arc::clone(&events),
        Some("100".to_owned()),
    );
    rt.set_chat_hooks(Webhooks::open(&root.0, &json!({})));

    // 1. Lần 1: đồng bộ 2061/0 (5B LE), ghi Store & phát SSE auto_delete_ttl.
    assert!(rt.sync_auto_delete_chat(false).await.unwrap());
    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd), (2061, 0));
        assert_eq!(recorded[0].body, build_get_auto_delete_chat_params());
        assert_eq!(recorded[0].body.len(), 5);
    }

    let store = Store::open(&root.0, "100").unwrap();
    assert_eq!(store.get_conversation_ttl("group", PC_GID), Ok(Some(86_400_000)));
    assert_eq!(store.get_conversation_ttl("user", PC_UID), Ok(Some(604_800_000)));

    let mut ttl_events = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while ttl_events.len() < 2 {
            let ev = sub.next().await;
            if ev["type"] == "auto_delete_ttl" {
                ttl_events.push(ev);
            }
        }
    })
    .await
    .unwrap();
    assert!(ttl_events.iter().any(|ev| {
        ev["thread_type"] == "group" && ev["thread_id"] == PC_GID && ev["ttl"] == 86_400_000_i64
    }));
    assert!(ttl_events.iter().any(|ev| {
        ev["thread_type"] == "user" && ev["thread_id"] == PC_UID && ev["ttl"] == 604_800_000_i64
    }));

    // 2. Lần 2 gọi ngay: bị chặn bởi cửa sổ 12h.
    assert!(!rt.sync_auto_delete_chat(false).await.unwrap());
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 1);

    // 3. Quá cửa sổ 12h: gửi 2061/0 lần 2, reset hội thoại vắng mặt về 0.
    let (cur_gen, _) = rt.session_with_gen().unwrap();
    let old_ms = (crate::auth::now() * 1000.0) as i64 - AUTO_DELETE_SYNC_TTL_MS - 1_000;
    rt.set_auto_delete_sync_timestamps_for_test(cur_gen, old_ms, 0);
    assert!(rt.sync_auto_delete_chat(false).await.unwrap());
    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (2061, 0));
    }
    assert_eq!(store.get_conversation_ttl("group", PC_GID), Ok(Some(0)));
    assert_eq!(store.get_conversation_ttl("user", PC_UID), Ok(Some(604_800_000)));

    let reset_ev = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let ev = sub.next().await;
            if ev["type"] == "auto_delete_ttl" {
                break ev;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(reset_ev["thread_type"], "group");
    assert_eq!(reset_ev["thread_id"], PC_GID);
    assert_eq!(reset_ev["ttl"], 0_i64);

    // 4. force = true vượt cửa sổ 12h.
    assert!(rt.sync_auto_delete_chat(true).await.unwrap());
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 3);

    // 5. logout() reset state và dừng mọi tác vụ nền.
    rt.logout().await.unwrap();
    assert_eq!(rt.background_task_count(), 0);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_conv_ack_cloud_onboarding_caches_and_respects_force_refresh() {
    let mut session = sample_mobile_session(109);
    let capture = ConvHttpCapture {
        zcid: session.zcid.clone(),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(fake_conv_http_handler)
            .with_state(capture.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    session.mfetch_host = base.clone();
    session.service_hosts.insert("zcloud".into(), base);

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for payload in ["{}", "{}", r#"{"forceRefresh":true}"#] {
        let (code, _, resp) = send(
            &app,
            "POST",
            "/api/svc/ack_cloud_onboarding",
            &cookie,
            payload,
        )
        .await;
        assert_eq!(code, 200, "{payload}: {resp}");
        assert_eq!(resp["data"]["acked"], true, "{payload}: {resp}");
    }

    let calls = capture.calls.lock().unwrap();
    let paths: Vec<&str> = calls.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/cloudmedia/keys/v1/authenticate",
            "/cloudmedia/onboarding/ack/v1",
            "/cloudmedia/onboarding/ack/v1",
            "/cloudmedia/keys/v1/authenticate",
            "/cloudmedia/onboarding/ack/v1",
        ]
    );
    for idx in [1_usize, 2, 4] {
        assert_eq!(
            calls[idx].headers.get("cloud-viewer-key").map(String::as_str),
            Some("vk_fetched_123"),
            "call {idx} missing cloud-viewer-key"
        );
    }
}
