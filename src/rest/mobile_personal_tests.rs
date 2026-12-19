use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{
    mobile_timeline_tests::sample_mobile_session,
    router, router_with_endpoints,
    tests::{login_ok, send},
};
use crate::{
    accounts::{Accounts, SessionMode},
    mobile::{
        constants::*,
        crypto::{
            SocketCrypto, decrypt_zcid_params, pack_chat_element_frame, unpack_chat_element_frame,
        },
        personal::*,
        session::{MobileSessionStore, MobileStateFile, SocketServerEntry},
        x25519::x25519_public_key,
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
    zalo::{crypto as zalo_crypto, http::ZaloEndpoints},
};

fn seed_mobile_account(root: &Fixture, session: crate::mobile::session::MobileSession) {
    let uid_text = session.uid.to_string();
    let mut modes = serde_json::Map::new();
    modes.insert(uid_text.clone(), json!("mobile"));
    let mut mobile_uids = serde_json::Map::new();
    mobile_uids.insert(uid_text.clone(), json!(session.uid));
    let accounts_json = serde_json::to_vec(&json!({
        "root_uid": uid_text,
        "modes": modes,
        "mobile_uids": mobile_uids,
    }))
    .unwrap();
    write_private_atomic(&root.0.join("accounts.json"), &accounts_json).unwrap();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();
}

#[tokio::test]
async fn mobile_personal_capabilities_match_verified_matrix() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, caps) = send(&app, "GET", "/api/account/100/mode", &cookie, "").await;
    assert_eq!(code, 200, "{caps}");
    assert_eq!(caps["uid"], "100");
    assert_eq!(caps["mode"], "mobile");

    let list = caps["capabilities"].as_array().unwrap();
    let enabled_24 = [
        "get_settings",
        "update_settings",
        "get_block_list",
        "block_user",
        "unblock_user",
        "get_alias_list",
        "change_friend_alias",
        "remove_friend_alias",
        "get_friend_recommends",
        "block_view_feed",
        "get_my_profile",
        "update_profile",
        "get_avatar_list",
        "reuse_avatar",
        "last_online",
        "find_user",
        "get_user_info",
        "get_user_by_phone",
        "send_friend_request",
        "accept_friend_request",
        "reject_friend_request",
        "undo_friend_request",
        "get_sent_friend_requests",
        "remove_friend",
    ];
    assert_eq!(enabled_24.len(), 24);
    for action in enabled_24 {
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == true),
            "expected {action} to have mobile == true in {caps}"
        );
    }

    assert!(
        list.iter()
            .any(|v| v["action"] == "change_account_avatar" && v["mobile"] == false),
        "expected change_account_avatar to have mobile == false"
    );
    assert!(
        list.iter()
            .any(|v| v["action"] == "call" && v["mobile"] == true),
        "expected call to have mobile == true"
    );
    assert!(!super::account_mode::supports(
        SessionMode::Mobile,
        "send_message"
    ));
    let (sm_code, _, sm_body) = send(&app, "POST", "/api/svc/send_message", &cookie, "{}").await;
    assert_eq!(sm_code, 501);
    assert_eq!(sm_body["error"], "chua_ho_tro_dien_thoai");
}

#[derive(Clone)]
struct HttpCapture {
    zcid: String,
    calls: Arc<Mutex<Vec<(String, String, BTreeMap<String, String>, Value)>>>,
}

