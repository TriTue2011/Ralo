use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::mobile_test_harness::{
    FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
    spawn_fake_mobile_http, spawn_fake_mobile_socket,
};
use super::{
    mobile_timeline_tests::sample_mobile_session,
    router,
    tests::{login_ok, send},
};
use crate::mobile::{board_ops::*, constants::*};
use crate::test_support::Fixture;

const BOARD_ACTIONS_27: &[&str] = &[
    "get_poll_detail",
    "get_list_board",
    "get_list_pin_topics",
    "get_friend_board_list",
    "get_list_reminder",
    "get_reminder",
    "get_reminder_responses",
    "create_poll",
    "vote_poll",
    "lock_poll",
    "add_poll_options",
    "share_poll",
    "create_note_group",
    "edit_note_group",
    "create_note",
    "edit_note",
    "remove_group_topic",
    "pin_board_topic",
    "unpin_board_topic",
    "reorder_pin_topics",
    "multi_unpin_board_topics",
    "pin_friend_message",
    "reorder_friend_board",
    "unpin_friend_messages",
    "create_reminder",
    "edit_reminder",
    "remove_reminder",
];

const TODO_NOT_APPLICABLE_9: &[&str] = &[
    "get_todo_list",
    "get_todo_detail",
    "create_todo",
    "update_todo",
    "update_todo_status",
    "delete_todo",
    "ding_todo",
    "ack_ding_todo",
    "verify_todo",
];

#[tokio::test]
async fn mobile_board_capabilities_and_todo_not_applicable() {
    assert_eq!(BOARD_ACTIONS_27.len(), 27);
    assert_eq!(TODO_NOT_APPLICABLE_9.len(), 9);

    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, caps) = send(&app, "GET", "/api/account/100/mode", &cookie, "").await;
    assert_eq!(code, 200, "{caps}");
    assert_eq!(caps["mode"], "mobile");

    let list = caps["capabilities"].as_array().unwrap();
    for action in BOARD_ACTIONS_27 {
        assert!(
            list.iter()
                .any(|v| v["action"] == *action && v["mobile"] == true),
            "expected {action} to have mobile == true in {caps}"
        );
    }

    for action in TODO_NOT_APPLICABLE_9 {
        assert!(
            list.iter()
                .any(|v| v["action"] == *action && v["mobile"] == false),
            "expected {action} to have mobile == false in {caps}"
        );

        let path = format!("/api/svc/{action}");
        let (unauth_code, _, _) = send(&app, "POST", &path, "", "{}").await;
        assert_eq!(unauth_code, 401);

        let (todo_code, _, todo_body) = send(&app, "POST", &path, &cookie, "{}").await;
        assert_eq!(todo_code, 501, "{action}: {todo_body}");
        assert_eq!(todo_body["error"], "khong_ap_dung_dien_thoai");
    }
}

