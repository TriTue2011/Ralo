use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::Request,
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    task::JoinHandle,
};

use super::{
    attachment,
    media_tests::upload_request,
    mobile_test_harness::{
        FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
        spawn_fake_mobile_http, spawn_fake_mobile_socket,
    },
    mobile_timeline_tests::sample_mobile_session,
    router,
    send_tests::setup as setup_pc,
    svc::mobile_id::translate_body,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        board_ops::{CMD_BOARD_LIST, CMD_FRIEND_BOARD_LIST, CMD_FRIEND_BOARD_PIN},
        call::{CMD_CALL_REQUEST, CMD_GROUP_REQUEST, CMD_PRESELECT},
        constants::*,
        conv_ops::{CMD_AUTO_DELETE_UPDATE, CMD_PIN_CONVERSATION_SET, CMD_UNREAD_MARK_UPDATE},
        crypto::{
            SocketCrypto, decrypt_zcid_params, pack_chat_element_frame, unpack_chat_element_frame,
        },
        group_ops::{CMD_ADD_USER_TO_GROUP, CMD_APPROVE_PENDING_MEMBER, CMD_CHANGE_GROUP_NAME},
        id_map::{IdKind, IdMapStore},
    },
    test_support::{FakeZalo, Fixture},
};

const PC_UID_A: &str = "7156436988918976359";
const PC_UID_B: &str = "7156436988918976360";
const PC_UID_OWN: &str = "7156436988918976361";
const PC_UID_UNMAPPED: &str = "7999999999999999999";

const PC_GID_A: &str = "8156436988918976359";
const PC_GID_B: &str = "8156436988918976360";
const PC_GID_UNMAPPED: &str = "8999999999999999999";

const MOB_UID_A: i32 = 253_297_136;
const MOB_UID_B: i32 = 253_297_137;
const MOB_UID_OWN: i64 = 100;
const MOB_GID_A: i32 = 555_001_001;
const MOB_GID_B: i32 = 555_001_002;

fn seed_id_map(root: &Fixture) -> IdMapStore {
    let store = IdMapStore::open(&root.0);
    store
        .upsert_manual(
            IdKind::User,
            PC_UID_A,
            &MOB_UID_A.to_string(),
            None,
            1_700_000_000.0,
        )
        .unwrap();
    store
        .upsert_manual(
            IdKind::User,
            PC_UID_B,
            &MOB_UID_B.to_string(),
            None,
            1_700_000_000.0,
        )
        .unwrap();
    store
        .upsert_manual(
            IdKind::Group,
            PC_GID_A,
            &MOB_GID_A.to_string(),
            None,
            1_700_000_000.0,
        )
        .unwrap();
    store
        .upsert_manual(
            IdKind::Group,
            PC_GID_B,
            &MOB_GID_B.to_string(),
            None,
            1_700_000_000.0,
        )
        .unwrap();
    store
}

fn contains_i32_le(bytes: &[u8], val: i32) -> bool {
    bytes.windows(4).any(|w| w == val.to_le_bytes())
}

fn contains_i64_le(bytes: &[u8], val: i64) -> bool {
    bytes.windows(8).any(|w| w == val.to_le_bytes())
}

async fn assert_unmapped_409(
    app: &Router,
    cookie: &str,
    action: &str,
    body: Value,
) {
    let (code, _, resp) = send(
        app,
        "POST",
        &format!("/api/svc/{action}"),
        cookie,
        body.to_string(),
    )
    .await;
    assert_eq!(code, 409, "{action}: {resp}");
    assert_eq!(resp["error"], "chua_anh_xa_id_dien_thoai", "{action}: {resp}");
}

// ---------------------------------------------------------------------------
// 1. Unit tests for centralized translate_body
// ---------------------------------------------------------------------------