async fn fake_mobile_http(State(state): State<HttpCapture>, request: Request) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let parsed_url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
    let query: BTreeMap<String, String> = parsed_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let cookie_header = request
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    assert!(
        cookie_header.contains("session_key=sk_isolated_secret"),
        "missing mobile session_key cookie on {path}: {cookie_header}"
    );

    let extra = if request.method() == Method::POST {
        let zcid_hdr = request
            .headers()
            .get("zcid")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(!zcid_hdr.is_empty(), "missing zcid header on POST {path}");
        let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let body_str = String::from_utf8(bytes.to_vec()).unwrap();
        let form_url = reqwest::Url::parse(&format!("http://fake.invalid/?{body_str}")).unwrap();
        let form: BTreeMap<String, String> = form_url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(form.get("encryptParams").map(String::as_str), Some("1"));
        let enc_data = form.get("data").expect("missing encrypted data form field");
        decrypt_zcid_params(enc_data, &state.zcid).unwrap()
    } else {
        assert!(query.contains_key("sig"), "missing sig on GET {path}");
        Value::Null
    };

    state
        .calls
        .lock()
        .unwrap()
        .push((method, path.clone(), query.clone(), extra));

    let payload = match path.as_str() {
        "/api/setting/getAll" => json!({
            "error_code": 0,
            "data": {
                "privacy": {
                    "recently_online_status": { "id": 27, "value": 1 },
                    "receive_message": { "id": 1, "value": 2 },
                    "accept_stranger_call": { "id": 25, "value": 4 },
                    "view_birthday": { "id": 7, "value": 2 }
                },
                "settings": {
                    "two_factor_authentication": { "id": 43, "value": 1 }
                }
            }
        }),
        "/api/friend/getblocklist" => json!({
            "error_code": 0,
            "data": [
                { "uid": 201, "dpn": "Blocked A" },
                { "uid": 203, "dpn": "Blocked C" }
            ]
        }),
        "/api/list-v2" => json!({
            "error_code": 0,
            "data": {
                "aliases": [{ "userId": 202, "alias": "Ban B" }],
                "loadMore": false
            }
        }),
        "/api/feed/blacklist/add" | "/api/feed/blacklist/delete" => json!({
            "error_code": 0,
            "data": { "ok": true }
        }),
        "/api/contact/getProfile" => match query.get("id").map(String::as_str) {
            Some("100") => json!({
                "error_code": 0,
                "data": {
                    "dpn": "Mobile Me",
                    "avt": "https://ava.zalo.me/me.png",
                    "uname": "me_mob"
                }
            }),
            Some("202") => json!({
                "error_code": 0,
                "data": { "uid": 202, "dpn": "Friend 202" }
            }),
            other => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error_code": -1, "unexpected_id": other })),
                )
                    .into_response();
            }
        },
        "/api/update.UpdateAccount" => json!({
            "error_code": 0,
            "data": { "ok": true }
        }),
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error_code": -1, "unexpected_path": path })),
            )
                .into_response();
        }
    };
    Json(payload).into_response()
}

