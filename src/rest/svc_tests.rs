use super::*;
use super::media_tests::upload_request;
use super::{tests::{send,login_ok},send_tests::setup};
use crate::{storage::write_private_atomic,store::Store,test_support::{FakeZalo,Fixture},zalo::{crypto,http::ZaloEndpoints,ws}};

#[tokio::test]
async fn catalog_auth_unknown_deferred_validation_and_wire_methods(){
    let (app,_root,_fake,state,cookie)=setup().await;
    assert_eq!(send(&app,"POST","/api/svc/mark_seen","","{}").await.2,json!({"error":"chua_dang_nhap_app"}));
    assert_eq!(send(&app,"POST","/api/svc/fake-unknown",&cookie,"{}").await.0,404);
    for action in ["undo_message","delete_message","add_reaction","send_typing_event","quote_message","forward_message"] {
        assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,"{}").await.0,400,"{action}");
    }
    assert!(state.calls.lock().unwrap().is_empty());
    let all:Vec<_>=include_str!("svc_actions.txt").split_whitespace().collect();assert_eq!(all.len(),329);
    for (action,input,path) in [("get_auto_delete_chat",json!({}),"/api/conv/autodelete/getConvers")]{
        // Máy chủ giả (send_tests::fake) tự trả getConvers mà KHÔNG ghi vào calls — vì mọi lượt gửi giờ tra ttl «tin tự xoá» của hội thoại
        // qua đường này. Kiểm bằng kết quả: lấy đúng dữ liệu máy giả trả cho `path` ({"convers":[]}).
        let _=path;let result=send(&app,"POST",&format!("/api/svc/{action}"),&cookie,input.to_string()).await;
        assert_eq!(result.0,200);assert_eq!(result.2["data"]["convers"],json!([]),"{}",result.2);
    }
    for kind in ["user","group"] {
        for (action,input,suffix) in [
            ("send_typing_event",json!({}),"typing"),
            ("undo_message",json!({"msg_id":"fake-mid","cli_msg_id":"123"}),if kind=="group"{"undomsg"}else{"undo"}),
            ("delete_message",json!({"msg_id":"fake-mid","cli_msg_id":"123","owner_id":"fake-sender"}),if kind=="group"{"deletemsg"}else{"delete"}),
            ("add_reaction",json!({"msg_id":"fake-mid","cli_msg_id":"123","icon":"heart"}),"reaction"),
            ("quote_message",json!({"msg_id":"fake-mid","text":"fake-reply","qmsg_owner":"fake-sender","qmsg_cli_id":"123","ttl":86400000}),"quote"),
            ("mark_seen",json!({"msg_ids":"123,456"}),"seen"),
        ]{
            let mut input=input;input["type"]=json!(kind);input["thread_id"]=json!("g-raw-id");
            let result=send(&app,"POST",&format!("/api/svc/{action}"),&cookie,input.to_string()).await;
            assert_eq!(result.0,200,"{action}");assert_eq!(result.2["ok"],true);assert_eq!(result.2["action"],action);
            if action == "quote_message" {
                let expected_len = if kind == "group" { 6 } else { 4 };
                assert_eq!(result.2.as_object().unwrap().len(), expected_len, "{kind}: {}", result.2);
                assert_eq!(result.2["ttl_ap_dung_ms"], 0);
                if kind == "group" {
                    assert_eq!(result.2["ttl_canh_bao"]["ly_do"], "nhom");
                    assert_eq!(result.2["ttl_canh_bao"]["xin_ms"], 86_400_000);
                    assert_eq!(result.2["ttl_canh_bao"]["ap_dung_ms"], 0);
                    assert!(result.2["warning"].as_str().is_some_and(|w| !w.is_empty()));
                }
            } else {
                assert_eq!(result.2.as_object().unwrap().len(),3);
            }
            let calls=state.calls.lock().unwrap();let (method,path,body)=calls.last().unwrap();assert_eq!(method,"POST");assert_eq!(path,&format!("/api/{}/{suffix}",if kind=="group"{"group"}else{"message"}));
            if action=="undo_message"{assert!(body["clientId"].is_u64());assert_eq!(body["cliMsgIdUndo"],123);assert_eq!(body.get("imei").is_some(),kind=="group");}
            if action=="delete_message"{assert_eq!(body["msgs"][0],json!({"cliMsgId":"123","globalMsgId":"fake-mid","ownerId":"fake-sender","destId":"g-raw-id"}));}
            if action=="add_reaction"{let info:Value=serde_json::from_str(body["react_list"][0]["message"].as_str().unwrap()).unwrap();assert_eq!(info["rIcon"],"/-heart");assert_eq!(info["rMsg"][0]["cMsgID"],123);assert_eq!(body["react_list"][0]["clientId"],123);}
            if action=="mark_seen"{assert_eq!(body["msg_ids"],json!([123,456]));assert_eq!(body[if kind=="group"{"grid"}else{"senderId"}],"g-raw-id");}
        }
        let result=send(&app,"POST","/api/svc/forward_message",&cookie,json!({"type":kind,"dest_thread_ids":["fake-a","fake-b"],"message":"fake-forward","ttl":900}).to_string()).await;
        assert_eq!(result.0,200);assert!(result.2["data"]["results"].is_array());
        let calls=state.calls.lock().unwrap();let (_,path,body)=calls.last().unwrap();assert!(path.ends_with("/mforward"));assert_eq!(body["totalIds"],2);assert_eq!(body["msgType"],"1");assert_eq!(body[if kind=="group"{"grids"}else{"toIds"}][0]["ttl"],900);
    }
}

/// ĐỐI CHIẾU CẤP TRƯỜNG với Python THẬT cho các dịch vụ nhắn tin cốt lõi (thu hồi, xoá, trích dẫn, thả cảm xúc, chuyển tiếp, đã xem).
/// Vector sinh bằng `tools/sinh_svc_core_vectors.py` (chặn mã hoá của bản Python trong tham-khao-py/ và ghi tham số thật). Trường ngẫu nhiên
/// (clientId, cliMsgId cấp ngoài) được thay bằng «<ngau nhien>»; chuỗi JSON lồng nhau so theo GIÁ TRỊ đã phân tích.
#[tokio::test]
async fn core_messaging_services_send_exactly_what_python_sends(){
    fn parsed(v:&Value,top:bool)->Value{
        match v {
            Value::Object(m)=>Value::Object(m.iter().map(|(k,x)|(k.clone(),if k=="clientId"||k=="imei"||(top&&k=="cliMsgId"){json!("<ngau nhien>")}else{parsed(x,false)})).collect()),
            Value::Array(a)=>Value::Array(a.iter().map(|x|parsed(x,false)).collect()),
            Value::String(s)=>match serde_json::from_str::<Value>(s){Ok(j) if j.is_object()||j.is_array()=>parsed(&j,false),_=>v.clone()},
            _=>v.clone(),
        }
    }
    let vectors:Vec<Value>=serde_json::from_str(include_str!("../../tests/contract/svc-core-vectors.json")).unwrap();
    assert!(vectors.len()>=12);
    let (app,_root,_fake,state,cookie)=setup().await;
    for case in vectors {
        let action=case["action"].as_str().unwrap();let want=&case["captured"][0];
        let before=state.calls.lock().unwrap().len();
        let result=send(&app,"POST",&format!("/api/svc/{action}"),&cookie,case["input"].to_string()).await;
        assert_eq!(result.0,200,"{action} {}: {}",case["kind"],result.2);
        let calls=state.calls.lock().unwrap();assert!(calls.len()>before,"{action}: không có lời gọi tới Zalo");
        let (method,path,body)=calls.last().unwrap();
        assert_eq!((method.as_str(),path.as_str()),(want["method"].as_str().unwrap(),want["path"].as_str().unwrap()),"{action} {}",case["kind"]);
        assert_eq!(parsed(body,true),parsed(&want["params"],true),"{action} {} lệch Python\n  Rust : {body}\n  Python: {}",case["kind"],want["params"]);
    }
}

