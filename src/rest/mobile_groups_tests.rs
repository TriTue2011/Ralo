use std::{collections::BTreeMap, time::Duration};

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::{
    mobile_test_harness::*,
    router,
    tests::{login_ok, send},
};
use crate::{
    accounts::SessionMode,
    mobile::{
        constants::*,
        contacts::{
            CMD_BATCH_PROFILES, SUBCMD_BATCH_PROFILES, build_batch_profiles_socket_params,
        },
        group_ops::*,
    },
    test_support::Fixture,
};

async fn next_sse_event<S, B, E>(stream: &mut S) -> (String, Value)
where
    S: futures_util::Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::fmt::Debug,
{
    let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = String::from_utf8(chunk.as_ref().to_vec()).unwrap();
    let event = text
        .lines()
        .find_map(|line| line.strip_prefix("event: "))
        .unwrap_or("")
        .to_owned();
    let data = text
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap();
    (event, serde_json::from_str(data).unwrap())
}

#[tokio::test]
async fn mobile_groups_capabilities_and_not_applicable_gates() {
    let root = Fixture::new();
    let session = session_with_fake_socket_and_http(100, 1, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, caps) = send(&app, "GET", "/api/account/100/mode", &cookie, "").await;
    assert_eq!(code, 200, "{caps}");
    let list = caps["capabilities"].as_array().unwrap();

    let enabled_34 = [
        "get_group_list_v3",
        "get_e2ee_group_list",
        "get_group_info_v2",
        "get_extra_group_info",
        "get_group_members_info",
        "get_group_link",
        "get_group_link_info",
        "get_group_blocked_members",
        "get_group_blocked_member",
        "get_pending_group_members",
        "get_group_invite_box_list",
        "get_group_invite_box_info",
        "get_related_friend_group",
        "create_group",
        "change_group_name",
        "change_group_owner",
        "update_group_settings",
        "add_user_to_group",
        "invite_members_v2",
        "invite_user_to_groups",
        "remove_user_from_group",
        "remove_user_from_groups",
        "add_group_deputy",
        "remove_group_deputy",
        "add_group_blocked_member",
        "remove_group_blocked_member",
        "review_pending_member_request",
        "enable_group_link",
        "disable_group_link",
        "join_group",
        "join_group_invite_box",
        "delete_group_invite_box",
        "leave_group",
        "disperse_group",
    ];
    assert_eq!(enabled_34.len(), 34);
    for action in enabled_34 {
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == true),
            "expected {action} to have mobile == true in {caps}"
        );
    }

    let not_applicable_4 = [
        "get_quota_community",
        "check_quota_community_member",
        "analyse_group",
        "upgrade_group_to_community",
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

    for action in ["change_group_avatar"] {
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == false),
            "expected {action} to have mobile == false"
        );
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "chua_ho_tro_dien_thoai", "{action}: {body}");
    }
}

#[tokio::test]
async fn mobile_groups_http_end_to_end() {
    let base_session = session_with_fake_socket_and_http(100, 1, None, &[]);
    let (fake_http, http_calls) = spawn_fake_mobile_http(
        &base_session.zcid,
        |path: &str, query: &BTreeMap<String, String>, _post: &Value| match path {
            "/group/list" => {
                assert!(query.contains_key("sig"), "missing sig on /group/list");
                let page = query.get("page").map(String::as_str).unwrap_or("1");
                if page == "1" {
                    (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "groups": [
                                    {"groupId": "1001", "name": "Nhóm Thường", "isE2ee": 0, "version": 11, "totalMembers": 4},
                                    {"groupId": "1002", "name": "Nhóm E2EE 1", "isE2ee": 1, "version": 22, "totalMembers": 2}
                                ],
                                "hasMoreList": true,
                                "lastGroupId": "1002"
                            }
                        }),
                    )
                } else {
                    (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "groups": [
                                    {"groupId": "1003", "name": "Nhóm E2EE 2", "isE2ee": true, "version": 33, "totalMembers": 3}
                                ],
                                "hasMoreList": false
                            }
                        }),
                    )
                }
            }
            "/group/info" => {
                assert!(query.contains_key("sig"), "missing sig on /group/info");
                let gid = query.get("group_id").map(String::as_str).unwrap_or("");
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "group": {
                                "groupId": gid,
                                "name": format!("Group {gid}"),
                                "totalMembers": 8,
                                "isE2ee": if gid == "1002" { 1 } else { 0 },
                                "setting": "{\"lockSendMsg\":1,\"joinAppr\":1}",
                                "extraInfo": "{\"mentionAll\":2}"
                            }
                        }
                    }),
                )
            }
            other => (
                StatusCode::NOT_FOUND,
                json!({"error_code": -1, "error_message": format!("unexpected path {other}")}),
            ),
        },
    )
    .await;

    let http_base = format!("http://{}", fake_http.addr);
    let mut session = session_with_fake_socket_and_http(100, 1, Some(&http_base), &["group_api"]);
    session.socket_servers.clear();
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_group_list_v3
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_list_v3", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["total"], 3);
    assert_eq!(r["data"]["group_ids"], json!(["1001", "1002", "1003"]));
    assert_eq!(r["data"]["gridVerMap"]["1002"], 22);

    // 2. get_e2ee_group_list
    let (c, _, r) = send(&app, "POST", "/api/svc/get_e2ee_group_list", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["total"], 2);
    assert_eq!(r["data"]["group_ids"], json!(["1002", "1003"]));
    assert_eq!(r["data"]["groups"][0]["isE2ee"], true);
    assert_eq!(r["data"]["groups"][1]["isE2ee"], true);

    // 3. get_group_info_v2 (single gid -> top-level + gridInfoMap)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_info_v2",
        &cookie,
        r#"{"group_id":"1002"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["name"], "Group 1002");
    assert_eq!(r["data"]["isE2ee"], true);
    assert_eq!(r["data"]["setting"]["lockSendMsg"], 1);
    assert_eq!(r["data"]["gridInfoMap"]["1002"]["extraInfo"]["mentionAll"], 2);

    // 3b. get_group_info_v2 (multi gid CSV)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_info_v2",
        &cookie,
        r#"{"group_ids":"1001,1002"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["gridInfoMap"]["1001"]["name"], "Group 1001");
    assert_eq!(r["data"]["gridInfoMap"]["1002"]["name"], "Group 1002");

    // 4. get_extra_group_info
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_extra_group_info",
        &cookie,
        r#"{"grids":["1001","1002"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["gridInfoMap"]["1001"]["extraInfo"]["mentionAll"], 2);
    assert_eq!(r["data"]["gridInfoMap"]["1002"]["setting"]["joinAppr"], 1);

    let recorded = http_calls.lock().unwrap();
    assert!(recorded.iter().any(|c| c.method == "GET" && c.path == "/group/list"));
    assert!(recorded.iter().any(|c| c.method == "GET" && c.path == "/group/info"));
}

