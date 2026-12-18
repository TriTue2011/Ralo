use super::*;
use std::collections::VecDeque;
use axum::{extract::Request, http::Method};
use crate::zalo::crypto;
const KEY:&str="MDEyMzQ1Njc4OWFiY2RlZg==";

fn same(actual:&Value,expected:&Value,label:&str) {
    // Python's frozen clock marks dynamic IDs/timestamps. All other data must match exactly.
    if expected==1700000000123u64 || expected==1700000000u64 {
        assert!(actual.as_u64().is_some_and(|n|n>=expected.as_u64().unwrap()),"{label}: {actual}");return;
    }
    if expected=="1700000000123" {
        assert!(actual.as_str().and_then(|s|s.parse::<u64>().ok()).is_some_and(|n|n>=1700000000123),"{label}");return;
    }
    if expected=="pcw_1700000000123" {
        let timestamp=actual.as_str().and_then(|s|s.strip_prefix("pcw_")).and_then(|s|s.parse::<u64>().ok());
        assert!(timestamp.is_some_and(|n|n>=1700000000123),"{label}");return;
    }
    if let (Some(a),Some(e))=(actual.as_object(),expected.as_object()) {
        assert_eq!(a.len(),e.len(),"{label}: {actual} != {expected}");
        for (key,value) in e{same(&actual[key],value,&format!("{label}.{key}"));}return;
    }
    if let (Some(a),Some(e))=(actual.as_array(),expected.as_array()) {
        assert_eq!(a.len(),e.len(),"{label}");for (a,e) in a.iter().zip(e){same(a,e,label);}return;
    }
    if let (Some(a),Some(e))=(actual.as_str(),expected.as_str()) {
        if let (Ok(a),Ok(e))=(serde_json::from_str::<Value>(a),serde_json::from_str::<Value>(e)) {
            if a.is_object()||a.is_array(){same(&a,&e,label);return;}
        }
    }
    assert_eq!(actual,expected,"{label}");
}

#[derive(Clone)]
struct Oracle(Arc<Mutex<VecDeque<Value>>>);
async fn upstream(State(state):State<Oracle>,request:Request)->Response {
    let expected={
        let mut queue=state.0.lock().unwrap();
        if request.uri().path().ends_with("/conv/autodelete/getConvers")
            && queue.front().is_none_or(|e| e["path"].as_str()!=Some("/api/conv/autodelete/getConvers"))
        {
            drop(queue);
            return Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":{"convers":[]}})).unwrap()})).into_response();
        }
        queue.pop_front().expect("unexpected Zalo call")
    };
    let method=request.method().to_string();assert_eq!(method,if expected["method"]=="POST_QUERY" {"POST"} else {expected["method"].as_str().unwrap()});
    assert_eq!(request.uri().path(),expected["path"].as_str().unwrap());
    assert_eq!(request.headers()[header::COOKIE],"zpw_sek=fake-cookie");
    let url=reqwest::Url::parse(&format!("http://fake.invalid{}",request.uri())).unwrap();
    let query:std::collections::HashMap<_,_>=url.query_pairs().into_owned().collect();
    assert_eq!(query["zpw_type"],"24");assert_eq!(query["zpw_ver"],"697");
    if expected["encrypted"]==false {
        let mut wanted=std::collections::HashMap::from([("zpw_type".to_owned(),"24".to_owned()),("zpw_ver".to_owned(),"697".to_owned())]);
        for (key,value) in expected["body"].as_object().unwrap() {
            if value.is_string() || value.is_number() || value.is_boolean() {
                let value=match value {Value::String(s)=>s.clone(),Value::Bool(true)=>"True".into(),Value::Bool(false)=>"False".into(),_=>value.to_string()};
                wanted.insert(key.clone(),value);
            }
        }
        assert_eq!(query,wanted);assert_eq!(method,"GET");
        assert!(to_bytes(request.into_body(),1024*1024).await.unwrap().is_empty());
    } else if expected["no_params"]==true {
        assert_eq!(query.len(),2);assert!(!query.contains_key("params"));
    } else {
    let encoded=if request.method()==Method::GET{query["params"].clone()}else if expected["method"]=="POST_QUERY" {
        let body=to_bytes(request.into_body(),1024*1024).await.unwrap();assert!(body.is_empty());query["params"].clone()
    } else {
        assert!(!query.contains_key("params"));
        let body=to_bytes(request.into_body(),1024*1024).await.unwrap();
        let form=reqwest::Url::parse(&format!("http://fake.invalid/?{}",String::from_utf8(body.to_vec()).unwrap())).unwrap();
        form.query_pairs().find(|(k,_)|k=="params").unwrap().1.into_owned()
    };
    if expected["raw_empty_params"] == true {
        assert_eq!(encoded, crypto::session_encrypt_bytes(KEY, b"").unwrap());
    } else {
        let body=crypto::postlogin(&json!({"data":encoded}),KEY).unwrap();same(&body,&expected["body"],expected["path"].as_str().unwrap());
    }
    }
    let reply=expected.get("reply").cloned().unwrap_or(json!({"fake":"reply","items":[{"id":"fake-result"}]}));
    Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":reply})).unwrap()})).into_response()
}

