use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::Request,
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};
use serde_json::{Value, json};

use super::{
    mobile_test_harness::{
        FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
        spawn_fake_mobile_http, spawn_fake_mobile_socket,
    },
    mobile_timeline_tests::sample_mobile_session,
    router, router_with_endpoints,
    tests::{login_ok, send},
};
use crate::{
    accounts::SessionMode,
    mobile::{
        crypto::{decrypt_zcid_params, encrypt_zcid_params},
        sticker_ops::*,
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
    zalo::{crypto as zalo_crypto, http::ZaloEndpoints},
};

fn assert_default_guggy_rest_shape(resp: &Value, expected_id: &str) {
    assert_eq!(resp["ok"], true, "{resp}");
    assert_eq!(resp["action"], "get_default_guggy_gifs", "{resp}");
    assert_eq!(resp["data"]["guggys"][0]["id"], expected_id, "{resp}");
    assert_eq!(resp["data"]["guggys"][0]["guggy_id"], expected_id, "{resp}");
    assert_eq!(resp["data"]["content"][0]["id"], expected_id, "{resp}");
    assert_eq!(resp["data"]["items"][0]["id"], expected_id, "{resp}");
}

#[tokio::test]
async fn mobile_sticker_capabilities_and_not_applicable_gates() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, caps) = send(&app, "GET", "/api/account/100/mode", &cookie, "").await;
    assert_eq!(code, 200, "{caps}");
    assert_eq!(caps["mode"], "mobile");

    let list = caps["capabilities"].as_array().unwrap();
    let enabled_19 = [
        "get_stickers",
        "get_sticker_categories_v2",
        "get_stickers_detail",
        "get_sticker_category_detail",
        "get_recommended_stickers",
        "get_sticker_suggest_keywords",
        "get_sticker_suggestion",
        "get_sticker_hello",
        "get_a_i_sticker_list",
        "get_personalized_sticker_list",
        "update_personalized_sticker_list",
        "search_sticker",
        "get_tenor_sticker_mapping",
        "get_message_effects",
        "get_message_effect_by_id",
        "search_gifs",
        "get_trending_gifs",
        "search_guggy_gifs",
        "get_default_guggy_gifs",
    ];
    assert_eq!(enabled_19.len(), 19);
    for action in enabled_19 {
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == true),
            "expected {action} to have mobile == true in {caps}"
        );
    }

    let not_applicable_4 = [
        "get_gif_categories",
        "get_gif_dictionaries",
        "get_gifs_by_category",
        "get_gifs_by_dictionary",
    ];
    for action in not_applicable_4 {
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == false),
            "expected {action} to have mobile == false"
        );
        assert!(!super::account_mode::supports(SessionMode::Mobile, action));
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "khong_ap_dung_dien_thoai", "{action}: {body}");
    }
}