#[tokio::test]
async fn mobile_groups_socket_end_to_end() {
    let base_session = session_with_fake_socket_and_http(100, 1, None, &[]);
    let (fake_http, _http_calls) = spawn_fake_mobile_http(
        &base_session.zcid,
        |path: &str, query: &BTreeMap<String, String>, _post: &Value| match path {
            "/group/info" => {
                let gid = query.get("group_id").map(String::as_str).unwrap_or("");
                match gid {
                    "501" => (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "group": {
                                    "groupId": "501",
                                    "name": "Already Joined",
                                    "isMember": 1
                                }
                            }
                        }),
                    ),
                    "502" => (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "group": {
                                    "groupId": "502",
                                    "name": "Direct Gid Group"
                                }
                            }
                        }),
                    ),
                    _ => (
                        StatusCode::NOT_FOUND,
                        json!({"error_code": -1, "error_message": format!("unexpected gid {gid}")}),
                    ),
                }
            }
            other => (
                StatusCode::NOT_FOUND,
                json!({"error_code": -1, "error_message": format!("unexpected path {other}")}),
            ),
        },
    )
    .await;

    let replies = vec![
        // 5. get_group_members_info (394/1)
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": [{"userId": "201", "displayName": "Member A"}, {"userId": "202", "displayName": "Member B"}]
        })),
        // 6. get_group_link (904/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"link": "https://zalo.me/g/abc123", "enabled": 1}})),
        // 7a. get_group_link_info via link -> 901/3 -> 906/0
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"groupId": 500, "isMember": 0}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"groupId": "500", "name": "Public Group", "totalMembers": 12}})),
        // 7b. get_group_link_info already joined -> 901/3 returns directly without 906/0
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"groupId": 501, "isMember": 1, "name": "Already Joined"}})),
        // 7b2. get_group_link_info already joined via type="7" + item.ginfo -> 901/3 returns without 906/0
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "type": "7",
                "item": {
                    "gid": "503",
                    "ginfo": {"name": "Joined Type 7", "totalMembers": 7}
                }
            }
        })),
        // 7c. get_group_link_info direct gid -> 904/1 + HTTP /group/info (NO 906/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"link": "https://zalo.me/g/502", "enable": 1}})),
        // 8. get_group_blocked_members (1962/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"users": [{"userId": "301", "displayName": "Blocked"}], "hasMore": false}})),
        // 9. get_group_blocked_member (1962/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"users": [], "hasMore": false}})),
        // 10. get_pending_group_members (231/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"users": [{"userId": "302", "displayName": "Pending"}], "hasMore": true}})),
        // 11. get_group_invite_box_list (1963/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"invInfo": [{"groupId": "600", "name": "Invite 600"}], "hasMore": false}})),
        // 12. get_group_invite_box_info (906/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"groupId": "600", "name": "Invite 600 Detail"}})),
        // 13. get_related_friend_group (2000/0 x2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"suggestGroup": [10, 20]}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"suggestGroup": [30]}})),
        // 14. create_group (1757/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"groupId": "700"}})),
        // 15. change_group_name (1758/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 16. change_group_owner (1960/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 17. update_group_settings (1966/0 x2: blockName=true, lockSendMsg=false)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 18. add_user_to_group (238/5)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"errorMem": []}})),
        // 19. invite_members_v2 (238/5 with phones)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"errorMem": []}})),
        // 20. remove_user_from_group (228/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 21. remove_user_from_groups (228/0 x2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 22. add_group_deputy (235/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 23. remove_group_deputy (235/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 24. add_group_blocked_member (234/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 25. remove_group_blocked_member (234/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 26a. review_pending_member_request approve (226/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 26b. review_pending_member_request reject via payload (232/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 27. enable_group_link (902/1)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"link": "https://zalo.me/g/new"}})),
        // 28. disable_group_link (903/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 29a. join_group via link (901/3 -> 244/4)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"groupId": 800, "isMember": 0}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"joined": true}})),
        // 29b. join_group direct gid (244/4)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"joined": true}})),
        // 30. join_group_invite_box (244/4 x2)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"joined": true}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"joined": true}})),
        // 31. delete_group_invite_box (1964/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 32. leave_group (223/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 33. disperse_group (242/0)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
    ];

    let http_base = format!("http://{}", fake_http.addr);
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, Some(&http_base), &["group_api"]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // Subscribe to SSE before leave_group / disperse_group so we observe thread_removed events.
    let sse = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/events?account=100")
                .header(axum::http::header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse.status().as_u16(), 200);
    let mut sse_stream = sse.into_body().into_data_stream();
    let first_chunk = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8(first_chunk.to_vec()).unwrap().contains("retry: 2000"));

    // 5. get_group_members_info
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_members_info", &cookie, r#"{"member_ids":["201_0",202]}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["profiles"]["201"]["displayName"], "Member A");
    assert_eq!(r["data"]["members"].as_array().unwrap().len(), 2);

    // 6. get_group_link
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_link", &cookie, r#"{"group_id":"500"}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["link"], "https://zalo.me/g/abc123");

    // 7a. get_group_link_info via link
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_link_info", &cookie, r#"{"link":"https://zalo.me/g/abc123"}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["groupId"], "500");
    assert_eq!(r["data"]["name"], "Public Group");

    // 7b. get_group_link_info already joined
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_link_info", &cookie, r#"{"url":"https://zalo.me/g/joined"}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["isMember"], 1);

    // 7b2. get_group_link_info already joined via type="7" + item.ginfo (no 906/0)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_link_info", &cookie, r#"{"link":"https://zalo.me/g/joined7"}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["groupId"], "503");
    assert_eq!(r["data"]["name"], "Joined Type 7");
    assert_eq!(r["data"]["alreadyJoined"], true);

    // 7c. get_group_link_info direct group_id (904/1 + HTTP /group/info, no 906/0)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_link_info", &cookie, r#"{"group_id":502}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["name"], "Direct Gid Group");
    assert_eq!(r["data"]["link"], "https://zalo.me/g/502");
    assert_eq!(r["data"]["enable"], 1);

    // 8 & 9. get_group_blocked_members & get_group_blocked_member
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_blocked_members", &cookie, r#"{"group_id":"500","page":1,"last_id":9}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["blocked_members"][0]["userId"], "301");

    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_blocked_member", &cookie, r#"{"thread_id":"500"}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["total"], 0);

    // 10. get_pending_group_members
    let (c, _, r) = send(&app, "POST", "/api/svc/get_pending_group_members", &cookie, r#"{"group_id":"500","offset":5,"count":25}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["pending_members"][0]["userId"], "302");
    assert_eq!(r["data"]["hasMore"], true);

    // 11. get_group_invite_box_list
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_invite_box_list", &cookie, r#"{"page":2,"last_gid":123}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["invitations"][0]["groupId"], "600");

    // 12. get_group_invite_box_info
    let (c, _, r) = send(&app, "POST", "/api/svc/get_group_invite_box_info", &cookie, r#"{"group_id":"600"}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["name"], "Invite 600 Detail");

    // 13. get_related_friend_group
    let (c, _, r) = send(&app, "POST", "/api/svc/get_related_friend_group", &cookie, r#"{"user_ids":[201,202]}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["groupRelateds"]["201"], json!([10, 20]));
    assert_eq!(r["data"]["groupRelateds"]["202"], json!([30]));

    // 14. create_group
    let (c, _, r) = send(&app, "POST", "/api/svc/create_group", &cookie, r#"{"name":"Nhóm Mới","desc":"Mô tả","member_ids":["201","202"],"is_e2ee":true}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["groupId"], "700");

    // 15. change_group_name
    let (c, _, r) = send(&app, "POST", "/api/svc/change_group_name", &cookie, r#"{"group_id":"700","name":"Tên Đổi"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 16. change_group_owner
    let (c, _, r) = send(&app, "POST", "/api/svc/change_group_owner", &cookie, r#"{"group_id":"700","member_id":"201"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 17. update_group_settings
    let (c, _, r) = send(&app, "POST", "/api/svc/update_group_settings", &cookie, r#"{"group_id":"700","blockName":1,"lockSendMsg":false}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["updated"], json!({"blockName": 1, "lockSendMsg": 0}));

    // 18. add_user_to_group
    let (c, _, r) = send(&app, "POST", "/api/svc/add_user_to_group", &cookie, r#"{"group_id":"700","member_id":"201,202"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 19. invite_members_v2
    let (c, _, r) = send(&app, "POST", "/api/svc/invite_members_v2", &cookie, r#"{"groupId":"g700","members":["203"],"phones":["0901234567"]}"#).await;
    assert_eq!(c, 200, "{r}");

    // 20. remove_user_from_group
    let (c, _, r) = send(&app, "POST", "/api/svc/remove_user_from_group", &cookie, r#"{"group_id":"700","member_id":"203"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 21. remove_user_from_groups
    let (c, _, r) = send(&app, "POST", "/api/svc/remove_user_from_groups", &cookie, r#"{"groupIds":["700","701"],"memberId":"203"}"#).await;
    assert_eq!(c, 200, "{r}");
    assert!(r["data"]["results"]["700"].is_object());
    assert!(r["data"]["results"]["701"].is_object());

    // 22 & 23. add_group_deputy & remove_group_deputy
    let (c, _, r) = send(&app, "POST", "/api/svc/add_group_deputy", &cookie, r#"{"group_id":"700","member_id":"201"}"#).await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(&app, "POST", "/api/svc/remove_group_deputy", &cookie, r#"{"group_id":"700","member_id":"201"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 24 & 25. add_group_blocked_member & remove_group_blocked_member
    let (c, _, r) = send(&app, "POST", "/api/svc/add_group_blocked_member", &cookie, r#"{"group_id":"700","user_ids":"301"}"#).await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(&app, "POST", "/api/svc/remove_group_blocked_member", &cookie, r#"{"group_id":"700","user_ids":"301"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 26a & 26b. review_pending_member_request
    let (c, _, r) = send(&app, "POST", "/api/svc/review_pending_member_request", &cookie, r#"{"group_id":"700","member_ids":["401"],"is_approve":true}"#).await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(&app, "POST", "/api/svc/review_pending_member_request", &cookie, r#"{"groupId":"700","payload":{"members":[{"uid":"402"}],"isApprove":false}}"#).await;
    assert_eq!(c, 200, "{r}");

    // 27 & 28. enable_group_link & disable_group_link
    let (c, _, r) = send(&app, "POST", "/api/svc/enable_group_link", &cookie, r#"{"group_id":"700"}"#).await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(&app, "POST", "/api/svc/disable_group_link", &cookie, r#"{"group_id":"700"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 29a & 29b. join_group
    let (c, _, r) = send(&app, "POST", "/api/svc/join_group", &cookie, r#"{"link":"https://zalo.me/g/join1","answer":"Hi","join_src":2,"pool_type":1}"#).await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(&app, "POST", "/api/svc/join_group", &cookie, r#"{"group_id":"801"}"#).await;
    assert_eq!(c, 200, "{r}");

    // 30. join_group_invite_box
    let (c, _, r) = send(&app, "POST", "/api/svc/join_group_invite_box", &cookie, r#"{"group_ids":["802","803"]}"#).await;
    assert_eq!(c, 200, "{r}");

    // 31. delete_group_invite_box
    let (c, _, r) = send(&app, "POST", "/api/svc/delete_group_invite_box", &cookie, r#"{"group_id":"804","is_block":true}"#).await;
    assert_eq!(c, 200, "{r}");

    // 32. leave_group -> emits SSE thread_removed (reason: leave_group) & marks group left
    let (c, _, r) = send(&app, "POST", "/api/svc/leave_group", &cookie, r#"{"group_id":"900"}"#).await;
    assert_eq!(c, 200, "{r}");
    let (mut ev, mut ev_data) = next_sse_event(&mut sse_stream).await;
    for _ in 0..5 {
        if ev == "thread_removed" {
            break;
        }
        (ev, ev_data) = next_sse_event(&mut sse_stream).await;
    }
    assert_eq!(ev, "thread_removed");
    assert_eq!(ev_data["thread_type"], "group");
    assert_eq!(ev_data["thread_id"], "900");
    assert_eq!(ev_data["reason"], "leave_group");

    // 33. disperse_group -> emits SSE thread_removed (reason: disperse_group)
    let (c, _, r) = send(&app, "POST", "/api/svc/disperse_group", &cookie, r#"{"group_id":"901"}"#).await;
    assert_eq!(c, 200, "{r}");
    let (mut ev, mut ev_data) = next_sse_event(&mut sse_stream).await;
    for _ in 0..5 {
        if ev == "thread_removed" {
            break;
        }
        (ev, ev_data) = next_sse_event(&mut sse_stream).await;
    }
    assert_eq!(ev, "thread_removed");
    assert_eq!(ev_data["thread_type"], "group");
    assert_eq!(ev_data["thread_id"], "901");
    assert_eq!(ev_data["reason"], "disperse_group");

    // Logout cleanly and wait for mock peer to finish on EOF.
    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (CMD_BATCH_PROFILES, SUBCMD_BATCH_PROFILES, build_batch_profiles_socket_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, &[201, 202])),
        (CMD_GET_GROUP_LINK, SUBCMD_GET_GROUP_LINK, build_get_group_link_params(500)),
        (CMD_RESOLVE_GROUP_LINK, SUBCMD_RESOLVE_GROUP_LINK, build_resolve_group_link_params("https://zalo.me/g/abc123").unwrap()),
        (CMD_GROUP_INVITE_BOX_INFO, SUBCMD_GROUP_INVITE_BOX_INFO, build_group_invite_box_info_params(500)),
        (CMD_RESOLVE_GROUP_LINK, SUBCMD_RESOLVE_GROUP_LINK, build_resolve_group_link_params("https://zalo.me/g/joined").unwrap()),
        (CMD_RESOLVE_GROUP_LINK, SUBCMD_RESOLVE_GROUP_LINK, build_resolve_group_link_params("https://zalo.me/g/joined7").unwrap()),
        (CMD_GET_GROUP_LINK, SUBCMD_GET_GROUP_LINK, build_get_group_link_params(502)),
        (CMD_GROUP_FILTER_MEMBERS, SUBCMD_GROUP_FILTER_MEMBERS, build_group_blocked_members_params(500, 1, 9)),
        (CMD_GROUP_FILTER_MEMBERS, SUBCMD_GROUP_FILTER_MEMBERS, build_group_blocked_members_params(500, 0, 0)),
        (CMD_PENDING_GROUP_MEMBERS, SUBCMD_PENDING_GROUP_MEMBERS, build_pending_group_members_params(500, 5, 25)),
        (CMD_GROUP_INVITE_BOX_LIST, SUBCMD_GROUP_INVITE_BOX_LIST, build_group_invite_box_list_params(2, 123)),
        (CMD_GROUP_INVITE_BOX_INFO, SUBCMD_GROUP_INVITE_BOX_INFO, build_group_invite_box_info_params(600)),
        (CMD_RELATED_FRIEND_GROUP, SUBCMD_RELATED_FRIEND_GROUP, build_related_friend_group_params(201)),
        (CMD_RELATED_FRIEND_GROUP, SUBCMD_RELATED_FRIEND_GROUP, build_related_friend_group_params(202)),
        (CMD_CREATE_GROUP, SUBCMD_CREATE_GROUP, build_create_group_params("Nhóm Mới", Some("Mô tả"), &[201, 202], Some(true)).unwrap()),
        (CMD_CHANGE_GROUP_NAME, SUBCMD_CHANGE_GROUP_NAME, build_change_group_name_params(700, "Tên Đổi").unwrap()),
        (CMD_CHANGE_GROUP_OWNER, SUBCMD_CHANGE_GROUP_OWNER, build_change_group_owner_params(700, 201)),
        (CMD_UPDATE_GROUP_SETTING, SUBCMD_UPDATE_GROUP_SETTING, build_update_group_setting_params(700, 1, true)),
        (CMD_UPDATE_GROUP_SETTING, SUBCMD_UPDATE_GROUP_SETTING, build_update_group_setting_params(700, 10, false)),
        (CMD_ADD_USER_TO_GROUP, SUBCMD_ADD_USER_TO_GROUP, build_add_user_to_group_params(700, &[201, 202], &[]).unwrap()),
        (CMD_ADD_USER_TO_GROUP, SUBCMD_ADD_USER_TO_GROUP, build_add_user_to_group_params(700, &[203], &["0901234567".to_owned()]).unwrap()),
        (CMD_REMOVE_USER_FROM_GROUP, SUBCMD_REMOVE_USER_FROM_GROUP, build_remove_user_from_group_params(700, &[203])),
        (CMD_REMOVE_USER_FROM_GROUP, SUBCMD_REMOVE_USER_FROM_GROUP, build_remove_user_from_group_params(700, &[203])),
        (CMD_REMOVE_USER_FROM_GROUP, SUBCMD_REMOVE_USER_FROM_GROUP, build_remove_user_from_group_params(701, &[203])),
        (CMD_GROUP_DEPUTY, SUBCMD_GROUP_DEPUTY, build_group_deputy_params(700, true, &[201])),
        (CMD_GROUP_DEPUTY, SUBCMD_GROUP_DEPUTY, build_group_deputy_params(700, false, &[201])),
        (CMD_GROUP_BLOCKED_MEMBER, SUBCMD_GROUP_BLOCKED_MEMBER, build_group_blocked_member_params(700, true, &[301])),
        (CMD_GROUP_BLOCKED_MEMBER, SUBCMD_GROUP_BLOCKED_MEMBER, build_group_blocked_member_params(700, false, &[301])),
        (CMD_APPROVE_PENDING_MEMBER, SUBCMD_APPROVE_PENDING_MEMBER, build_review_pending_member_params(700, &[401], true)),
        (CMD_REJECT_PENDING_MEMBER, SUBCMD_REJECT_PENDING_MEMBER, build_review_pending_member_params(700, &[402], false)),
        (CMD_ENABLE_GROUP_LINK, SUBCMD_ENABLE_GROUP_LINK, build_enable_group_link_params(700)),
        (CMD_DISABLE_GROUP_LINK, SUBCMD_DISABLE_GROUP_LINK, build_disable_group_link_params(700)),
        (CMD_RESOLVE_GROUP_LINK, SUBCMD_RESOLVE_GROUP_LINK, build_resolve_group_link_params("https://zalo.me/g/join1").unwrap()),
        (CMD_JOIN_GROUP, SUBCMD_JOIN_GROUP, build_join_group_params(800, "Hi", 2, 1, "https://zalo.me/g/join1").unwrap()),
        (CMD_JOIN_GROUP, SUBCMD_JOIN_GROUP, build_join_group_params(801, "", 0, 0, "").unwrap()),
        (CMD_JOIN_GROUP, SUBCMD_JOIN_GROUP, build_join_group_params(802, "", 0, 0, "").unwrap()),
        (CMD_JOIN_GROUP, SUBCMD_JOIN_GROUP, build_join_group_params(803, "", 0, 0, "").unwrap()),
        (CMD_DELETE_GROUP_INVITE_BOX, SUBCMD_DELETE_GROUP_INVITE_BOX, build_delete_group_invite_box_params(804, true)),
        (CMD_LEAVE_GROUP, SUBCMD_LEAVE_GROUP, build_leave_group_params(900)),
        (CMD_DISPERSE_GROUP, SUBCMD_DISPERSE_GROUP, build_disperse_group_params(901)),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "socket mismatch at index {idx}"
        );
    }
}

#[tokio::test]
async fn mobile_groups_input_validation_errors() {
    let root = Fixture::new();
    let session = session_with_fake_socket_and_http(100, 1, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (action, payload) in [
        ("get_group_info_v2", json!({})),
        ("get_extra_group_info", json!({"group_ids": []})),
        ("get_group_members_info", json!({})),
        ("get_group_link", json!({})),
        ("get_group_link_info", json!({})),
        ("get_group_blocked_members", json!({"group_id": "10", "page": 300})),
        ("get_pending_group_members", json!({"group_id": "10", "count": 0})),
        ("get_group_invite_box_list", json!({"page": -1})),
        ("get_group_invite_box_info", json!({})),
        ("get_group_invite_box_info", json!({"group_id": "10", "offset": -1})),
        ("get_group_invite_box_info", json!({"group_id": "10", "count": 0})),
        ("get_related_friend_group", json!({})),
        ("create_group", json!({"member_ids": ["1"]})),
        ("change_group_name", json!({"group_id": "10"})),
        ("change_group_owner", json!({"group_id": "10", "member_id": "1,2"})),
        ("update_group_settings", json!({"group_id": "10"})),
        ("update_group_settings", json!({"group_id": "10", "banDuration": 60})),
        ("add_user_to_group", json!({"group_id": "10"})),
        ("invite_members_v2", json!({"group_id": "10"})),
        ("invite_user_to_groups", json!({"userId": "202"})),
        ("invite_user_to_groups", json!({"groupId": ["1001"]})),
        ("remove_user_from_group", json!({"group_id": "10"})),
        ("remove_user_from_groups", json!({"group_ids": ["10"]})),
        ("add_group_deputy", json!({"group_id": "10"})),
        ("remove_group_deputy", json!({"group_id": "10"})),
        ("add_group_blocked_member", json!({"group_id": "10"})),
        ("remove_group_blocked_member", json!({"group_id": "10"})),
        ("review_pending_member_request", json!({"group_id": "10", "members": ["1"]})),
        ("review_pending_member_request", json!({"group_id": "10", "is_approve": true})),
        ("enable_group_link", json!({})),
        ("disable_group_link", json!({})),
        ("join_group", json!({})),
        ("join_group_invite_box", json!({})),
        ("delete_group_invite_box", json!({})),
        ("leave_group", json!({})),
        ("disperse_group", json!({})),
    ] {
        let (c, _, body) = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(c, 400, "{action} with {payload}: {body}");
    }
}

#[tokio::test]
async fn mobile_group_invite_box_info_113_fallback() {
    let replies = vec![
        // Case 1: 906/0 returns 113 -> fallback 1963/0 finds gid 601
        FakeSocketReply::Json(json!({"error_code": 113, "error_message": "not in cache"})),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {"invInfo": [{"groupId": "601", "name": "Fallback Invite 601"}], "hasMore": false}
        })),
        // Case 2: 906/0 returns 113 -> fallback 1963/0 does not contain gid 602 -> 404
        FakeSocketReply::Json(json!({"error_code": 113, "error_message": "not in cache"})),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {"invInfo": [{"groupId": "601", "name": "Fallback Invite 601"}], "hasMore": false}
        })),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_invite_box_info",
        &cookie,
        r#"{"group_id":"601","offset":1,"count":20}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["groupId"], "601");
    assert_eq!(r["data"]["name"], "Fallback Invite 601");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_invite_box_info",
        &cookie,
        r#"{"group_id":"602"}"#,
    )
    .await;
    assert_eq!(c, 404, "{r}");
    assert_eq!(r["error"], "khong_co_loi_moi_nhom");

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (
            CMD_GROUP_INVITE_BOX_INFO,
            SUBCMD_GROUP_INVITE_BOX_INFO,
            build_group_invite_box_info_params_with_page(601, 1, 20),
        ),
        (
            CMD_GROUP_INVITE_BOX_LIST,
            SUBCMD_GROUP_INVITE_BOX_LIST,
            build_group_invite_box_list_params(0, 0),
        ),
        (
            CMD_GROUP_INVITE_BOX_INFO,
            SUBCMD_GROUP_INVITE_BOX_INFO,
            build_group_invite_box_info_params(602),
        ),
        (
            CMD_GROUP_INVITE_BOX_LIST,
            SUBCMD_GROUP_INVITE_BOX_LIST,
            build_group_invite_box_list_params(0, 0),
        ),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "socket mismatch at index {idx}"
        );
    }
}

#[tokio::test]
async fn mobile_groups_invite_user_to_groups_e2e() {
    let replies = vec![
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"errorMem": []}})),
        FakeSocketReply::Json(json!({"error_code": 0, "data": {"errorMem": []}})),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for bad_payload in [
        r#"{"userId":"202"}"#,
        r#"{"groupId":["g1001","1002"]}"#,
        r#"{"userId":"0","groupId":["1001"]}"#,
    ] {
        let (c, _, r) = send(
            &app,
            "POST",
            "/api/svc/invite_user_to_groups",
            &cookie,
            bad_payload,
        )
        .await;
        assert_eq!(c, 400, "invite_user_to_groups with {bad_payload}: {r}");
    }

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/invite_user_to_groups",
        &cookie,
        r#"{"userId":"202","groupId":["g1001","1002"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["user_id"], "202");
    assert!(r["data"]["results"]["1001"].is_object());
    assert!(r["data"]["results"]["1002"].is_object());

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected = [
        (
            CMD_ADD_USER_TO_GROUP,
            SUBCMD_ADD_USER_TO_GROUP,
            build_add_user_to_group_params(1001, &[202], &[]).unwrap(),
        ),
        (
            CMD_ADD_USER_TO_GROUP,
            SUBCMD_ADD_USER_TO_GROUP,
            build_add_user_to_group_params(1002, &[202], &[]).unwrap(),
        ),
    ];
    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "socket mismatch at index {idx}"
        );
    }
}

#[tokio::test]
async fn mobile_get_group_info_normalizes_setting_grid_map_and_ids() {
    use crate::mobile::id_map::{IdKind, IdMapStore};

    let base_session = session_with_fake_socket_and_http(100, 1, None, &[]);
    let (fake_http, _http_calls) = spawn_fake_mobile_http(
        &base_session.zcid,
        |path: &str, query: &BTreeMap<String, String>, _post: &Value| match path {
            "/group/info" => {
                let gid = query.get("group_id").map(String::as_str).unwrap_or("");
                match gid {
                    "1002" => (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "group": {
                                    "groupId": "1002",
                                    "name": "Nhom Normalized",
                                    "creatorId": 201,
                                    "admins": [{"id": "201"}, 202],
                                    "currentMems": [{"uid": "201"}, {"userId": 202}, {"id": "203"}],
                                    "pendingApprove": {"uids": ["203"]},
                                    "isE2ee": 1,
                                    "setting": "{\"lockSendMsg\":1,\"lockSetNickname\":1}",
                                    "extraInfo": "{\"mentionAll\":2}",
                                    "totalMembers": 3
                                }
                            }
                        }),
                    ),
                    "1003" => (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "group": {
                                    "groupId": "1003",
                                    "name": "Group 1003",
                                    "admins": [{"id": "301"}],
                                    "members": ["301", 302],
                                    "setting": "{\"blockName\":1}"
                                }
                            }
                        }),
                    ),
                    _ => (
                        StatusCode::NOT_FOUND,
                        json!({"error_code": -1, "error_message": format!("unexpected gid {gid}")}),
                    ),
                }
            }
            other => (
                StatusCode::NOT_FOUND,
                json!({"error_code": -1, "error_message": format!("unexpected path {other}")}),
            ),
        },
    )
    .await;

    let http_base = format!("http://{}", fake_http.addr);
    let mut session = session_with_fake_socket_and_http(100, 1, Some(&http_base), &["group_api"]);
    session.socket_servers.clear();
    let root = Fixture::new();
    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(
            IdKind::Group,
            "8156436988918976359",
            "1002",
            None,
            1_700_000_000.0,
        )
        .unwrap();
    for (pc_uid, mob_uid) in [
        ("8000000000000000201", "201"),
        ("8000000000000000202", "202"),
        ("8000000000000000203", "203"),
    ] {
        id_map
            .upsert_manual(IdKind::User, pc_uid, mob_uid, None, 1_700_000_000.0)
            .unwrap();
    }
    drop(id_map);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. thread_id with PC->Mobile mapping -> canonicalized + parsed setting + gridInfoMap
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_info",
        &cookie,
        r#"{"thread_id":"8156436988918976359"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["id"], "8156436988918976359");
    assert_eq!(r["data"]["groupId"], "8156436988918976359");
    assert_eq!(r["data"]["name"], "Nhom Normalized");
    assert_eq!(r["data"]["isE2ee"], true);
    assert_eq!(r["data"]["setting"]["lockSendMsg"], 1);
    assert_eq!(r["data"]["setting"]["lockSetNickname"], 1);
    assert_eq!(r["data"]["extraInfo"]["mentionAll"], 2);
    assert_eq!(r["data"]["creatorId"], "8000000000000000201");
    assert_eq!(
        r["data"]["adminIds"],
        json!(["8000000000000000201", "8000000000000000202"])
    );
    assert_eq!(
        r["data"]["memberIds"],
        json!([
            "8000000000000000201",
            "8000000000000000202",
            "8000000000000000203"
        ])
    );
    assert_eq!(
        r["data"]["pendingApprove"]["uids"],
        json!(["8000000000000000203"])
    );
    assert_eq!(
        r["data"]["gridInfoMap"]["8156436988918976359"]["name"],
        "Nhom Normalized"
    );
    assert_eq!(
        r["data"]["gridInfoMap"]["8156436988918976359"]["adminIds"],
        json!(["8000000000000000201", "8000000000000000202"])
    );

    // 2. groupId alias with PC->Mobile mapping
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_info",
        &cookie,
        r#"{"groupId":"8156436988918976359"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["groupId"], "8156436988918976359");
    assert_eq!(
        r["data"]["gridInfoMap"]["8156436988918976359"]["memberIds"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // 3. Unmapped mobile groupId -> keeps mobile IDs while normalizing admins/members/setting
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_info",
        &cookie,
        r#"{"groupId":"1003"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["id"], "1003");
    assert_eq!(r["data"]["adminIds"], json!(["301"]));
    assert_eq!(r["data"]["memberIds"], json!(["301", "302"]));
    assert_eq!(r["data"]["setting"]["blockName"], 1);
    assert_eq!(r["data"]["gridInfoMap"]["1003"]["name"], "Group 1003");
}

#[tokio::test]
async fn mobile_group_management_permission_errors_and_leave_v2() {
    let replies = vec![
        // 1-7. Server permission errors across 7 group management actions
        FakeSocketReply::Json(json!({"error_code": 17013, "error_message": "permission denied"})),
        FakeSocketReply::Json(json!({"error_code": 18002, "error_message": "not owner"})),
        FakeSocketReply::Json(json!({"error_code": 17013, "error_message": "permission denied"})),
        FakeSocketReply::Json(json!({"error_code": 18002, "error_message": "permission denied"})),
        FakeSocketReply::Json(json!({"error_code": 17013, "error_message": "permission denied"})),
        FakeSocketReply::Json(json!({"error_code": 18002, "error_message": "not owner"})),
        FakeSocketReply::Json(json!({"error_code": 17013, "error_message": "permission denied"})),
        // 8. update_group_settings with lockSetNickname: true (1966/0, setting_id=9)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 9. update_group_settings with both nickname and lockSetNickname (deduped to 1 call)
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
        // 10. leave_group v2 (239/1) with silent + prevent_add + new_owner_id
        FakeSocketReply::Json(json!({"error_code": 0, "data": {}})),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let sse = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/events?account=100")
                .header(axum::http::header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse.status().as_u16(), 200);
    let mut sse_stream = sse.into_body().into_data_stream();
    let first_chunk = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8(first_chunk.to_vec()).unwrap().contains("retry: 2000"));

    for (action, payload, expected_code) in [
        ("add_group_deputy", json!({"group_id": "700", "member_id": "201"}), 17013),
        ("remove_group_deputy", json!({"group_id": "700", "member_id": "201"}), 18002),
        ("change_group_owner", json!({"group_id": "700", "member_id": "201"}), 17013),
        ("remove_user_from_group", json!({"group_id": "700", "member_id": "201"}), 18002),
        ("update_group_settings", json!({"group_id": "700", "blockName": true}), 17013),
        ("disperse_group", json!({"group_id": "700"}), 18002),
        (
            "review_pending_member_request",
            json!({"group_id": "700", "member_ids": ["401"], "is_approve": true}),
            17013,
        ),
    ] {
        let (c, _, r) = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(c, 502, "{action}: {r}");
        assert_eq!(r["code"], expected_code, "{action}: {r}");
    }

    // Negative new_owner_id must be rejected at input validation (no socket call)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/leave_group",
        &cookie,
        r#"{"group_id":"902","new_owner_id":-1}"#,
    )
    .await;
    assert_eq!(c, 400, "{r}");

    // Session must NOT have been marked expired by 17013/18002 permission errors
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_group_settings",
        &cookie,
        r#"{"group_id":"700","lockSetNickname":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["updated"], json!({"lockSetNickname": 1}));

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_group_settings",
        &cookie,
        r#"{"group_id":"700","nickname":false,"lockSetNickname":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["updated"], json!({"nickname": 0}));

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/leave_group",
        &cookie,
        r#"{"group_id":"902","silent":true,"prevent_add":true,"new_owner_id":"201"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    let (mut ev, mut ev_data) = next_sse_event(&mut sse_stream).await;
    for _ in 0..5 {
        if ev == "thread_removed" {
            break;
        }
        (ev, ev_data) = next_sse_event(&mut sse_stream).await;
    }
    assert_eq!(ev, "thread_removed");
    assert_eq!(ev_data["thread_type"], "group");
    assert_eq!(ev_data["thread_id"], "902");
    assert_eq!(ev_data["reason"], "leave_group");

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (CMD_GROUP_DEPUTY, SUBCMD_GROUP_DEPUTY, build_group_deputy_params(700, true, &[201])),
        (CMD_GROUP_DEPUTY, SUBCMD_GROUP_DEPUTY, build_group_deputy_params(700, false, &[201])),
        (CMD_CHANGE_GROUP_OWNER, SUBCMD_CHANGE_GROUP_OWNER, build_change_group_owner_params(700, 201)),
        (CMD_REMOVE_USER_FROM_GROUP, SUBCMD_REMOVE_USER_FROM_GROUP, build_remove_user_from_group_params(700, &[201])),
        (CMD_UPDATE_GROUP_SETTING, SUBCMD_UPDATE_GROUP_SETTING, build_update_group_setting_params(700, 1, true)),
        (CMD_DISPERSE_GROUP, SUBCMD_DISPERSE_GROUP, build_disperse_group_params(700)),
        (CMD_APPROVE_PENDING_MEMBER, SUBCMD_APPROVE_PENDING_MEMBER, build_review_pending_member_params(700, &[401], true)),
        (CMD_UPDATE_GROUP_SETTING, SUBCMD_UPDATE_GROUP_SETTING, build_update_group_setting_params(700, 9, true)),
        (CMD_UPDATE_GROUP_SETTING, SUBCMD_UPDATE_GROUP_SETTING, build_update_group_setting_params(700, 9, false)),
        (CMD_LEAVE_GROUP_V2, SUBCMD_LEAVE_GROUP_V2, build_leave_group_v2_params(902, 201, true, true).unwrap()),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "socket mismatch at index {idx}"
        );
    }
}