#[tokio::test]
async fn every_declared_service_matches_python_on_fake_zalo() {
    let state=Oracle(Arc::new(Mutex::new(VecDeque::new())));
    let fake=FakeZalo::spawn(Router::new().fallback(upstream).with_state(state.clone())).await;
    let root=Fixture::new();
    let table:Value=serde_json::from_str(include_str!("svc_catalog.json")).unwrap();
    let mut services=json!({});
    for entry in table.as_object().unwrap().values() {
        for spec in [&entry["wire"],&entry["zca"]] {
            if let Some(service)=spec["endpoint"][1]["service"].as_str() { services[service]=json!([format!("http://{}",fake.addr)]); }
        }
    }
    write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&json!({"zpw_sek":"fake-cookie","uid":"fake-own","device_id":"fake-device","client":"pc","zpw_enk":KEY,"service_map":services})).unwrap()).unwrap();
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(fake.addr));
    let cookie=login_ok(&app).await;
    let mut cases=0;
    for (action,entry) in table.as_object().unwrap() {
        if entry["manual"].is_string() {
            let response=send(&app,"POST",&format!("/api/svc/{action}"),&cookie,"{}").await;
            assert_eq!(response.0,409,"{action}");assert_eq!(response.2["status"],"manual");assert!(response.2["error"].is_string());continue;
        }
        for case in entry["cases"].as_array().unwrap() {
            for read in case["reads"].as_array().unwrap(){state.0.lock().unwrap().push_back(read.clone());}
            state.0.lock().unwrap().push_back(case.clone());
            let response=send(&app,"POST",&format!("/api/svc/{action}"),&cookie,case["input"].to_string()).await;
            assert_eq!(response.0,200,"{action}: {}",response.2);
            assert_eq!(response.2["action"],*action);assert_eq!(response.2["ok"],true);
            let mut data=response.2["data"].clone();
            // Phần riêng Ralo: ẩn trò chuyện có mã PIN ⇒ get_hidden_conversations báo thêm has_pin (bool); phần còn lại vẫn phải khớp Python.
            if action=="get_hidden_conversations" {
                assert!(data["has_pin"].is_boolean(),"{action}: thiếu has_pin: {data}");
                data.as_object_mut().unwrap().remove("has_pin");
            }
            assert_eq!(data,json!({"fake":"reply","items":[{"id":"fake-result"}]}),"{action}");
            assert_eq!(response.2.get("source").is_some(),entry["kind"]=="zca");
            if entry["kind"]=="zca"{assert_eq!(response.2["unverified"],true);}
            assert!(state.0.lock().unwrap().is_empty(),"missing calls: {action}");cases+=1;
        }
    }
    assert!(cases>=166);
    let output=json!({"oracle_cases":cases,"declarations":table.as_object().unwrap().len()});
    std::fs::create_dir_all("target").unwrap();std::fs::write("target/m9-svc-observed.json",output.to_string()).unwrap();
}