#[tokio::test]
async fn mobile_sticker_socket_actions_end_to_end() {
    let replies = vec![
        // 1. get_stickers (177/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "cates": [{ "id": 1, "name": "Basic" }] }
        })),
        // 2. get_sticker_categories_v2 (177/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "cates": [{ "id": 2, "name": "V2 Pack" }] }
        })),
        // 3. get_stickers_detail cate_id=3 -> 175/0 + 172/4
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "cate": { "id": 3, "name": "Ami" } }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "list": [{ "id": 301, "type": 7 }], "version": 9 }
        })),
        // 4. get_sticker_category_detail cateId=4 -> 175/0 + 172/4
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "cate": { "id": 4, "name": "Qoobee" } }
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "list": [{ "id": 401, "type": 2 }], "version": 4 }
        })),
        // 5. get_recommended_stickers (176/1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "cates": [{ "id": 5, "name": "Hot" }] }
        })),
        // 6. get_sticker_suggestion (1400/5)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "stickers": [{ "id": 601, "cateId": 5 }] }
        })),
        // 6b. get_sticker_suggestion via ZCA options object (1400/5)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "stickers": [{ "id": 602, "cateId": 5 }] }
        })),
        // 7. get_sticker_hello default "hello" (1400/5)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "stickers": [{ "id": 701, "text": "hello" }] }
        })),
        // 8. get_sticker_hello explicit "hi" (1400/5)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "stickers": [{ "id": 702, "text": "hi" }] }
        })),
        // 9. get_a_i_sticker_list (1484/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "items": [{ "id": 801, "isAI": true }] }
        })),
        // 10. get_personalized_sticker_list (1411/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "cates": [11, 22], "version": 5 }
        })),
        // 11. update_personalized_sticker_list (1412/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "version": 6 }
        })),
        // 12. search_sticker (1480/4, completionType=0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "stickers": [{ "id": 901, "text": "cat" }] }
        })),
        // 13. get_tenor_sticker_mapping (1419/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "mapping": [{ "tenor": "haha", "stickerId": 99 }] }
        })),
        // 14. get_message_effects [10, 20] (1418/1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "effects": [{ "id": 10 }, { "id": 20 }] }
        })),
        // 15. get_message_effects {} (1418/1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "effects": [{ "id": 1 }, { "id": 2 }] }
        })),
        // 16. get_message_effect_by_id id=42 (1418/1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "effects": [{ "id": 42, "name": "Heart" }] }
        })),
        // 17. search_gifs (1480/4, completionType=1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "content": [{ "type": 1, "content": { "gifId": "gif_1" } }] }
        })),
        // 18. get_trending_gifs (1480/4, completionType=1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "content": [{ "type": 1, "content": { "gifId": "trend_1" } }] }
        })),
        // 19. search_guggy_gifs (1480/4, completionType=3)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "content": [{ "type": 3, "content": { "guggy_id": "gug_1" } }] }
        })),
        // 20. get_default_guggy_gifs (1480/4, completionType=3)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "content": [{
                    "type": 3,
                    "content": {
                        "guggy_id": "gug_def_1",
                        "thumb": { "url": "https://cdn.zalo.invalid/def_t.webp" }
                    }
                }]
            }
        })),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let mut session = session_with_fake_socket_and_http(100, port, None, &[]);
    let zcid_for_settings = session.zcid.clone();
    let (fake_http, settings_calls) =
        spawn_fake_mobile_http(&session.zcid, move |path, _query, post| {
            if path == "/api/settings/getListZaloSettings" {
                let list_key = post
                    .get("listKeyLv0")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let inner = if list_key.contains("emoticonEffect") {
                    json!({
                        "settings": {
                            "emoticonEffect": { "smile": 1, "heart": 2 }
                        }
                    })
                } else if list_key.contains("searchFunctions") {
                    json!({
                        "settings": {
                            "searchFunctions": [
                                { "command": "@GIF", "completionType": 1, "empty_keyword": "trending" },
                                { "command": "@GUGGY", "completionType": 3, "empty_keyword": "hello" }
                            ]
                        }
                    })
                } else {
                    json!({ "settings": {} })
                };
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": encrypt_zcid_params(&inner, &zcid_for_settings).unwrap(),
                    }),
                )
            } else {
                (
                    StatusCode::NOT_FOUND,
                    json!({ "error_code": 404, "unexpected": path }),
                )
            }
        })
        .await;
    let http_base = format!("http://{}", fake_http.addr);
    session
        .service_hosts
        .insert("register_talk_m_s".into(), http_base.clone());
    session
        .service_hosts
        .insert("suggest_sticker".into(), http_base);

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_stickers
    let (c, _, r) = send(&app, "POST", "/api/svc/get_stickers", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["cates"][0]["id"], 1);

    // 2. get_sticker_categories_v2
    let (c, _, r) = send(&app, "POST", "/api/svc/get_sticker_categories_v2", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["cates"][0]["id"], 2);

    // 3. get_stickers_detail (cate_id)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_stickers_detail",
        &cookie,
        r#"{"sticker_album":"3"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["cate"]["name"], "Ami");
    assert_eq!(r["data"]["list"][0]["id"], 301);
    assert_eq!(r["data"]["version"], 9);

    // 4. get_sticker_category_detail
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_sticker_category_detail",
        &cookie,
        r#"{"cateId":4,"icon_size":24,"version":2}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["cate"]["name"], "Qoobee");
    assert_eq!(r["data"]["list"][0]["id"], 401);

    // 5. get_recommended_stickers
    let (c, _, r) = send(&app, "POST", "/api/svc/get_recommended_stickers", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["cates"][0]["id"], 5);

    // 6. get_sticker_suggestion
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_sticker_suggestion",
        &cookie,
        r#"{"keyword":"vui"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["stickers"][0]["id"], 601);

    // 6b. get_sticker_suggestion (options object)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_sticker_suggestion",
        &cookie,
        r#"{"options":{"keyword":"cute"}}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["stickers"][0]["id"], 602);

    // 7. get_sticker_hello (default "hello")
    let (c, _, r) = send(&app, "POST", "/api/svc/get_sticker_hello", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["stickers"][0]["id"], 701);

    // 8. get_sticker_hello (explicit "hi")
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_sticker_hello",
        &cookie,
        r#"{"keyword":"hi"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["stickers"][0]["id"], 702);

    // 9. get_a_i_sticker_list
    let (c, _, r) = send(&app, "POST", "/api/svc/get_a_i_sticker_list", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["items"][0]["id"], 801);

    // 10. get_personalized_sticker_list
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_personalized_sticker_list",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["cates"], json!([11, 22]));

    // 11. update_personalized_sticker_list
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_personalized_sticker_list",
        &cookie,
        r#"{"stickerCateIds":[11,22],"version":5}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["version"], 6);

    // 12. search_sticker
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/search_sticker",
        &cookie,
        r#"{"keyword":"cat","limit":25,"type":"group"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["stickers"][0]["id"], 901);

    // 13. get_tenor_sticker_mapping
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_tenor_sticker_mapping",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["mapping"][0]["stickerId"], 99);

    // 14. get_message_effects [10, 20]
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_message_effects",
        &cookie,
        r#"{"effect_ids":[10,20]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["effects"][1]["id"], 20);

    // 15. get_message_effects {}
    let (c, _, r) = send(&app, "POST", "/api/svc/get_message_effects", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["effects"][0]["id"], 1);

    // 16. get_message_effect_by_id
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_message_effect_by_id",
        &cookie,
        r#"{"id":42}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["id"], 42);
    assert_eq!(r["data"]["name"], "Heart");

    // 17. search_gifs
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/search_gifs",
        &cookie,
        r#"{"keyword":"dance","limit":12}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["gifs"][0]["id"], "gif_1");

    // 18. get_trending_gifs
    let (c, _, r) = send(&app, "POST", "/api/svc/get_trending_gifs", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["gifs"][0]["id"], "trend_1");

    // 19. search_guggy_gifs
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/search_guggy_gifs",
        &cookie,
        r#"{"keyword":"cheers","limit":8}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["guggys"][0]["id"], "gug_1");

    // 20. get_default_guggy_gifs
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_default_guggy_gifs",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_default_guggy_rest_shape(&r, "gug_def_1");

    // Logout cleanly and wait for mock socket peer.
    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (177, 0, build_sticker_categories_params()),
        (177, 0, build_sticker_categories_params()),
        (175, 0, build_sticker_category_info_params(3)),
        (172, 4, build_sticker_category_stickers_params(3, 18, -1)),
        (175, 0, build_sticker_category_info_params(4)),
        (172, 4, build_sticker_category_stickers_params(4, 24, 2)),
        (176, 1, build_recommended_stickers_params()),
        (1400, 5, build_sticker_suggestion_params("vui").unwrap()),
        (1400, 5, build_sticker_suggestion_params("cute").unwrap()),
        (1400, 5, build_sticker_suggestion_params("hello").unwrap()),
        (1400, 5, build_sticker_suggestion_params("hi").unwrap()),
        (1484, 0, build_ai_sticker_list_params()),
        (1411, 0, build_personalized_sticker_list_params()),
        (
            1412,
            0,
            build_update_personalized_sticker_list_params(5, &[11, 22]).unwrap(),
        ),
        (
            1480,
            4,
            build_sticker_search_params(COMPLETION_TYPE_STICKER, "cat", 25, 1, "").unwrap(),
        ),
        (1419, 0, build_tenor_sticker_mapping_params()),
        (1418, 1, build_message_effects_params(&[10, 20]).unwrap()),
        (1418, 1, build_message_effects_params(&[1, 2]).unwrap()),
        (1418, 1, build_message_effects_params(&[42]).unwrap()),
        (
            1480,
            4,
            build_sticker_search_params(COMPLETION_TYPE_GIF, "dance", 12, 0, "").unwrap(),
        ),
        (
            1480,
            4,
            build_sticker_search_params(
                COMPLETION_TYPE_GIF,
                "trending",
                10,
                0,
                &build_default_search_tracking_json(COMPLETION_TYPE_GIF, "trending"),
            )
            .unwrap(),
        ),
        (
            1480,
            4,
            build_sticker_search_params(COMPLETION_TYPE_GUGGY, "cheers", 8, 0, "").unwrap(),
        ),
        (
            1480,
            4,
            build_sticker_search_params(
                COMPLETION_TYPE_GUGGY,
                "hello",
                10,
                0,
                &build_default_search_tracking_json(COMPLETION_TYPE_GUGGY, "hello"),
            )
            .unwrap(),
        ),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "socket command mismatch at index {idx}"
        );
    }
    let http_recorded = settings_calls.lock().unwrap();
    assert_eq!(http_recorded.len(), 3);
    assert!(
        http_recorded
            .iter()
            .all(|c| c.path == "/api/settings/getListZaloSettings")
    );
}