#[path = "svc_oracle_tests.rs"]
mod oracle;
#[path = "svc_transport_tests.rs"]
mod transport;
#[path = "svc_native_tests.rs"]
mod native_tests;
#[path = "svc_multistep_tests.rs"]
mod multistep_tests;
#[path = "svc_cloud_contract_tests.rs"]
mod cloud_contract_tests;
#[tokio::test]
async fn recall_delete_local_rows_and_seen_v2_use_original_message(){
    let (app,root,_fake,state,cookie)=setup().await;
    let sent=send(&app,"POST","/api/thread/fake-peer/send",&cookie,r#"{"message":"fake-original"}"#).await.2;
    let body=json!({"thread_id":"fake-peer","msg_id":sent["data"]["msgId"],"cli_msg_id":sent["message"]["client_id"]});
    assert_eq!(send(&app,"POST","/api/svc/undo_message",&cookie,body.to_string()).await.0,200);
    let history=send(&app,"GET","/api/thread/fake-peer/history",&cookie,"").await.2;assert_eq!(history["messages"][0]["recalled"],true);
    assert_eq!(send(&app,"POST","/api/svc/delete_message",&cookie,body.to_string()).await.0,200);
    assert_eq!(send(&app,"GET","/api/thread/fake-peer/history",&cookie,"").await.2["messages"],json!([]));
    let store=Store::open(&root.0,"fake-own").unwrap();store.record("user","fake-peer",&json!({"id":"12345","sender_id":"fake-peer","time":1700000000,"direction":"in","is_self":false,
        "raw":{"msgId":"12345","cliMsgId":"777","uidFrom":"fake-peer","idTo":"fake-own","msgType":"webchat","ts":1700000000000i64}})).unwrap();
    assert_eq!(send(&app,"POST","/api/svc/mark_seen",&cookie,r#"{"thread_id":"fake-peer","msg_ids":["12345"]}"#).await.0,200);
    let calls=state.calls.lock().unwrap();let (_,path,body)=calls.last().unwrap();assert_eq!(path,"/api/message/seenv2");
    let infos:Value=serde_json::from_str(body["msgInfos"].as_str().unwrap()).unwrap();assert_eq!(infos["senderId"],"fake-peer");assert_eq!(infos["data"][0]["cmi"],"777");assert_eq!(infos["data"][0]["di"],"0");assert_eq!(infos["data"][0]["mt"],"webchat");
    drop(calls);
    assert_eq!(send(&app,"POST","/api/thread/fake-peer/seen","","{}").await.0,401);
    let seen_res=send(&app,"POST","/api/thread/fake-peer/seen",&cookie,r#"{"type":"user","msg_ids":["12345"]}"#).await;
    assert_eq!(seen_res.0,200);
    assert_eq!(seen_res.2["ok"],true);
    let calls=state.calls.lock().unwrap();let (_,path,body)=calls.last().unwrap();assert_eq!(path,"/api/message/seenv2");
    let infos:Value=serde_json::from_str(body["msgInfos"].as_str().unwrap()).unwrap();assert_eq!(infos["senderId"],"fake-peer");assert_eq!(infos["data"][0]["cmi"],"777");
    drop(calls);
    let seen_grp=send(&app,"POST","/api/thread/fake-group/seen",&cookie,r#"{"type":"group","msg_ids":["12345"]}"#).await;
    assert_eq!(seen_grp.0,200);
    assert_eq!(seen_grp.2["ok"],true);
    let calls=state.calls.lock().unwrap();let (_,path,body)=calls.last().unwrap();assert_eq!(path,"/api/group/seen");
    assert_eq!(body["grid"],"fake-group");
    assert_eq!(body["msg_ids"],json!([12345]));
}
#[tokio::test]
async fn service_map_reaction_ssrf_is_blocked_before_network_and_logout_keeps_app_cookie(){
    let fake=FakeZalo::spawn(Router::new().fallback(||async {panic!("unexpected upstream");#[allow(unreachable_code)] Json(json!({}))})).await;
    let root=Fixture::new();write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&json!({"zpw_sek":"fake-cookie","uid":"fake-own","client":"pc","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","service_map":{"reaction":["https://evil.invalid/"]}})).unwrap()).unwrap();
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(fake.addr));let cookie=login_ok(&app).await;
    let result=send(&app,"POST","/api/svc/add_reaction",&cookie,r#"{"thread_id":"fake-peer","msg_id":"1","cli_msg_id":"2","icon":"like"}"#).await;
    assert_eq!((result.0,result.2),(502,json!({"error":"url_zalo_bi_chan"})));
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
    assert_eq!(send(&app,"POST","/api/svc/mark_seen",&cookie,"{}").await.2,json!({"error":"chua_dang_nhap"}));
    assert_eq!(send(&app,"GET","/api/app/status",&cookie,"").await.2["logged_in"],true);
}

#[tokio::test]
async fn get_list_pin_topics_returns_empty_200_on_zalo_business_errors_but_keeps_502_on_auth_and_http() {
    const TEST_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
    let (app, _root, _fake, state, cookie) = setup().await;
    for (status, payload) in [
        (200, json!({"error_code": 0, "data": crate::zalo::crypto::session_encrypt(TEST_KEY, &json!({"error_code": 265})).unwrap()})),
        (200, json!({"error_code": 0, "data": crate::zalo::crypto::session_encrypt(TEST_KEY, &json!({"error_code": 227})).unwrap()})),
        (200, json!({"error_code": 114, "data": ""})),
    ] {
        *state.reply.lock().unwrap() = Some((status, payload));
        let res = send(&app, "POST", "/api/svc/get_list_pin_topics", &cookie, r#"{"confirm":true,"groupId":"7207174697869896661"}"#).await;
        assert_eq!(res.0, 200, "unexpected status: {}", res.2);
        assert_eq!(res.2["ok"], true);
        assert_eq!(res.2["data"], json!({"items": []}));
    }
    for (status, payload) in [
        (200, json!({"error_code": 0, "data": crate::zalo::crypto::session_encrypt(TEST_KEY, &json!({"error_code": 600})).unwrap()})),
        (503, json!({})),
    ] {
        *state.reply.lock().unwrap() = Some((status, payload));
        let res = send(&app, "POST", "/api/svc/get_list_pin_topics", &cookie, r#"{"confirm":true,"groupId":"7207174697869896661"}"#).await;
        assert_eq!(res.0, 502, "auth/http errors must stay 502: {}", res.2);
    }
}

/// Board pin/unpin must use the endpoint and wire payload recorded in svc_catalog.json.
#[tokio::test]
async fn pin_unpin_board_topic_send_exact_catalog_cases_on_mock_code_0() {
    let (app, _root, _fake, state, cookie) = setup().await;
    for (action, input, path, body) in [
        (
            "pin_board_topic",
            r#"{"groupId":"g123","topicId":"456","type":3}"#,
            "/api/board/pinv2",
            json!({"grid": "123", "topicId": "456", "type": 3}),
        ),
        (
            "unpin_board_topic",
            r#"{"groupId":"g123","topic":{"topicId":"456","topicType":3},"boardVersion":0}"#,
            "/api/board/unpinv2",
            json!({"grid": "123", "topic": {"topicId": "456", "topicType": 3}, "boardVersion": 0, "imei": "fake-device"}),
        ),
    ] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, input).await;
        assert_eq!(res.0, 200, "{action}: {}", res.2);
        assert_eq!(res.2["ok"], true);
        assert_eq!(res.2["action"], action);
        let calls = state.calls.lock().unwrap();
        let (method, upstream_path, upstream_body) = calls.last().unwrap();
        assert_eq!(method, "GET", "{action}");
        assert_eq!(upstream_path, path, "{action}");
        assert_eq!(upstream_body, &body, "{action}");
    }
}

#[tokio::test]
async fn vote_poll_delete_message_owner_and_zca_coercion_regressions() {
    let (app, _root, _fake, state, cookie) = setup().await;

    let res = send(&app, "POST", "/api/svc/vote_poll", &cookie, r#"{"poll_id":"9","option_ids":"2"}"#).await;
    assert_eq!(res.0, 200, "vote_poll without thread_id should succeed: {}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/poll/vote");
        assert_eq!(body["poll_id"], "9");
        assert_eq!(body["option_ids"], json!(["2"]));
    }
    let before = state.calls.lock().unwrap().len();
    let res = send(&app, "POST", "/api/svc/vote_poll", &cookie, r#"{"poll_id":"9","option_ids":"2","type":"user"}"#).await;
    assert_eq!(res.0, 409, "vote_poll with type=user must be rejected: {}", res.2);
    assert_eq!(state.calls.lock().unwrap().len(), before);

    for owner in [json!(""), Value::Null] {
        let payload = json!({
            "type": "user",
            "thread_id": "fake-peer",
            "msg_id": "1",
            "cli_msg_id": "2",
            "owner_id": owner
        });
        let res = send(&app, "POST", "/api/svc/delete_message", &cookie, payload.to_string()).await;
        assert_eq!(res.0, 200, "delete_message empty/null owner_id should default to own: {}", res.2);
        let calls = state.calls.lock().unwrap();
        let (_, _, body) = calls.last().unwrap();
        assert_eq!(body["msgs"][0]["ownerId"], "fake-own");
    }
    let before = state.calls.lock().unwrap().len();
    let res = send(&app, "POST", "/api/svc/delete_message", &cookie, r#"{"type":"user","thread_id":"fake-peer","msg_id":"1","cli_msg_id":"2","owner_id":true}"#).await;
    assert_eq!(res.0, 400, "delete_message non-string/number owner_id must fail: {}", res.2);
    assert_eq!(state.calls.lock().unwrap().len(), before);

    let res = send(&app, "POST", "/api/svc/get_message_effect_by_id", &cookie, r#"{"id":"eff_heart"}"#).await;
    assert_eq!(res.0, 200, "get_message_effect_by_id string id should succeed: {}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (_, _, body) = calls.last().unwrap();
        assert_eq!(body["id"], "eff_heart");
    }

    let before = state.calls.lock().unwrap().len();
    let res = send(&app, "POST", "/api/svc/register_catalog", &cookie, r#"{"enable":"enabled"}"#).await;
    assert_eq!(res.0, 400, "register_catalog unrecognized boolean string must fail: {}", res.2);
    let res = send(&app, "POST", "/api/svc/delete_bank_account", &cookie, r#"{"confirm":true,"accountId":42,"isDefault":"tru"}"#).await;
    assert_eq!(res.0, 400, "delete_bank_account unrecognized boolean string must fail: {}", res.2);
    assert_eq!(state.calls.lock().unwrap().len(), before);

    let res = send(&app, "POST", "/api/svc/decrypt_gids", &cookie, r#"{"gids":"g_12345"}"#).await;
    assert_eq!(res.0, 200, "decrypt_gids single string gid should succeed: {}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (_, _, body) = calls.last().unwrap();
        assert_eq!(body["gids"], json!(["g_12345"]));
        assert_eq!(body["globalUids"], "[\"g_12345\"]");
    }

    let before = state.calls.lock().unwrap().len();
    let res = send(&app, "POST", "/api/svc/block_o_a", &cookie, r#"{"confirm":true,"oaId":{"bad":1}}"#).await;
    assert_eq!(res.0, 400, "block_o_a non-string oaId must fail: {}", res.2);
    assert_eq!(state.calls.lock().unwrap().len(), before);
}

#[tokio::test]
async fn media_store_services_map_thread_and_pagination_keys() {
    const TEST_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
    let calls: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    async fn fake_media(
        State(calls): State<Arc<Mutex<Vec<(String, String, Value)>>>>,
        request: axum::extract::Request,
    ) -> Response {
        let method = request.method().to_string();
        let path = request.uri().path().to_owned();
        let query = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
        let encoded = query.query_pairs().find(|(k, _)| k == "params").unwrap().1.into_owned();
        let body = crate::zalo::crypto::postlogin(&json!({"data": encoded}), TEST_KEY).unwrap();
        calls.lock().unwrap().push((method, path, body));
        Json(json!({
            "error_code": 0,
            "data": crate::zalo::crypto::session_encrypt(TEST_KEY, &json!({"error_code": 0, "data": {"items": []}})).unwrap()
        })).into_response()
    }
    let fake = FakeZalo::spawn(Router::new().fallback(fake_media).with_state(calls.clone())).await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "service_map": {
                "media_store": [format!("http://{}", fake.addr)],
                "media_store_send2me": [format!("http://{}", fake.addr)]
            },
            "zpw_sek": "fake-cookie",
            "uid": "fake-own",
            "client": "pc",
            "device_id": "fake-device",
            "zpw_enk": TEST_KEY
        })).unwrap(),
    ).unwrap();

    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    let res = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"groupId":"g123","threadId":"t456","mediaType":"file","limit":15,"lastId":"987654","lastFetchId":42}"#,
    ).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/mediastore/list");
        assert_eq!(
            body,
            &json!({
                "media_type": "file",
                "group_id": "g123",
                "thread_id": "t456",
                "limit": 15,
                "last_id": 987654,
                "last_fetch_id": 42,
                "imei": "fake-device"
            })
        );
    }

    let res = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"threadId":"t789","lastId":"cursor_abc"}"#,
    ).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/mediastore/list");
        assert_eq!(
            body,
            &json!({
                "media_type": "media",
                "thread_id": "t789",
                "limit": 20,
                "last_id": "cursor_abc",
                "imei": "fake-device"
            })
        );
    }

    let res = send(
        &app,
        "POST",
        "/api/svc/get_personal_media",
        &cookie,
        r#"{"mediaType":"link","limit":10,"lastId":"112233","lastFetchId":7}"#,
    ).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/media/oneone/list");
        assert_eq!(
            body,
            &json!({
                "media_type": "link",
                "limit": 10,
                "last_id": 112233,
                "last_fetch_id": 7
            })
        );
    }

    let res = send(
        &app,
        "POST",
        "/api/svc/get_personal_media",
        &cookie,
        "{}",
    ).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/media/oneone/list");
        assert_eq!(body, &json!({"media_type": "media", "limit": 20}));
    }
}

#[tokio::test]
async fn add_reaction_none_removes_own_reaction_with_rtype_minus_one() {
    let (app, _root, _fake, state, cookie) = setup().await;

    let add_res = send(
        &app,
        "POST",
        "/api/svc/add_reaction",
        &cookie,
        r#"{"type":"user","thread_id":"fake-peer","msg_id":"fake-mid","cli_msg_id":"123","icon":"heart"}"#,
    ).await;
    assert_eq!(add_res.0, 200, "{}", add_res.2);

    let list_after_add = send(
        &app,
        "GET",
        "/api/reaction/list?thread_type=user&thread_id=fake-peer",
        &cookie,
        "",
    ).await;
    assert_eq!(list_after_add.0, 200, "{}", list_after_add.2);
    assert_eq!(list_after_add.2["reactions"]["fake-mid"]["fake-own"], "/-heart");

    let remove_res = send(
        &app,
        "POST",
        "/api/svc/add_reaction",
        &cookie,
        r#"{"type":"user","thread_id":"fake-peer","msg_id":"fake-mid","cli_msg_id":"123","icon":"none"}"#,
    ).await;
    assert_eq!(remove_res.0, 200, "{}", remove_res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/reaction");
        let info: Value = serde_json::from_str(body["react_list"][0]["message"].as_str().unwrap()).unwrap();
        assert_eq!(info["rType"], -1);
        assert_eq!(info["rIcon"], "");
    }

    let list_after_remove = send(
        &app,
        "GET",
        "/api/reaction/list?thread_type=user&thread_id=fake-peer",
        &cookie,
        "",
    ).await;
    assert_eq!(list_after_remove.0, 200, "{}", list_after_remove.2);
    assert_eq!(list_after_remove.2["reactions"], json!({}));

    let group_res = send(
        &app,
        "POST",
        "/api/svc/add_reaction",
        &cookie,
        r#"{"type":"group","thread_id":"fake-grp","msg_id":"fake-gmid","cli_msg_id":"456","icon":"custom","r_type":-1,"r_icon":""}"#,
    ).await;
    assert_eq!(group_res.0, 200, "{}", group_res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/reaction");
        let info: Value = serde_json::from_str(body["react_list"][0]["message"].as_str().unwrap()).unwrap();
        assert_eq!(info["rType"], -1);
        assert_eq!(info["rIcon"], "");
    }
}

#[tokio::test]
async fn add_reaction_angry_face_uses_pipe_icon_matching_rich_text() {
    let (app, _root, _fake, state, cookie) = setup().await;

    let res = send(
        &app,
        "POST",
        "/api/svc/add_reaction",
        &cookie,
        r#"{"thread_id":"fake-peer","msg_id":"fake-gmid","cli_msg_id":"456","icon":"angry_face"}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);

    let calls = state.calls.lock().unwrap();
    let (method, path, body) = calls.last().unwrap();
    assert_eq!(method, "POST");
    assert_eq!(path, "/api/message/reaction");
    let info: Value = serde_json::from_str(body["react_list"][0]["message"].as_str().unwrap()).unwrap();
    assert_eq!(info["rType"], 47);
    assert_eq!(info["rIcon"], ">-|");
}

#[tokio::test]
async fn quote_message_media_types_and_group_qmsg_attach() {
    let (app, _root, _fake, state, cookie) = setup().await;

    // 1. Photo quote in group with mentions -> /api/group/quote, qmsgType=32, qmsg="", qmsgAttach + mentionInfo
    let photo_payload = json!({
        "type": "group",
        "thread_id": "grp-photo-1",
        "msg_id": "9001",
        "qmsg_cli_id": "9002",
        "qmsg_owner": "peer-photo",
        "qmsg_ts": 1700000000100u64,
        "text": "@An xem anh nay",
        "mentions": [{"uid": "u-an", "name": "An"}],
        "qmsg_msg_type": "chat.photo",
        "qmsg_content": {
            "href": "https://cdn.example/ori.jpg",
            "thumb": "https://cdn.example/thumb.jpg",
            "title": "anh dep",
            "params": "{\"w\":800,\"h\":600}"
        }
    });
    let res = send(&app, "POST", "/api/svc/quote_message", &cookie, photo_payload.to_string()).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/quote");
        assert_eq!(body["qmsgType"], 32);
        assert_eq!(body["qmsg"], "");
        assert_eq!(body["visibility"], 0);
        assert_eq!(body["language"], "vi");
        assert!(body["mentionInfo"].is_string());
        let mentions: Value = serde_json::from_str(body["mentionInfo"].as_str().unwrap()).unwrap();
        assert_eq!(mentions[0]["uid"], "u-an");
        let attach: Value = serde_json::from_str(body["qmsgAttach"].as_str().unwrap()).unwrap();
        assert_eq!(attach["href"], "https://cdn.example/ori.jpg");
        assert_eq!(attach["thumb"], "https://cdn.example/thumb.jpg");
        assert_eq!(attach["title"], "anh dep");
        assert_eq!(attach["params"], "{\"w\":800,\"h\":600}");
        assert_eq!(attach["thumbUrl"], "https://cdn.example/thumb.jpg");
        assert_eq!(attach["oriUrl"], "https://cdn.example/ori.jpg");
        assert_eq!(attach["normalUrl"], "https://cdn.example/ori.jpg");
    }

    // 2. Photo quote in 1-1 chat -> /api/message/quote, qmsgType=32, qmsg="", no qmsgAttach, has imei
    let dm_photo_payload = json!({
        "type": "user",
        "thread_id": "peer-dm-1",
        "msg_id": "9003",
        "qmsg_cli_id": "9004",
        "qmsg_owner": "peer-dm-1",
        "qmsg_ts": 1700000000200u64,
        "text": "tra loi anh",
        "qmsg_msg_type": "chat.photo",
        "qmsg_content": {
            "href": "https://cdn.example/dm.jpg",
            "thumb": "https://cdn.example/dm_t.jpg"
        }
    });
    let res = send(&app, "POST", "/api/svc/quote_message", &cookie, dm_photo_payload.to_string()).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/quote");
        assert_eq!(body["qmsgType"], 32);
        assert_eq!(body["qmsg"], "");
        assert!(body.get("qmsgAttach").is_none());
        assert!(body.get("imei").is_some());
    }

    // 3. Plain text quote in group without qmsg_property_ext -> qmsgType=1, qmsg="xin chao", no qmsgAttach
    let text_payload = json!({
        "type": "group",
        "thread_id": "grp-text-1",
        "msg_id": "9005",
        "qmsg_owner": "peer-1",
        "text": "ok ban",
        "qmsg_msg_type": "webchat",
        "qmsg_content": "xin chao"
    });
    let res = send(&app, "POST", "/api/svc/quote_message", &cookie, text_payload.to_string()).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/group/quote");
        assert_eq!(body["qmsgType"], 1);
        assert_eq!(body["qmsg"], "xin chao");
        assert!(body.get("qmsgAttach").is_none());
    }

    // 4. All mapped msgType values + sticker qmsgAttach omits null thumbUrl/oriUrl/normalUrl
    for (msg_type, expected_qmsg_type) in [
        ("chat.voice", 31u64),
        ("chat.photo", 32u64),
        ("chat.sticker", 36u64),
        ("chat.doodle", 37u64),
        ("chat.link", 38u64),
        ("chat.recommended", 38u64),
        ("chat.location.new", 43u64),
        ("chat.video.msg", 44u64),
        ("share.file", 46u64),
        ("chat.gif", 49u64),
    ] {
        let payload = json!({
            "type": "group",
            "thread_id": "grp-map-1",
            "msg_id": "9010",
            "qmsg_owner": "peer-1",
            "text": "rep",
            "qmsg_msg_type": msg_type,
            "qmsg_content": {"id": 55, "catId": 7}
        });
        let res = send(&app, "POST", "/api/svc/quote_message", &cookie, payload.to_string()).await;
        assert_eq!(res.0, 200, "{msg_type}: {}", res.2);
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/group/quote");
        assert_eq!(body["qmsgType"], json!(expected_qmsg_type), "{msg_type}");
        if msg_type == "chat.sticker" {
            let attach: Value = serde_json::from_str(body["qmsgAttach"].as_str().unwrap()).unwrap();
            assert_eq!(attach["id"], 55);
            assert_eq!(attach["catId"], 7);
            assert!(attach.get("thumbUrl").is_none());
            assert!(attach.get("oriUrl").is_none());
            assert!(attach.get("normalUrl").is_none());
        }
    }

    // 5. chat.todo quote in group -> qmsgType=1, qmsg="Mua sua", qmsgAttach properties.ext
    let todo_payload = json!({
        "type": "group",
        "thread_id": "grp-todo-1",
        "msg_id": "9020",
        "qmsg_owner": "peer-1",
        "text": "da mua",
        "qmsg_msg_type": "chat.todo",
        "qmsg_content": {
            "params": r#"{"item":{"content":"Mua sua"}}"#
        }
    });
    let res = send(&app, "POST", "/api/svc/quote_message", &cookie, todo_payload.to_string()).await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, body) = calls.last().unwrap();
        assert_eq!(path, "/api/group/quote");
        assert_eq!(body["qmsgType"], 1);
        assert_eq!(body["qmsg"], "Mua sua");
        let attach: Value = serde_json::from_str(body["qmsgAttach"].as_str().unwrap()).unwrap();
        assert_eq!(attach["properties"]["ext"], r#"{"shouldParseLinkOrContact":0}"#);
    }

    // 6. Rejected quotes: group.poll -> 400; webchat with object content -> 400
    let before = state.calls.lock().unwrap().len();
    let poll_payload = json!({
        "type": "group",
        "thread_id": "grp-rej-1",
        "msg_id": "9030",
        "qmsg_owner": "peer-1",
        "text": "chon 1",
        "qmsg_msg_type": "group.poll",
        "qmsg_content": "Binh chon"
    });
    let res = send(&app, "POST", "/api/svc/quote_message", &cookie, poll_payload.to_string()).await;
    assert_eq!(res.0, 400, "{}", res.2);

    let bad_webchat_payload = json!({
        "type": "group",
        "thread_id": "grp-rej-2",
        "msg_id": "9031",
        "qmsg_owner": "peer-1",
        "text": "rep",
        "qmsg_msg_type": "webchat",
        "qmsg_content": {"href": "https://example.com"}
    });
    let res = send(&app, "POST", "/api/svc/quote_message", &cookie, bad_webchat_payload.to_string()).await;
    assert_eq!(res.0, 400, "{}", res.2);
    assert_eq!(state.calls.lock().unwrap().len(), before);
}

