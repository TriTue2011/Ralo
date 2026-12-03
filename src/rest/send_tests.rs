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
    // Tra ttl «tin tự xoá» của hội thoại (chat.rs::conversation_ttl): không phải lượt gửi — không ghi vào calls, trả không hội thoại nào bật.
    if path.ends_with("/conv/autodelete/getConvers"){return Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":{"convers":[]}})).unwrap()})).into_response();}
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
    // 29/11 chủ máy «tôi đánh mới cũng bị»: bản lưu tin tự gửi phải mang mentions như tin nhận, không thì web không tô màu @Tên.
    let tagged=history["messages"].as_array().unwrap().iter().find(|m|m["text"]=="😀 @Tên").expect("tin gắn thẻ phải có trong lịch sử");
    assert_eq!((tagged["mentions"][0]["uid"].as_str(),tagged["mentions"][0]["pos"].as_u64(),tagged["mentions"][0]["len"].as_u64()),(Some("fake-peer"),Some(3),Some(4)));
    let mut tasks=Vec::new();for _ in 0..50{let app=app.clone();let cookie=cookie.clone();tasks.push(tokio::spawn(async move {send(&app,"POST","/api/thread/fake-peer/send",&cookie,r#"{"message":"FAKE-CONTENT-MUST-NOT-BE-LOGGED"}"#).await.0}));}
    for task in tasks{assert_eq!(task.await.unwrap(),200);}
    let mut ids:Vec<_>=state.calls.lock().unwrap().iter().map(|(_,_,v)|v["clientId"].as_u64().unwrap()).collect();let count=ids.len();ids.sort_unstable();ids.dedup();assert_eq!(ids.len(),count);
}

/// RALO-TRIEN-KHAI-1-4 (P1-10): tin dài chia theo ngân sách 3000 byte/tin; mention chỉ đi kèm đoạn
/// chứa nó (pos đã dời); tin > 150.000 ký tự lỗi trước khi gửi, không gửi lượt nào.
#[tokio::test]
async fn long_text_splits_at_3000_bytes_and_overlong_text_is_rejected_before_sending(){
    let (app,_root,_fake,state,cookie)=setup().await;
    // 3001 ASCII → 2 lượt gửi (3000+1), 2 bản ghi trong lịch sử, trả về parts=2.
    let long="a".repeat(3001);
    let (code,_,result)=send(&app,"POST","/api/thread/fake-peer/send",&cookie,json!({"message":long}).to_string()).await;
    assert_eq!(code,200);assert_eq!(result["parts"],json!(2));
    {
        let calls=state.calls.lock().unwrap();
        let sends:Vec<_>=calls.iter().filter(|(_,p,_)|p.ends_with("/sms")).collect();
        assert_eq!(sends.len(),2);
        assert_eq!(sends[0].2["message"].as_str().unwrap().len(),3000);
        assert_eq!(sends[1].2["message"].as_str().unwrap(),"a");
    }
    let history=send(&app,"GET","/api/thread/fake-peer/history",&cookie,"").await.2;
    assert_eq!(history["messages"].as_array().unwrap().len(),2);
    // Nhóm, mention ở đoạn 2: đoạn 1 đi /api/group/sendmsg (không mention), đoạn 2 đi
    // /api/group/mention với mentionInfo pos đã dời về 0.
    let text="x".repeat(2995)+" @Tên"+&"y".repeat(100);
    let (code,_,_)=send(&app,"POST","/api/thread/g-raw/send",&cookie,json!({"message":text,"type":"group","mentions":[{"uid":"fake-peer","name":"Tên"}]}).to_string()).await;
    assert_eq!(code,200);
    {
        let calls=state.calls.lock().unwrap();
        let plain:Vec<_>=calls.iter().filter(|(_,p,_)|p.ends_with("/api/group/sendmsg")).collect();
        let tagged:Vec<_>=calls.iter().filter(|(_,p,_)|p.ends_with("/api/group/mention")).collect();
        assert_eq!((plain.len(),tagged.len()),(1,1));
        assert_eq!(plain[0].2["message"].as_str().unwrap().len(),2996);
        let info:Value=serde_json::from_str(tagged[0].2["mentionInfo"].as_str().unwrap()).unwrap();
        assert_eq!(info,json!([{"pos":0,"uid":"fake-peer","len":4,"type":0}]));
    }
    // 150001 ký tự → 413 (JSON 64 KiB của REST chặn trước), không gửi lượt nào.
    // Giới hạn 150.000 ký tự của tầng chat được kiểm riêng trong chat.rs (send_text không
    // chạm mạng khi vượt giới hạn).
    let overlong="b".repeat(150001);
    let before=state.calls.lock().unwrap().len();
    assert_eq!(send(&app,"POST","/api/thread/fake-peer/send",&cookie,json!({"message":overlong}).to_string()).await.0,413);
    assert_eq!(state.calls.lock().unwrap().len(),before);
}
/// RALO-TRIEN-KHAI-1-4 (P1-5): gửi danh thiếp 1-1 + nhóm theo forwardContactOA của PC
/// (nhóm POST /api/group/contact cmd 11827, 1-1 POST /api/message/contact cmd 11774).
#[tokio::test]
async fn contact_wire_group_and_user_match_pc_forward_contact(){
    let (app,_root,_fake,state,cookie)=setup().await;
    for (kind,thread,path,grid_key) in [("user","fake-peer","/api/message/contact","toId"),("group","g123","/api/group/contact","grid")] {
        let input=json!({"type":kind,"contact_id":"fake-peer","name":"Fake Peer","avatar":"https://img.zdn.vn/fake-avt","qr_code_url":"https://qr.zdn.vn/fake","oa_short_link":"https://oa.zalo.me/fake","ttl":98765});
        let result=send(&app,"POST",&format!("/api/thread/{thread}/sendcontact"),&cookie,input.to_string()).await;
        assert_eq!(result.0,200,"{kind}: {}",result.2);
        let calls=state.calls.lock().unwrap();let (method,actual_path,body)=calls.last().unwrap();
        assert_eq!(method,"POST");assert_eq!(actual_path,path);
        assert_eq!(body[grid_key],if kind=="group"{"123"}else{"fake-peer"});
        assert_eq!(body["qrCodeUrl"],"https://qr.zdn.vn/fake");assert_eq!(body["oaShortLink"],"https://oa.zalo.me/fake");
        assert_eq!(body["contactId"],"fake-peer");assert_eq!(body["ttl"],98765);
        assert!(body["clientId"].is_u64());
        assert_eq!(body.get("visibility").is_some(),kind=="group");assert_eq!(body.get("imei").is_some(),kind=="group");
        assert_eq!(result.2["message"]["kind"],"contact");assert_eq!(result.2["message"]["text"],"Fake Peer");
    }
    let history=send(&app,"GET","/api/thread/g123/history?type=group",&cookie,"").await.2;
    let saved=history["messages"].as_array().unwrap().iter().find(|m|m["kind"]=="contact").expect("danh thiếp nhóm phải có trong lịch sử");
    assert_eq!(saved["raw"]["content"]["action"],"recommened.user");
    assert_eq!(saved["raw"]["content"]["params"],"fake-peer");
    // Thiếu contact_id / sai type → 400, không gửi.
    let before=state.calls.lock().unwrap().len();
    for body in [r#"{"type":"user"}"#,r#"{"type":"user","contact_id":""}"#,r#"{"type":"user","contact_id":4}"#,r#"{"type":"nhom","contact_id":"fake-peer"}"#]{
        assert_eq!(send(&app,"POST","/api/thread/fake-peer/sendcontact",&cookie,body).await.0,400,"{body}");
    }
    assert_eq!(state.calls.lock().unwrap().len(),before);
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
    for input in [
        json!({"message":"x","styles":[{"start":0,"len":1,"st":"invented"}]}),
        json!({"message":"x","recall_after":-1}),
        json!({"message":"x","recall_after":"wrong"}),
        json!({"message":"x","recall_after":86401}),
        json!({"message":"x","format":"html"}),
        json!({"message":"**x**","format":"markdown","styles":[{"start":0,"len":1,"st":"b"}]}),
    ] {
        assert_eq!(send(&app,"POST","/api/thread/fake/send",&cookie,input.to_string()).await.0,400);
    }
    assert_eq!(state.calls.lock().unwrap().len(),1);
}

#[tokio::test]
async fn b4_5_markdown_rich_text_emoji_style_emphasis_and_ai_markup_wire_contract() {
    let (app, _root, _fake, state, cookie) = setup().await;

    assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send", "", r#"{"message":"x"}"#).await.0, 401);
    assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send?account=unknown", &cookie, r#"{"message":"x"}"#).await.0, 404);

    // 1. Markdown + UTF-16 surrogate + group mentions
    let grp_body = json!({
        "type": "group",
        "message": "😀 **chào** @Tên {red}29°C{/}",
        "format": "markdown",
        "mentions": [{"uid": "fake-peer", "name": "Tên"}]
    });
    let (code, _, res) = send(&app, "POST", "/api/thread/g-rich/send", &cookie, grp_body.to_string()).await;
    assert_eq!(code, 200);
    assert_eq!(res["ok"], true);
    assert_eq!(res["ai_style"], false);
    assert!(res["recall_at"].is_null());
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, wire) = calls.last().unwrap();
        assert_eq!((method.as_str(), path.as_str()), ("POST", "/api/group/mention"));
        assert_eq!(wire["message"], "😀 chào @Tên 29°C");
        let mentions: Value = serde_json::from_str(wire["mentionInfo"].as_str().unwrap()).unwrap();
        assert_eq!(mentions[0]["pos"], 8);
        assert_eq!(mentions[0]["len"], 4);
        let tp: Value = serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();
        assert_eq!(
            tp,
            json!({"styles":[{"start":3,"len":4,"st":"b"},{"start":13,"len":4,"st":"c_db342e"}],"ver":0})
        );
    }

    // 2. auto_emphasis + emoji + zalo_emoji + auto_emoji
    let emp_body = json!({
        "message": "Nhiệt độ 29°C và **cao**",
        "format": "markdown",
        "auto_emphasis": "cam",
        "emoji": "warn",
        "zalo_emoji": "heart",
        "auto_emoji": true
    });
    assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send", &cookie, emp_body.to_string()).await.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let wire = &calls.last().unwrap().2;
        assert_eq!(wire["message"], "/-heart ⚠️ 🌡️ Nhiệt độ 29°C và cao");
        let tp: Value = serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();
        assert_eq!(
            tp,
            json!({"styles":[{"start":24,"len":4,"st":"c_f27806,b"},{"start":32,"len":3,"st":"c_f27806,b"}],"ver":0})
        );
    }

    // 3. style (heading/underline/size auto)
    let st_body = json!({
        "message": "Báo cáo\nXem https://example.invalid/x\n(ghi chú)",
        "style": {"heading": "auto", "underline": "auto", "size": "auto"}
    });
    assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send", &cookie, st_body.to_string()).await.0, 200);
    {
        let calls = state.calls.lock().unwrap();
        let wire = &calls.last().unwrap().2;
        let tp: Value = serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();
        assert_eq!(
            tp,
            json!({"styles":[{"start":0,"len":7,"st":"f_18,b"},{"start":12,"len":25,"st":"u"},{"start":38,"len":9,"st":"f_13"}],"ver":0})
        );
    }

    // 4. ai_markup accepted vs rejected (tampered text)
    let ai_ok = json!({
        "message": "Nhiệt độ 29°C",
        "ai_markup": "🌡️ Nhiệt độ **{red}29°C{/}**",
        "style": {"bold": "auto", "color": "green", "heading": "auto"},
        "auto_emoji": true
    });
    let (code_ok, _, res_ok) = send(&app, "POST", "/api/thread/fake-peer/send", &cookie, ai_ok.to_string()).await;
    assert_eq!(code_ok, 200);
    assert_eq!(res_ok["ai_style"], true);
    {
        let calls = state.calls.lock().unwrap();
        let wire = &calls.last().unwrap().2;
        assert_eq!(wire["message"], "🌡️ Nhiệt độ 29°C");
        let tp: Value = serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();
        assert_eq!(
            tp,
            json!({"styles":[{"start":0,"len":13,"st":"c_15a85f"},{"start":13,"len":4,"st":"c_db342e,b"}],"ver":0})
        );
    }

    let ai_bad = json!({
        "message": "Nhiệt độ 29°C",
        "ai_markup": "Nhiệt độ 30°C",
        "auto_emphasis": "red"
    });
    let (code_bad, _, res_bad) = send(&app, "POST", "/api/thread/fake-peer/send", &cookie, ai_bad.to_string()).await;
    assert_eq!(code_bad, 200);
    assert_eq!(res_bad["ai_style"], false);
    {
        let calls = state.calls.lock().unwrap();
        let wire = &calls.last().unwrap().2;
        assert_eq!(wire["message"], "Nhiệt độ 29°C");
        let tp: Value = serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();
        assert_eq!(tp, json!({"styles":[{"start":9,"len":4,"st":"c_db342e,b"}],"ver":0}));
    }

    // 5. Invalid options return 400 without touching upstream
    let before = state.calls.lock().unwrap().len();
    for bad_input in [
        json!({"message": "x", "format": "html"}),
        json!({"message": "x", "zalo_emoji": "khong_co"}),
        json!({"message": "x", "emoji": "ascii_bad"}),
        json!({"message": "x", "style": {"font": "bad"}}),
        json!({"message": "1", "auto_emphasis": "purple"}),
        json!({"message": "hi", "styles": [{"start": 0, "len": 2, "st": "b"}], "emoji": "ok"}),
        json!({"message": "hi", "styles": [{"start": 0, "len": 2, "st": "b"}], "auto_emphasis": true}),
        json!({"message": "hi", "styles": [{"start": 0, "len": 2, "st": "b"}], "style": {"bold": "on"}}),
    ] {
        assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send", &cookie, bad_input.to_string()).await.0, 400, "{bad_input}");
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b4_5_recall_after_auto_undo_retry_restart_and_account_isolation() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use tower::ServiceExt;

    #[derive(Clone)]
    struct MultiRecallFake {
        calls: Arc<Mutex<Vec<(String, String, String, Value)>>>,
        undo_fails_left: Arc<AtomicUsize>,
    }

    async fn fake_zalo(State(fake): State<MultiRecallFake>, request: Request) -> Response {
        let method = request.method().to_string();
        let path = request.uri().path().to_owned();
        let uid = match request.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()) {
            Some("zpw_sek=fake-cookie-one") => "one",
            Some("zpw_sek=fake-cookie-two") => "two",
            other => panic!("unexpected cookie: {other:?}"),
        };
        let query = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
        let q: std::collections::HashMap<_, _> = query.query_pairs().into_owned().collect();
        let encoded = if request.method() == Method::GET {
            q["params"].clone()
        } else {
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let form = reqwest::Url::parse(&format!("http://fake.invalid/?{}", String::from_utf8(bytes.to_vec()).unwrap())).unwrap();
            form.query_pairs().find(|(k, _)| k == "params").unwrap().1.into_owned()
        };
        let body = crypto::postlogin(&json!({"data": encoded}), KEY).unwrap();
        fake.calls.lock().unwrap().push((uid.to_owned(), method, path.clone(), body.clone()));
        if path.ends_with("/api/message/undo")
            && uid == "one"
            && fake.undo_fails_left.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1)).is_ok()
        {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code": 500}))).into_response();
        }
        let resp = json!({"msgId": format!("fake-mid-{uid}-{}", body["clientId"])});
        Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": resp})).unwrap()})).into_response()
    }

    let fake_state = MultiRecallFake {
        calls: Arc::new(Mutex::new(Vec::new())),
        undo_fails_left: Arc::new(AtomicUsize::new(1)),
    };
    let fake = FakeZalo::spawn(Router::new().fallback(fake_zalo).with_state(fake_state.clone())).await;

    let root = Fixture::new();
    let extra = crate::accounts::Accounts::open(&root.0, None).prepare_additional("two").unwrap();
    for (uid, dir) in [("one", &root.0), ("two", &extra)] {
        write_private_atomic(
            &dir.join("session.json"),
            &serde_json::to_vec(&json!({
                "uid": uid,
                "zpw_sek": format!("fake-cookie-{uid}"),
                "zpw_enk": KEY,
                "device_id": format!("dev-{uid}"),
                "client": "pc"
            })).unwrap(),
        ).unwrap();
    }

    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let cfg = root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_RECALL_POLL_MS", "20")]).unwrap();
    let app = router_with_endpoints(cfg, endpoints.clone());
    let cookie = login_ok(&app).await;

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let r1 = send(&app, "GET", "/api/thread/fake-peer/history?account=one", &cookie, "").await.0;
            let r2 = send(&app, "GET", "/api/thread/fake-peer/history?account=two", &cookie, "").await.0;
            if r1 == 200 && r2 == 200 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();

    // Auth & IDOR checks
    assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send", "", r#"{"message":"x","recall_after":1}"#).await.0, 401);
    assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send?account=unknown", &cookie, r#"{"message":"x","recall_after":1}"#).await.0, 404);
    assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send?account=..", &cookie, r#"{"message":"x","recall_after":1}"#).await.0, 404);
    for bad in [-1, 86401] {
        assert_eq!(send(&app, "POST", "/api/thread/fake-peer/send", &cookie, json!({"message":"x","recall_after":bad}).to_string()).await.0, 400);
        assert_eq!(send(&app, "POST", "/api/thread/fake-peer/sendlink", &cookie, json!({"link":"https://example.invalid","recall_after":bad}).to_string()).await.0, 400);
    }
    let mp_bad = b"--r\r\nContent-Disposition: form-data; name=\"recall_after\"\r\n\r\n86401\r\n--r\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n\r\nhi\r\n--r--\r\n";
    for endpoint in ["sendfile", "sendvoice"] {
        let req = HttpRequest::builder()
            .method("POST")
            .uri(format!("/api/thread/fake-peer/{endpoint}"))
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=r")
            .body(Body::from(mp_bad.to_vec()))
            .unwrap();
        assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 400);
    }
    assert!(fake_state.calls.lock().unwrap().is_empty());

    // 1. Send message on account one (recall_after: 1, fails once then retries +5s) & link on group & message on account two
    let (c1, _, r1) = send(&app, "POST", "/api/thread/fake-peer/send?account=one", &cookie, r#"{"message":"TIN-BI-MAT-RECALL","recall_after":1}"#).await;
    assert_eq!(c1, 200);
    assert!(r1["recall_at"].as_f64().unwrap() > 0.0);
    let mid_one = r1["data"]["msgId"].as_str().unwrap().to_owned();

    let (c_grp, _, r_grp) = send(&app, "POST", "/api/thread/fake-grp/sendlink?account=one", &cookie, r#"{"type":"group","link":"https://example.invalid/r","recall_after":1}"#).await;
    assert_eq!(c_grp, 200);
    assert!(r_grp["recall_at"].as_f64().unwrap() > 0.0);
    let mid_grp = r_grp["data"]["msgId"].as_str().unwrap().to_owned();

    let (c2, _, r2) = send(&app, "POST", "/api/thread/fake-peer/send?account=two", &cookie, r#"{"message":"TIN-HAI","recall_after":1}"#).await;
    assert_eq!(c2, 200);
    assert!(r2["recall_at"].as_f64().unwrap() > 0.0);

    // recall_queue.json exists with 0600, has no plaintext message content, and is isolated per account
    let q_one = root.0.join("recall_queue.json");
    let q_two = extra.join("recall_queue.json");
    assert!(q_one.is_file() && q_two.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&q_one).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&q_two).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let q_raw = std::fs::read_to_string(&q_one).unwrap();
    assert!(!q_raw.contains("TIN-BI-MAT-RECALL"));
    assert!(q_raw.contains(&mid_one));

    // Wait for auto-undo (including retry on one/user) + group undomsg + two/user
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let calls = fake_state.calls.lock().unwrap();
            let one_undos = calls.iter().filter(|(u, _, p, b)| u == "one" && p == "/api/message/undo" && b["msgId"] == mid_one).count();
            let grp_undos = calls.iter().filter(|(u, _, p, b)| u == "one" && p == "/api/group/undomsg" && b["msgId"] == mid_grp).count();
            let two_undos = calls.iter().filter(|(u, _, p, _)| u == "two" && p == "/api/message/undo").count();
            if one_undos >= 2 && grp_undos >= 1 && two_undos >= 1 {
                break;
            }
            drop(calls);
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.unwrap();

    {
        let calls = fake_state.calls.lock().unwrap();
        let grp_undo = &calls.iter().find(|(u, _, p, _)| u == "one" && p == "/api/group/undomsg").unwrap().3;
        assert_eq!(grp_undo["grid"], "fake-grp");
        assert_eq!(grp_undo["visibility"], 0);
        assert_eq!(grp_undo["imei"], "dev-one");
        assert!(grp_undo["cliMsgIdUndo"].is_u64());
    }

    // Chờ ≥ recall_after(1s) + RETRY_GAP(5s) của lần thử lại sau khi lần thu hồi đầu trên tài khoản one thất bại; 3 s không bao giờ đủ.
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let h_one = send(&app, "GET", "/api/thread/fake-peer/history?account=one", &cookie, "").await.2;
            let h_grp = send(&app, "GET", "/api/thread/fake-grp/history?account=one&type=group", &cookie, "").await.2;
            let h_two = send(&app, "GET", "/api/thread/fake-peer/history?account=two", &cookie, "").await.2;
            if h_one["messages"][0]["recalled"] == true
                && h_grp["messages"][0]["recalled"] == true
                && h_two["messages"][0]["recalled"] == true
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();

    // 2. Restart persistence: schedule recall_after=1, drop app immediately, restart, and verify auto-recall completes
    let (cr, _, rr) = send(&app, "POST", "/api/thread/fake-restart/send?account=one", &cookie, r#"{"message":"TIN-KHOI-DONG-LAI","recall_after":1}"#).await;
    assert_eq!(cr, 200);
    let mid_restart = rr["data"]["msgId"].as_str().unwrap().to_owned();
    assert!(std::fs::read_to_string(&q_one).unwrap().contains(&mid_restart));
    drop(app);

    let cfg2 = root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_RECALL_POLL_MS", "20")]).unwrap();
    let app2 = router_with_endpoints(cfg2, endpoints);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let h = send(&app2, "GET", "/api/thread/fake-restart/history?account=one", &cookie, "").await;
            if h.0 == 200 && h.2["messages"].as_array().is_some_and(|m| m.first().is_some_and(|x| x["recalled"] == true)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.unwrap();
}

#[test]
fn album_gui_di_giu_vi_tri_album_trong_ban_ghi_tu_gui() {
    // Bên nhận nhận từ Zalo raw.content.params {group_layout_id,id_in_group,total_item_in_group,is_group_layout};
    // bản ghi tự gửi phải có đúng các khoá đó thì giao diện bên gửi mới gom thành album (albumOf trong app.js).
    let bundle=json!({"groupLayoutId":"1795700000000","totalItemInGroup":3,"isGroupLayout":1,"idInGroup":2,"width":640,"height":480});
    let content=super::send::album_params_for_test(&bundle).unwrap();
    assert_eq!(content["params"]["group_layout_id"],"1795700000000");
    assert_eq!(content["params"]["id_in_group"],2);
    assert_eq!(content["params"]["total_item_in_group"],3);
    assert_eq!(content["params"]["is_group_layout"],1);
    assert!(super::send::album_params_for_test(&json!({"width":640})).is_none(), "ảnh lẻ không có dấu album");
}

#[tokio::test]
async fn sendfile_chan_duoi_thuc_thi_va_mime_anh_nhu_duong_service() {
    // B5: trước phiếu này sendfile không chặn đuôi thực thi (chỉ đường
    // service chặn); sau phiếu này cả hai đường dùng chung upload_policy.
    // Trên mã cũ, case .exe này không bị chặn ở REST mà đi tiếp tới
    // upstream — test đỏ (không trả 400); trên mã mới trả 400 và không
    // gọi upstream lần nào.
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use tower::ServiceExt;
    let (app, _root, _fake, state, cookie) = setup().await;
    let post = |body: Vec<u8>| {
        HttpRequest::builder()
            .method("POST")
            .uri("/api/thread/fake-peer/sendfile")
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=r")
            .body(Body::from(body))
            .unwrap()
    };
    let exe = b"--r\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.exe\"\r\nContent-Type: application/octet-stream\r\n\r\nhi\r\n--r--\r\n".to_vec();
    let res = app.clone().oneshot(post(exe)).await.unwrap();
    assert_eq!(res.status(), 400);
    let body = axum::body::to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["error"], "dinh_dang_tep_bi_chan");
    assert!(state.calls.lock().unwrap().is_empty(), "file bi chan khong duoc goi upstream");

    // Ảnh có magic bytes JPEG thật nhưng khai MIME ngoài danh sách cho phép.
    let mut photo = b"--r\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\nphoto\r\n--r\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.jpg\"\r\nContent-Type: image/gif\r\n\r\n".to_vec();
    photo.extend_from_slice(b"\xff\xd8\xff fake-jpeg");
    photo.extend_from_slice(b"\r\n--r--\r\n");
    let res = app.clone().oneshot(post(photo)).await.unwrap();
    assert_eq!(res.status(), 400);
    let body = axum::body::to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["error"], "mime_anh_khong_hop_le");
    assert!(state.calls.lock().unwrap().is_empty(), "anh mime la khong duoc goi upstream");
}

/// RALO-TRIEN-KHAI-2-4: tin dài 3001 ký tự, đoạn 1 tới Zalo, đoạn 2 lỗi MẠNG (máy giả cắt
/// kết nối giữa chừng) → lịch sử vẫn có đoạn 1, API trả partial + phần còn lại; gửi lại
/// phần còn lại thì chỉ gửi đoạn 2, không gửi trùng đoạn 1.
#[tokio::test]
async fn long_text_partial_network_failure_keeps_first_part_and_retry_sends_only_remainder(){
    use std::sync::atomic::{AtomicUsize,Ordering};
    #[derive(Clone)]
    struct Flaky { sends:Arc<AtomicUsize>, calls:Arc<Mutex<Vec<(String,Value)>>> }
    async fn flaky(State(state):State<Flaky>,request:Request)->Response {
        let path=request.uri().path().to_owned();
        if path.ends_with("/conv/autodelete/getConvers"){return Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":{"convers":[]}})).unwrap()})).into_response();}
        let query=reqwest::Url::parse(&format!("http://fake.invalid{}",request.uri())).unwrap();
        let q:std::collections::HashMap<_,_>=query.query_pairs().into_owned().collect();
        let encoded=if request.method()==Method::GET {q["params"].clone()}else{
            let bytes=to_bytes(request.into_body(),1024*1024).await.unwrap();
            let form=reqwest::Url::parse(&format!("http://fake.invalid/?{}",String::from_utf8(bytes.to_vec()).unwrap())).unwrap();
            form.query_pairs().find(|(k,_)|k=="params").unwrap().1.into_owned()
        };
        let body=crypto::postlogin(&json!({"data":encoded}),KEY).unwrap();
        state.calls.lock().unwrap().push((path.clone(),body.clone()));
        // Lượt gửi thứ 2: cắt kết nối giữa chừng (thân trả về lỗi) → phía gửi thấy lỗi mạng, không phải lỗi Zalo.
        if state.sends.fetch_add(1,Ordering::Relaxed)==1 {
            let stream=futures_util::stream::once(async {Err::<axum::body::Bytes,std::io::Error>(std::io::Error::new(std::io::ErrorKind::ConnectionReset,"fake-reset"))});
            return (StatusCode::OK,axum::body::Body::from_stream(stream)).into_response();
        }
        let response=json!({"msgId":format!("fake-msg-{}",body["clientId"])});
        Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":response})).unwrap()})).into_response()
    }
    let state=Flaky {sends:Arc::new(AtomicUsize::new(0)),calls:Arc::new(Mutex::new(Vec::new()))};
    let fake=FakeZalo::spawn(Router::new().fallback(flaky).with_state(state.clone())).await;
    let root=Fixture::new();saved(&root);
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(fake.addr));
    let cookie=login_ok(&app).await;
    let long="a".repeat(3001);
    let (code,_,result)=send(&app,"POST","/api/thread/fake-peer/send",&cookie,json!({"message":long}).to_string()).await;
    assert_eq!(code,502,"lỗi mạng ở đoạn 2 phải trả 502: {result}");
    assert_eq!(result["error"],"loi_ket_noi_zalo","{result}");
    assert_eq!(result["partial"],true,"{result}");
    assert_eq!(result["sent_parts"],1,"{result}");
    assert_eq!(result["parts"],2,"{result}");
    assert_eq!(result["remaining"],"a","retry chỉ gửi đoạn 2: {result}");
    assert_eq!(result["sent"].as_array().unwrap().len(),1,"{result}");
    assert_eq!(result["sent"][0]["text"].as_str().unwrap().len(),3000,"{result}");
    // Lịch sử có đoạn 1 dù đoạn 2 lỗi.
    let history=send(&app,"GET","/api/thread/fake-peer/history",&cookie,"").await.2;
    let messages=history["messages"].as_array().unwrap();
    assert_eq!(messages.len(),1,"lịch sử phải có đoạn 1: {history}");
    assert_eq!(messages[0]["text"].as_str().unwrap().len(),3000);
    // Retry đúng phần còn lại: chỉ 1 lượt gửi nữa, đoạn 1 không bị gửi trùng.
    let (code,_,_)=send(&app,"POST","/api/thread/fake-peer/send",&cookie,json!({"message":result["remaining"]}).to_string()).await;
    assert_eq!(code,200);
    let calls=state.calls.lock().unwrap();
    let sends:Vec<_>=calls.iter().filter(|(p,_)|p.ends_with("/sms")).collect();
    assert_eq!(sends.len(),3,"2 lượt lần đầu (1 OK + 1 lỗi mạng) + 1 lượt retry: {sends:?}");
    assert_eq!(sends.iter().filter(|(_,b)|b["message"].as_str().unwrap().len()==3000).count(),1,"đoạn 1 chỉ gửi đúng 1 lần");
    assert_eq!(sends[2].1["message"],"a");
    let history=send(&app,"GET","/api/thread/fake-peer/history",&cookie,"").await.2;
    assert_eq!(history["messages"].as_array().unwrap().len(),2,"sau retry lịch sử đủ 2 đoạn");
}