#[tokio::test]
async fn mobile_personal_http_actions_end_to_end() {
    let mut session = sample_mobile_session(100);
    let capture = HttpCapture {
        zcid: session.zcid.clone(),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(fake_mobile_http)
            .with_state(capture.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    session.tapi_host = base.clone();
    session.friend_host = base.clone();
    for key in [
        "system_setting_s",
        "alias_api_s",
        "api_talk",
        "register_talk_m_s",
        "friend",
        "tapi",
    ] {
        session.service_hosts.insert(key.into(), base.clone());
    }

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_settings
    let (c, _, settings) = send(&app, "POST", "/api/svc/get_settings", &cookie, "{}").await;
    assert_eq!(c, 200, "{settings}");
    assert_eq!(settings["ok"], true);
    assert_eq!(settings["data"]["show_online_status"], 1);
    assert_eq!(settings["data"]["receive_message"], 2);
    assert_eq!(settings["data"]["accept_stranger_call"], 4);
    assert_eq!(settings["data"]["view_birthday"], 2);
    assert_eq!(settings["data"]["setting_2FA_status"], 1);

    // 2. get_block_list
    let (c, _, blocks) = send(
        &app,
        "POST",
        "/api/svc/get_block_list",
        &cookie,
        r#"{"page":1,"count":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{blocks}");
    assert_eq!(blocks["data"]["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(blocks["data"]["profiles"][0]["userId"], "201");
    assert_eq!(blocks["data"]["profiles"][0]["displayName"], "Blocked A");
    assert_eq!(blocks["data"]["hasMore"], true);
    assert_eq!(blocks["data"]["total"], 2);

    // 3. get_alias_list
    let (c, _, aliases) = send(
        &app,
        "POST",
        "/api/svc/get_alias_list",
        &cookie,
        r#"{"page":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{aliases}");
    assert_eq!(aliases["data"]["items"][0]["userId"], "202");
    assert_eq!(aliases["data"]["items"][0]["alias"], "Ban B");
    assert_eq!(aliases["data"]["hasMore"], false);

    // 4. block_view_feed (true & false)
    let (c, _, bvf_add) = send(
        &app,
        "POST",
        "/api/svc/block_view_feed",
        &cookie,
        r#"{"user_id":"42","is_block_feed":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{bvf_add}");
    assert_eq!(
        bvf_add["data"],
        json!({ "user_id": "42", "is_block_feed": true })
    );

    let (c, _, bvf_del) = send(
        &app,
        "POST",
        "/api/svc/block_view_feed",
        &cookie,
        r#"{"user_id":"42","is_block_feed":false}"#,
    )
    .await;
    assert_eq!(c, 200, "{bvf_del}");
    assert_eq!(
        bvf_del["data"],
        json!({ "user_id": "42", "is_block_feed": false })
    );

    // 5. get_my_profile + accounts metadata caching
    let (c, _, my_prof) = send(&app, "POST", "/api/svc/get_my_profile", &cookie, "{}").await;
    assert_eq!(c, 200, "{my_prof}");
    assert_eq!(my_prof["data"]["profile"]["userId"], "100");
    assert_eq!(my_prof["data"]["profile"]["displayName"], "Mobile Me");
    assert_eq!(
        my_prof["data"]["profile"]["avatar"],
        "https://ava.zalo.me/me.png"
    );
    assert_eq!(my_prof["data"]["profile"]["username"], "me_mob");

    let (meta_name, meta_avatar) = {
        let meta = Accounts::open(&root.0, None);
        let (n, a) = meta.profile("100");
        (n.to_owned(), a.to_owned())
    };
    assert_eq!(meta_name, "Mobile Me");
    assert_eq!(meta_avatar, "https://ava.zalo.me/me.png");

    let (acc_code, _, acc_list) = send(&app, "GET", "/api/accounts", &cookie, "").await;
    assert_eq!(acc_code, 200);
    assert_eq!(acc_list["accounts"][0]["display_name"], "Mobile Me");

    // 6. update_profile
    let (c, _, upd_prof) = send(
        &app,
        "POST",
        "/api/svc/update_profile",
        &cookie,
        r#"{"name":"Mobile Updated","dob":"1995-08-19","gender":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{upd_prof}");

    // 7. get_user_info
    let (c, _, user_info) = send(
        &app,
        "POST",
        "/api/svc/get_user_info",
        &cookie,
        r#"{"user_id":"202"}"#,
    )
    .await;
    assert_eq!(c, 200, "{user_info}");
    assert_eq!(
        user_info["data"]["changed_profiles"]["202"]["displayName"],
        "Friend 202"
    );
    assert_eq!(
        user_info["data"]["changed_profiles"]["202"]["userId"],
        "202"
    );

    // Verify all recorded upstream HTTP calls
    let calls = capture.calls.lock().unwrap();
    let paths: Vec<&str> = calls.iter().map(|(_, p, _, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/api/setting/getAll",
            "/api/friend/getblocklist",
            "/api/list-v2",
            "/api/feed/blacklist/add",
            "/api/feed/blacklist/delete",
            "/api/contact/getProfile",
            "/api/update.UpdateAccount",
            "/api/contact/getProfile",
        ]
    );
    // Verify block_view_feed query params
    assert_eq!(
        calls[3].2.get("userIds").map(String::as_str),
        Some("[42]")
    );
    assert_eq!(
        calls[4].2.get("userId").map(String::as_str),
        Some("42")
    );
    // Verify decrypted update_profile payload
    let dec = &calls[6].3;
    assert_eq!(dec["last_name"], "Mobile Updated");
    assert_eq!(dec["day"], "19");
    assert_eq!(dec["month"], "08");
    assert_eq!(dec["year"], "1995");
    assert_eq!(dec["gender"], "1");
    assert_eq!(dec["type"], "1");
}

#[tokio::test]
async fn mobile_personal_socket_actions_end_to_end() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mut session = sample_mobile_session(100);
    session.key_set_id = Some("ks_test_00000001".into());
    session.key_set_value = Some(STANDARD.encode([0x61_u8; 32]));
    session.socket_servers = vec![SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: addr.port(),
        key: 5,
        pub_key: STANDARD.encode(x25519_public_key([0x42_u8; 32])),
        tag_name: String::new(),
        aes_key: String::new(),
    }];

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let replies = Arc::new(Mutex::new(VecDeque::from(vec![
        // 1. update_settings (show_online_status -> 273/1)
        json!({"error_code": 0, "data": {}}),
        // 2. update_settings (setting_2FA_status -> 271/0)
        json!({"error_code": 0, "data": {}}),
        // 3. block_user (370/1)
        json!({"error_code": 0, "data": {}}),
        // 4. unblock_user (371/1)
        json!({"error_code": 0, "data": {}}),
        // 5. change_friend_alias (1720/0)
        json!({"error_code": 0, "data": {}}),
        // 6. remove_friend_alias (1720/0)
        json!({"error_code": 0, "data": {}}),
        // 7. get_friend_recommends (1584/2)
        json!({
            "error_code": 0,
            "data": {
                "requestList": {
                    "id": 1,
                    "list": [{ "uid": 301, "dpn": "Xin Ket Ban", "msg": "Cho ket ban" }]
                },
                "suggestList": {
                    "id": 2,
                    "list": [{ "uid": 302, "dpn": "Goi Y" }]
                }
            }
        }),
        // 8. get_avatar_list (2032/1)
        json!({
            "error_code": 0,
            "data": {
                "header": { "hasMore": 1, "lastPhotoId": 999 },
                "layoutList": [{
                    "content": [
                        { "photoId": 888, "thumbUrl": "https://img.zalo.me/t1.jpg", "srcUrl": "https://img.zalo.me/f1.jpg" },
                        { "photoId": 999, "photoUrl": "https://img.zalo.me/f2.jpg" }
                    ]
                }]
            }
        }),
        // 9. reuse_avatar (2033/0, after confirm: true)
        json!({"error_code": 0, "data": {"ok": true}}),
        // 10a. last_online (1971/0, visible)
        json!({"error_code": 0, "data": {"timestamp": 1_700_000_000_000_i64, "settingOnlineStatus": 1}}),
        // 10b. last_online (1971/0, suppressed)
        json!({"error_code": 0, "data": {"timestamp": 1_700_000_000_000_i64, "settingOnlineStatus": 0}}),
        // 11. find_user (613/2)
        json!({"error_code": 0, "data": {"profile": {"uid": 404, "dpn": "Found Phone", "avt": "https://ava.zalo.me/404.png"}}}),
        // 12a. get_user_by_phone (613/2, ok)
        json!({"error_code": 0, "data": {"profile": {"uid": 404, "dpn": "Found Phone"}}}),
        // 12b. get_user_by_phone (613/2, error 2027)
        json!({"error_code": 2027, "error_message": "search rate limit"}),
        // 13a. send_friend_request (373/3, ok)
        json!({"error_code": 0, "data": {"ok": true}}),
        // 13b. send_friend_request (373/3, error 222)
        json!({"error_code": 222, "error_message": "already requested"}),
        // 14. accept_friend_request (374/1)
        json!({"error_code": 0, "data": {"ok": true}}),
        // 15. reject_friend_request (375/2)
        json!({"error_code": 0, "data": {"ok": true}}),
        // 16. undo_friend_request (397/1)
        json!({"error_code": 0, "data": {"ok": true}}),
        // 17a. get_sent_friend_requests (396/4, list)
        json!({
            "error_code": 0,
            "data": {
                "hasMore": 0,
                "data": [{
                    "userId": "606",
                    "displayName": "Sent User",
                    "msg": "Xin chao",
                    "srcReq": 40,
                    "time": 1_700_000_123_i64
                }]
            }
        }),
        // 17b. get_sent_friend_requests (396/4, error 112)
        json!({"error_code": 112, "error_message": "empty"}),
        // 18. remove_friend (366/1)
        json!({"error_code": 0, "data": {"ok": true}}),
    ])));

    let recorded: Arc<Mutex<Vec<(i16, i8, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
    let replies_srv = Arc::clone(&replies);
    let recorded_srv = Arc::clone(&recorded);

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
            SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32]))
                .unwrap();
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

        loop {
            let Ok(size) = socket.read_u32_le().await else {
                break;
            };
            let size = size as usize;
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            if socket.read_exact(&mut bytes[4..]).await.is_err() {
                break;
            }
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&bytes).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if matches!(frame.cmd, 2 | 121 | 122 | 224) {
                continue;
            }
            let reply_json = replies_srv
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra socket command");
            recorded_srv
                .lock()
                .unwrap()
                .push((frame.cmd, frame.sub_cmd, frame.decoded_body_data.clone()));
            let body_bytes = serde_json::to_vec(&reply_json).unwrap();
            let resp = pack_chat_element_frame(
                &body_bytes,
                100,
                3,
                3,
                frame.cmd,
                frame.sub_cmd,
                frame.seq_id,
                0,
                0,
                0,
                0,
                0,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            socket
                .write_all(&crypto.seal_data_frame(&resp).unwrap())
                .await
                .unwrap();
        }
    });

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. update_settings (privacy 273/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_settings",
        &cookie,
        r#"{"setting_type":"show_online_status","status":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(
        r["data"],
        json!({"setting_type": "show_online_status", "status": 1})
    );

    // 2. update_settings (app 271/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_settings",
        &cookie,
        r#"{"setting_type":"setting_2FA_status","status":0}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(
        r["data"],
        json!({"setting_type": "setting_2FA_status", "status": 0})
    );

    // 3. block_user (370/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/block_user",
        &cookie,
        r#"{"user_id":"201"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["user_id"], "201");

    // 4. unblock_user (371/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/unblock_user",
        &cookie,
        r#"{"user_id":"201"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["user_id"], "201");

    // 5. change_friend_alias (1720/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/change_friend_alias",
        &cookie,
        r#"{"friend_id":"202","alias":"Bạn Thân"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["alias"], "Bạn Thân");

    // 6. remove_friend_alias (1720/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/remove_friend_alias",
        &cookie,
        r#"{"friend_id":"202"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["friend_id"], "202");

    // 7. get_friend_recommends (1584/2)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_friend_recommends", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["recommItems"].as_array().unwrap().len(), 2);
    assert_eq!(r["data"]["recommItems"][0]["dataInfo"]["userId"], "301");
    assert_eq!(r["data"]["recommItems"][0]["recommType"], 2);
    assert_eq!(r["data"]["recommItems"][1]["dataInfo"]["userId"], "302");
    assert_eq!(r["data"]["recommItems"][1]["recommType"], 1);

    // 8. get_avatar_list (2032/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_avatar_list",
        &cookie,
        r#"{"page":1,"count":20}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["hasMore"], true);
    assert_eq!(r["data"]["lastPhotoId"], 999);
    assert_eq!(r["data"]["items"][0]["photoId"], "888");
    assert_eq!(r["data"]["items"][0]["avatar"], "https://img.zalo.me/f1.jpg");

    // 9. reuse_avatar (2033/0): missing confirm -> 400; confirm: true -> 200
    let (c_bad, _, _) = send(
        &app,
        "POST",
        "/api/svc/reuse_avatar",
        &cookie,
        r#"{"photoId":"888"}"#,
    )
    .await;
    assert_eq!(c_bad, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/reuse_avatar",
        &cookie,
        r#"{"photoId":"888","confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 10. last_online (1971/0): visible and suppressed
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/last_online",
        &cookie,
        r#"{"user_id":"202"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["lastOnline"], 1_700_000_000_000_i64);
    assert_eq!(r["data"]["settings"]["show_online_status"], true);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/last_online",
        &cookie,
        r#"{"user_id":"203"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["lastOnline"], 0);
    assert_eq!(r["data"]["settings"]["show_online_status"], false);

    // 11. find_user (613/2)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/find_user",
        &cookie,
        r#"{"phone":"0901234567"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["userId"], "404");
    assert_eq!(r["data"]["displayName"], "Found Phone");

    // 12. get_user_by_phone (613/2): ok + error 2027 -> HTTP 429
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_user_by_phone",
        &cookie,
        r#"{"phone":"+84901234567"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["userId"], "404");

    let (c_429, _, r_429) = send(
        &app,
        "POST",
        "/api/svc/get_user_by_phone",
        &cookie,
        r#"{"phone":"0900000001"}"#,
    )
    .await;
    assert_eq!(c_429, 429, "{r_429}");
    assert_eq!(r_429["error"], "tim_kiem_sdt_bi_gioi_han");

    // 13. send_friend_request (373/3): ok + error 222 -> 200 {already: true}
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_friend_request",
        &cookie,
        r#"{"user_id":"202","message":"Chao ban"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_friend_request",
        &cookie,
        r#"{"user_id":"202","message":"Chao lai"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"], json!({"code": 222, "already": true}));

    // 14. accept_friend_request (374/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/accept_friend_request",
        &cookie,
        r#"{"user_id":"303"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 15. reject_friend_request (375/2)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/reject_friend_request",
        &cookie,
        r#"{"user_id":"404"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 16. undo_friend_request (397/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/undo_friend_request",
        &cookie,
        r#"{"friend_id":"505"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 17. get_sent_friend_requests (396/4): list + error 112 -> empty
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_sent_friend_requests",
        &cookie,
        r#"{"page":1,"count":25}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["hasMore"], false);
    assert_eq!(r["data"]["requests"][0]["userId"], "606");
    assert_eq!(r["data"]["requests"][0]["time"], 1_700_000_123_000_i64);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_sent_friend_requests",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"], json!({"requests": [], "hasMore": false}));

    // 18. remove_friend (366/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/remove_friend",
        &cookie,
        r#"{"friend_id":"707"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // Logout cleanly and wait for mock peer to finish on EOF.
    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    assert_eq!(logout_body["ok"], true);
    tokio::time::timeout(Duration::from_secs(5), peer)
        .await
        .unwrap()
        .unwrap();

    assert!(replies.lock().unwrap().is_empty(), "unconsumed mock replies remain");

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (273, 1, build_update_privacy_setting_params(27, 1)),
        (271, 0, build_update_app_setting_params(43, 0)),
        (370, 1, build_block_user_params(201, DEFAULT_API_KEY, 10)),
        (371, 1, build_unblock_user_params(201, 2)),
        (1720, 0, build_change_alias_params(202, "Bạn Thân", 1)),
        (1720, 0, build_change_alias_params(202, "", 1)),
        (1584, 2, build_friend_recommends_params(120, 10)),
        (2032, 1, build_avatar_list_params(100, 1, 20)),
        (2033, 0, build_reuse_avatar_params(888)),
        (1971, 0, build_last_online_params(202)),
        (1971, 0, build_last_online_params(203)),
        (613, 2, build_find_user_phone_params("84901234567", "VN")),
        (613, 2, build_find_user_phone_params("84901234567", "VN")),
        (613, 2, build_find_user_phone_params("84900000001", "VN")),
        (373, 3, build_send_friend_request_params(202, "Chao ban", -1)),
        (373, 3, build_send_friend_request_params(202, "Chao lai", -1)),
        (374, 1, build_accept_friend_request_params(303)),
        (375, 2, build_reject_friend_request_params(404)),
        (397, 1, build_undo_friend_request_params(505)),
        (396, 4, build_sent_friend_requests_params(1, 25)),
        (396, 4, build_sent_friend_requests_params(1, 50)),
        (366, 1, build_remove_friend_params(707, 30)),
    ];

    let got = recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, ((g_cmd, g_sub, g_body), (e_cmd, e_sub, e_body))) in
        got.iter().zip(expected.iter()).enumerate()
    {
        assert_eq!(
            (*g_cmd, *g_sub, g_body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "mismatch at command index {idx}"
        );
    }

    // Extra structural checks explicitly called out in spec:
    // block_user (index 2) includes api_key; unblock_user (index 3) is 13 bytes without api_key.
    assert!(
        got[2]
            .2
            .windows(DEFAULT_API_KEY.len())
            .any(|w| w == DEFAULT_API_KEY.as_bytes())
    );
    assert_eq!(got[3].2.len(), 13);
    // change_friend_alias (index 4) carries UTF-8 bytes; remove_friend_alias (index 5) has 0-length alias.
    let alias_utf8 = "Bạn Thân".as_bytes();
    assert_eq!(&got[4].2[9..13], &(alias_utf8.len() as i32).to_le_bytes());
    assert_eq!(&got[4].2[13..13 + alias_utf8.len()], alias_utf8);
    assert_eq!(got[5].2.len(), 17);
    assert_eq!(&got[5].2[9..13], &0_i32.to_le_bytes());
    // find_user (index 11) writes raw b"VN" without length prefix.
    assert_eq!(&got[11].2[4..15], b"84901234567");
    assert_eq!(&got[11].2[15..17], b"VN");
    // remove_friend (index 21) uses cmd=366, NOT 371.
    assert_eq!(got[21].0, 366);
    assert_ne!(got[21].0, 371);
}