#[tokio::test]
async fn mobile_sticker_http_keywords_and_cdn_fallback_end_to_end() {
    // Part 1: get_sticker_suggest_keywords (Mode 1 signed GET) + get_stickers_detail sid CDN 16-byte LE header
    let mut session = sample_mobile_session(100);
    let captured_cdn_urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_cdn_urls_srv = Arc::clone(&captured_cdn_urls);

    let fake_cdn = FakeZalo::spawn(Router::new().route(
        "/api/emoticon/sticker",
        get(move |req: Request| {
            let captured_cdn_urls_srv = Arc::clone(&captured_cdn_urls_srv);
            async move {
                captured_cdn_urls_srv
                    .lock()
                    .unwrap()
                    .push(req.uri().to_string());
                let mut buf = Vec::with_capacity(20);
                buf.extend_from_slice(&20_000_i32.to_le_bytes());
                buf.extend_from_slice(&77_i32.to_le_bytes());
                buf.extend_from_slice(&555_i32.to_le_bytes());
                buf.extend_from_slice(&3_i32.to_le_bytes());
                buf.extend_from_slice(b"WEBP");
                (StatusCode::OK, buf).into_response()
            }
        }),
    ))
    .await;

    let (fake_http, http_calls) = spawn_fake_mobile_http(&session.zcid, |path, _query, _post| {
        if path == "/suggestion/v3/getListKeyword" {
            (
                StatusCode::OK,
                json!({ "error_code": 0, "data": { "keywords": ["hello", "vui"] } }),
            )
        } else {
            (
                StatusCode::NOT_FOUND,
                json!({ "error_code": -1, "unexpected": path }),
            )
        }
    })
    .await;

    let suggest_base = format!("http://{}", fake_http.addr);
    let cdn_base = format!("http://{}", fake_cdn.addr);
    session
        .service_hosts
        .insert("suggest_sticker".into(), suggest_base.clone());
    session
        .service_hosts
        .insert("stickers_download".into(), cdn_base.clone());

    let root = Fixture::new();
    seed_mobile_account(&root, session.clone());
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_sticker_suggest_keywords
    let (c, _, kw_resp) = send(
        &app,
        "POST",
        "/api/svc/get_sticker_suggest_keywords",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{kw_resp}");
    assert_eq!(kw_resp["data"]["keywords"], json!(["hello", "vui"]));
    {
        let calls = http_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.method, "GET");
        assert_eq!(call.path, "/suggestion/v3/getListKeyword");
        assert!(call.has_session_cookie);
        assert_eq!(call.query.get("platform_type").map(String::as_str), Some("1"));
        assert_eq!(
            call.query.get("client_version").map(String::as_str),
            Some("261002802")
        );
        assert!(call.query.get("imei").is_some_and(|s| !s.is_empty()));
        assert!(call.query.get("model").is_some_and(|s| !s.is_empty()));
        assert!(call.query.get("sig").is_some_and(|s| !s.is_empty()));
    }

    // 2. get_stickers_detail with sid -> 16-byte LE CDN header
    let (c, _, sid_resp) = send(
        &app,
        "POST",
        "/api/svc/get_stickers_detail",
        &cookie,
        r#"{"sid":555}"#,
    )
    .await;
    assert_eq!(c, 200, "{sid_resp}");
    assert_eq!(sid_resp["data"]["magic"], 20_000);
    assert_eq!(sid_resp["data"]["cid"], 77);
    assert_eq!(sid_resp["data"]["cate_id"], 77);
    assert_eq!(sid_resp["data"]["sid"], 555);
    assert_eq!(sid_resp["data"]["type"], 3);
    assert_eq!(
        captured_cdn_urls.lock().unwrap().as_slice(),
        ["/api/emoticon/sticker?eid=555&size=130"]
    );

    // Part 2: CDN 404 falls back to Mode 2 GET {suggest_sticker_host}/api/message/sticker/sticker_detail
    let zcid_for_fallback = session.zcid.clone();
    let (fake_fallback_http, fallback_calls) =
        spawn_fake_mobile_http(&zcid_for_fallback, |path, _query, _post| {
            if path == "/api/message/sticker/sticker_detail" {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": { "id": 555, "cateId": 88, "stickerWebpUrl": "https://cdn.zalo.invalid/555.webp" }
                    }),
                )
            } else {
                (StatusCode::NOT_FOUND, json!({ "error_code": 404 }))
            }
        })
        .await;

    let mut session2 = sample_mobile_session(100);
    let fallback_base = format!("http://{}", fake_fallback_http.addr);
    session2
        .service_hosts
        .insert("suggest_sticker".into(), fallback_base.clone());
    session2
        .service_hosts
        .insert("stickers_download".into(), fallback_base);

    let root2 = Fixture::new();
    seed_mobile_account(&root2, session2);
    let app2 = router(root2.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie2 = login_ok(&app2).await;

    let (c, _, fb_resp) = send(
        &app2,
        "POST",
        "/api/svc/get_stickers_detail",
        &cookie2,
        r#"{"sticker_id":555}"#,
    )
    .await;
    assert_eq!(c, 200, "{fb_resp}");
    assert_eq!(fb_resp["data"]["id"], 555);
    assert_eq!(fb_resp["data"]["cateId"], 88);

    let calls2 = fallback_calls.lock().unwrap();
    assert_eq!(calls2.len(), 2);
    assert_eq!(calls2[0].path, "/api/emoticon/sticker");
    assert_eq!(calls2[1].method, "GET");
    assert_eq!(calls2[1].path, "/api/message/sticker/sticker_detail");
    assert!(calls2[1].has_session_cookie);
    assert!(calls2[1].has_zcid_header);
    assert_eq!(
        calls2[1].query.get("encryptParams").map(String::as_str),
        Some("1")
    );
    assert!(calls2[1].query.get("sig").is_some_and(|s| !s.is_empty()));
    let dec = decrypt_zcid_params(calls2[1].query.get("data").unwrap(), &zcid_for_fallback).unwrap();
    assert_eq!(dec["sid"], 555);
}