#[tokio::test]
async fn mobile_group_apk_list_keys_default_pending_and_members_canonicalize() {
    use crate::mobile::id_map::{IdKind, IdMapStore};

    let replies = vec![
        // 1. get_pending_group_members (231/1) with APK keys lstRequestUser + loadMore
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "lstRequestUser": [{"uid": "203", "dpn": "Xin Vao", "avt": "https://a"}],
                "loadMore": 1
            }
        })),
        // 1b. get_pending_group_members (231/1) with PC cursor last_uid translated to mobile uid 203
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "lstRequestUser": [],
                "loadMore": 0
            }
        })),
        // 2. get_group_blocked_members (1962/0) with APK key blockMembers
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "blockMembers": [{"uid": "202", "dpn": "Bi Chan"}],
                "hasMore": false
            }
        })),
        // 3. get_group_invite_box_list (1963/0) with APK keys invites + isHasMore + owner_id
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "invites": [{"groupId": "1002", "name": "Moi Vao", "owner_id": 201}],
                "isHasMore": 1
            }
        })),
        // 4. get_group_members_info (394/1) with profiles map
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {
                "profiles": {
                    "201": {"uid": "201", "dpn": "Thanh Vien 201"}
                }
            }
        })),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(
            IdKind::Group,
            "8156436988918976359",
            "1002",
            None,
            1_700_000_000.0,
        )
        .unwrap();
    for (pc_uid, mob_uid) in [
        ("8000000000000000201", "201"),
        ("8000000000000000202", "202"),
        ("8000000000000000203", "203"),
    ] {
        id_map
            .upsert_manual(IdKind::User, pc_uid, mob_uid, None, 1_700_000_000.0)
            .unwrap();
    }
    drop(id_map);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_pending_group_members default (no count/last_uid) -> sends (1002, 0, 0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_pending_group_members",
        &cookie,
        r#"{"group_id":"8156436988918976359"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["pending_members"][0]["userId"], "8000000000000000203");
    assert_eq!(r["data"]["pending_members"][0]["displayName"], "Xin Vao");
    assert_eq!(r["data"]["hasMore"], true);

    // 1b. get_pending_group_members with PC cursor last_uid -> translates 8000000000000000203 to 203
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_pending_group_members",
        &cookie,
        r#"{"group_id":"8156436988918976359","page":1,"last_uid":"8000000000000000203"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["hasMore"], false);

    // 2. get_group_blocked_members with APK blockMembers
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_blocked_members",
        &cookie,
        r#"{"group_id":"8156436988918976359"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["blocked_members"][0]["userId"], "8000000000000000202");
    assert_eq!(r["data"]["blocked_members"][0]["displayName"], "Bi Chan");

    // 3. get_group_invite_box_list with APK invites + isHasMore + owner_id
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_invite_box_list",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["invitations"][0]["groupId"], "1002");
    assert_eq!(r["data"]["invitations"][0]["creatorId"], "201");
    assert_eq!(r["data"]["hasMore"], true);

    // 4. get_group_members_info canonicalizes profiles keys & members[*].userId
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_members_info",
        &cookie,
        r#"{"member_ids":["8000000000000000201"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(
        r["data"]["profiles"]["8000000000000000201"]["displayName"],
        "Thanh Vien 201"
    );
    assert_eq!(r["data"]["members"][0]["userId"], "8000000000000000201");

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (
            CMD_PENDING_GROUP_MEMBERS,
            SUBCMD_PENDING_GROUP_MEMBERS,
            build_pending_group_members_params(1002, 0, 0),
        ),
        (
            CMD_PENDING_GROUP_MEMBERS,
            SUBCMD_PENDING_GROUP_MEMBERS,
            build_pending_group_members_params(1002, 1, 203),
        ),
        (
            CMD_GROUP_FILTER_MEMBERS,
            SUBCMD_GROUP_FILTER_MEMBERS,
            build_group_blocked_members_params(1002, 0, 0),
        ),
        (
            CMD_GROUP_INVITE_BOX_LIST,
            SUBCMD_GROUP_INVITE_BOX_LIST,
            build_group_invite_box_list_params(0, 0),
        ),
        (
            CMD_BATCH_PROFILES,
            SUBCMD_BATCH_PROFILES,
            build_batch_profiles_socket_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, &[201]),
        ),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "socket mismatch at index {idx}"
        );
    }
}