#[tokio::test]
async fn upload_services_wire_contracts_and_security_rejections() {
    use md5::{Digest, Md5};
    use std::{collections::HashMap, time::Duration};
    use tokio::sync::mpsc;

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
    type CapturedCall = (
        String,
        String,
        HashMap<String, String>,
        Option<Value>,
        String,
        String,
        String,
        Vec<u8>,
    );

    #[derive(Clone)]
    struct UploadFake {
        calls: Arc<Mutex<Vec<CapturedCall>>>,
        events: mpsc::Sender<Value>,
        receiver: Arc<tokio::sync::Mutex<mpsc::Receiver<Value>>>,
        file_url: Arc<Mutex<String>>,
    }

    async fn upload_socket(
        State(state): State<UploadFake>,
        upgrade: axum::extract::ws::WebSocketUpgrade,
    ) -> Response {
        use axum::extract::ws::Message;
        upgrade.on_upgrade(move |mut socket| async move {
            socket
                .send(Message::Binary(ws::encode(1, 1, &json!({"key": KEY})).into()))
                .await
                .unwrap();
            while let Some(batch) = state.receiver.lock().await.recv().await {
                let payload = json!({"encrypt": 0, "data": json!({"data": batch}).to_string()});
                if socket.send(Message::Binary(ws::encode(601, 0, &payload).into())).await.is_err() {
                    break;
                }
            }
        })
    }

    async fn fake_upload(State(state): State<UploadFake>, request: Request) -> Response {
        let method = request.method().to_string();
        let path = request.uri().path().to_owned();
        let ctype = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        if !ctype.starts_with("multipart/") {
            return Json(json!({
                "error_code": 0,
                "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {}})).unwrap()
            }))
            .into_response();
        }
        assert_eq!(request.headers()[header::COOKIE], "zpw_sek=fake-cookie");
        let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!(query.get("zpw_ver").map(String::as_str), Some("697"));
        assert_eq!(query.get("zpw_type").map(String::as_str), Some("24"));
        let encrypted_params_opt = query
            .get("params")
            .map(|enc| crypto::postlogin(&json!({"data": enc}), KEY).unwrap());
        let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let parts = attachment::parse(&bytes, &ctype).unwrap();
        assert_eq!(parts.files.len(), 1);
        let (part_field, part) = parts.files.into_iter().next().unwrap();
        state.calls.lock().unwrap().push((
            method,
            path.clone(),
            query,
            encrypted_params_opt.clone(),
            part_field,
            part.filename,
            part.mime,
            part.data,
        ));
        let reply = if path.ends_with("/photo_original/upload") {
            json!({
                "finished": 1,
                "photoId": "fake-photo-1",
                "normalUrl": "https://cdn.example/normal.jpg",
                "hdUrl": "https://cdn.example/hd.jpg",
                "thumbUrl": "https://cdn.example/thumb.jpg",
                "chunkId": 1,
                "clientFileId": 11
            })
        } else if path.ends_with("/asyncfile/upload") {
            let client_id = encrypted_params_opt
                .as_ref()
                .and_then(|p| p.get("clientId"))
                .cloned()
                .unwrap_or(json!(1));
            let file_id = format!("fake-file-{client_id}");
            let file_url = state.file_url.lock().unwrap().clone();
            let batch = json!({
                "controls": [{
                    "content": {
                        "act_type": "file_done",
                        "fileId": file_id,
                        "data": json!({"url": file_url}).to_string()
                    }
                }]
            });
            let events = state.events.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let _ = events.send(batch).await;
            });
            json!({
                "finished": 1,
                "fileId": file_id,
                "chunkId": 1,
                "clientFileId": 22
            })
        } else {
            json!({"ok": true})
        };
        Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": reply})).unwrap()
        }))
        .into_response()
    }

    let (events, receiver) = mpsc::channel(16);
    let state = UploadFake {
        calls: Arc::new(Mutex::new(Vec::new())),
        events,
        receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
        file_url: Arc::new(Mutex::new(String::new())),
    };
    let fake = FakeZalo::spawn(
        Router::new()
            .route("/ws", get(upload_socket))
            .fallback(fake_upload)
            .with_state(state.clone()),
    )
    .await;
    let expected_file_url = format!("http://{}/synthetic-file", fake.addr);
    *state.file_url.lock().unwrap() = expected_file_url.clone();

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "service_map": {"backuppcmobile": [format!("http://{}", fake.addr)]},
            "send2me_id": "fake-s2m",
            "ws_endpoint": [format!("ws://{}/ws", fake.addr)],
            "zpw_enk": KEY,
            "uid": "fake-own",
            "device_id": "fake-device",
            "client": "pc",
            "zpw_sek": "fake-cookie"
        }))
        .unwrap(),
    )
    .unwrap();

    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "1"), ("ZALO_PC_WS_BACKOFF_MS", "20")])
            .unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(640_u32.to_be_bytes());
    png.extend(360_u32.to_be_bytes());

    // 1. change_account_avatar
    let res = upload_request(
        &app,
        &cookie,
        "/api/svc/change_account_avatar",
        &[("confirm", "true")],
        Some(("avatar.png", "image/png", &png)),
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.1);
    assert_eq!(res.1["ok"], true);
    assert_eq!(res.1["action"], "change_account_avatar");
    assert!(res.1.get("source").is_none());
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, query, params_opt, field, filename, mime, bytes) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/profile/upavatar");
        assert!(!query.contains_key("type"));
        let params = params_opt.as_ref().unwrap();
        assert_eq!(params["avatarSize"], 120);
        assert_eq!(params["language"], "vi");
        let meta: Value = serde_json::from_str(params["metaData"].as_str().unwrap()).unwrap();
        assert_eq!(meta["origin"], json!({"width": 640, "height": 360}));
        assert_eq!(meta["processed"], json!({"width": 640, "height": 360, "size": png.len()}));
        assert_eq!(field, "fileContent");
        assert_eq!(filename, "blob");
        assert_eq!(mime, "image/png");
        assert_eq!(bytes, &png);
    }

    // 2. change_group_avatar
    let res = upload_request(
        &app,
        &cookie,
        "/api/svc/change_group_avatar",
        &[("thread_id", "g-100"), ("type", "group"), ("confirm", "true")],
        Some(("gavatar.png", "image/png", &png)),
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.1);
    assert_eq!(res.1["ok"], true);
    assert_eq!(res.1["action"], "change_group_avatar");
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, query, params_opt, field, filename, mime, bytes) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/upavatar");
        assert!(!query.contains_key("type"));
        let params = params_opt.as_ref().unwrap();
        assert_eq!(params["grid"], "g-100");
        assert_eq!(params["originWidth"], 640);
        assert_eq!(params["originHeight"], 360);
        assert_eq!(field, "fileContent");
        assert_eq!(filename, "blob");
        assert_eq!(mime, "image/png");
        assert_eq!(bytes, &png);
    }

    // 3. upload_attachment (image)
    let res = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "u-200"), ("type", "user")],
        Some(("pic.png", "image/png", &png)),
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.1);
    assert_eq!(res.1["ok"], true);
    assert_eq!(res.1["action"], "upload_attachment");
    assert_eq!(res.1["source"], "zca");
    assert_eq!(res.1["unverified"], true);
    assert_eq!(res.1["data"][0]["fileType"], "image");
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, query, params_opt, field, filename, _, bytes) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/photo_original/upload");
        assert_eq!(query.get("type").map(String::as_str), Some("2"));
        let params = params_opt.as_ref().unwrap();
        assert_eq!(params["toid"], "u-200");
        assert_eq!(params["chunkId"], 1);
        assert_eq!(params["totalChunk"], 1);
        assert_eq!(field, "chunkContent");
        assert_eq!(filename, "pic.png");
        assert_eq!(bytes, &png);
    }

    // 4. upload_attachment (non-image, WS file_done)
    let doc_bytes = b"hello-attachment-doc";
    let expected_md5 = format!("{:x}", Md5::digest(doc_bytes));
    let res = tokio::time::timeout(
        Duration::from_secs(5),
        upload_request(
            &app,
            &cookie,
            "/api/svc/upload_attachment",
            &[("thread_id", "g-100"), ("type", "group")],
            Some(("doc.txt", "text/plain", doc_bytes)),
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.0, 200, "{}", res.1);
    assert_eq!(res.1["ok"], true);
    assert_eq!(res.1["source"], "zca");
    assert_eq!(res.1["data"][0]["fileType"], "others");
    assert_eq!(res.1["data"][0]["fileUrl"], expected_file_url);
    assert_eq!(res.1["data"][0]["checksum"], expected_md5);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, query, params_opt, field, filename, _, bytes) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/asyncfile/upload");
        assert_eq!(query.get("type").map(String::as_str), Some("11"));
        let params = params_opt.as_ref().unwrap();
        assert_eq!(params["grid"], "g-100");
        assert_eq!(field, "chunkContent");
        assert_eq!(filename, "doc.txt");
        assert_eq!(bytes, doc_bytes);
    }

    // 5. upload_product_photo
    let res = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_product_photo",
        &[],
        Some(("prod.png", "image/png", &png)),
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.1);
    assert_eq!(res.1["ok"], true);
    assert_eq!(res.1["source"], "zca");
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, query, params_opt, field, filename, _, bytes) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/product/upload/photo");
        assert!(!query.contains_key("type"));
        let params = params_opt.as_ref().unwrap();
        assert_eq!(params["toid"], "fake-s2m");
        assert_eq!(params["featureId"], 1);
        assert_eq!(field, "chunkContent");
        assert_eq!(filename, "undefined");
        assert_eq!(bytes, &png);
    }

    // 6. upload_backup_chunk
    let chunk_bytes = b"backup-chunk-bytes";
    let res = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_backup_chunk",
        &[],
        Some(("chunk.bin", "application/octet-stream", chunk_bytes)),
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.1);
    assert_eq!(res.1["ok"], true);
    assert_eq!(res.1["source"], "zca");
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, query, params_opt, field, filename, _, bytes) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/backuppc2mb/upload");
        assert!(!query.contains_key("params"));
        assert!(!query.contains_key("type"));
        assert!(params_opt.is_none());
        assert_eq!(field, "chunkContent");
        assert_eq!(filename, "chunk.bin");
        assert_eq!(bytes, chunk_bytes);
    }

    // Security rejections (zero upstream calls)
    let before = state.calls.lock().unwrap().len();
    assert_eq!(
        send(&app, "POST", "/api/svc/change_account_avatar", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/upload_attachment",
            &[("thread_id", "u-1"), ("url", "http://127.0.0.1/x")],
            Some(("doc.txt", "text/plain", b"hi")),
        )
        .await
        .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/upload_attachment",
            &[("thread_id", "u-1"), ("path", "/etc/passwd")],
            Some(("doc.txt", "text/plain", b"hi")),
        )
        .await
        .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/change_account_avatar",
            &[],
            Some(("a.png", "image/png", &png)),
        )
        .await
        .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/change_group_avatar",
            &[("thread_id", "g-100"), ("type", "group")],
            Some(("a.png", "image/png", &png)),
        )
        .await
        .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/change_account_avatar",
            &[("confirm", "true")],
            Some(("a.png", "image/png", b"not-an-image")),
        )
        .await
        .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/upload_product_photo",
            &[],
            Some(("p.png", "image/png", b"not-an-image")),
        )
        .await
        .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/upload_attachment",
            &[("thread_id", "u-1"), ("type", "user")],
            Some(("malware.exe", "application/octet-stream", b"MZ")),
        )
        .await
        .0,
        400
    );
    assert_eq!(
        upload_request(
            &app,
            &cookie,
            "/api/svc/upload_backup_chunk",
            &[],
            Some(("chunk.bin", "text/html", b"<html>")),
        )
        .await
        .0,
        400
    );
    let grp_user = upload_request(
        &app,
        &cookie,
        "/api/svc/change_group_avatar",
        &[("thread_id", "u-1"), ("type", "user"), ("confirm", "true")],
        Some(("a.png", "image/png", &png)),
    )
    .await;
    assert_eq!(grp_user.0, 409);
    assert_eq!(grp_user.1["status"], "unsupported");
    assert_eq!(state.calls.lock().unwrap().len(), before);

    // upload_backup_chunk when backuppcmobile is absent from service_map -> 409 unsupported
    let (app_no_map, _root2, _fake2, state2, cookie2) = setup().await;
    let missing_map = upload_request(
        &app_no_map,
        &cookie2,
        "/api/svc/upload_backup_chunk",
        &[],
        Some(("chunk.bin", "application/octet-stream", b"abc")),
    )
    .await;
    assert_eq!(missing_map.0, 409);
    assert_eq!(missing_map.1["status"], "unsupported");
    assert!(state2.calls.lock().unwrap().is_empty());
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&app_no_map, "POST", "/api/zalo/logout", &cookie2, "{}").await;
}