#[tokio::test]
async fn zca_raw_confirmation_and_type_validation_do_not_send() {
    let (app,_root,_fake,state,cookie)=setup().await;
    let table:Value=serde_json::from_str(include_str!("svc_catalog.json")).unwrap();
    for (action,entry) in table.as_object().unwrap() {
        if !entry["zca"].is_object(){continue;}
        let spec=&entry["zca"];
        if spec["danger"]==true {
            let mut input=entry["cases"][0]["input"].clone();input.as_object_mut().unwrap().remove("confirm");
            assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,input.to_string()).await.0,400,"{action}");
        }
        if spec["mode"]=="raw" {
            for params in [Value::Null,json!([]),json!(true),json!("{broken")]{
                assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,json!({"params":params,"confirm":true}).to_string()).await.0,400,"{action}");
            }
            if let Some(builder) = spec["builder"].as_str() {
                let bad_cases = match builder {
                    "update_translate_setting" => [
                        ("type", json!(true)),
                        ("settings", json!([])),
                        ("threadId", json!(true)),
                    ],
                    "review_pending_member_request" => [
                        ("groupId", json!(true)),
                        ("payload", json!([])),
                        ("payload", json!({"members": [], "isApprove": true})),
                    ],
                    "add_conversation_label" => [
                        ("text", json!("")),
                        ("color", json!("abc")),
                        ("conversations", json!(true)),
                    ],
                    "create_auto_reply" => [
                        ("content", json!([])),
                        ("isEnable", json!("maybe")),
                        ("scope", json!(true)),
                    ],
                    "create_todo" => [
                        ("title", json!("")),
                        ("dueDate", json!("not-a-num")),
                        ("assignees", json!(true)),
                    ],
                    _ => [
                        ("type", json!(true)),
                        ("immutableItems", json!("{}")),
                        ("text", json!([])),
                    ],
                };
                for (key, value) in bad_cases {
                    let mut input=entry["cases"][1]["input"].clone();
                    input[key]=value;
                    assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,input.to_string()).await.0,400,"{action}: {key}");
                }
            }
        } else {
            for arg in spec["args"].as_array().unwrap() {
                if arg["required"]!=true{continue;}
                let mut input=entry["cases"][0]["input"].clone();input.as_object_mut().unwrap().remove(arg["name"].as_str().unwrap());
                assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,input.to_string()).await.0,400,"{action}");
            }
        }
    }
    assert!(state.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn svc_boundary_auth_types_and_upstream_error_codes() {
    let (app,_root,_fake,state,cookie)=setup().await;
    for action in ["export_session","get_cookie","get_context"] {
        if !include_str!("svc_catalog.json").contains(&format!("\"{action}\":{{")){continue;}
        let response=send(&app,"POST",&format!("/api/svc/{action}"),&cookie,"{}").await;
        assert_eq!(response.0,409);let body=response.2.to_string();assert!(!body.contains("fake-cookie"));assert!(!body.contains(KEY));
    }
    for body in [
        "{}",
        r#"{"url":"file:///etc/passwd"}"#,
        r#"{"url":"javascript:alert(1)"}"#,
        r#"{"url":"https://user:pass@example.com"}"#,
        r#"{"params":{"url":"file:///etc/passwd"}}"#,
    ] {
        assert_eq!(send(&app,"POST","/api/svc/scan_u_r_l",&cookie,body).await.0,400,"{body}");
    }
    assert!(state.calls.lock().unwrap().is_empty());
    assert_eq!(send(&app,"POST","/api/svc/parse_link",&cookie,"{}").await.0,400,"parse_link đã mở: thiếu link là lỗi 400, không còn 409 manual");
    for action in ["Bad","a-b","a.b","a%20b"] {assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,"{}").await.0,404);}
    for body in ["[]","{",r#"{"user_id":{}}"#,r#"{"user_id":[]}"#,r#"{"user_id":true}"#] {
        assert_eq!(send(&app,"POST","/api/svc/block_user",&cookie,body).await.0,400);
    }
    assert!(state.calls.lock().unwrap().is_empty());
    for (code,payload,expected) in [(503,json!({}),"zalo_http_status=503"),(200,json!({"error_code":114,"error_message":"fake-secret-must-not-escape"}),"outer error_code=114"),(200,json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":801})).unwrap()}),"inner error_code=801")] {
        *state.reply.lock().unwrap()=Some((code,payload));
        let response=send(&app,"POST","/api/svc/block_user",&cookie,r#"{"user_id":"fake-peer"}"#).await;
        assert_eq!((response.0,response.2),(502,json!({"error":expected})));
    }
    // RALO-TRIEN-KHAI-1-12: giới hạn tra cứu theo SĐT (312/313, cả lớp ngoài lẫn lớp trong)
    // trả 429 tim_kiem_sdt_bi_gioi_han thay vì 502 chung chung.
    for payload in [json!({"error_code":312,"error_message":"fake-limit"}),json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":313})).unwrap()})] {
        *state.reply.lock().unwrap()=Some((200,payload));
        let response=send(&app,"POST","/api/svc/get_user_by_phone",&cookie,r#"{"phone":"+84900000000"}"#).await;
        assert_eq!((response.0,response.2),(429,json!({"error":"tim_kiem_sdt_bi_gioi_han","retry_after_seconds":60})));
    }
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
    for action in include_str!("svc_actions.txt").split_whitespace() {
        let expected_status = if crate::rest::account_mode::supports(crate::accounts::SessionMode::Pc, action) {
            401
        } else {
            501
        };
        assert_eq!(send(&app,"POST",&format!("/api/svc/{action}"),&cookie,"{}").await.0,expected_status,"{action}");
    }
}

#[tokio::test]
async fn get_multi_users_by_phones_normalises_phones_and_rejects_invalid() {
    let (app, _root, _fake, state, cookie) = setup().await;
    for bad_input in [
        json!({"phoneNumbers": []}),
        json!({"phoneNumbers": ["abc"]}),
        json!({"phoneNumbers": ["0900000000", "123"]}),
        json!({"phoneNumbers": ""}),
        json!({"phoneNumbers": true}),
    ] {
        let res = send(
            &app,
            "POST",
            "/api/svc/get_multi_users_by_phones",
            &cookie,
            bad_input.to_string(),
        )
        .await;
        assert_eq!(res.0, 400, "{bad_input}: {}", res.2);
    }
    assert!(state.calls.lock().unwrap().is_empty());

    for (input_phones, expected_phones) in [
        (
            json!(["0900000000", "+84 900 000 001", "0084900000002", "+1 202 000 0000"]),
            json!(["84900000000", "84900000001", "84900000002", "12020000000"]),
        ),
        (json!("0900000000"), json!(["84900000000"])),
        (
            json!("0900000000, +84900000001"),
            json!(["84900000000", "84900000001"]),
        ),
    ] {
        let res = send(
            &app,
            "POST",
            "/api/svc/get_multi_users_by_phones",
            &cookie,
            json!({"phoneNumbers": input_phones}).to_string(),
        )
        .await;
        assert_eq!(res.0, 200, "{input_phones}: {}", res.2);
        let calls = state.calls.lock().unwrap();
        let (method, path, body) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/friend/profile/multiget");
        assert_eq!(body["phones"], expected_phones);
    }
}