#[tokio::test]
async fn mobile_sticker_validation_errors_session_expiry_and_pc_regression() {
    // 1. Validation 400 checks & session expiry 102
    let mut session = sample_mobile_session(100);
    let (fake_http, _calls) = spawn_fake_mobile_http(&session.zcid, |path, _q, _p| {
        if path == "/suggestion/v3/getListKeyword" {
            (
                StatusCode::OK,
                json!({ "error_code": 102, "error_message": "session expired" }),
            )
        } else {
            (StatusCode::NOT_FOUND, json!({ "error_code": -1 }))
        }
    })
    .await;
    session
        .service_hosts
        .insert("suggest_sticker".into(), format!("http://{}", fake_http.addr));

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (action, payload) in [
        ("get_stickers_detail", "{}"),
        ("get_sticker_category_detail", "{}"),
        ("get_sticker_suggestion", "{}"),
        ("search_sticker", "{}"),
        ("search_gifs", "{}"),
        ("search_guggy_gifs", "{}"),
        ("get_message_effect_by_id", "{}"),
        ("get_message_effect_by_id", r#"{"id":"eff_heart"}"#),
        ("update_personalized_sticker_list", "{}"),
        ("update_personalized_sticker_list", r#"{"stickerCateIds":[-1]}"#),
    ] {
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, payload).await;
        assert_eq!(c, 400, "{action} {payload} -> {body}");
    }

    let (c, _, exp_body) = send(
        &app,
        "POST",
        "/api/svc/get_sticker_suggest_keywords",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 401, "{exp_body}");
    assert_eq!(exp_body["code"], 102);

    let (st_c, _, st_body) = send(&app, "GET", "/api/mobile/status", &cookie, "").await;
    assert_eq!(st_c, 200);
    assert_eq!(st_body["expired_code"], 102);

    // 2. PC mode regression: get_stickers & get_gif_categories route to PC svc::wire/zca, NOT mobile.
    const TEST_PC_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
    let pc_calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let pc_calls_srv = Arc::clone(&pc_calls);
    let fake_pc = FakeZalo::spawn(Router::new().fallback(move |req: Request| {
        let pc_calls_srv = Arc::clone(&pc_calls_srv);
        async move {
            pc_calls_srv
                .lock()
                .unwrap()
                .push((req.method().to_string(), req.uri().path().to_owned()));
            let encrypted = zalo_crypto::session_encrypt(
                TEST_PC_KEY,
                &json!({ "error_code": 0, "data": { "items": [] } }),
            )
            .unwrap();
            Json(json!({ "error_code": 0, "data": encrypted }))
        }
    }))
    .await;

    let root_pc = Fixture::new();
    write_private_atomic(
        &root_pc.0.join("session.json"),
        serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "uid": "fake-own",
            "client": "pc",
            "device_id": "fake-device",
            "zpw_enk": TEST_PC_KEY,
            "service_map": {
                "sticker": [format!("http://{}", fake_pc.addr)]
            }
        }))
        .unwrap()
        .as_slice(),
    )
    .unwrap();

    let app_pc = router_with_endpoints(
        root_pc.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake_pc.addr),
    );
    let cookie_pc = login_ok(&app_pc).await;

    let (c, _, r) = send(&app_pc, "POST", "/api/svc/get_stickers", &cookie_pc, "{}").await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(
        &app_pc,
        "POST",
        "/api/svc/get_gif_categories",
        &cookie_pc,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let calls_pc = pc_calls.lock().unwrap();
    assert!(
        calls_pc
            .iter()
            .any(|(m, p)| m == "GET" && p == "/api/message/sticker/category/list")
    );
    assert!(
        calls_pc
            .iter()
            .any(|(m, p)| m == "GET" && p == "/api/message/giphy/cates")
    );
}