#[test]
fn translate_body_covers_all_shapes_and_preserves_non_entity_ids() {
    let fix = Fixture::new();
    let store = seed_id_map(&fix);
    let own_str = PC_UID_OWN;
    let group_ids = [i64::from(MOB_GID_A)];

    // A. String, Number, CSV, Array, g-prefix, _0 suffix
    let mut b1 = json!({
        "group_id": format!("g{PC_GID_A}_0"),
        "member_ids": format!("{PC_UID_A}_0,{PC_UID_B}")
    });
    translate_body("add_user_to_group", &mut b1, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
    assert_eq!(b1["group_id"], MOB_GID_A.to_string());
    assert_eq!(b1["member_ids"], format!("{MOB_UID_A},{MOB_UID_B}"));

    // B. review_pending_member_request with JSON-encoded payload string + object members
    let mut b2 = json!({
        "group_id": PC_GID_A,
        "payload": json!({
            "members": [{"uid": format!("{PC_UID_A}_0")}, {"userId": PC_UID_B.parse::<i64>().unwrap()}],
            "is_approve": true
        }).to_string()
    });
    translate_body(
        "review_pending_member_request",
        &mut b2,
        &store,
        MOB_UID_OWN,
        Some(own_str),
        &group_ids,
    )
    .unwrap();
    let parsed_payload: Value = serde_json::from_str(b2["payload"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_payload["members"][0]["uid"], MOB_UID_A.to_string());
    assert_eq!(parsed_payload["members"][1]["userId"], i64::from(MOB_UID_B));

    // C. verify_friend with friend_pversion_map keys inside params
    let mut b3 = json!({
        "params": {
            "friend_pversion_map": {
                PC_UID_A: 12,
                PC_UID_B: 34
            }
        }
    });
    translate_body("verify_friend", &mut b3, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
    assert_eq!(b3["params"]["friend_pversion_map"][MOB_UID_A.to_string()], 12);
    assert_eq!(b3["params"]["friend_pversion_map"][MOB_UID_B.to_string()], 34);
    assert!(b3["params"]["friend_pversion_map"].get(PC_UID_A).is_none());

    // D. board params as JSON string + pin_friend_message topic.senderUid own_uid fallback
    let mut b4 = json!({
        "params": json!({
            "friend_id": format!("{PC_UID_A}_0"),
            "topic": json!({"senderUid": PC_UID_OWN, "msgId": "9999999999999999999"}).to_string()
        }).to_string()
    });
    translate_body("pin_friend_message", &mut b4, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
    let parsed_b4: Value = serde_json::from_str(b4["params"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_b4["friend_id"], MOB_UID_A.to_string());
    let parsed_topic: Value = serde_json::from_str(parsed_b4["topic"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_topic["senderUid"], MOB_UID_OWN.to_string());
    assert_eq!(parsed_topic["msgId"], "9999999999999999999");

    // E. quote_message preserves @All sentinel "-1" and non-entity msg_id
    let mut b5 = json!({
        "type": "group",
        "thread_id": PC_GID_A,
        "msg_id": "9888888888888888888",
        "qmsg_owner": PC_UID_A,
        "mentions": [{"uid": "-1", "pos": 0, "len": 4}, {"uid": PC_UID_B, "pos": 5, "len": 3}]
    });
    translate_body("quote_message", &mut b5, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
    assert_eq!(b5["thread_id"], MOB_GID_A.to_string());
    assert_eq!(b5["qmsg_owner"], MOB_UID_A.to_string());
    assert_eq!(b5["msg_id"], "9888888888888888888");
    assert_eq!(b5["mentions"][0]["uid"], "-1");
    assert_eq!(b5["mentions"][1]["uid"], MOB_UID_B.to_string());

    // F. get_conv_offline_messages queueInfo / data
    let mut b6 = json!({
        "queueInfo": json!({"gIds": [{"gId": PC_GID_A, "fGmi": 9111111111111111111_i64}]}).to_string()
    });
    translate_body("get_conv_offline_messages", &mut b6, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
    let parsed_qi: Value = serde_json::from_str(b6["queueInfo"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_qi["gIds"][0]["gId"], MOB_GID_A.to_string());
    assert_eq!(parsed_qi["gIds"][0]["fGmi"], 9111111111111111111_i64);

    // G. Cursors == 0 skipped; non-entity IDs untouched across domains
    let mut b7 = json!({ "last_gid": "0" });
    translate_body("get_group_invite_box_list", &mut b7, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
    assert_eq!(b7["last_gid"], "0");

    for (action, sample) in [
        ("vote_poll", json!({"poll_id": PC_UID_UNMAPPED, "option_ids": [PC_UID_UNMAPPED]})),
        ("delete_conversation_label", json!({"label_ids": [PC_UID_UNMAPPED]})),
        ("update_catalog", json!({"catalog_id": PC_UID_UNMAPPED, "catalog_name": "X"})),
        ("delete_avatar", json!({"confirm": true, "photo_id": PC_UID_UNMAPPED})),
        ("remove_quick_message", json!({"item_id": PC_UID_UNMAPPED})),
        ("get_stickers_detail", json!({"cate_id": PC_UID_UNMAPPED, "sticker_id": PC_UID_UNMAPPED})),
        ("get_message_effect_by_id", json!({"id": PC_UID_UNMAPPED})),
        ("cancel_voice_call", json!({"call_id": 12345})),
    ] {
        let mut cloned = sample.clone();
        translate_body(action, &mut cloned, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
        assert_eq!(cloned, sample, "non-entity ID changed for {action}");
    }

    // H. Unmapped PC ID returns 409 chua_anh_xa_id_dien_thoai (except local-only mark_seen)
    let mut b_unmapped = json!({"user_id": PC_UID_UNMAPPED});
    assert!(translate_body("block_user", &mut b_unmapped, &store, MOB_UID_OWN, Some(own_str), &group_ids).is_err());

    let mut b_seen = json!({"thread_id": PC_UID_UNMAPPED, "type": "user"});
    translate_body("mark_seen", &mut b_seen, &store, MOB_UID_OWN, Some(own_str), &group_ids).unwrap();
    assert_eq!(b_seen["thread_id"], PC_UID_UNMAPPED);
}

// ---------------------------------------------------------------------------
// 2. End-to-end: Nhóm (svc_mobile_groups.rs)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mobile_svc_groups_translates_pc_ids_and_rejects_unmapped() {
    let root = Fixture::new();
    seed_id_map(&root);
    let replies = vec![
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "ok": true } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "errorMembers": [] } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "ok": true } })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    seed_mobile_account(&root, session_with_fake_socket_and_http(100, port, None, &[]));
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // Mapped: change_group_name
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/change_group_name",
        &cookie,
        json!({"group_id": PC_GID_A, "name": "Nhom Moi"}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // Mapped: add_user_to_group
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/add_user_to_group",
        &cookie,
        json!({"group_id": format!("g{PC_GID_A}"), "member_ids": [PC_UID_A, format!("{PC_UID_B}_0")]}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // Mapped: review_pending_member_request with payload JSON string
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/review_pending_member_request",
        &cookie,
        json!({
            "group_id": PC_GID_B,
            "payload": json!({"members": [{"uid": PC_UID_A}], "is_approve": true}).to_string()
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].cmd, CMD_CHANGE_GROUP_NAME);
    assert!(contains_i32_le(&calls[0].body, MOB_GID_A));
    assert_eq!(calls[1].cmd, CMD_ADD_USER_TO_GROUP);
    assert!(contains_i32_le(&calls[1].body, MOB_GID_A));
    assert!(contains_i32_le(&calls[1].body, MOB_UID_A));
    assert!(contains_i32_le(&calls[1].body, MOB_UID_B));
    assert_eq!(calls[2].cmd, CMD_APPROVE_PENDING_MEMBER);
    assert!(contains_i32_le(&calls[2].body, MOB_GID_B));
    assert!(contains_i32_le(&calls[2].body, MOB_UID_A));
    drop(calls);

    // Unmapped group_id or member_id -> 409 & 0 extra socket calls
    assert_unmapped_409(&app, &cookie, "change_group_name", json!({"group_id": PC_GID_UNMAPPED, "name": "X"})).await;
    assert_unmapped_409(&app, &cookie, "add_user_to_group", json!({"group_id": PC_GID_A, "member_ids": [PC_UID_UNMAPPED]})).await;
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 3);
    fake_sock.peer.abort();
}

// ---------------------------------------------------------------------------
// 3. End-to-end: Hội thoại (svc_mobile_conv.rs)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mobile_svc_conv_translates_pc_ids_and_rejects_unmapped() {
    let root = Fixture::new();
    seed_id_map(&root);
    let replies = vec![
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "ok": true } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "ok": true } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "ok": true } })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    seed_mobile_account(&root, session_with_fake_socket_and_http(100, port, None, &[]));
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/set_pinned_conversation",
        &cookie,
        json!({"thread_id": PC_UID_A, "type": "user", "pinned": true}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_auto_delete_chat",
        &cookie,
        json!({"thread_id": PC_GID_A, "type": "group", "ttl": 86_400_000}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/add_unread_mark",
        &cookie,
        json!({"convsGroup": [{"id": PC_GID_B, "ts": 1_700_000_000_000_i64}]}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].cmd, CMD_PIN_CONVERSATION_SET);
    assert!(contains_i64_le(&calls[0].body, i64::from(MOB_UID_A)));
    assert_eq!(calls[1].cmd, CMD_AUTO_DELETE_UPDATE);
    assert!(contains_i32_le(&calls[1].body, MOB_GID_A));
    assert_eq!(calls[2].cmd, CMD_UNREAD_MARK_UPDATE);
    let body_str = String::from_utf8_lossy(&calls[2].body);
    assert!(body_str.contains(&MOB_GID_B.to_string()), "{body_str}");
    assert!(!body_str.contains(PC_GID_B), "{body_str}");
    drop(calls);

    assert_unmapped_409(&app, &cookie, "set_pinned_conversation", json!({"thread_id": PC_UID_UNMAPPED, "pinned": true})).await;
    assert_unmapped_409(&app, &cookie, "add_unread_mark", json!({"convsGroup": [PC_GID_UNMAPPED]})).await;
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 3);
    fake_sock.peer.abort();
}

// ---------------------------------------------------------------------------
// 4. End-to-end: Bảng tin (svc_mobile_board.rs)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mobile_svc_board_translates_pc_ids_and_rejects_unmapped() {
    let root = Fixture::new();
    seed_id_map(&root);
    let replies = vec![
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "items": [] } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "items": [] } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "boardVersion": 2 } })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    seed_mobile_account(&root, session_with_fake_socket_and_http(100, port, None, &[]));
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_list_board",
        &cookie,
        json!({"params": {"group_id": format!("g{PC_GID_A}"), "board_type": 0}}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_friend_board_list",
        &cookie,
        json!({"friend_id": format!("{PC_UID_A}_0")}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/pin_friend_message",
        &cookie,
        json!({
            "friend_id": PC_UID_A,
            "topic": {"msgId": "777", "senderUid": PC_UID_B, "title": "ghim"}
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].cmd, CMD_BOARD_LIST);
    assert!(contains_i32_le(&calls[0].body, MOB_GID_A));
    assert_eq!(calls[1].cmd, CMD_FRIEND_BOARD_LIST);
    assert!(contains_i32_le(&calls[1].body, MOB_UID_A));
    assert_eq!(calls[2].cmd, CMD_FRIEND_BOARD_PIN);
    assert!(contains_i32_le(&calls[2].body, MOB_UID_A));
    let pin_str = String::from_utf8_lossy(&calls[2].body);
    assert!(pin_str.contains(&MOB_UID_B.to_string()), "{pin_str}");
    assert!(!pin_str.contains(PC_UID_B), "{pin_str}");
    drop(calls);

    assert_unmapped_409(&app, &cookie, "get_list_board", json!({"group_id": PC_GID_UNMAPPED})).await;
    assert_unmapped_409(&app, &cookie, "get_friend_board_list", json!({"friend_id": PC_UID_UNMAPPED})).await;
    assert_unmapped_409(&app, &cookie, "pin_friend_message", json!({"friend_id": PC_UID_A, "topic": {"senderUid": PC_UID_UNMAPPED, "msgId": "1"}})).await;
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 3);
    fake_sock.peer.abort();
}

