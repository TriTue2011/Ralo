use super::*;
use super::tests::{send,login_ok};
use axum::{extract::Request,http::Method};
use crate::{storage::write_private_atomic,test_support::{FakeZalo,Fixture},zalo::crypto};

const KEY:&str="MDEyMzQ1Njc4OWFiY2RlZg=="; // 16 byte tổng hợp.
#[derive(Clone)]
pub(super) struct Capture { pub(super) calls:Arc<Mutex<Vec<(String,String,Value)>>>,pub(super) reply:Arc<Mutex<Option<(u16,Value)>>> }
impl Capture {fn new()->Self{Self {calls:Arc::new(Mutex::new(Vec::new())),reply:Arc::new(Mutex::new(None))}}}
async fn fake(State(state):State<Capture>,request:Request)->Response {
    let method=request.method().to_string();let path=request.uri().path().to_owned();
    let query=reqwest::Url::parse(&format!("http://fake.invalid{}",request.uri())).unwrap();
    let q:std::collections::HashMap<_,_>=query.query_pairs().into_owned().collect();
    assert_eq!(q.get("zpw_ver").unwrap(),"697");assert_eq!(q.get("zpw_type").unwrap(),"24");
    assert_eq!(request.headers()[header::COOKIE],"zpw_sek=fake-cookie");
    let encoded=if request.method()==Method::GET {q["params"].clone()}else{
        let bytes=to_bytes(request.into_body(),1024*1024).await.unwrap();
        let form=reqwest::Url::parse(&format!("http://fake.invalid/?{}",String::from_utf8(bytes.to_vec()).unwrap())).unwrap();
        form.query_pairs().find(|(k,_)|k=="params").unwrap().1.into_owned()
    };
    let body=crypto::postlogin(&json!({"data":encoded}),KEY).unwrap();
    let response=json!({"msgId":format!("fake-msg-{}",body["clientId"])});
    state.calls.lock().unwrap().push((method,path,body));
    let (status,value)=state.reply.lock().unwrap().clone().unwrap_or((200,json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":response})).unwrap()})));
    (StatusCode::from_u16(status).unwrap(),Json(value)).into_response()
}
fn saved(root:&Fixture){
    write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&json!({"zpw_sek":"fake-cookie","uid":"fake-own","client":"pc","device_id":"fake-device","zpw_enk":KEY})).unwrap()).unwrap();
}
pub(super) async fn setup()->(Router,Fixture,FakeZalo,Capture,String){
    let state=Capture::new();let fake=FakeZalo::spawn(Router::new().fallback(fake).with_state(state.clone())).await;
    let root=Fixture::new();saved(&root);
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(fake.addr));
    let cookie=login_ok(&app).await;(app,root,fake,state,cookie)
}
#[tokio::test]
async fn text_user_group_mention_wire_sqlite_and_burst_ids(){
    let (app,_root,_fake,state,cookie)=setup().await;
    for (body,path,method) in [
        (json!({"message":"  fake-text  ","ttl":86400000}),"/api/message/sms","GET"),
        (json!({"message":"fake-group-text","type":"group","ttl":12345}),"/api/group/sendmsg","GET"),
        (json!({"message":"😀 @Tên","type":"group","ttl":456,"mentions":[{"uid":"fake-peer","name":"Tên"}]}),"/api/group/mention","POST")
    ] {
        let (code,_,result)=send(&app,"POST","/api/thread/g-raw-id/send",&cookie,body.to_string()).await;
        assert_eq!(code,200);assert_eq!(result["ok"],true);assert_eq!(result["ai_style"],false);assert!(result["recall_at"].is_null());
        assert_eq!(result["message"]["id"],result["data"]["msgId"]);
        let calls=state.calls.lock().unwrap();let (actual_method,actual_path,wire)=calls.last().unwrap();
        assert_eq!(actual_method,method);assert_eq!(actual_path,path);assert_eq!(wire["ttl"],body["ttl"]);assert!(wire["clientId"].is_u64());
        assert_eq!(wire[if body["type"]=="group"{"grid"}else{"toid"}],"g-raw-id");
        assert_eq!(wire.get("imei").is_some(),path!="/api/group/mention");
        if path.ends_with("mention"){assert_eq!(serde_json::from_str::<Value>(wire["mentionInfo"].as_str().unwrap()).unwrap()[0]["pos"],3);}
    }
    let history=send(&app,"GET","/api/thread/g-raw-id/history?type=group",&cookie,"").await.2;
    assert_eq!(history["messages"].as_array().unwrap().len(),2);
    let mut tasks=Vec::new();for _ in 0..50{let app=app.clone();let cookie=cookie.clone();tasks.push(tokio::spawn(async move {send(&app,"POST","/api/thread/fake-peer/send",&cookie,r#"{"message":"FAKE-CONTENT-MUST-NOT-BE-LOGGED"}"#).await.0}));}
    for task in tasks{assert_eq!(task.await.unwrap(),200);}
    let mut ids:Vec<_>=state.calls.lock().unwrap().iter().map(|(_,_,v)|v["clientId"].as_u64().unwrap()).collect();let count=ids.len();ids.sort_unstable();ids.dedup();assert_eq!(ids.len(),count);
}
#[tokio::test]
async fn send_auth_validation_and_upstream_errors_do_not_record(){
    let (app,root,_fake,state,cookie)=setup().await;
    assert_eq!(send(&app,"POST","/api/thread/fake/send","","{}").await.2,json!({"error":"chua_dang_nhap_app"}));
    for body in ["{}","{","[]",r#"{"message":1}"#,r#"{"message":"x","type":4}"#,r#"{"message":"x","ttl":-1}"#,r#"{"message":"x","type":"group","mentions":{}}"#]{
        assert_eq!(send(&app,"POST","/api/thread/fake/send",&cookie,body).await.0,400);
    }
    assert!(state.calls.lock().unwrap().is_empty());
    for (status,payload,expected) in [
        (503,json!({}),"zalo_http_status=503"),
        (200,json!({"error_code":114,"error_message":"FAKE-CONTENT-MUST-NOT-BE-LOGGED"}),"outer error_code=114"),
        (200,json!({"error_code":0,"data":"%%"}),"khong_giai_ma_duoc_phan_hoi"),
        (200,json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":801,"data":null})).unwrap()}),"inner error_code=801"),
        (200,json!({"error_code":0,"data":{}}),"zalo_khong_tra_ma_tin")
    ] {
        *state.reply.lock().unwrap()=Some((status,payload));
        let result=send(&app,"POST","/api/thread/fake/send",&cookie,r#"{"message":"fake-text"}"#).await;
        assert_eq!((result.0,result.2),(502,json!({"error":expected})));
    }
    assert_eq!(send(&app,"GET","/api/thread/fake/history",&cookie,"").await.2["messages"],json!([]));
    drop(app);let empty=router(root.config(&[]).unwrap());let cookie=login_ok(&empty).await;
    send(&empty,"POST","/api/zalo/logout",&cookie,"{}").await;
    assert_eq!(send(&empty,"POST","/api/thread/fake/send",&cookie,"{}").await.2,json!({"error":"chua_dang_nhap"}));
}
#[tokio::test]
async fn link_wire_metadata_ttl_and_no_fallback_on_error(){
    let (app,_root,_fake,state,cookie)=setup().await;
    for kind in ["user","group"] {
        let input=json!({"type":kind,"link":"https://example.invalid/fake","message":"fake-caption","title":"fake-title","desc":"fake-desc","thumbnail":"https://img.zdn.vn/fake","ttl":98765});
        let result=send(&app,"POST","/api/thread/g-raw/sendlink",&cookie,input.to_string()).await;
        assert_eq!(result.0,200);assert_eq!(result.2.as_object().unwrap().len(),4);
        let calls=state.calls.lock().unwrap();let (method,path,body)=calls.last().unwrap();
        assert_eq!(method,"POST");assert_eq!(path,if kind=="group"{"/api/group/sendlink"}else{"/api/message/link"});
        assert_eq!(body[if kind=="group"{"grid"}else{"toId"}],"g-raw");assert_eq!(body["ttl"],98765);
        assert_eq!(body["href"],input["link"]);assert_eq!(body["msg"],input["message"]);assert_eq!(body["title"],input["title"]);assert_eq!(body["desc"],input["desc"]);assert_eq!(body["thumb"],input["thumbnail"]);
        assert_eq!(body["mentionInfo"],if kind=="group"{"[]"}else{""});assert_eq!(body.get("visibility").is_some(),kind=="group");assert_eq!(body.get("imei").is_some(),kind=="group");
        assert!(body["clientId"].is_u64());for key in ["src","type","media"]{assert!(body.get(key).is_none());}
    }
    for body in ["{}",r#"{"link":" "}"#,r#"{"link":4}"#,r#"{"link":"x","message":true}"#]{assert_eq!(send(&app,"POST","/api/thread/fake/sendlink",&cookie,body).await.0,400);}
    let before=state.calls.lock().unwrap().len();*state.reply.lock().unwrap()=Some((500,json!({})));
    assert_eq!(send(&app,"POST","/api/thread/fake/sendlink",&cookie,r#"{"link":"https://example.invalid"}"#).await.0,502);
    assert_eq!(state.calls.lock().unwrap().len(),before+1);
}
#[tokio::test]
async fn explicit_styles_are_json_string_and_invalid_options_never_send(){
    let (app,_root,_fake,state,cookie)=setup().await;
    let input=json!({"message":"😀 fake","styles":[{"start":"0","len":"2","st":" b, i "}],"recall_after":"0"});
    assert_eq!(send(&app,"POST","/api/thread/fake/send",&cookie,input.to_string()).await.0,200);
    let wire=state.calls.lock().unwrap().last().unwrap().2.clone();assert!(wire["textProperties"].is_string());
    let styles:Value=serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();assert_eq!(styles,json!({"styles":[{"start":0,"len":2,"st":"b,i"}],"ver":0}));
    for input in [json!({"message":"x","styles":[{"start":0,"len":1,"st":"invented"}]}),json!({"message":"x","recall_after":-1}),json!({"message":"x","recall_after":"wrong"})]{
        assert_eq!(send(&app,"POST","/api/thread/fake/send",&cookie,input.to_string()).await.0,400);
    }
    assert_eq!(send(&app,"POST","/api/thread/fake/send",&cookie,r#"{"message":"x","recall_after":10}"#).await.0,501);
    assert_eq!(state.calls.lock().unwrap().len(),1);
}