#[tokio::test]
async fn mobile_board_validation_rejects_bad_inputs() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let cases: &[(&str, &str)] = &[
        ("get_poll_detail", "{}"),
        ("get_poll_detail", r#"{"poll_id":"0"}"#),
        ("get_list_board", r#"{"thread_id":"123","type":"user"}"#),
        ("get_list_board", r#"{"group_id":"abc"}"#),
        ("create_poll", r#"{"group_id":"123","options":["a","b"]}"#),
        ("create_poll", r#"{"group_id":"123","question":"Q?"}"#),
        ("vote_poll", r#"{"poll_id":"10"}"#),
        ("add_poll_options", r#"{"poll_id":"10","options":[]}"#),
        ("create_note", r#"{"group_id":"123","title":""}"#),
        (
            "edit_note",
            r#"{"group_id":"123","topic_id":"55","title":"New","pin_act":9}"#,
        ),
        ("pin_board_topic", r#"{"group_id":"123","topic_id":"55"}"#),
        ("reorder_pin_topics", r#"{"group_id":"123","topics":[]}"#),
        (
            "create_reminder",
            r#"{"thread_id":"202","type":"user","title":"Call","remind_time":"bad-date"}"#,
        ),
        ("remove_reminder", "{}"),
    ];

    for (action, payload) in cases {
        let path = format!("/api/svc/{action}");
        let (unauth, _, _) = send(&app, "POST", &path, "", *payload).await;
        assert_eq!(unauth, 401, "{action} unauth");

        let (code, _, body) = send(&app, "POST", &path, &cookie, *payload).await;
        assert_eq!(code, 400, "{action} payload={payload} -> {body}");
    }
}

#[tokio::test]
async fn mobile_board_all_27_actions_end_to_end() {
    let sample_zcid = sample_mobile_session(100).zcid;
    let (fake_http, http_calls) = spawn_fake_mobile_http(&sample_zcid, |path, query, _| {
        if path == "/getcalendar" {
            assert!(query.contains_key("sig"), "missing sig on /getcalendar");
            assert!(
                query.contains_key("eventsRange"),
                "missing eventsRange on /getcalendar"
            );
            assert_eq!(query.get("srcReq").map(String::as_str), Some("1"));
            assert_eq!(query.get("isFirstReq").map(String::as_str), Some("1"));
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "data": {
                        "events": [
                            { "eventId": "9001", "title": "1-1 Call" }
                        ]
                    }
                }),
            )
        } else {
            (
                StatusCode::NOT_FOUND,
                json!({ "error_code": -1, "unexpected_path": path }),
            )
        }
    })
    .await;

    let replies = vec![
        // 1. get_poll_detail (1641/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"poll_id": 111, "question": "Lunch?"}})),
        // 2. get_list_board (1700/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"items": []}})),
        // 3. get_list_pin_topics (1703/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 5, "items": []}})),
        // 4. get_friend_board_list (1708/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 2, "items": []}})),
        // 5. get_list_reminder group (1769/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"events": [{"id": 1}]}})),
        // 6a. get_reminder default (1760/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"eventId": 77, "title": "Rem"}})),
        // 6b. get_reminder board topic (249/2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 78, "title": "BoardRem"}})),
        // 7. get_reminder_responses (1756/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"responses": []}})),
        // 8. create_poll (1640/3)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"poll_id": 222}})),
        // 9. vote_poll (1645/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        // 10. lock_poll (1647/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"closed": true}})),
        // 11. add_poll_options (1645/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"added": 2}})),
        // 12. share_poll (1648/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"shared": true}})),
        // 13. create_note_group (1752/2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 301}})),
        // 14. edit_note_group (1753/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 301}})),
        // 15. create_note (1752/2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 302}})),
        // 16a. edit_note with pin_act=1 -> 1753/1 + 246/3
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 302}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"pinned": true}})),
        // 16b. edit_note with pin_act=2 -> 1753/1 + 241/3
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 302}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"unpinned": true}})),
        // 17. remove_group_topic (1701/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"removed": true}})),
        // 18. pin_board_topic (246/3)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        // 19. unpin_board_topic (241/3)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        // 20. reorder_pin_topics (1704/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 6}})),
        // 21. multi_unpin_board_topics (241/3 x 2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        // 22. pin_friend_message (1705/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 3}})),
        // 23. reorder_friend_board (1707/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 4}})),
        // 24. unpin_friend_messages (1706/0 x 2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        // 25a. create_reminder group (1752/2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 401}})),
        // 25b. create_reminder 1-1 (1764/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"eventId": 402}})),
        // 26a. edit_reminder group (1753/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 401}})),
        // 26b. edit_reminder 1-1 (1765/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"eventId": 402}})),
        // 27a. remove_reminder default (1761/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        // 27b. remove_reminder board topic (1701/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
    ];

    let (sock_port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let http_base = format!("http://{}", fake_http.addr);
    let session = session_with_fake_socket_and_http(
        100,
        sock_port,
        Some(&http_base),
        &["calendar_api_s"],
    );

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let call = |action: &str, payload: Value| {
        let app = &app;
        let cookie = &cookie;
        let action = action.to_owned();
        let path = format!("/api/svc/{action}");
        let body = payload.to_string();
        async move {
            let (code, _, resp) = send(app, "POST", &path, cookie, body).await;
            assert_eq!(code, 200, "action={action} failed: {resp}");
            assert_eq!(resp["ok"], true, "action={action} ok!=true: {resp}");
            resp
        }
    };

    // 1. get_poll_detail
    let r = call("get_poll_detail", json!({"poll_id": "111"})).await;
    assert_eq!(r["data"]["poll_id"], 111);

    // 2. get_list_board
    call(
        "get_list_board",
        json!({"thread_id": "555", "type": "group", "board_type": 3, "page": 2, "last_id": 99, "last_type": 3}),
    )
    .await;

    // 3. get_list_pin_topics
    call(
        "get_list_pin_topics",
        json!({"groupId": "g555", "boardVersion": 5}),
    )
    .await;

    // 4. get_friend_board_list
    call(
        "get_friend_board_list",
        json!({"conversationId": "202", "version": 2}),
    )
    .await;

    // 5a. get_list_reminder (group -> socket 1769/0)
    call(
        "get_list_reminder",
        json!({"thread_id": "555", "type": "group", "time_min": 1000, "time_max": 2000, "last_event_id": 10, "last_ts": 1500}),
    )
    .await;

    // 5b. get_list_reminder (1-1 / global -> HTTP GET /getcalendar)
    let r_cal = call(
        "get_list_reminder",
        json!({"thread_id": "202", "type": "user", "time_min": 1000, "time_max": 2000}),
    )
    .await;
    assert_eq!(r_cal["data"]["events"][0]["eventId"], "9001");

    // 6a. get_reminder (default 1760/1)
    call("get_reminder", json!({"reminder_id": "77"})).await;

    // 6b. get_reminder (is_board_topic: true -> 249/2)
    call(
        "get_reminder",
        json!({"reminder_id": "78", "is_board_topic": true}),
    )
    .await;

    // 7. get_reminder_responses
    call("get_reminder_responses", json!({"reminder_id": "77"})).await;

    // 8. create_poll
    call(
        "create_poll",
        json!({
            "thread_id": "555",
            "type": "group",
            "question": "Lunch?",
            "options": "Pho,Bun",
            "allow_multi_choices": true,
            "allow_add_new_option": false,
            "is_anonymous": true,
            "hide_vote_preview": true,
            "pin_act": true,
            "expired_time": 1800000000000_i64
        }),
    )
    .await;

    // 9. vote_poll
    call(
        "vote_poll",
        json!({"poll_id": "222", "option_ids": "10,20", "thread_id": "555", "type": "group"}),
    )
    .await;

    // 10. lock_poll
    call("lock_poll", json!({"poll_id": "222"})).await;

    // 11. add_poll_options
    call(
        "add_poll_options",
        json!({
            "pollId": 222,
            "options": [{"content": "Com", "voted": true}, "Mien"],
            "votedOptionIds": [10]
        }),
    )
    .await;

    // 12. share_poll
    call("share_poll", json!({"pollId": 222})).await;

    // 13. create_note_group
    call(
        "create_note_group",
        json!({"thread_id": "555", "type": "group", "title": "Rules", "pin_act": true}),
    )
    .await;

    // 14. edit_note_group
    call(
        "edit_note_group",
        json!({"thread_id": "555", "type": "group", "topic_id": "301", "title": "Rules v2"}),
    )
    .await;

    // 15. create_note (ZCA options shape)
    call(
        "create_note",
        json!({"groupId": "g555", "options": {"title": "ZCA Note", "pinAct": true}}),
    )
    .await;

    // 16a. edit_note with pin_act=1
    call(
        "edit_note",
        json!({"groupId": "555", "options": {"topicId": "302", "title": "ZCA v2", "pinAct": true}}),
    )
    .await;

    // 16b. edit_note with pin_act=2
    call(
        "edit_note",
        json!({"groupId": "555", "topic_id": "302", "title": "ZCA v3", "pin_act": 2}),
    )
    .await;

    // 17. remove_group_topic
    call(
        "remove_group_topic",
        json!({"groupId": "g555", "topicId": "301", "type": 0}),
    )
    .await;

    // 18. pin_board_topic
    call(
        "pin_board_topic",
        json!({"groupId": "g555", "topicId": "456", "type": 3}),
    )
    .await;

    // 19. unpin_board_topic
    call(
        "unpin_board_topic",
        json!({"groupId": "g555", "topic": {"topicId": "456", "topicType": 3}}),
    )
    .await;

    // 20. reorder_pin_topics
    call(
        "reorder_pin_topics",
        json!({
            "groupId": "g555",
            "boardVersion": 5,
            "topics": [{"topicId": "456", "topicType": 3}, {"topicId": "301", "topicType": 0}]
        }),
    )
    .await;

    // 21. multi_unpin_board_topics
    call(
        "multi_unpin_board_topics",
        json!({
            "groupId": "555",
            "topics": [{"topicId": "456", "topicType": 3}, {"topicId": "301", "topicType": 0}]
        }),
    )
    .await;

    // 22. pin_friend_message
    call(
        "pin_friend_message",
        json!({
            "conversationId": "202",
            "version": 2,
            "topic": {
                "title": "Pinned hello",
                "msg_type": 0,
                "global_msg_id": "9001",
                "client_msg_id": "8001",
                "senderUid": "202",
                "senderName": "Friend",
                "topicType": 2
            }
        }),
    )
    .await;

    // 23. reorder_friend_board
    call(
        "reorder_friend_board",
        json!({
            "conversationId": "202",
            "version": 3,
            "topics": [{"topicId": "701", "topicType": 2}]
        }),
    )
    .await;

    // 24. unpin_friend_messages
    call(
        "unpin_friend_messages",
        json!({
            "conversationId": "202",
            "version": 4,
            "topics": [{"topicId": "701", "topicType": 2}, {"topicId": "702", "topicType": 2}]
        }),
    )
    .await;

    // 25a. create_reminder (group -> 1752/2)
    call(
        "create_reminder",
        json!({
            "thread_id": "555",
            "type": "group",
            "title": "Standup",
            "content": "Daily",
            "remind_time": "2027-01-15T22:00:00+07:00"
        }),
    )
    .await;

    // 25b. create_reminder (1-1 -> 1764/0)
    call(
        "create_reminder",
        json!({
            "thread_id": "202",
            "type": "user",
            "title": "Coffee",
            "remind_time": "2027-01-15T22:00:00+07:00"
        }),
    )
    .await;

    // 26a. edit_reminder (group -> 1753/1)
    call(
        "edit_reminder",
        json!({
            "thread_id": "555",
            "type": "group",
            "topic_id": "401",
            "title": "Standup v2",
            "remind_time": 1800025200000_i64
        }),
    )
    .await;

    // 26b. edit_reminder (1-1 -> 1765/0)
    call(
        "edit_reminder",
        json!({
            "thread_id": "202",
            "type": "user",
            "topic_id": "402",
            "title": "Coffee v2",
            "remind_time": 1800025200000_i64
        }),
    )
    .await;

    // 27a. remove_reminder (default -> 1761/0)
    call(
        "remove_reminder",
        json!({"reminder_id": "402", "thread_id": "202", "type": "user"}),
    )
    .await;

    // 27b. remove_reminder (is_board_topic: true + group_id -> 1701/1)
    call(
        "remove_reminder",
        json!({"reminder_id": "401", "group_id": "555", "is_board_topic": true}),
    )
    .await;

    // Clean logout to close socket and finish fake peer
    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    // Verify HTTP call for 1-1 get_list_reminder
    let captured_http = http_calls.lock().unwrap();
    assert_eq!(captured_http.len(), 1);
    assert_eq!(captured_http[0].method, "GET");
    assert_eq!(captured_http[0].path, "/getcalendar");
    let er_json: Value =
        serde_json::from_str(captured_http[0].query.get("eventsRange").unwrap()).unwrap();
    assert_eq!(er_json[0]["timeMin"], 1000);
    assert_eq!(er_json[0]["timeMax"], 2000);

    // Verify all 35 recorded socket frames match exact builders
    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (CMD_POLL_DETAIL, SUBCMD_POLL_DETAIL, build_get_poll_detail_params(111).unwrap()),
        (CMD_BOARD_LIST, SUBCMD_BOARD_LIST, build_get_list_board_params(555, 3, 2, 99, 3)),
        (CMD_PIN_TOPICS_LIST, SUBCMD_PIN_TOPICS_LIST, build_get_list_pin_topics_params(555, 5).unwrap()),
        (CMD_FRIEND_BOARD_LIST, SUBCMD_FRIEND_BOARD_LIST, build_get_friend_board_list_params(202, 2).unwrap()),
        (CMD_GROUP_REMINDER_LIST, SUBCMD_GROUP_REMINDER_LIST, build_get_group_reminder_list_params(555, 1000, 2000, 10, 1500).unwrap()),
        (CMD_REMINDER_DETAIL, SUBCMD_REMINDER_DETAIL, build_get_reminder_params(77).unwrap()),
        (CMD_BOARD_TOPIC_DETAIL, SUBCMD_BOARD_TOPIC_DETAIL, build_get_reminder_params(78).unwrap()),
        (CMD_REMINDER_RESPONSES, SUBCMD_REMINDER_RESPONSES, build_get_reminder_responses_params(77).unwrap()),
        (
            CMD_POLL_CREATE,
            SUBCMD_POLL_CREATE,
            build_create_poll_params(&CreatePollInput {
                gid: 555,
                question: "Lunch?",
                options: &["Pho".to_owned(), "Bun".to_owned()],
                is_multi: true,
                allow_add: false,
                is_anon: true,
                hide_vote_preview: true,
                is_pin: true,
                end_time_ms: 1_800_000_000_000,
            })
            .unwrap(),
        ),
        (CMD_POLL_VOTE_OR_ADD, SUBCMD_POLL_VOTE_OR_ADD, build_vote_poll_params(222, &[10, 20]).unwrap()),
        (CMD_POLL_LOCK, SUBCMD_POLL_LOCK, build_lock_poll_params(222).unwrap()),
        (
            CMD_POLL_VOTE_OR_ADD,
            SUBCMD_POLL_VOTE_OR_ADD,
            build_add_poll_options_params(
                222,
                &[
                    NewPollOption { text: "Com".into(), checked: true },
                    NewPollOption { text: "Mien".into(), checked: false },
                ],
                &[10],
            )
            .unwrap(),
        ),
        (CMD_POLL_SHARE, SUBCMD_POLL_SHARE, build_share_poll_params(222).unwrap()),
        (
            CMD_GROUP_TOPIC_CREATE,
            SUBCMD_GROUP_TOPIC_CREATE,
            build_create_group_note_params(&GroupNoteCreateInput {
                gid: 555,
                title: "Rules",
                extra: "",
                own_uid: 100,
                need_pin: true,
                emoji: "📢",
                repeat_rule: None,
            })
            .unwrap(),
        ),
        (
            CMD_GROUP_TOPIC_EDIT,
            SUBCMD_GROUP_TOPIC_EDIT,
            build_edit_group_note_params(&GroupNoteEditInput {
                gid: 555,
                topic_id: 301,
                title: "Rules v2",
                extra: "",
                own_uid: 100,
            })
            .unwrap(),
        ),
        (
            CMD_GROUP_TOPIC_CREATE,
            SUBCMD_GROUP_TOPIC_CREATE,
            build_create_group_note_params(&GroupNoteCreateInput {
                gid: 555,
                title: "ZCA Note",
                extra: "",
                own_uid: 100,
                need_pin: true,
                emoji: "📢",
                repeat_rule: None,
            })
            .unwrap(),
        ),
        (
            CMD_GROUP_TOPIC_EDIT,
            SUBCMD_GROUP_TOPIC_EDIT,
            build_edit_group_note_params(&GroupNoteEditInput {
                gid: 555,
                topic_id: 302,
                title: "ZCA v2",
                extra: "",
                own_uid: 100,
            })
            .unwrap(),
        ),
        (CMD_BOARD_TOPIC_PIN, SUBCMD_BOARD_TOPIC_PIN, build_pin_board_topic_params(555, TOPIC_TYPE_NOTE, 302).unwrap()),
        (
            CMD_GROUP_TOPIC_EDIT,
            SUBCMD_GROUP_TOPIC_EDIT,
            build_edit_group_note_params(&GroupNoteEditInput {
                gid: 555,
                topic_id: 302,
                title: "ZCA v3",
                extra: "",
                own_uid: 100,
            })
            .unwrap(),
        ),
        (CMD_BOARD_TOPIC_UNPIN, SUBCMD_BOARD_TOPIC_UNPIN, build_unpin_board_topic_params(555, 302, TOPIC_TYPE_NOTE).unwrap()),
        (CMD_GROUP_TOPIC_REMOVE, SUBCMD_GROUP_TOPIC_REMOVE, build_remove_group_topic_params(555, 0, 301).unwrap()),
        (CMD_BOARD_TOPIC_PIN, SUBCMD_BOARD_TOPIC_PIN, build_pin_board_topic_params(555, 3, 456).unwrap()),
        (CMD_BOARD_TOPIC_UNPIN, SUBCMD_BOARD_TOPIC_UNPIN, build_unpin_board_topic_params(555, 456, 3).unwrap()),
        (
            CMD_PIN_TOPICS_REORDER,
            SUBCMD_PIN_TOPICS_REORDER,
            build_reorder_board_topics_params(
                555,
                5,
                &[
                    BoardTopicRef { topic_id: 456, topic_type: 3 },
                    BoardTopicRef { topic_id: 301, topic_type: 0 },
                ],
            )
            .unwrap(),
        ),
        (CMD_BOARD_TOPIC_UNPIN, SUBCMD_BOARD_TOPIC_UNPIN, build_unpin_board_topic_params(555, 456, 3).unwrap()),
        (CMD_BOARD_TOPIC_UNPIN, SUBCMD_BOARD_TOPIC_UNPIN, build_unpin_board_topic_params(555, 301, 0).unwrap()),
        (
            CMD_FRIEND_BOARD_PIN,
            SUBCMD_FRIEND_BOARD_PIN,
            build_pin_friend_message_params(&FriendPinTopicInput {
                friend_id: 202,
                board_version: 2,
                title: "Pinned hello",
                msg_type: 1,
                global_msg_id: "9001",
                client_msg_id: "8001",
                sender_uid: "202",
                sender_name: "Friend",
                thumb: "",
                extra: "",
                topic_type: 2,
            })
            .unwrap(),
        ),
        (
            CMD_FRIEND_BOARD_REORDER,
            SUBCMD_FRIEND_BOARD_REORDER,
            build_reorder_board_topics_params(
                202,
                3,
                &[BoardTopicRef { topic_id: 701, topic_type: 2 }],
            )
            .unwrap(),
        ),
        (CMD_FRIEND_BOARD_UNPIN, SUBCMD_FRIEND_BOARD_UNPIN, build_unpin_friend_message_params(202, 701, 2, 4).unwrap()),
        (CMD_FRIEND_BOARD_UNPIN, SUBCMD_FRIEND_BOARD_UNPIN, build_unpin_friend_message_params(202, 702, 2, 4).unwrap()),
        (
            CMD_GROUP_TOPIC_CREATE,
            SUBCMD_GROUP_TOPIC_CREATE,
            build_create_group_reminder_params(&GroupReminderCreateInput {
                gid: 555,
                title: "Standup",
                extra: "Daily",
                own_uid: 100,
                need_pin: false,
                emoji: "⏰",
                repeat_rule: None,
                start_ms: 1_800_025_200_000,
                end_ms: 0,
            })
            .unwrap(),
        ),
        (
            CMD_REMINDER_CREATE_1TO1,
            SUBCMD_REMINDER_CREATE_1TO1,
            build_create_1to1_reminder_params(&OneToOneReminderCreateInput {
                friend_uid: 202,
                title: "Coffee",
                desc: "",
                emoji: "⏰",
                repeat_rule: None,
                start_ms: 1_800_025_200_000,
                end_ms: 1_800_025_200_000,
            })
            .unwrap(),
        ),
        (
            CMD_GROUP_TOPIC_EDIT,
            SUBCMD_GROUP_TOPIC_EDIT,
            build_edit_group_reminder_params(&GroupReminderEditInput {
                gid: 555,
                topic_id: 401,
                title: "Standup v2",
                extra: "",
                own_uid: 100,
                emoji: None,
                repeat_rule: None,
                time_range: Some((1_800_025_200_000, 0)),
            })
            .unwrap(),
        ),
        (
            CMD_REMINDER_EDIT_1TO1,
            SUBCMD_REMINDER_EDIT_1TO1,
            build_edit_1to1_reminder_params(&OneToOneReminderEditInput {
                reminder_id: 402,
                title: "Coffee v2",
                desc: "",
                emoji: None,
                repeat_rule: None,
                time_range: Some((1_800_025_200_000, 1_800_025_200_000)),
            })
            .unwrap(),
        ),
        (CMD_REMINDER_REMOVE, SUBCMD_REMINDER_REMOVE, build_remove_reminder_params(402).unwrap()),
        (CMD_GROUP_TOPIC_REMOVE, SUBCMD_GROUP_TOPIC_REMOVE, build_remove_group_topic_params(555, TOPIC_TYPE_REMINDER, 401).unwrap()),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "mismatch at command index {idx}"
        );
    }
    // Check header-omission invariants explicitly
    assert_eq!(got[1].body.len(), 27); // get_list_board (1700/1) omits tracking & at10
    assert_eq!(got[1].body[0], CLIENT_TYPE_IOS);
    assert_eq!(got[7].body.len(), 17); // get_reminder_responses (1756/0) omits at10
}