// ---------------------------------------------------------------------------
// 5. End-to-end: Tin nhắn (svc_mobile_msg.rs + svc.rs::mobile_dispatch)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mobile_svc_msg_translates_pc_ids_and_rejects_unmapped() {
    let root = Fixture::new();
    seed_id_map(&root);
    let replies = vec![
        FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
        FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session_probe = sample_mobile_session(100);
    let (fake_http, http_calls) = spawn_fake_mobile_http(&session_probe.zcid, |_path, _q, _post| {
        (StatusCode::OK, json!({ "error_code": 0, "data": { "items": [] } }))
    })
    .await;
    let base = format!("http://{}", fake_http.addr);
    let session = session_with_fake_socket_and_http(100, port, Some(&base), &["mfetch"]);
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // Mapped: quote_message group with @All "-1" + PC_UID_B mention
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "group",
            "thread_id": PC_GID_A,
            "msg_id": "555",
            "qmsg_cli_id": "554",
            "qmsg_owner": PC_UID_A,
            "text": "@All @B chao",
            "mentions": [
                {"uid": "-1", "pos": 0, "len": 4},
                {"uid": PC_UID_B, "pos": 5, "len": 2}
            ]
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // Mapped: forward_message user
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/forward_message",
        &cookie,
        json!({"type": "user", "dest_thread_ids": [PC_UID_A], "message": "chuyen tiep"}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // Mapped: get_group_chat_history (HTTP mfetch)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_chat_history",
        &cookie,
        json!({"thread_id": PC_GID_A}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let sock_calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(sock_calls.len(), 2);
    assert_eq!(sock_calls[0].cmd, 207);
    assert_eq!(sock_calls[0].destination, MOB_GID_A);
    assert!(contains_i32_le(&sock_calls[0].body, MOB_UID_A));
    assert!(contains_i32_le(&sock_calls[0].body, MOB_UID_B));
    assert_eq!(sock_calls[1].cmd, 113);
    assert_eq!(sock_calls[1].destination, MOB_UID_A);
    drop(sock_calls);

    let http_recorded = http_calls.lock().unwrap();
    assert_eq!(http_recorded.len(), 1);
    let data_json: Value = serde_json::from_str(http_recorded[0].decrypted_post["data"].as_str().unwrap()).unwrap();
    assert_eq!(data_json["gIds"][0]["gId"], MOB_GID_A.to_string());
    drop(http_recorded);

    // Unmapped PC ID -> 409 & 0 calls
    assert_unmapped_409(&app, &cookie, "quote_message", json!({"type": "user", "thread_id": PC_UID_UNMAPPED, "msg_id": "1", "qmsg_owner": PC_UID_A, "text": "hi"})).await;
    assert_unmapped_409(&app, &cookie, "forward_message", json!({"type": "group", "dest_thread_ids": [PC_GID_UNMAPPED], "message": "hi"})).await;
    assert_unmapped_409(&app, &cookie, "get_group_chat_history", json!({"thread_id": PC_GID_UNMAPPED})).await;
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 2);
    assert_eq!(http_calls.lock().unwrap().len(), 1);

    // Local-only mark_seen with unmapped PC ID succeeds without socket call
    let (c_seen, _, r_seen) = send(
        &app,
        "POST",
        "/api/svc/mark_seen",
        &cookie,
        json!({"type": "user", "thread_id": PC_UID_UNMAPPED, "msg_ids": ["1"]}).to_string(),
    )
    .await;
    assert_eq!(c_seen, 200, "{r_seen}");
    assert_eq!(r_seen["data"]["local_only"], true);
    fake_sock.peer.abort();
}

// ---------------------------------------------------------------------------
// 6. End-to-end: Sticker (send_sticker + svc_mobile_sticker.rs)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mobile_svc_sticker_translates_thread_and_keeps_sticker_ids_untouched() {
    let root = Fixture::new();
    seed_id_map(&root);
    let replies = vec![
        FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
        FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "cate": { "id": 3, "name": "Ami" } } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "list": [{ "id": 301, "type": 7 }] } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": [{ "id": 9, "name": "Spark" }] })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    seed_mobile_account(&root, session_with_fake_socket_and_http(100, port, None, &[]));
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // send_sticker user + group with 19-digit PC IDs
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({"type": "user", "thread_id": PC_UID_A, "sticker_id": 301, "cate_id": 3}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({"type": "group", "thread_id": PC_GID_A, "sticker_id": 302, "cate_id": 4}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // Catalog/effect actions keep numeric IDs untouched (never 409)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_stickers_detail", &cookie, r#"{"cate_id":3}"#).await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(&app, "POST", "/api/svc/get_message_effect_by_id", &cookie, r#"{"id":9}"#).await;
    assert_eq!(c, 200, "{r}");

    let calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[0].destination, MOB_UID_A);
    assert_eq!(calls[1].destination, MOB_GID_A);
    drop(calls);

    assert_unmapped_409(
        &app,
        &cookie,
        "send_sticker",
        json!({"type": "user", "thread_id": PC_UID_UNMAPPED, "sticker_id": 301, "cate_id": 3}),
    )
    .await;
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 5);
    fake_sock.peer.abort();
}