#[tokio::test]
async fn mobile_groups_info_routes_failover_to_second_group_api_host() {
    let base_session = session_with_fake_socket_and_http(100, 1, None, &[]);
    let (fake1, calls1) = spawn_fake_mobile_http(
        &base_session.zcid,
        |path: &str, _query: &BTreeMap<String, String>, _post: &Value| match path {
            "/group/info" => (StatusCode::BAD_GATEWAY, json!({ "error_code": -1 })),
            other => (
                StatusCode::NOT_FOUND,
                json!({"error_code": -1, "error_message": format!("unexpected path {other}")}),
            ),
        },
    )
    .await;
    let (fake2, calls2) = spawn_fake_mobile_http(
        &base_session.zcid,
        |path: &str, query: &BTreeMap<String, String>, _post: &Value| match path {
            "/group/info" => {
                assert!(query.contains_key("sig"), "missing sig on fake2 /group/info");
                let gid = query.get("group_id").map(String::as_str).unwrap_or("");
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "group": {
                                "groupId": gid,
                                "name": format!("Group {gid}"),
                                "totalMembers": 8,
                                "isE2ee": 0,
                                "setting": "{\"lockSendMsg\":1,\"joinAppr\":1}",
                                "extraInfo": "{\"mentionAll\":2}"
                            }
                        }
                    }),
                )
            }
            other => (
                StatusCode::NOT_FOUND,
                json!({"error_code": -1, "error_message": format!("unexpected path {other}")}),
            ),
        },
    )
    .await;

    let base1 = format!("http://{}", fake1.addr);
    let base2 = format!("http://{}", fake2.addr);
    let mut session = base_session;
    session.socket_servers.clear();
    session.group_api_host = base1.clone();
    session.service_hosts.insert("group_api".into(), base1.clone());
    session
        .service_host_lists
        .insert("group_api".into(), vec![base1, base2]);

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let assert_info_failover_calls = |label: &str| {
        let c1 = calls1.lock().unwrap();
        assert_eq!(c1.len(), 1, "{label}: expected 1 call on fake1");
        assert_eq!(c1[0].path, "/group/info");
        assert_eq!(
            c1[0].query.get("group_id").map(String::as_str),
            Some("1002")
        );

        let c2 = calls2.lock().unwrap();
        assert_eq!(c2.len(), 1, "{label}: expected 1 call on fake2");
        assert_eq!(c2[0].path, "/group/info");
        assert_eq!(
            c2[0].query.get("group_id").map(String::as_str),
            Some("1002")
        );
    };

    // 1. get_group_info_v2
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_info_v2",
        &cookie,
        r#"{"group_id":"1002"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["name"], "Group 1002");
    assert_eq!(r["data"]["gridInfoMap"]["1002"]["name"], "Group 1002");
    assert_info_failover_calls("get_group_info_v2");

    calls1.lock().unwrap().clear();
    calls2.lock().unwrap().clear();

    // 2. get_extra_group_info
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_extra_group_info",
        &cookie,
        r#"{"group_ids":["1002"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["gridInfoMap"]["1002"]["name"], "Group 1002");
    assert_eq!(r["data"]["groups"][0]["name"], "Group 1002");
    assert_info_failover_calls("get_extra_group_info");
}