#[tokio::test]
async fn mobile_board_pin_message_direct_group_1752_and_1to1_1705() {
    use std::sync::{Arc, Mutex};
    use crate::mobile::id_map::{IdKind, IdMapStore};

    let ok = || FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}}));
    let replies = vec![ok(), ok(), ok(), ok(), ok(), ok()];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    const PC_GID: &str = "8156436988918976359";
    const PC_UID_PEER: &str = "7156436988918976359";
    const PC_UID_SENDER: &str = "7156436988918976360";
    const PC_GID_UNMAPPED: &str = "8999999999999999999";

    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(IdKind::Group, PC_GID, "555", None, 1_700_000_000.0)
        .unwrap();
    id_map
        .upsert_manual(IdKind::User, PC_UID_PEER, "202", None, 1_700_000_000.0)
        .unwrap();
    id_map
        .upsert_manual(IdKind::User, PC_UID_SENDER, "203", None, 1_700_000_000.0)
        .unwrap();

    let config = Arc::new(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let endpoints = crate::zalo::http::ZaloEndpoints::default();
    let zalo = Arc::new(super::AccountRuntime::load_with_mobile_uid(
        &config,
        &config.data_dir,
        Some("100"),
        Some(100),
        endpoints.clone(),
        None,
        Arc::new(tokio::sync::Semaphore::new(1)),
        Arc::new(crate::events::EventHub::default()),
    ));
    let accounts = Arc::new(Mutex::new(super::account_registry::AccountRegistry {
        metadata: crate::accounts::Accounts::open(&config.data_dir, None),
        root: zalo.clone(),
        additional: Default::default(),
        pending_mobile: Default::default(),
    }));
    let app = super::App {
        devices: zalo.devices.clone(),
        auth: Arc::new(Mutex::new(crate::auth::Auth::load(&config))),
        zalo,
        accounts,
        qr: Arc::new(super::account_qr::AccountQr::new(endpoints)),
        privacy: Arc::new(Mutex::new(super::privacy::Gate::default())),
        proxy: Arc::new(crate::proxy::ProxyStore::new(&config.data_dir)),
        config,
        ingress_prefix: None,
    };

    // 1. Group message pin -> 1752/2
    let grp_pin = super::svc::mobile_board::pin_message_direct(
        &app,
        "group",
        PC_GID,
        &json!({
            "title": "Group hello",
            "global_msg_id": "9001",
            "client_msg_id": "8001",
            "senderUid": PC_UID_SENDER,
            "senderName": "Bob",
            "emoji": "📌",
        }),
    )
    .await
    .unwrap();
    assert_eq!(grp_pin["ok"], true);

    // 2. 1-1 message pin -> 1705/0 (msg_type=0 defaults to 1 when text; senderUid translated)
    let dm_pin = super::svc::mobile_board::pin_message_direct(
        &app,
        "user",
        PC_UID_PEER,
        &json!({
            "title": "DM hello",
            "msg_type": 0,
            "global_msg_id": "9002",
            "client_msg_id": "8002",
            "senderUid": PC_UID_SENDER,
            "senderName": "Bob",
            "board_version": 2,
        }),
    )
    .await
    .unwrap();
    assert_eq!(dm_pin["ok"], true);

    // 3. list_pins_direct (group 1703/0, user 1708/0)
    super::svc::mobile_board::list_pins_direct(&app, "group", PC_GID)
        .await
        .unwrap();
    super::svc::mobile_board::list_pins_direct(&app, "user", PC_UID_PEER)
        .await
        .unwrap();

    // 4. unpin_message_direct (group 241/3, user 1706/0)
    super::svc::mobile_board::unpin_message_direct(
        &app,
        "group",
        PC_GID,
        &json!({"topic_id": 701}),
    )
    .await
    .unwrap();
    super::svc::mobile_board::unpin_message_direct(
        &app,
        "user",
        PC_UID_PEER,
        &json!({"topic_id": 702, "version": 4}),
    )
    .await
    .unwrap();

    // Unmapped PC ID returns 409 Conflict without sending socket traffic
    let unmapped = super::svc::mobile_board::pin_message_direct(
        &app,
        "group",
        PC_GID_UNMAPPED,
        &json!({"title": "Nope"}),
    )
    .await
    .unwrap_err();
    assert_eq!(unmapped.status(), StatusCode::CONFLICT);

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), 6);
    assert_eq!(
        (got[0].cmd, got[0].sub_cmd, got[0].body.as_slice()),
        (
            CMD_GROUP_TOPIC_CREATE,
            SUBCMD_GROUP_TOPIC_CREATE,
            build_pin_group_message_params(&GroupMessagePinInput {
                gid: 555,
                title: "Group hello",
                msg_type: 1,
                global_msg_id: "9001",
                client_msg_id: "8001",
                sender_uid: "203",
                sender_name: "Bob",
                thumb: "",
                extra: "",
                own_uid: 100,
                emoji: "📌",
            })
            .unwrap()
            .as_slice(),
        )
    );
    assert_eq!(
        (got[1].cmd, got[1].sub_cmd, got[1].body.as_slice()),
        (
            CMD_FRIEND_BOARD_PIN,
            SUBCMD_FRIEND_BOARD_PIN,
            build_pin_friend_message_params(&FriendPinTopicInput {
                friend_id: 202,
                board_version: 2,
                title: "DM hello",
                msg_type: 1,
                global_msg_id: "9002",
                client_msg_id: "8002",
                sender_uid: "203",
                sender_name: "Bob",
                thumb: "",
                extra: "",
                topic_type: TOPIC_TYPE_MESSAGE,
            })
            .unwrap()
            .as_slice(),
        )
    );
    assert_eq!(
        (got[2].cmd, got[2].sub_cmd, got[2].body.as_slice()),
        (
            CMD_PIN_TOPICS_LIST,
            SUBCMD_PIN_TOPICS_LIST,
            build_get_list_pin_topics_params(555, 0).unwrap().as_slice(),
        )
    );
    assert_eq!(
        (got[3].cmd, got[3].sub_cmd, got[3].body.as_slice()),
        (
            CMD_FRIEND_BOARD_LIST,
            SUBCMD_FRIEND_BOARD_LIST,
            build_get_friend_board_list_params(202, 0).unwrap().as_slice(),
        )
    );
    assert_eq!(
        (got[4].cmd, got[4].sub_cmd, got[4].body.as_slice()),
        (
            CMD_BOARD_TOPIC_UNPIN,
            SUBCMD_BOARD_TOPIC_UNPIN,
            build_unpin_board_topic_params(555, 701, TOPIC_TYPE_MESSAGE)
                .unwrap()
                .as_slice(),
        )
    );
    assert_eq!(
        (got[5].cmd, got[5].sub_cmd, got[5].body.as_slice()),
        (
            CMD_FRIEND_BOARD_UNPIN,
            SUBCMD_FRIEND_BOARD_UNPIN,
            build_unpin_friend_message_params(202, 702, TOPIC_TYPE_MESSAGE, 4)
                .unwrap()
                .as_slice(),
        )
    );
    drop(got);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_board_edit_note_group_respects_pin_act() {
    let replies = vec![
        // edit_note_group with pin_act=true -> 1753/1 + 246/3
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 301}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"pinned": true}})),
        // edit_note_group with pin_act=false -> 1753/1 + 241/3
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 301}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"unpinned": true}})),
    ];
    let (sock_port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, sock_port, None, &[]);

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code1, _, resp1) = send(
        &app,
        "POST",
        "/api/svc/edit_note_group",
        &cookie,
        r#"{"thread_id":"555","type":"group","topic_id":"301","title":"Rules pin","pin_act":true}"#,
    )
    .await;
    assert_eq!(code1, 200, "edit_note_group pin failed: {resp1}");
    assert_eq!(resp1["ok"], true, "edit_note_group pin ok!=true: {resp1}");

    let (code2, _, resp2) = send(
        &app,
        "POST",
        "/api/svc/edit_note_group",
        &cookie,
        r#"{"thread_id":"555","type":"group","topic_id":"301","title":"Rules unpin","pin_act":false}"#,
    )
    .await;
    assert_eq!(code2, 200, "edit_note_group unpin failed: {resp2}");
    assert_eq!(resp2["ok"], true, "edit_note_group unpin ok!=true: {resp2}");

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (
            CMD_GROUP_TOPIC_EDIT,
            SUBCMD_GROUP_TOPIC_EDIT,
            build_edit_group_note_params(&GroupNoteEditInput {
                gid: 555,
                topic_id: 301,
                title: "Rules pin",
                extra: "",
                own_uid: 100,
            })
            .unwrap(),
        ),
        (
            CMD_BOARD_TOPIC_PIN,
            SUBCMD_BOARD_TOPIC_PIN,
            build_pin_board_topic_params(555, TOPIC_TYPE_NOTE, 301).unwrap(),
        ),
        (
            CMD_GROUP_TOPIC_EDIT,
            SUBCMD_GROUP_TOPIC_EDIT,
            build_edit_group_note_params(&GroupNoteEditInput {
                gid: 555,
                topic_id: 301,
                title: "Rules unpin",
                extra: "",
                own_uid: 100,
            })
            .unwrap(),
        ),
        (
            CMD_BOARD_TOPIC_UNPIN,
            SUBCMD_BOARD_TOPIC_UNPIN,
            build_unpin_board_topic_params(555, 301, TOPIC_TYPE_NOTE).unwrap(),
        ),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "mismatch at command index {idx}"
        );
    }
}