// ---------------------------------------------------------------------------
// 7. End-to-end: Gọi (svc_mobile_call.rs + POST /api/call/request)
// ---------------------------------------------------------------------------

struct CallSocketHarness {
    port: u16,
    recorded: Arc<Mutex<Vec<(i16, i8, Vec<u8>)>>>,
    peer: JoinHandle<()>,
}

async fn spawn_call_fake_socket(uid: i32) -> CallSocketHarness {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_srv = Arc::clone(&recorded);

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
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        socket.write_all(&crypto.seal_data_frame(&ack).unwrap()).await.unwrap();

        loop {
            let Ok(size) = socket.read_u32_le().await else {
                break;
            };
            let size = size as usize;
            if size < 4 {
                break;
            }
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
            rec_srv.lock().unwrap().push((
                frame.cmd,
                frame.sub_cmd,
                frame.decoded_body_data.clone(),
            ));
            if frame.cmd == CMD_PRESELECT {
                continue;
            }
            let payload = if frame.cmd == CMD_GROUP_REQUEST {
                json!({ "error_code": 0, "data": { "callId": 9001 } })
            } else {
                json!({
                    "error_code": 0,
                    "data": {
                        "status": 0,
                        "sessId": "sess_mobile_svc_30_bytes_padding_1",
                        "rtpIP": "1.2.3.4:4400",
                        "rtcpIP": "1.2.3.4:4401"
                    }
                })
            };
            let resp = pack_chat_element_frame(
                &serde_json::to_vec(&payload).unwrap(),
                uid,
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
            socket.write_all(&crypto.seal_data_frame(&resp).unwrap()).await.unwrap();
        }
    });

    CallSocketHarness {
        port,
        recorded,
        peer,
    }
}