#[tokio::test]
async fn mobile_groups_blocked_member_payload_and_invite_member_types() {
    let replies = vec![
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {"users": [], "hasMore": false}
        })),
        FakeSocketReply::Json(json!({
            "error_code": 0,
            "data": {"errorMem": []}
        })),
    ];

    let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_blocked_member",
        &cookie,
        r#"{"groupId":"700","payload":{"page":2,"lastId":99}}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/invite_members_v2",
        &cookie,
        r#"{"groupId":"700","members":["201","202"],"memberTypes":[0,3]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
        .await
        .unwrap()
        .unwrap();

    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (
            CMD_GROUP_FILTER_MEMBERS,
            SUBCMD_GROUP_FILTER_MEMBERS,
            build_group_blocked_members_params(700, 2, 99),
        ),
        (
            CMD_ADD_USER_TO_GROUP,
            SUBCMD_ADD_USER_TO_GROUP,
            build_add_user_to_group_params_with_types(700, &[201, 202], &[0, 3], &[]).unwrap(),
        ),
    ];

    let got = fake_sock.recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, (g, (e_cmd, e_sub, e_body))) in got.iter().zip(expected.iter()).enumerate() {
        assert_eq!(
            (g.cmd, g.sub_cmd, g.body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "socket mismatch at index {idx}"
        );
    }
}
