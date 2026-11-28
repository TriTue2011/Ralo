use super::*;
use super::{tests::{send,login_ok},send_tests::setup};
use crate::{storage::write_private_atomic,store::Store,test_support::{FakeZalo,Fixture}};

#[tokio::test]
async fn catalog_auth_unknown_deferred_validation_and_wire_methods(){
    let (app,_root,_fake,state,cookie)=setup().await;
    assert_eq!(send(&app,"POST","/api/svc/mark_seen","","{}").await.2,json!({"error":"chua_dang_nhap_app"}));
    assert_eq!(send(&app,"POST","/api/svc/fake-unknown",&cookie,"{}").await.0,404);
    for action in ["undo_message","delete_message","add_reaction","send_typing_event","quote_message","forward_message"] {
        assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,"{}").await.0,400,"{action}");
    }
    assert!(state.calls.lock().unwrap().is_empty());
    let all:Vec<_>=include_str!("svc_actions.txt").split_whitespace().collect();assert_eq!(all.len(),325);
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
            assert_eq!(result.0,200,"{action}");assert_eq!(result.2["ok"],true);assert_eq!(result.2["action"],action);assert_eq!(result.2.as_object().unwrap().len(),3);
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