#[tokio::test]
async fn mobile_svc_and_rest_call_translate_pc_ids_and_reject_unmapped() {
    let root = Fixture::new();
    seed_id_map(&root);
    let harness = spawn_call_fake_socket(100).await;
    seed_mobile_account(
        &root,
        session_with_fake_socket_and_http(100, harness.port, None, &[]),
    );
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. /api/svc/request_voice_call with 19-digit PC callee_id
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/request_voice_call",
        &cookie,
        json!({"callee_id": PC_UID_A, "call_id": 8801}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // 2. /api/svc/request_group_call with 19-digit group_id + member_ids
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/request_group_call",
        &cookie,
        json!({"group_id": PC_GID_A, "call_id": 8802, "member_ids": [PC_UID_A, PC_UID_B]}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // 3. REST POST /api/call/request with 19-digit PC callee_id
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        json!({"callee_id": PC_UID_B, "type": "user", "srtp": "off"}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");
    let _ = send(&app, "POST", "/api/call/end", &cookie, "{}").await;

    let frames = harness.recorded.lock().unwrap();
    let call_reqs: Vec<&Vec<u8>> = frames
        .iter()
        .filter(|(cmd, _, _)| *cmd == CMD_CALL_REQUEST)
        .map(|(_, _, b)| b)
        .collect();
    assert_eq!(call_reqs.len(), 2);
    assert_eq!(&call_reqs[0][2..6], &MOB_UID_A.to_le_bytes());
    assert_eq!(&call_reqs[1][2..6], &MOB_UID_B.to_le_bytes());

    let grp_req = frames
        .iter()
        .find(|(cmd, _, _)| *cmd == CMD_GROUP_REQUEST)
        .map(|(_, _, b)| b)
        .expect("missing CMD_GROUP_REQUEST");
    let grp_str = String::from_utf8_lossy(grp_req);
    assert!(grp_str.contains(&MOB_GID_A.to_string()), "{grp_str}");
    assert!(grp_str.contains(&MOB_UID_A.to_string()), "{grp_str}");
    assert!(grp_str.contains(&MOB_UID_B.to_string()), "{grp_str}");
    assert!(!grp_str.contains(PC_GID_A), "{grp_str}");
    let before_count = frames.len();
    drop(frames);

    // Unmapped -> 409 & 0 extra frames
    assert_unmapped_409(&app, &cookie, "request_voice_call", json!({"callee_id": PC_UID_UNMAPPED})).await;
    assert_unmapped_409(&app, &cookie, "request_group_call", json!({"group_id": PC_GID_UNMAPPED, "member_ids": [PC_UID_A]})).await;
    let (c_rest, _, r_rest) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        json!({"callee_id": PC_UID_UNMAPPED, "type": "user"}).to_string(),
    )
    .await;
    assert_eq!(c_rest, 409, "{r_rest}");
    assert_eq!(r_rest["error"], "chua_anh_xa_id_dien_thoai");
    assert_eq!(harness.recorded.lock().unwrap().len(), before_count);
    harness.peer.abort();
}

// ---------------------------------------------------------------------------
// 8. End-to-end: Mở rộng (svc_mobile_extra.rs)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ExtraFakeState {
    zcid: String,
    base_url: Arc<Mutex<String>>,
    calls: Arc<Mutex<Vec<(String, BTreeMap<String, String>, Value)>>>,
}

async fn handle_extra_fake_http(
    axum::extract::State(state): axum::extract::State<ExtraFakeState>,
    request: Request,
) -> Response {
    let path = request.uri().path().to_owned();
    let parsed_url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
    let query: BTreeMap<String, String> = parsed_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let base_url = state.base_url.lock().unwrap().clone();

    if path == "/upload-config" {
        state.calls.lock().unwrap().push((path, query, Value::Null));
        return Json(json!({
            "error_code": 0,
            "data": { "listUrls": [format!("{base_url}/upload-raw")] }
        }))
        .into_response();
    }
    if path == "/upload-raw" {
        state.calls.lock().unwrap().push((path, query, Value::Null));
        return Json(json!({
            "error_code": 0,
            "data": {
                "normalUrl": format!("{base_url}/cdn/photo.png"),
                "thumbUrl": format!("{base_url}/cdn/photo_thumb.png"),
            }
        }))
        .into_response();
    }

    let ctype = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let extra = if request.method() == Method::POST && ctype.starts_with("multipart/form-data") {
        let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let parts = attachment::parse(&bytes, &ctype).unwrap();
        json!({ "fields": parts.fields })
    } else if request.method() == Method::POST {
        let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let body_str = String::from_utf8(bytes.to_vec()).unwrap();
        let form_url = reqwest::Url::parse(&format!("http://fake.invalid/?{body_str}")).unwrap();
        let form: BTreeMap<String, String> = form_url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if let Some(enc_data) = form.get("data") {
            decrypt_zcid_params(enc_data, &state.zcid).unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    state.calls.lock().unwrap().push((path.clone(), query, extra));
    match path.as_str() {
        "/api/community/abuse/reportv2" => {
            Json(json!({ "error_code": 0, "data": { "reported": true } })).into_response()
        }
        _ => (StatusCode::NOT_FOUND, Json(json!({ "error_code": -1 }))).into_response(),
    }
}

#[tokio::test]
async fn mobile_svc_extra_translates_pc_ids_and_rejects_unmapped() {
    let root = Fixture::new();
    seed_id_map(&root);
    let replies = vec![
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "bizInfo": {} } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "profiles": [] } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "profiles": [] } })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let probe = sample_mobile_session(100);
    let base_holder = Arc::new(Mutex::new(String::new()));
    let http_calls = Arc::new(Mutex::new(Vec::new()));
    let fake_http = FakeZalo::spawn(
        Router::new()
            .fallback(handle_extra_fake_http)
            .with_state(ExtraFakeState {
                zcid: probe.zcid.clone(),
                base_url: Arc::clone(&base_holder),
                calls: Arc::clone(&http_calls),
            }),
    )
    .await;
    let base = format!("http://{}", fake_http.addr);
    *base_holder.lock().unwrap() = base.clone();

    let mut session = session_with_fake_socket_and_http(100, port, Some(&base), &["zalo_m"]);
    session
        .service_hosts
        .insert("upload_config".into(), format!("{base}/upload-config"));
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, r) = send(&app, "POST", "/api/svc/get_biz_account", &cookie, json!({"friend_id": PC_UID_A}).to_string()).await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(&app, "POST", "/api/svc/get_mini_profile", &cookie, json!({"friend_ids": [PC_UID_A, PC_UID_B]}).to_string()).await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/verify_friend",
        &cookie,
        json!({"params": {"friend_pversion_map": {PC_UID_A: 7}}}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_report",
        &cookie,
        json!({"thread_id": PC_UID_A, "type": "user", "reason": 1}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(320_u32.to_be_bytes());
    png.extend(240_u32.to_be_bytes());
    let (c_up, r_up) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", PC_GID_A), ("type", "group")],
        Some(("pic.png", "image/png", &png)),
    )
    .await;
    assert_eq!(c_up, 200, "{r_up}");

    let sock_calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(sock_calls.len(), 3);
    assert_eq!(&sock_calls[0].body[0..4], &MOB_UID_A.to_le_bytes());
    assert!(contains_i32_le(&sock_calls[1].body, MOB_UID_A));
    assert!(contains_i32_le(&sock_calls[1].body, MOB_UID_B));
    assert_eq!(&sock_calls[2].body[13..17], &MOB_UID_A.to_le_bytes());
    drop(sock_calls);

    let recorded_http = http_calls.lock().unwrap();
    let report_call = recorded_http
        .iter()
        .find(|(p, _, _)| p == "/api/community/abuse/reportv2")
        .expect("missing send_report call");
    assert_eq!(report_call.2["fields"]["uidto"], MOB_UID_A.to_string());
    let up_cfg_call = recorded_http
        .iter()
        .find(|(p, _, _)| p == "/upload-config")
        .expect("missing upload-config call");
    assert_eq!(
        up_cfg_call.1.get("destId").map(String::as_str),
        Some(MOB_GID_A.to_string().as_str())
    );
    let http_count = recorded_http.len();
    drop(recorded_http);

    // Unmapped PC IDs -> 409 & 0 extra calls
    assert_unmapped_409(&app, &cookie, "get_biz_account", json!({"friend_id": PC_UID_UNMAPPED})).await;
    assert_unmapped_409(&app, &cookie, "get_mini_profile", json!({"friend_ids": [PC_UID_UNMAPPED]})).await;
    assert_unmapped_409(&app, &cookie, "verify_friend", json!({"params": {"friend_pversion_map": {PC_UID_UNMAPPED: 1}}})).await;
    assert_unmapped_409(&app, &cookie, "send_report", json!({"thread_id": PC_UID_UNMAPPED, "reason": 1})).await;
    let (c_unmapped_up, r_unmapped_up) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", PC_GID_UNMAPPED), ("type", "group")],
        Some(("pic.png", "image/png", &png)),
    )
    .await;
    assert_eq!(c_unmapped_up, 409, "{r_unmapped_up}");
    assert_eq!(r_unmapped_up["error"], "chua_anh_xa_id_dien_thoai");

    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 3);
    assert_eq!(http_calls.lock().unwrap().len(), http_count);
    fake_sock.peer.abort();
}