#[tokio::test]
async fn new_account_pin_biz_and_scan_url_services_validation() {
    let (app, _root, _fake, state, cookie) = setup().await;

    // 1. delete_avatar
    assert_eq!(
        send(&app, "POST", "/api/svc/delete_avatar", &cookie, r#"{"photoId":"p1,p2"}"#)
            .await
            .0,
        400
    );
    assert!(state.calls.lock().unwrap().is_empty());
    let res = send(
        &app,
        "POST",
        "/api/svc/delete_avatar",
        &cookie,
        r#"{"photoId":"p1,p2","confirm":true}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    assert_eq!(res.2["source"], "zca");
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/social/del-avatars");
        assert_eq!(body["delPhotos"], r#"[{"photoId":"p1"},{"photoId":"p2"}]"#);
        assert_eq!(body["imei"], "fake-device");
    }

    // 2. reuse_avatar
    let before = state.calls.lock().unwrap().len();
    assert_eq!(
        send(&app, "POST", "/api/svc/reuse_avatar", &cookie, r#"{"photoId":"p1"}"#)
            .await
            .0,
        400
    );
    assert_eq!(state.calls.lock().unwrap().len(), before);
    let res = send(
        &app,
        "POST",
        "/api/svc/reuse_avatar",
        &cookie,
        r#"{"photoId":"p1","confirm":true}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/social/reuse-avatar");
        assert_eq!(body["photoId"], "p1");
        assert_eq!(body["isPostSocial"], 0);
        assert_eq!(body["imei"], "fake-device");
    }

    // 3. update_hidden_convers_pin
    let before = state.calls.lock().unwrap().len();
    assert_eq!(
        send(&app, "POST", "/api/svc/update_hidden_convers_pin", &cookie, r#"{"pin":"1234"}"#)
            .await
            .0,
        400
    );
    for bad_pin in ["123", "12345", "abcd"] {
        let res = send(
            &app,
            "POST",
            "/api/svc/update_hidden_convers_pin",
            &cookie,
            json!({"pin": bad_pin, "confirm": true}).to_string(),
        )
        .await;
        assert_eq!(res.0, 400);
        assert!(
            !res.2.to_string().contains(bad_pin),
            "error response leaked invalid pin"
        );
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);
    let res = send(
        &app,
        "POST",
        "/api/svc/update_hidden_convers_pin",
        &cookie,
        r#"{"pin":"1234","confirm":true}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    assert!(res.2.get("source").is_none());
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/hiddenconvers/update-pin");
        assert_eq!(body["new_pin"], "81dc9bdb52d04dc20036dbd8313ed055");
        assert_eq!(body["imei"], "fake-device");
    }

    // 4. reset_hidden_convers_pin
    let before = state.calls.lock().unwrap().len();
    assert_eq!(
        send(&app, "POST", "/api/svc/reset_hidden_convers_pin", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(state.calls.lock().unwrap().len(), before);
    let res = send(
        &app,
        "POST",
        "/api/svc/reset_hidden_convers_pin",
        &cookie,
        r#"{"confirm":true}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, _) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/hiddenconvers/reset");
    }

    // 5. register_trial_biz_account & push_profile_verification_message
    let before = state.calls.lock().unwrap().len();
    for action in ["register_trial_biz_account", "push_profile_verification_message"] {
        assert_eq!(
            send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}")
                .await
                .0,
            400,
            "{action}"
        );
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);

    let res = send(
        &app,
        "POST",
        "/api/svc/register_trial_biz_account",
        &cookie,
        r#"{"confirm":true}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/social/profile/biz-register-trial-v2");
        assert_eq!(body["uid"], "fake-own");
        assert_eq!(body["language"], "vi");
    }

    let res = send(
        &app,
        "POST",
        "/api/svc/push_profile_verification_message",
        &cookie,
        r#"{"confirm":true}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/social/ekyc/push-oa");
        assert_eq!(body["uid"], "fake-own");
        assert_eq!(body["groupName"], "");
        assert_eq!(body["type"], 0);
    }

    // 6. scan_u_r_l
    let before = state.calls.lock().unwrap().len();
    for bad_body in [
        r#"{"url":"ftp://example.com/a"}"#,
        r#"{"url":"file:///etc/passwd"}"#,
        r#"{"url":"javascript:alert(1)"}"#,
        r#"{"url":"https://u:p@example.com"}"#,
        r#"{"params":{"url":"file:///etc/passwd"}}"#,
        r#"{"url":"ftp://example.com","params":{"url":"https://example.com"}}"#,
    ] {
        assert_eq!(
            send(&app, "POST", "/api/svc/scan_u_r_l", &cookie, bad_body)
                .await
                .0,
            400,
            "{bad_body}"
        );
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);

    let res = send(
        &app,
        "POST",
        "/api/svc/scan_u_r_l",
        &cookie,
        r#"{"url":"https://example.com/path?a=1"}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    assert_eq!(res.2["source"], "zca");
    assert_eq!(res.2["unverified"], true);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/message/scanurl");
        assert_eq!(body, &json!({"url": "https://example.com/path?a=1"}));
    }
}

/// RALO-TRIEN-KHAI-1-4 (P1-7): invite/v2 của Zalo PC — nhiều thành viên (kèm loại) vào MỘT nhóm
/// (POST /api/group/invite/v2, cmd 12444); khác invite/multi (MỘT thành viên vào NHIỀU nhóm, cmd 12605).
#[tokio::test]
async fn invite_members_v2_sends_exact_pc_params() {
    let (app, _root, _fake, state, cookie) = setup().await;
    let res = send(&app, "POST", "/api/svc/invite_members_v2", &cookie, r#"{"groupId":"g123","members":["u1","u2"],"memberTypes":[0,0]}"#).await;
    assert_eq!(res.0, 200, "invite_members_v2: {}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/group/invite/v2");
        assert_eq!(body["grid"], "123");
        assert_eq!(body["members"], json!(["u1", "u2"]));
        assert_eq!(body["memberTypes"], json!([0, 0]));
        assert_eq!(body["imei"], "fake-device");
        assert_eq!(body["clientLang"], "vi");
    }
    // Không kèm memberTypes vẫn gửi được (optional).
    let res = send(&app, "POST", "/api/svc/invite_members_v2", &cookie, r#"{"groupId":"g123","members":["u1"]}"#).await;
    assert_eq!(res.0, 200, "invite_members_v2 không memberTypes: {}", res.2);
    {
        let calls = state.calls.lock().unwrap();
        let (_, _, body) = calls.last().unwrap();
        assert_eq!(body["grid"], "123");
        assert!(body.get("memberTypes").is_none());
    }
}

#[tokio::test]
async fn p2_four_write_actions_ui_bodies_reach_fake_upstream_with_wire_params() {
    const TEST_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
    let calls: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    async fn fake_upstream(
        State(calls): State<Arc<Mutex<Vec<(String, String, Value)>>>>,
        request: axum::extract::Request,
    ) -> Response {
        let method = request.method().to_string();
        let path = request.uri().path().to_owned();
        let query = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
        let encoded = if method == "GET" {
            query.query_pairs().find(|(k, _)| k == "params").unwrap().1.into_owned()
        } else {
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let form = reqwest::Url::parse(&format!(
                "http://fake.invalid/?{}",
                String::from_utf8(bytes.to_vec()).unwrap()
            ))
            .unwrap();
            form.query_pairs().find(|(k, _)| k == "params").unwrap().1.into_owned()
        };
        let body = crypto::postlogin(&json!({"data": encoded}), TEST_KEY).unwrap();
        calls.lock().unwrap().push((method, path, body));
        Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(TEST_KEY, &json!({"error_code": 0, "data": {"ok": true}})).unwrap()
        }))
        .into_response()
    }
    let fake = FakeZalo::spawn(Router::new().fallback(fake_upstream).with_state(calls.clone())).await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "service_map": {
                "auto_reply": [format!("http://{}", fake.addr)],
                "boards": [format!("http://{}", fake.addr)]
            },
            "zpw_sek": "fake-cookie",
            "uid": "fake-own",
            "client": "pc",
            "device_id": "fake-device",
            "zpw_enk": TEST_KEY
        }))
        .unwrap(),
    )
    .unwrap();

    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let ui_cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../tests/contract/p2-write-ui-requests.json"
    ))
    .unwrap();
    assert!(ui_cases.len() >= 4);
    let mut covered_actions: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    for case in &ui_cases {
        let name = case["name"].as_str().unwrap();
        let action = case["action"].as_str().unwrap();
        let http_method = case["method"].as_str().unwrap();
        let http_path = case["path"].as_str().unwrap();
        assert_eq!(
            http_path,
            format!("/api/svc/{action}").as_str(),
            "{name}"
        );
        let ui_body = &case["ui_body"];
        let expected = &case["expected_upstream"];
        let expected_method = expected["method"].as_str().unwrap();
        let expected_path = expected["path"].as_str().unwrap();
        let expected_body = &expected["body"];

        let before = calls.lock().unwrap().len();
        let res = send(&app, http_method, http_path, &cookie, ui_body.to_string()).await;
        assert_eq!(res.0, 200, "{name}: {}", res.2);
        assert_eq!(res.2["ok"], true, "{name}");
        assert_eq!(res.2["source"], "zca", "{name}");
        assert_eq!(res.2["unverified"], true, "{name}");

        {
            let recorded = calls.lock().unwrap();
            assert_eq!(recorded.len(), before + 1, "{name}");
            let (method, path, body) = recorded.last().unwrap();
            assert_eq!(method.as_str(), expected_method, "{name}");
            assert_eq!(path.as_str(), expected_path, "{name}");
            if let Some(expected_label) = expected_body.get("labelInfo").and_then(Value::as_str) {
                let actual_label = body
                    .get("labelInfo")
                    .and_then(Value::as_str)
                    .expect("labelInfo phai la chuoi JSON");
                let actual_json: Value = serde_json::from_str(actual_label).unwrap();
                let expected_json: Value = serde_json::from_str(expected_label).unwrap();
                assert_eq!(actual_json, expected_json, "{name} labelInfo");
            }
            assert_eq!(body, expected_body, "{name}");
        }
        covered_actions.insert(action.to_owned());
    }
    for action in [
        "review_pending_member_request",
        "add_conversation_label",
        "create_auto_reply",
        "create_todo",
    ] {
        assert!(
            covered_actions.contains(action),
            "thieu action {action} trong p2-write-ui-requests.json"
        );
    }

    for (action, input, expected_method, expected_path, expected_body) in [
        (
            "review_pending_member_request",
            json!({
                "groupId": "g1",
                "payload": {"members": [{"uid": "u123", "name": "Nguoi thu"}], "isApprove": true},
                "confirm": true
            }),
            "GET",
            "/api/group/pending-mems/review",
            json!({"grid": "g1", "members": ["u123"], "isApprove": 1}),
        ),
        (
            "add_conversation_label",
            json!({"text": "Doi tac", "color": 3900150, "conversations": []}),
            "POST",
            "/api/convlabel/manage/add",
            json!({"labelInfo": "{\"color\":3900150,\"text\":\"Doi tac\"}", "add": []}),
        ),
        (
            "create_auto_reply",
            json!({
                "content": "Xin chao",
                "isEnable": true,
                "startTime": 1796259600000_i64,
                "endTime": 1796292000000_i64,
                "scope": "all"
            }),
            "POST",
            "/api/autoreply/create",
            json!({
                "cliLang": "vi",
                "enable": true,
                "content": "Xin chao",
                "startTime": 1796259600000_i64,
                "endTime": 1796292000000_i64,
                "recurrence": ["RRULE:FREQ=DAILY;"],
                "scope": "all"
            }),
        ),
        (
            "create_todo",
            json!({"title": "Viec thu", "content": ""}),
            "POST",
            "/api/board/personal/todo/create",
            json!({"title": "Viec thu", "content": "", "src": -1, "imei": "fake-device"}),
        ),
        (
            "review_pending_member_request",
            json!({
                "groupId": "g2",
                "payload": {"members": [{"userId": "u1"}, {"id": 42}, "u3"], "isApprove": false}
            }),
            "GET",
            "/api/group/pending-mems/review",
            json!({"grid": "g2", "members": ["u1", "42", "u3"], "isApprove": 0}),
        ),
        (
            "add_conversation_label",
            json!({"text": "VIP", "color": "16711680", "emoji": "⭐", "conversations": ["c1", "c2"]}),
            "POST",
            "/api/convlabel/manage/add",
            json!({"labelInfo": "{\"color\":16711680,\"emoji\":\"⭐\",\"text\":\"VIP\"}", "add": ["c1", "c2"]}),
        ),
        (
            "create_auto_reply",
            json!({
                "content": "Nghi trua",
                "isEnable": false,
                "startTime": 1000,
                "endTime": 2000,
                "scope": 1,
                "uids": "u1, u2"
            }),
            "POST",
            "/api/autoreply/create",
            json!({
                "cliLang": "vi",
                "enable": false,
                "content": "Nghi trua",
                "startTime": 1000,
                "endTime": 2000,
                "recurrence": ["RRULE:FREQ=DAILY;"],
                "scope": 1,
                "uids": ["u1", "u2"]
            }),
        ),
        (
            "create_todo",
            json!({
                "title": "Hop nhom",
                "dueDate": 1796300000000_i64,
                "assignees": ["u1", "u2"]
            }),
            "POST",
            "/api/board/personal/todo/create",
            json!({
                "title": "Hop nhom",
                "dueDate": 1796300000000_i64,
                "assignees": ["u1", "u2"],
                "src": -1,
                "imei": "fake-device"
            }),
        ),
    ] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, input.to_string()).await;
        assert_eq!(res.0, 200, "{action}: {}", res.2);
        assert_eq!(res.2["ok"], true);
        assert_eq!(res.2["source"], "zca");
        assert_eq!(res.2["unverified"], true);
        let recorded = calls.lock().unwrap();
        let (method, path, body) = recorded.last().unwrap();
        assert_eq!(method, expected_method, "{action}");
        assert_eq!(path, expected_path, "{action}");
        assert_eq!(body, &expected_body, "{action}");
    }

    let before = calls.lock().unwrap().len();
    for (action, bad_input) in [
        ("review_pending_member_request", json!({"payload": {"members": ["u1"], "isApprove": true}})),
        ("review_pending_member_request", json!({"groupId": "g1", "payload": "not-json"})),
        ("review_pending_member_request", json!({"groupId": "g1", "payload": {"members": [], "isApprove": true}})),
        ("review_pending_member_request", json!({"groupId": "g1", "payload": {"members": ["u1"]}})),
        ("add_conversation_label", json!({"text": "   ", "color": 3900150})),
        ("add_conversation_label", json!({"text": "Tag", "color": "abc"})),
        ("add_conversation_label", json!({"text": "Tag", "color": 12.5})),
        ("add_conversation_label", json!({"text": "Tag", "color": 3900150, "conversations": true})),
        ("create_auto_reply", json!({"content": "", "isEnable": true, "startTime": 100, "endTime": 200, "scope": "all"})),
        ("create_auto_reply", json!({"content": "Hi", "isEnable": "maybe", "startTime": 100, "endTime": 200, "scope": "all"})),
        ("create_auto_reply", json!({"content": "Hi", "isEnable": true, "endTime": 200, "scope": "all"})),
        ("create_auto_reply", json!({"content": "Hi", "isEnable": true, "startTime": 100, "endTime": 200, "scope": true})),
        ("create_todo", json!({"title": "", "content": ""})),
        ("create_todo", json!({"title": 123})),
        ("create_todo", json!({"title": "T", "dueDate": "bad"})),
        ("create_todo", json!({"title": "T", "assignees": true})),
    ] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, bad_input.to_string()).await;
        assert_eq!(res.0, 400, "{action}: {bad_input}");
    }
    assert_eq!(calls.lock().unwrap().len(), before);
}
