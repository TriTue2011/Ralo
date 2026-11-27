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
        assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,input.to_string()).await.0,200);
        let calls=state.calls.lock().unwrap();let (method,actual_path,_)=calls.last().unwrap();assert_eq!(method,"GET");assert_eq!(actual_path,path);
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