// ---------------------------------------------------------------------------
// 9. End-to-end: Cá nhân (svc_mobile.rs)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mobile_svc_personal_translates_pc_ids_and_rejects_unmapped() {
    let root = Fixture::new();
    seed_id_map(&root);
    let replies = vec![
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "ok": true } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": { "ok": true } })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": [{ "uid": MOB_UID_A, "dpn": "Ban A" }] })),
        FakeSocketReply::Json(json!({ "error_code": 0, "data": [{ "uid": MOB_UID_B, "dpn": "Ban B" }] })),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let probe = sample_mobile_session(100);
    let expected_uid = MOB_UID_A.to_string();
    let (fake_http, http_calls) = spawn_fake_mobile_http(&probe.zcid, move |path, query, _| {
        assert_eq!(path, "/api/contact/getProfile");
        assert_eq!(query.get("id").map(String::as_str), Some(expected_uid.as_str()));
        (
            StatusCode::OK,
            json!({ "error_code": 0, "data": { "uid": MOB_UID_A, "dpn": "Ban A" } }),
        )
    })
    .await;
    let base = format!("http://{}", fake_http.addr);
    seed_mobile_account(
        &root,
        session_with_fake_socket_and_http(100, port, Some(&base), &["tapi"]),
    );
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, r) = send(&app, "POST", "/api/svc/block_user", &cookie, json!({"user_id": PC_UID_A}).to_string()).await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(&app, "POST", "/api/svc/change_friend_alias", &cookie, json!({"friend_id": PC_UID_B, "alias": "Biet danh"}).to_string()).await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(&app, "POST", "/api/svc/get_user_info", &cookie, json!({"user_id": [format!("{PC_UID_A}_0")]}).to_string()).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["changed_profiles"][PC_UID_A]["displayName"], "Ban A");
    assert_eq!(r["data"]["changed_profiles"][PC_UID_A]["userId"], PC_UID_A);
    assert!(r["data"]["changed_profiles"].get(MOB_UID_A.to_string().as_str()).is_none());

    let (c, _, r) = send(&app, "POST", "/api/svc/get_user_info", &cookie, json!({"ids": [PC_UID_B]}).to_string()).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["changed_profiles"][PC_UID_B]["displayName"], "Ban B");

    let calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert_eq!(&calls[0].body[0..4], &MOB_UID_A.to_le_bytes());
    assert!(contains_i32_le(&calls[1].body, MOB_UID_B));
    assert_eq!(calls[2].cmd, 394);
    assert_eq!(calls[2].sub_cmd, 1);
    assert_eq!(calls[2].body.len(), 21);
    assert!(contains_i32_le(&calls[2].body, MOB_UID_A));
    assert_eq!(calls[3].cmd, 394);
    assert_eq!(calls[3].sub_cmd, 1);
    assert_eq!(calls[3].body.len(), 21);
    assert!(contains_i32_le(&calls[3].body, MOB_UID_B));
    drop(calls);

    assert_eq!(http_calls.lock().unwrap().len(), 0);
    assert_unmapped_409(&app, &cookie, "block_user", json!({"user_id": PC_UID_UNMAPPED})).await;
    assert_unmapped_409(&app, &cookie, "change_friend_alias", json!({"friend_id": PC_UID_UNMAPPED, "alias": "X"})).await;
    assert_unmapped_409(&app, &cookie, "get_user_info", json!({"user_id": [PC_UID_UNMAPPED]})).await;
    assert_unmapped_409(&app, &cookie, "get_user_info", json!({"ids": [PC_UID_UNMAPPED]})).await;
    assert_unmapped_409(&app, &cookie, "get_user_info", json!({"uid": PC_UID_UNMAPPED})).await;
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 4);
    assert_eq!(http_calls.lock().unwrap().len(), 0);
    fake_sock.peer.abort();
}