#[tokio::test]
async fn mobile_sticker_default_gifs_http_fallback_and_empty_effects_end_to_end() {
    let replies = vec![
        // 1. get_default_guggy_gifs (1399/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "expired_time": 86400,
                "trending_keyword": {
                    "icon_url": "https://cdn.zalo.invalid/icon.png",
                    "key_words": [
                        {
                            "id": 1,
                            "title": "Sticker",
                            "type": 0,
                            "trending_list": [{ "order": 0, "Cate_id": 10, "Sticker_id": 20, "sticker_type": 3 }]
                        },
                        {
                            "id": 2,
                            "title": "Guggy",
                            "type": 2,
                            "trending_list": [{
                                "order": 0,
                                "guggy_id": "gug_1399_1",
                                "thumb": { "url": "https://cdn.zalo.invalid/t.webp", "width": 120, "height": 120 },
                                "small": { "url": "https://cdn.zalo.invalid/s.webp", "width": 240, "height": 240 },
                                "normal": { "url": "https://cdn.zalo.invalid/n.webp", "width": 480, "height": 480 }
                            }]
                        }
                    ]
                }
            }
        })),
        // 2. get_trending_gifs (1399/0)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "expired_time": 86400,
                "trending_keyword": {
                    "key_words": [
                        {
                            "id": 3,
                            "title": "GIF",
                            "type": 1,
                            "trending_list": [
                                {
                                    "order": 0,
                                    "gifId": "gif_1399_1",
                                    "thumbGif": { "url": "https://cdn.zalo.invalid/g1_t.gif", "width": 120, "height": 90 },
                                    "smallGif": { "url": "https://cdn.zalo.invalid/g1_s.gif", "width": 240, "height": 180 },
                                    "mediumGif": { "url": "https://cdn.zalo.invalid/g1_m.gif", "width": 360, "height": 270 },
                                    "largeGif": { "url": "https://cdn.zalo.invalid/g1_l.gif", "width": 480, "height": 360 }
                                },
                                {
                                    "order": 1,
                                    "gifId": "gif_1399_2",
                                    "thumbGif": { "url": "https://cdn.zalo.invalid/g2_t.gif", "width": 120, "height": 90 },
                                    "smallGif": { "url": "https://cdn.zalo.invalid/g2_s.gif", "width": 240, "height": 180 },
                                    "mediumGif": { "url": "https://cdn.zalo.invalid/g2_m.gif", "width": 360, "height": 270 },
                                    "largeGif": { "url": "https://cdn.zalo.invalid/g2_l.gif", "width": 480, "height": 360 }
                                }
                            ]
                        }
                    ]
                }
            }
        })),
        // 3. get_message_effects [99] (1418/1)
        FakeSocketReply::Json(json!({
            "error_code": 1001,
            "error_message": "effect not found"
        })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let mut session = session_with_fake_socket_and_http(100, port, None, &[]);
    let zcid_for_http = session.zcid.clone();

    let (fake_http, http_calls) =
        spawn_fake_mobile_http(&session.zcid, move |path, _query, post| match path {
            "/api/settings/getListZaloSettings" => {
                let list_key = post
                    .get("listKeyLv0")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let inner = if list_key.contains("searchFunctions") {
                    json!({
                        "settings": {
                            "searchFunctions": [
                                { "command": "@GIF", "completionType": 1 },
                                { "command": "@GUGGY", "completionType": 3, "empty_keyword": "" }
                            ]
                        }
                    })
                } else {
                    json!({
                        "settings": {
                            "emoticonEffect": {}
                        }
                    })
                };
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": encrypt_zcid_params(&inner, &zcid_for_http).unwrap(),
                    }),
                )
            }
            _ => (
                StatusCode::NOT_FOUND,
                json!({ "error_code": 404, "unexpected": path }),
            ),
        })
        .await;

    let base = format!("http://{}", fake_http.addr);
    session
        .service_hosts
        .insert("register_talk_m_s".into(), base.clone());
    session
        .service_hosts
        .insert("suggest_sticker".into(), base);

    let root = Fixture::new();
    seed_mobile_account(&root, session.clone());
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_default_guggy_gifs {} -> searchFunctions lacks empty_keyword for completionType=3 -> cmd 1399/0
    let (c, _, gug_resp) = send(
        &app,
        "POST",
        "/api/svc/get_default_guggy_gifs",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{gug_resp}");
    assert_default_guggy_rest_shape(&gug_resp, "gug_1399_1");
    assert_eq!(gug_resp["data"]["expired_time"], 86400);

    // 2. get_trending_gifs -> cmd 1399/0 with offset & limit
    let (c, _, gif_resp) = send(
        &app,
        "POST",
        "/api/svc/get_trending_gifs",
        &cookie,
        r#"{"offset":1,"limit":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{gif_resp}");
    assert_eq!(gif_resp["data"]["gifs"].as_array().unwrap().len(), 1);
    assert_eq!(gif_resp["data"]["gifs"][0]["id"], "gif_1399_2");
    assert_eq!(gif_resp["data"]["gifs"][0]["gifId"], "gif_1399_2");

    // 3. get_message_effects {} when emoticonEffect is empty -> returns [] without touching socket
    let (c, _, empty_eff) = send(&app, "POST", "/api/svc/get_message_effects", &cookie, "{}").await;
    assert_eq!(c, 200, "{empty_eff}");
    assert_eq!(empty_eff["data"]["effects"], json!([]));
    assert_eq!(empty_eff["data"]["data"], json!([]));

    // 4. get_message_effects with explicit ID when socket returns error_code 1001 -> returns empty effects
    let (c, _, err_1001_eff) = send(
        &app,
        "POST",
        "/api/svc/get_message_effects",
        &cookie,
        r#"{"effect_ids":[99]}"#,
    )
    .await;
    assert_eq!(c, 200, "{err_1001_eff}");
    assert_eq!(err_1001_eff["data"]["effects"], json!([]));
    assert_eq!(err_1001_eff["data"]["data"], json!([]));

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let sock_recorded = fake_sock.recorded.lock().unwrap();
    assert_eq!(sock_recorded.len(), 3);
    assert_eq!(
        (
            sock_recorded[0].cmd,
            sock_recorded[0].sub_cmd,
            sock_recorded[0].body.as_slice()
        ),
        (1399, 0, build_trending_stickers_params().as_slice())
    );
    assert_eq!(
        (
            sock_recorded[1].cmd,
            sock_recorded[1].sub_cmd,
            sock_recorded[1].body.as_slice()
        ),
        (1399, 0, build_trending_stickers_params().as_slice())
    );
    assert_eq!(
        (
            sock_recorded[2].cmd,
            sock_recorded[2].sub_cmd,
            sock_recorded[2].body.as_slice()
        ),
        (
            1418,
            1,
            build_message_effects_params(&[99]).unwrap().as_slice()
        )
    );

    let calls = http_calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(
        calls
            .iter()
            .all(|c| c.path == "/api/settings/getListZaloSettings")
    );
}

#[tokio::test]
async fn mobile_sticker_default_guggy_empty_and_malformed_trending_responses() {
    let replies = vec![
        // 1. Valid trending_keyword.key_words with only type: 0 stickers
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "expired_time": 3600,
                "trending_keyword": {
                    "key_words": [
                        {
                            "id": 1,
                            "title": "Sticker",
                            "type": 0,
                            "trending_list": [{ "order": 0, "Cate_id": 10, "Sticker_id": 20 }]
                        }
                    ]
                }
            }
        })),
        // 2. Missing trending_keyword
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "unexpected": 1 }
        })),
        // 3. Malformed key_words
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "trending_keyword": { "key_words": "bad" } }
        })),
        // 4. Non-object item in trending_list
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "trending_keyword": {
                    "key_words": [{ "id": 1, "type": 2, "trending_list": [17] }]
                }
            }
        })),
        // 5. Missing valid id in trending_list item
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "trending_keyword": {
                    "key_words": [{ "id": 1, "type": 2, "trending_list": [{}] }]
                }
            }
        })),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let mut session = session_with_fake_socket_and_http(100, port, None, &[]);
    let zcid_for_http = session.zcid.clone();

    let (fake_http, http_calls) =
        spawn_fake_mobile_http(&session.zcid, move |path, _query, _post| {
            if path == "/api/settings/getListZaloSettings" {
                let inner = json!({
                    "settings": {
                        "searchFunctions": [
                            { "command": "@GIF", "completionType": 1 }
                        ]
                    }
                });
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": encrypt_zcid_params(&inner, &zcid_for_http).unwrap(),
                    }),
                )
            } else {
                (
                    StatusCode::NOT_FOUND,
                    json!({ "error_code": 404, "unexpected": path }),
                )
            }
        })
        .await;

    let base = format!("http://{}", fake_http.addr);
    session
        .service_hosts
        .insert("register_talk_m_s".into(), base.clone());
    session
        .service_hosts
        .insert("suggest_sticker".into(), base);

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. Only type: 0 stickers -> 200 with empty guggys & content
    let (c1, _, r1) = send(
        &app,
        "POST",
        "/api/svc/get_default_guggy_gifs",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c1, 200, "{r1}");
    assert_eq!(r1["data"]["guggys"], json!([]));
    assert_eq!(r1["data"]["content"], json!([]));

    // 2. Missing trending_keyword -> 502 with error containing trending_keyword
    let (c2, _, r2) = send(
        &app,
        "POST",
        "/api/svc/get_default_guggy_gifs",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c2, 502, "{r2}");
    assert!(
        r2["error"]
            .as_str()
            .is_some_and(|e| e.contains("trending_keyword")),
        "{r2}"
    );

    // 3. Malformed key_words -> 502 with error containing key_words
    let (c3, _, r3) = send(
        &app,
        "POST",
        "/api/svc/get_default_guggy_gifs",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c3, 502, "{r3}");
    assert!(
        r3["error"].as_str().is_some_and(|e| e.contains("key_words")),
        "{r3}"
    );

    // 4. Non-object item in trending_list -> 502 with error containing trending_list
    let (c4, _, r4) = send(
        &app,
        "POST",
        "/api/svc/get_default_guggy_gifs",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c4, 502, "{r4}");
    assert!(
        r4["error"]
            .as_str()
            .is_some_and(|e| e.contains("trending_list")),
        "{r4}"
    );

    // 5. Missing valid id in trending_list -> 502 with error containing trending_list
    let (c5, _, r5) = send(
        &app,
        "POST",
        "/api/svc/get_default_guggy_gifs",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c5, 502, "{r5}");
    assert!(
        r5["error"]
            .as_str()
            .is_some_and(|e| e.contains("trending_list")),
        "{r5}"
    );

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let sock_recorded = fake_sock.recorded.lock().unwrap();
    assert_eq!(sock_recorded.len(), 5);
    for (idx, call) in sock_recorded.iter().enumerate() {
        assert_eq!(
            (call.cmd, call.sub_cmd, call.body.as_slice()),
            (1399, 0, build_trending_stickers_params().as_slice()),
            "socket command mismatch at index {idx}"
        );
    }
    let calls = http_calls.lock().unwrap();
    assert_eq!(calls.len(), 5);
    assert!(
        calls
            .iter()
            .all(|c| c.path == "/api/settings/getListZaloSettings")
    );
}