#[tokio::test]
async fn mobile_gates_and_pc_mode_regression() {
    // Part 1: Mobile mode validation & unsupported gates
    let root_mob = Fixture::new();
    seed_mobile_account(&root_mob, sample_mobile_session(100));
    let app_mob = router(root_mob.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie_mob = login_ok(&app_mob).await;

    let (c, _, body) = send(
        &app_mob,
        "POST",
        "/api/svc/change_account_avatar",
        &cookie_mob,
        "{}",
    )
    .await;
    assert_eq!(c, 501);
    assert_eq!(body["error"], "chua_ho_tro_dien_thoai");

    let (c, _, body) = send(
        &app_mob,
        "POST",
        "/api/svc/update_settings",
        &cookie_mob,
        r#"{"setting_type":"quick_message_status","status":1}"#,
    )
    .await;
    assert_eq!(c, 501);
    assert_eq!(body["error"], "chua_ho_tro_dien_thoai");

    let (c, _, body) = send(
        &app_mob,
        "POST",
        "/api/svc/update_profile",
        &cookie_mob,
        "{}",
    )
    .await;
    assert_eq!(c, 400);
    assert_eq!(body["error"], "can name, dob hoac gender");

    // Part 2: PC and Web mode regression -> routes to svc::wire (/api/setting/me), NOT mobile (/api/setting/getAll)
    const TEST_PC_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
    for client in ["pc", "web"] {
        let pc_calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let pc_calls_srv = Arc::clone(&pc_calls);
        let fake_pc = FakeZalo::spawn(Router::new().fallback(move |req: Request| {
            let pc_calls_srv = Arc::clone(&pc_calls_srv);
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_owned();
                pc_calls_srv.lock().unwrap().push((method, path));
                let encrypted = zalo_crypto::session_encrypt(
                    TEST_PC_KEY,
                    &json!({ "error_code": 0, "data": { "show_online_status": 1 } }),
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
                "client": client,
                "device_id": "fake-device",
                "zpw_enk": TEST_PC_KEY,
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

        let (c, _, resp) = send(&app_pc, "POST", "/api/svc/get_settings", &cookie_pc, "{}").await;
        assert_eq!(c, 200, "client={client}: {resp}");
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["data"]["show_online_status"], 1);

        let calls = pc_calls.lock().unwrap();
        assert!(
            calls
                .iter()
                .any(|(m, p)| m == "GET" && p == "/api/setting/me"),
            "client={client} must route to PC/Web /api/setting/me, got {calls:?}"
        );
        assert!(calls.iter().all(|(_, p)| p != "/api/setting/getAll"));
    }
}

#[tokio::test]
async fn mobile_profiles_prefer_socket_and_alias_reads_load_more() {
    use super::mobile_test_harness::{
        FakeSocketReply, session_with_fake_socket_and_http, spawn_fake_mobile_http,
        spawn_fake_mobile_socket,
    };

    let root = Fixture::new();
    let replies = vec![
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "timestamp": 1, "settingOnlineStatus": 1 } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "profile": { "uid": 100, "dpn": "Socket Me", "avt": "https://ava/me.png" } } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "uid": 100, "dpn": "Socket Me 2" } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "uid": 202, "avt_full": "https://ava/202_full.jpg" } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": [{ "uid": 202, "dpn": "U202" }, { "uid": 203, "dpn": "U203" }] })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": [{ "uid": 202, "dpn": "U202" }] })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let probe = sample_mobile_session(100);
    let (fake_http, http_calls) = spawn_fake_mobile_http(&probe.zcid, |path, _, _| match path {
        "/api/list-v2" => (
            StatusCode::OK,
            json!({"error_code": 0, "data": {"items": [{"userId": 202, "alias": "Ban B"}], "loadMore": true}}),
        ),
        other => panic!("unexpected HTTP path: {other}"),
    })
    .await;
    let base = format!("http://{}", fake_http.addr);
    seed_mobile_account(
        &root,
        session_with_fake_socket_and_http(100, port, Some(&base), &["alias_api_s", "tapi"]),
    );

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, last_online) = send(&app, "POST", "/api/svc/last_online", &cookie, json!({"user_id": "202"}).to_string()).await;
    assert_eq!(c, 200, "{last_online}");

    let (c, _, my_prof) = send(&app, "POST", "/api/svc/get_my_profile", &cookie, "{}").await;
    assert_eq!(c, 200, "{my_prof}");
    assert_eq!(my_prof["data"]["profile"]["displayName"], "Socket Me");

    let (c, _, acct) = send(&app, "POST", "/api/svc/fetch_account_info", &cookie, "{}").await;
    assert_eq!(c, 200, "{acct}");
    assert_eq!(acct["data"]["profile"]["displayName"], "Socket Me 2");

    let (c, _, full_avt) = send(&app, "POST", "/api/svc/get_full_avatar", &cookie, json!({"uid": "202"}).to_string()).await;
    assert_eq!(c, 200, "{full_avt}");
    assert_eq!(full_avt["data"]["full_avatar"], "https://ava/202_full.jpg");

    let (c, _, uinfo_ids) = send(&app, "POST", "/api/svc/get_user_info", &cookie, json!({"ids": ["202", "203"]}).to_string()).await;
    assert_eq!(c, 200, "{uinfo_ids}");
    assert_eq!(uinfo_ids["data"]["changed_profiles"]["202"]["displayName"], "U202");
    assert_eq!(uinfo_ids["data"]["changed_profiles"]["203"]["displayName"], "U203");

    let (c, _, uinfo_uid) = send(&app, "POST", "/api/svc/get_user_info", &cookie, json!({"uid": "202"}).to_string()).await;
    assert_eq!(c, 200, "{uinfo_uid}");
    assert_eq!(uinfo_uid["data"]["changed_profiles"]["202"]["displayName"], "U202");

    let (c, _, aliases) = send(&app, "POST", "/api/svc/get_alias_list", &cookie, json!({"page": 1}).to_string()).await;
    assert_eq!(c, 200, "{aliases}");
    assert_eq!(aliases["data"]["hasMore"], true);
    assert_eq!(aliases["data"]["items"][0]["alias"], "Ban B");

    let recorded = fake_sock.recorded.lock().unwrap();
    assert_eq!(recorded.len(), 6);
    assert!(recorded[0].cmd == 1971 && recorded[0].sub_cmd == 0);
    for rec in &recorded[1..=3] {
        assert_eq!(rec.cmd, 151);
        assert_eq!(rec.sub_cmd, 4);
        assert_eq!(rec.body.len(), 13);
    }
    assert_eq!(recorded[4].cmd, 394);
    assert_eq!(recorded[4].sub_cmd, 1);
    assert_eq!(recorded[4].body.len(), 29);
    assert_eq!(recorded[5].cmd, 394);
    assert_eq!(recorded[5].sub_cmd, 1);
    assert_eq!(recorded[5].body.len(), 21);
    drop(recorded);

    assert_eq!(http_calls.lock().unwrap().len(), 1);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_profiles_auto_connect_socket_and_parse_batch_variants() {
    use super::mobile_test_harness::{
        FakeSocketReply, session_with_fake_socket_and_http, spawn_fake_mobile_http,
        spawn_fake_mobile_socket,
    };

    let cases = [
        (
            "get_my_profile",
            "{}".to_owned(),
            json!({ "error_code": 0, "data": { "profile": { "uid": 100, "dpn": "Cold Me" } } }),
            "/data/profile/displayName",
            "Cold Me",
        ),
        (
            "fetch_account_info",
            "{}".to_owned(),
            json!({ "error_code": 0, "data": { "uid": 100, "dpn": "Cold Acct" } }),
            "/data/profile/displayName",
            "Cold Acct",
        ),
        (
            "get_full_avatar",
            json!({ "uid": "202" }).to_string(),
            json!({ "error_code": 0, "data": { "uid": 202, "avt_full": "https://ava/202_cold.jpg" } }),
            "/data/full_avatar",
            "https://ava/202_cold.jpg",
        ),
    ];

    for (action, req_body, sock_reply, ptr, expected) in cases {
        let root = Fixture::new();
        let (port, fake_sock) =
            spawn_fake_mobile_socket(100, vec![FakeSocketReply::Json(sock_reply)]).await;
        let probe = sample_mobile_session(100);
        let (fake_http, http_calls) = spawn_fake_mobile_http(
            &probe.zcid,
            move |path, _, _| -> (StatusCode, Value) {
                panic!("unexpected HTTP path for {action}: {path}");
            },
        )
        .await;
        let base = format!("http://{}", fake_http.addr);
        seed_mobile_account(
            &root,
            session_with_fake_socket_and_http(100, port, Some(&base), &["tapi"]),
        );
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let path = format!("/api/svc/{action}");
        let (c, _, resp) = send(&app, "POST", &path, &cookie, req_body).await;
        assert_eq!(c, 200, "{action}: {resp}");
        assert_eq!(
            resp.pointer(ptr).and_then(Value::as_str),
            Some(expected),
            "{action}: {resp}"
        );

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1, "{action}");
        assert_eq!(recorded[0].cmd, 151, "{action}");
        assert_eq!(recorded[0].sub_cmd, 4, "{action}");
        drop(recorded);
        assert!(http_calls.lock().unwrap().is_empty(), "{action}");
        fake_sock.peer.abort();
    }

    // Cold get_user_info immediately after login + out-of-order nested profile + members wrapper
    let root = Fixture::new();
    let replies = vec![
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": [
                { "profile": { "uid": 203, "dpn": "B" } },
                { "profile": { "uid": 202, "dpn": "A" } }
            ]
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": { "members": [{ "uid": 202, "dpn": "Member 202" }] }
        })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let probe = sample_mobile_session(100);
    let (fake_http, http_calls) = spawn_fake_mobile_http(
        &probe.zcid,
        |path, _, _| -> (StatusCode, Value) {
            panic!("unexpected HTTP path for get_user_info: {path}");
        },
    )
    .await;
    let base = format!("http://{}", fake_http.addr);
    seed_mobile_account(
        &root,
        session_with_fake_socket_and_http(100, port, Some(&base), &["tapi"]),
    );
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, reordered) = send(
        &app,
        "POST",
        "/api/svc/get_user_info",
        &cookie,
        json!({ "ids": ["202", "203"] }).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{reordered}");
    assert_eq!(reordered["data"]["changed_profiles"]["202"]["displayName"], "A");
    assert_eq!(reordered["data"]["changed_profiles"]["202"]["userId"], "202");
    assert_eq!(reordered["data"]["changed_profiles"]["203"]["displayName"], "B");
    assert_eq!(reordered["data"]["changed_profiles"]["203"]["userId"], "203");

    let (c, _, members) = send(
        &app,
        "POST",
        "/api/svc/get_user_info",
        &cookie,
        json!({ "ids": ["202"] }).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{members}");
    assert_eq!(
        members["data"]["changed_profiles"]["202"]["displayName"],
        "Member 202"
    );
    assert_eq!(members["data"]["changed_profiles"]["202"]["userId"], "202");

    let recorded = fake_sock.recorded.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].cmd, 394);
    assert_eq!(recorded[0].sub_cmd, 1);
    assert_eq!(recorded[1].cmd, 394);
    assert_eq!(recorded[1].sub_cmd, 1);
    drop(recorded);
    assert!(http_calls.lock().unwrap().is_empty());
    fake_sock.peer.abort();
}