// ---------------------------------------------------------------------------
// 10. PC/Web isolation: 19-digit IDs stay verbatim in PC mode
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pc_mode_does_not_translate_19_digit_ids_even_when_id_map_exists() {
    let (app, root, _fake, state, cookie) = setup_pc().await;
    seed_id_map(&root);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_typing_event",
        &cookie,
        json!({"type": "user", "thread_id": PC_UID_A}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/message/typing");
        assert_eq!(body["toid"], PC_UID_A);
    }

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/add_user_to_group",
        &cookie,
        json!({"type": "group", "thread_id": PC_GID_A, "member_id": PC_UID_A}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/group/invite");
        assert_eq!(body["grid"], PC_GID_A);
        assert_eq!(body["members"], json!([PC_UID_A]));
    }

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/block_user",
        &cookie,
        json!({"user_id": PC_UID_UNMAPPED}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/friend/block");
        assert_eq!(body["fid"], PC_UID_UNMAPPED);
    }
}

// ---------------------------------------------------------------------------
// 11. Unit & multipart passthrough tests for ralo-dt-25-muc-con-lai ID translation
// ---------------------------------------------------------------------------

#[test]
fn translate_body_handles_new_mobile_actions_and_unmapped_rejections() {
    let root = Fixture::new();
    seed_id_map(&root);
    let id_map = crate::mobile::id_map::IdMapStore::open(&root.0);

    // send_bank_card (1-1 + group + unmapped)
    let mut bank_user = json!({
        "threadId": PC_UID_A,
        "type": "user",
        "payload": { "binBank": "970436", "numAccBank": "123456" }
    });
    super::svc::mobile_id::translate_body("send_bank_card", &mut bank_user, &id_map, 100, None, &[]).unwrap();
    assert_eq!(bank_user["threadId"], MOB_UID_A.to_string());

    let mut bank_grp = json!({
        "destUid": PC_GID_A,
        "destType": 1,
        "binBank": "970436",
        "numAccBank": "123456"
    });
    super::svc::mobile_id::translate_body("send_bank_card", &mut bank_grp, &id_map, 100, None, &[]).unwrap();
    assert_eq!(bank_grp["destUid"], MOB_GID_A.to_string());

    let mut bank_unmapped = json!({ "threadId": PC_UID_UNMAPPED, "type": "user" });
    assert!(super::svc::mobile_id::translate_body("send_bank_card", &mut bank_unmapped, &id_map, 100, None, &[]).is_err());

    // set_mute (user + group)
    let mut mute_user = json!({ "toid": PC_UID_A, "type": "user", "duration": 3600 });
    super::svc::mobile_id::translate_body("set_mute", &mut mute_user, &id_map, 100, None, &[]).unwrap();
    assert_eq!(mute_user["toid"], MOB_UID_A.to_string());

    let mut mute_grp = json!({ "thread_id": PC_GID_A, "isGroup": true, "duration": -1 });
    super::svc::mobile_id::translate_body("set_mute", &mut mute_grp, &id_map, 100, None, &[]).unwrap();
    assert_eq!(mute_grp["thread_id"], MOB_GID_A.to_string());

    // invite_user_to_groups
    let mut inv = json!({
        "userId": format!("{PC_UID_A}_0"),
        "groupId": [format!("g{PC_GID_A}"), PC_GID_B]
    });
    super::svc::mobile_id::translate_body("invite_user_to_groups", &mut inv, &id_map, 100, None, &[]).unwrap();
    assert_eq!(inv["userId"], MOB_UID_A.to_string());
    assert_eq!(inv["groupId"], json!([MOB_GID_A.to_string(), MOB_GID_B.to_string()]));

    // get_direct_message_status
    let mut dms = json!({
        "data": [PC_UID_A, { "tId": PC_UID_B }]
    });
    super::svc::mobile_id::translate_body("get_direct_message_status", &mut dms, &id_map, 100, None, &[]).unwrap();
    assert_eq!(dms["data"], json!([MOB_UID_A.to_string(), { "tId": MOB_UID_B.to_string() }]));

    // get_group_message_status
    let mut gms = json!({
        "groupIdOrItems": [
            { "tId": format!("g{PC_GID_A}"), "ids": [PC_UID_A, format!("{PC_UID_B}_0")] }
        ]
    });
    super::svc::mobile_id::translate_body("get_group_message_status", &mut gms, &id_map, 100, None, &[]).unwrap();
    assert_eq!(
        gms["groupIdOrItems"],
        json!([{ "tId": MOB_GID_A.to_string(), "ids": [MOB_UID_A.to_string(), MOB_UID_B.to_string()] }])
    );

    let mut gms_single = json!({
        "groupIdOrItems": PC_GID_A,
        "memberIds": [PC_UID_A]
    });
    super::svc::mobile_id::translate_body("get_group_message_status", &mut gms_single, &id_map, 100, None, &[]).unwrap();
    assert_eq!(gms_single["groupIdOrItems"], MOB_GID_A.to_string());
    assert_eq!(gms_single["memberIds"], json!([MOB_UID_A.to_string()]));

    // Edge cases: u-prefix in get_direct_message_status, group_-prefix in get_group_message_status, nested payload in send_bank_card
    let mut dms_u = json!({ "data": [format!("u{PC_UID_A}")] });
    super::svc::mobile_id::translate_body("get_direct_message_status", &mut dms_u, &id_map, 100, None, &[]).unwrap();
    assert_eq!(dms_u["data"], json!([MOB_UID_A.to_string()]));

    let mut gms_grp_prefix = json!({
        "groupIdOrItems": [{ "tId": format!("group_{PC_GID_A}"), "ids": [PC_UID_A] }]
    });
    super::svc::mobile_id::translate_body("get_group_message_status", &mut gms_grp_prefix, &id_map, 100, None, &[]).unwrap();
    assert_eq!(
        gms_grp_prefix["groupIdOrItems"],
        json!([{ "tId": MOB_GID_A.to_string(), "ids": [MOB_UID_A.to_string()] }])
    );

    let mut bank_nested = json!({
        "type": null,
        "payload": { "threadId": PC_GID_A, "type": "group", "binBank": "970436", "numAccBank": "123" }
    });
    super::svc::mobile_id::translate_body("send_bank_card", &mut bank_nested, &id_map, 100, None, &[]).unwrap();
    assert_eq!(bank_nested["payload"]["threadId"], MOB_GID_A.to_string());
}

#[tokio::test]
async fn upload_product_photo_bypasses_json_id_translator_for_multipart() {
    let root = Fixture::new();
    let probe = sample_mobile_session(100);
    let base_holder = Arc::new(Mutex::new(String::new()));
    let http_calls = Arc::new(Mutex::new(Vec::new()));
    let fake_http = FakeZalo::spawn(
        Router::new()
            .fallback(handle_extra_fake_http)
            .with_state(ExtraFakeState {
                zcid: probe.zcid.clone(),
                base_url: Arc::clone(&base_holder),
                calls: Arc::clone(&http_calls),
            }),
    )
    .await;
    let base = format!("http://{}", fake_http.addr);
    *base_holder.lock().unwrap() = base.clone();

    let mut session = sample_mobile_session(100);
    session
        .service_hosts
        .insert("upload_config".into(), format!("{base}/upload-config"));
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(120_u32.to_be_bytes());
    png.extend(120_u32.to_be_bytes());
    let (c, r) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_product_photo",
        &[],
        Some(("prod.png", "image/png", &png)),
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["normalUrl"], format!("{base}/cdn/photo.png"));
}

#[test]
fn translate_body_handles_get_last_seen_reaction_params_param() {
    let root = Fixture::new();
    let _ = seed_id_map(&root);
    let id_map = crate::mobile::id_map::IdMapStore::open(&root.0);

    let mut body = json!({
        "params": {
            "param": json!({
                "oneone": [PC_UID_A, PC_UID_UNMAPPED],
                "group": [format!("group_{PC_GID_A}")]
            })
            .to_string()
        }
    });
    super::svc::mobile_id::translate_body(
        "get_last_seen_reaction",
        &mut body,
        &id_map,
        100,
        None,
        &[],
    )
    .unwrap();

    let parsed: Value =
        serde_json::from_str(body["params"]["param"].as_str().unwrap()).unwrap();
    assert_eq!(
        parsed["oneone"],
        json!([MOB_UID_A.to_string(), PC_UID_UNMAPPED.to_string()])
    );
    assert_eq!(parsed["group"], json!([MOB_GID_A.to_string()]));
}
