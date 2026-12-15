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
    let encoded=if request.method()==Method::GET || q.contains_key("params") {q["params"].clone()}else{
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
    // 14/12: tin ttl 456 ms đã hết hạn lúc đọc ⇒ mặc định bị ẩn như Zalo; đọc kèm tin hết hạn để kiểm đủ 2 bản lưu
    let history=send(&app,"GET","/api/thread/g-raw-id/history?type=group&include_expired=1",&cookie,"").await.2;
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
        let encoded=if request.method()==Method::GET || q.contains_key("params") {q["params"].clone()}else{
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

#[tokio::test]
async fn auto_delete_ttl_wire_and_durable_jobs() {
    let (app,root,_fake,state,cookie)=setup().await;
    let (status,_,sent)=send(&app,"POST","/api/thread/fake-peer/send",&cookie,json!({"message":"TTL","tu_xoa_sau":"90s"}).to_string()).await;
    assert_eq!(status,200);assert_eq!(state.calls.lock().unwrap().last().unwrap().2["ttl"],90000);
    let mid=sent["message"]["id"].clone();
    let (status,_,job)=send(&app,"POST","/api/auto-delete/hen",&cookie,json!({"thread_id":"fake-peer","message_id":mid,"sau":"1h","che_do":"phia_toi"}).to_string()).await;
    assert_eq!(status,200,"{job}");
    let disk:Value=serde_json::from_slice(&std::fs::read(root.0.join("auto_delete.json")).unwrap()).unwrap();assert_eq!(disk["jobs"][0]["id"],job["id"]);
    assert_eq!(send(&app,"POST","/api/auto-delete/huy",&cookie,json!({"id":job["id"]}).to_string()).await.0,200);
    assert_eq!(send(&app,"POST","/api/auto-delete/hen",&cookie,json!({"thread_id":"fake-peer","message_id":mid,"luc":0,"sau":"1m"}).to_string()).await.0,400);
    assert_eq!(send(&app,"POST","/api/auto-delete/hen",&cookie,json!({"thread_id":"fake-peer","message_id":mid,"luc":0,"che_do":"phia_toi"}).to_string()).await.0,200);
    tokio::time::timeout(std::time::Duration::from_secs(10),async {
        loop { let (_,_,q)=send(&app,"GET","/api/auto-delete",&cookie,"").await;
            if q["jobs"][1]["status"]!="pending" {assert_eq!(q["jobs"][1]["result"],"phia_toi","{q}");break;}
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }).await.unwrap();
    let calls=state.calls.lock().unwrap();let body=&calls.iter().find(|c|c.1.ends_with("/api/message/delete")).unwrap().2;
    assert_eq!(body["onlyMe"],1);assert_eq!(body["msgs"][0]["globalMsgId"],mid);
}

#[tokio::test]
async fn auto_delete_options_preview_validation_ttl_errors_and_session_status() {
    let (app, _root, _fake, state, cookie) = setup().await;

    // 1. /api/auto-delete/options requires auth (401) and returns catalog (200).
    assert_eq!(send(&app, "GET", "/api/auto-delete/options", "", "").await.0, 401);
    let (code, _, opts) = send(&app, "GET", "/api/auto-delete/options", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(opts["hoi_thoai_ngay"], json!([0, 1, 7, 14]));
    assert_eq!(opts["che_do"], json!(["auto", "hai_phia", "phia_toi", "thu_hoi"]));
    for mode in ["auto", "hai_phia", "phia_toi", "thu_hoi"] {
        assert!(
            opts["mo_ta_che_do"][mode].as_str().is_some_and(|s| !s.is_empty()),
            "{opts}"
        );
    }
    assert_eq!(opts["mac_dinh_quy_tac"], "phia_toi");
    assert_eq!(opts["mac_dinh_hen"], "auto");

    // 2. Empty/whitespace/null tu_xoa_sau is treated as unset (allowed, ttl=0).
    for empty_ttl in [json!(""), json!("   "), Value::Null] {
        let (code, _, res) = send(
            &app,
            "POST",
            "/api/thread/fake-peer/send",
            &cookie,
            json!({"message": "tin binh thuong", "tu_xoa_sau": empty_ttl}).to_string(),
        )
        .await;
        assert_eq!(code, 200, "{res}");
        assert_eq!(state.calls.lock().unwrap().last().unwrap().2["ttl"], 0);
    }

    // 3. Send a message so we can test xem_truoc and validation.
    let (code, _, sent) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "tin cho xem truoc"}).to_string(),
    )
    .await;
    assert_eq!(code, 200);
    let mid = sent["message"]["id"].clone();

    // Empty message_id and invalid che_do/id are rejected with 400 without touching upstream.
    let before = state.calls.lock().unwrap().len();
    for bad_body in [
        json!({"thread_id": "fake-peer", "message_id": "", "sau": "1h"}),
        json!({"thread_id": "fake-peer", "message_id": "   ", "sau": "1h"}),
    ] {
        assert_eq!(
            send(&app, "POST", "/api/auto-delete/hen", &cookie, bad_body.to_string()).await.0,
            400,
            "{bad_body}"
        );
    }
    let (bad_mode_code, _, bad_mode_err) = send(
        &app,
        "POST",
        "/api/auto-delete/hen",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid, "sau": "1h", "che_do": "sai"}).to_string(),
    )
    .await;
    assert_eq!(bad_mode_code, 400, "{bad_mode_err}");
    assert!(
        bad_mode_err["error"].as_str().unwrap().contains("thu_hoi"),
        "{bad_mode_err}"
    );
    assert_eq!(
        send(&app, "POST", "/api/auto-delete/xem_truoc", &cookie, json!({"thread_id": "fake-peer", "message_id": ""}).to_string()).await.0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/auto-delete/huy", &cookie, json!({"id": 0}).to_string()).await.0,
        400
    );
    assert_eq!(state.calls.lock().unwrap().len(), before);

    // 4. xem_truoc returns strategy preview without scheduling a job.
    let (code, _, preview_auto) = send(
        &app,
        "POST",
        "/api/auto-delete/xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid, "che_do": "auto"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{preview_auto}");
    assert_eq!(preview_auto["ok"], true);
    assert_eq!(preview_auto["message_id"], mid);
    assert_eq!(preview_auto["preview"]["strategy"], "phia_toi");
    assert_eq!(preview_auto["preview"]["scope"], "phia_toi");
    assert_eq!(preview_auto["preview"]["two_sided"], false);

    let (code, _, preview_thu_hoi) = send(
        &app,
        "POST",
        "/api/auto-delete/xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid, "che_do": "thu_hoi"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{preview_thu_hoi}");
    assert_eq!(preview_thu_hoi["preview"]["strategy"], "thu_hoi");
    assert_eq!(preview_thu_hoi["preview"]["scope"], "thu_hoi");
    assert_eq!(preview_thu_hoi["preview"]["two_sided"], true);

    let (code, _, preview_hai_phia) = send(
        &app,
        "POST",
        "/api/auto-delete/xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid, "che_do": "hai_phia"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{preview_hai_phia}");
    assert_eq!(preview_hai_phia["preview"]["strategy"], "khong_the_hai_phia");
    assert_eq!(preview_hai_phia["preview"]["scope"], "khong_the_hai_phia");
    assert_eq!(preview_hai_phia["preview"]["two_sided"], false);

    let (code, _, preview_only) = send(
        &app,
        "POST",
        "/api/auto-delete/xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid, "che_do": "phia_toi"}).to_string(),
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(preview_only["preview"]["strategy"], "phia_toi");
    assert_eq!(preview_only["preview"]["two_sided"], false);

    let (code, _, job_thu_hoi) = send(
        &app,
        "POST",
        "/api/auto-delete/hen",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid, "sau": "1h", "che_do": "thu_hoi"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{job_thu_hoi}");
    assert_eq!(job_thu_hoi["mode"], "thu_hoi");
    assert_eq!(job_thu_hoi["strategy_preview"]["strategy"], "thu_hoi");

    // 5. Upstream error preserves raw error without explicit TTL vs TTL hint with explicit TTL.
    *state.reply.lock().unwrap() = Some((
        200,
        json!({"error_code": 114, "error_message": "FAKE-ERR"}),
    ));
    let (code, _, non_ttl_err) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "thuong"}).to_string(),
    )
    .await;
    assert_eq!((code, non_ttl_err), (502, json!({"error": "outer error_code=114"})));

    let (code, _, ttl_err) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "co ttl", "tu_xoa_sau": "90s"}).to_string(),
    )
    .await;
    assert_eq!(code, 502);
    assert_eq!(
        ttl_err,
        json!({"error": "Zalo từ chối thời lượng tự xoá hoặc yêu cầu gửi tin: outer error_code=114"})
    );

    // 6. /api/status includes sessions.pc_web, sessions.phone, health.session_type, health.last_transport_end.
    let (code, _, st) = send(&app, "GET", "/api/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(st["sessions"]["pc_web"]["logged_in"], true);
    assert_eq!(st["sessions"]["pc_web"]["client"], "pc");
    assert!(st["sessions"]["pc_web"]["sync"].is_string());
    assert!(st["sessions"]["pc_web"]["sync_error"].is_string());
    assert!(st["sessions"]["pc_web"]["keepalive"].is_string());
    assert!(st["sessions"]["pc_web"]["session_end_notice"].is_string());
    assert_eq!(st["sessions"]["phone"]["logged_in"], false);
    assert_eq!(st["health"]["session_type"], "pc_web");
    assert!(st["health"].get("last_transport_end").is_some());
}

#[tokio::test]
async fn auto_delete_zero_id_rejected_and_quote_message_separates_ttl_and_tu_xoa_sau() {
    let (app, _root, _fake, state, cookie) = setup().await;

    // 1. /api/auto-delete/hen with "0" must return 400 (Store::deletion_message rejects "0").
    let before = state.calls.lock().unwrap().len();
    let (code, _, body) = send(
        &app,
        "POST",
        "/api/auto-delete/hen",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": "0", "sau": "1h"}).to_string(),
    )
    .await;
    assert_eq!(code, 400, "{body}");
    assert_eq!(state.calls.lock().unwrap().len(), before);

    // 2. quote_message with both ttl and tu_xoa_sau sends qmsgTTL = ttl and ttl = tu_xoa_sau * 1000.
    let (code, _, res) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "thread_id": "fake-peer",
            "msg_id": "fake-mid",
            "text": "reply",
            "qmsg_owner": "fake-peer",
            "qmsg_cli_id": "123",
            "ttl": 5000,
            "tu_xoa_sau": "90s"
        })
        .to_string(),
    )
    .await;
    assert_eq!(code, 200, "{res}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, wire) = calls.last().unwrap();
        assert_eq!(path, "/api/message/quote");
        assert_eq!(wire["qmsgTTL"], 5000);
        assert_eq!(wire["ttl"], 90000);
    }

    // Invalid ttl for qmsgTTL returns 400 without touching upstream even when tu_xoa_sau is valid.
    let before = state.calls.lock().unwrap().len();
    let (code, _, _) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "thread_id": "fake-peer",
            "msg_id": "fake-mid",
            "text": "reply",
            "qmsg_owner": "fake-peer",
            "qmsg_cli_id": "123",
            "ttl": "bad",
            "tu_xoa_sau": "90s"
        })
        .to_string(),
    )
    .await;
    assert_eq!(code, 400);
    assert_eq!(state.calls.lock().unwrap().len(), before);
}

#[tokio::test]
async fn svc_auto_delete_ngay_sticker_ttl_and_quote_zero_qmsg_ttl() {
    let (app, _root, _fake, state, cookie) = setup().await;

    // 1. update_auto_delete_chat: ngay=7 -> ttl=604_800_000; invalid ngay=3 -> 400; conflict ttl+ngay -> 400.
    let (code, _, res) = send(
        &app,
        "POST",
        "/api/svc/update_auto_delete_chat",
        &cookie,
        json!({"thread_id": "fake-peer", "type": "user", "ngay": 7}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{res}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, wire) = calls.last().unwrap();
        assert_eq!(path, "/api/conv/autodelete/updateConvers");
        assert_eq!(wire["ttl"], 604_800_000_u64);
    }

    let before = state.calls.lock().unwrap().len();
    for bad_body in [
        json!({"thread_id": "fake-peer", "type": "user", "ngay": 3}),
        json!({"thread_id": "fake-peer", "type": "user", "ttl": 86_400_000_u64, "ngay": 7}),
    ] {
        let (code, _, res) = send(
            &app,
            "POST",
            "/api/svc/update_auto_delete_chat",
            &cookie,
            bad_body.to_string(),
        )
        .await;
        assert_eq!(code, 400, "{res}");
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);

    // 2. send_sticker with tu_xoa_sau: "90s" sends ttl=90000.
    let (code, _, res) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({"thread_id": "fake-peer", "type": "user", "sticker_id": "123", "tu_xoa_sau": "90s"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{res}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, wire) = calls.last().unwrap();
        assert_eq!(path, "/api/message/sticker");
        assert_eq!(wire["ttl"], 90_000_u64);
    }

    // 3. quote_message 1-1 with ttl: 0 + tu_xoa_sau: "90s" sends qmsgTTL=0 and ttl=90000;
    //    without tu_xoa_sau, ttl only populates qmsgTTL and does not leak into reply ttl.
    let (code, _, res) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "thread_id": "fake-peer",
            "msg_id": "fake-mid",
            "text": "reply",
            "qmsg_owner": "fake-peer",
            "qmsg_cli_id": "123",
            "ttl": 0,
            "tu_xoa_sau": "90s"
        })
        .to_string(),
    )
    .await;
    assert_eq!(code, 200, "{res}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, wire) = calls.last().unwrap();
        assert_eq!(path, "/api/message/quote");
        assert_eq!(wire["qmsgTTL"], 0);
        assert_eq!(wire["ttl"], 90_000_u64);
    }

    let (code, _, res) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "thread_id": "fake-peer",
            "msg_id": "fake-mid",
            "text": "reply",
            "qmsg_owner": "fake-peer",
            "qmsg_cli_id": "123",
            "ttl": 5000
        })
        .to_string(),
    )
    .await;
    assert_eq!(code, 200, "{res}");
    {
        let calls = state.calls.lock().unwrap();
        let (_, path, wire) = calls.last().unwrap();
        assert_eq!(path, "/api/message/quote");
        assert_eq!(wire["qmsgTTL"], 5000);
        assert!(wire.get("ttl").is_none(), "{wire}");
    }
}

#[tokio::test]
async fn auto_delete_rule_defaults_and_preview_is_read_only() {
    let (app, root, _fake, _state, cookie) = setup().await;

    // 1. quy_tac_xem_truoc mặc định che_do = "phia_toi" và hoàn toàn read-only.
    let (code, _, res_1d) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac_xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "giu_toi_da": "1d"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{res_1d}");
    assert_eq!(res_1d["ok"], true);
    assert_eq!(res_1d["che_do"], "phia_toi");
    assert_eq!(res_1d["tong"], 0u64);
    assert_eq!(res_1d["chac_hai_phia"], 0u64);
    assert_eq!(res_1d["co_the_hai_phia"], 0u64);
    assert_eq!(res_1d["chi_phia_toi"], 0u64);
    assert_eq!(res_1d["giu_nguyen"], 0u64);
    assert!(res_1d["tom_tat"].as_str().unwrap().contains("1 ngày"), "{res_1d}");

    let (code, _, res_0) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac_xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "giu_toi_da": 0}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{res_0}");
    assert_eq!(res_0["ok"], true);
    assert_eq!(res_0["che_do"], "phia_toi");
    assert_eq!(res_0["tong"], 0u64);
    assert_eq!(res_0["tom_tat"], "Tắt quy tắc tự xoá: không xoá tin nhắn nào.");

    assert!(!root.0.join("auto_delete.json").exists());
    let (code, _, list_empty) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(list_empty["rules"], json!([]));

    // 2. Payload lỗi cho quy_tac_xem_truoc trả 400 và không tạo auto_delete.json.
    for bad in [
        json!({"thread_id": "", "giu_toi_da": "1d"}),
        json!({"thread_id": "fake-peer", "type": "bad", "giu_toi_da": "1d"}),
        json!({"thread_id": "fake-peer", "giu_toi_da": "1d", "che_do": "sai"}),
        json!({"thread_id": "fake-peer", "giu_toi_da": ""}),
        json!({"thread_id": "fake-peer", "giu_toi_da": "bad"}),
        json!({"thread_id": "fake-peer"}),
    ] {
        let (code, _, err) = send(
            &app,
            "POST",
            "/api/auto-delete/quy_tac_xem_truoc",
            &cookie,
            bad.to_string(),
        )
        .await;
        assert_eq!(code, 400, "payload={bad} resp={err}");
    }
    assert!(!root.0.join("auto_delete.json").exists());

    // 3. Gửi 1 tin rồi xem trước với giu_toi_da = "1s" sau khi tin cũ hơn 1s.
    let (code, _, sent) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "tin test xem truoc quy tac"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{sent}");
    let mid = sent["message"]["id"].clone();
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;

    let (code, _, prev_default) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac_xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "giu_toi_da": "1s"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{prev_default}");
    assert_eq!(prev_default["che_do"], "phia_toi");
    assert_eq!(prev_default["tong"], 1u64);
    assert_eq!(prev_default["chi_phia_toi"], 1u64);

    let (code, _, prev_two) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac_xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "giu_toi_da": "1s", "che_do": "hai_phia"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{prev_two}");
    assert_eq!(prev_two["che_do"], "hai_phia");
    assert_eq!(prev_two["tong"], 1u64);
    assert_eq!(prev_two["giu_nguyen"], 1u64);
    assert_eq!(prev_two["chac_hai_phia"], 0u64);

    let (code, _, prev_thu_hoi) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac_xem_truoc",
        &cookie,
        json!({"thread_id": "fake-peer", "giu_toi_da": "1s", "che_do": "thu_hoi"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{prev_thu_hoi}");
    assert_eq!(prev_thu_hoi["che_do"], "thu_hoi");
    assert_eq!(prev_thu_hoi["tong"], 1u64);
    assert_eq!(prev_thu_hoi["thu_hoi_duoc"], 1u64);
    assert_eq!(prev_thu_hoi["giu_nguyen"], 0u64);
    assert!(!root.0.join("auto_delete.json").exists());

    // 4. POST /api/auto-delete/quy_tac không truyền che_do -> lưu mode == "phia_toi".
    let (code, _, rule_res) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac",
        &cookie,
        json!({"thread_id": "fake-peer", "giu_toi_da": "1d"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{rule_res}");
    let disk: Value = serde_json::from_slice(&std::fs::read(root.0.join("auto_delete.json")).unwrap()).unwrap();
    assert_eq!(disk["rules"][0]["mode"], "phia_toi");

    let (code, _, rule_thu_hoi) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac",
        &cookie,
        json!({"thread_id": "fake-peer-thu-hoi", "giu_toi_da": "1d", "che_do": "thu_hoi"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{rule_thu_hoi}");
    let disk: Value = serde_json::from_slice(&std::fs::read(root.0.join("auto_delete.json")).unwrap()).unwrap();
    assert_eq!(disk["rules"][1]["mode"], "thu_hoi");

    // 5. POST /api/auto-delete/hen không truyền che_do -> job["mode"] == "auto".
    let (code, _, job) = send(
        &app,
        "POST",
        "/api/auto-delete/hen",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid, "sau": "1h"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{job}");
    assert_eq!(job["mode"], "auto");
}

#[tokio::test]
async fn auto_delete_list_query_filter_and_unfiltered_compat() {
    let (app, _root, _fake, _state, cookie) = setup().await;

    let (c1, _, s1) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "peer msg 1"}).to_string(),
    )
    .await;
    assert_eq!(c1, 200, "{s1}");
    let mid1 = s1["message"]["id"].as_str().unwrap().to_owned();
    let cid1 = s1["message"]["client_id"].as_str().unwrap().to_owned();

    let (c2, _, s2) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "peer msg 2"}).to_string(),
    )
    .await;
    assert_eq!(c2, 200, "{s2}");
    let mid2 = s2["message"]["id"].as_str().unwrap().to_owned();

    let (cg, _, sg) = send(
        &app,
        "POST",
        "/api/thread/fake-group/send",
        &cookie,
        json!({"message": "group msg", "type": "group"}).to_string(),
    )
    .await;
    assert_eq!(cg, 200, "{sg}");
    let mid_grp = sg["message"]["id"].as_str().unwrap().to_owned();

    let (cj1, _, job1) = send(
        &app,
        "POST",
        "/api/auto-delete/hen",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid1, "sau": "1h"}).to_string(),
    )
    .await;
    assert_eq!(cj1, 200, "{job1}");

    let (cj2, _, job2) = send(
        &app,
        "POST",
        "/api/auto-delete/hen",
        &cookie,
        json!({"thread_id": "fake-peer", "message_id": mid2, "sau": "1h"}).to_string(),
    )
    .await;
    assert_eq!(cj2, 200, "{job2}");

    let (ch, _, cancel_res) = send(
        &app,
        "POST",
        "/api/auto-delete/huy",
        &cookie,
        json!({"id": job2["id"]}).to_string(),
    )
    .await;
    assert_eq!(ch, 200, "{cancel_res}");

    let (cjg, _, job_grp) = send(
        &app,
        "POST",
        "/api/auto-delete/hen",
        &cookie,
        json!({"type": "group", "thread_id": "fake-group", "message_id": mid_grp, "sau": "1h"}).to_string(),
    )
    .await;
    assert_eq!(cjg, 200, "{job_grp}");

    let (cr1, _, rr1) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac",
        &cookie,
        json!({"thread_id": "fake-peer", "giu_toi_da": "1d"}).to_string(),
    )
    .await;
    assert_eq!(cr1, 200, "{rr1}");

    let (cr2, _, rr2) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac",
        &cookie,
        json!({"type": "group", "thread_id": "fake-group", "giu_toi_da": "7d"}).to_string(),
    )
    .await;
    assert_eq!(cr2, 200, "{rr2}");

    let (code_all, _, list_all) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
    assert_eq!(code_all, 200, "{list_all}");
    assert_eq!(list_all["jobs"].as_array().unwrap().len(), 3);
    assert_eq!(list_all["rules"].as_array().unwrap().len(), 2);

    let (code_empty, _, list_empty_q) =
        send(&app, "GET", "/api/auto-delete?type=&thread_id=", &cookie, "").await;
    assert_eq!(code_empty, 200, "{list_empty_q}");
    assert_eq!(list_empty_q, list_all);

    let (code_filt, _, res_filt) = send(
        &app,
        "GET",
        "/api/auto-delete?type=user&thread_id=fake-peer",
        &cookie,
        "",
    )
    .await;
    assert_eq!(code_filt, 200, "{res_filt}");
    assert_eq!(res_filt["type"], "user");
    assert_eq!(res_filt["thread_id"], "fake-peer");
    let filt_jobs = res_filt["jobs"].as_array().unwrap();
    assert_eq!(filt_jobs.len(), 1);
    assert_eq!(filt_jobs[0]["id"], job1["id"]);
    assert_eq!(filt_jobs[0]["status"], "pending");
    let mids: Vec<&str> = filt_jobs[0]["message_ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(!mids.is_empty());
    assert!(mids.contains(&mid1.as_str()), "{mids:?}");
    assert!(mids.contains(&cid1.as_str()), "{mids:?}");
    let filt_rules = res_filt["rules"].as_array().unwrap();
    assert_eq!(filt_rules.len(), 1);
    assert_eq!(filt_rules[0]["type"], "user");
    assert_eq!(filt_rules[0]["thread_id"], "fake-peer");

    let (code_def, _, res_def) = send(
        &app,
        "GET",
        "/api/auto-delete?thread_id=fake-peer",
        &cookie,
        "",
    )
    .await;
    assert_eq!(code_def, 200, "{res_def}");
    assert_eq!(res_def, res_filt);

    assert_eq!(
        send(
            &app,
            "GET",
            "/api/auto-delete?type=bad&thread_id=fake-peer",
            &cookie,
            "",
        )
        .await
        .0,
        400
    );
    assert_eq!(
        send(&app, "GET", "/api/auto-delete?type=user", &cookie, "")
            .await
            .0,
        400
    );
}

#[tokio::test]
async fn pc_send_ralo_tu_xoa_sau_validation_and_schedules_job() {
    let (app, root, _fake, state, cookie) = setup().await;

    let before = state.calls.lock().unwrap().len();
    for bad_payload in [
        json!({"message": "loi thoi luong", "ralo_tu_xoa_sau": "bad"}),
        json!({"message": "loi che do", "ralo_tu_xoa_sau": "45s", "ralo_che_do": "sai"}),
        json!({"message": "loi che do khi khong hen", "ralo_che_do": 123}),
    ] {
        let (code, _, body) = send(
            &app,
            "POST",
            "/api/thread/fake-peer/send",
            &cookie,
            bad_payload.to_string(),
        )
        .await;
        assert_eq!(code, 400, "payload={bad_payload} body={body}");
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);

    let t0 = crate::auth::now();
    let (code, _, sent) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "tin ralo 45s", "ralo_tu_xoa_sau": "45s"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{sent}");
    assert_eq!(state.calls.lock().unwrap().last().unwrap().2["ttl"], 0);
    let job = &sent["ralo_auto_delete"];
    assert_eq!(job["status"], "pending");
    assert_eq!(job["mode"], "auto");
    assert_eq!(job["type"], "user");
    assert_eq!(job["thread_id"], "fake-peer");
    assert_eq!(job["message"]["id"], sent["message"]["id"]);
    let delta = job["at"].as_f64().unwrap() - t0;
    assert!((40.0_f64..=50.0_f64).contains(&delta), "delta={delta}");

    let (code_list, _, list) = send(
        &app,
        "GET",
        "/api/auto-delete?type=user&thread_id=fake-peer",
        &cookie,
        "",
    )
    .await;
    assert_eq!(code_list, 200, "{list}");
    assert_eq!(list["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(list["jobs"][0]["id"], job["id"]);

    let (code_lnk, _, sent_lnk) = send(
        &app,
        "POST",
        "/api/thread/fake-group/sendlink",
        &cookie,
        json!({
            "type": "group",
            "link": "https://example.com/tin",
            "ralo_tu_xoa_sau": "30s",
            "ralo_che_do": "phia_toi"
        })
        .to_string(),
    )
    .await;
    assert_eq!(code_lnk, 200, "{sent_lnk}");
    assert_eq!(sent_lnk["ralo_auto_delete"]["mode"], "phia_toi");
    assert_eq!(sent_lnk["ralo_auto_delete"]["type"], "group");
    assert_eq!(sent_lnk["ralo_auto_delete"]["thread_id"], "fake-group");

    let disk: Value =
        serde_json::from_slice(&std::fs::read(root.0.join("auto_delete.json")).unwrap()).unwrap();
    assert_eq!(disk["jobs"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn mobile_send_ralo_auto_delete_rules_schedule_and_tick_mobile_execute() {
    let root = Fixture::new();
    {
        let store = crate::store::Store::open(&root.0, "100").unwrap();
        let now = crate::auth::now();
        for (kind, tid, mid, cid, sid, is_self, text) in [
            ("user", "42", "9001", "8001", "100", true, "tin 1-1 xoa"),
            ("user", "42", "9004", "8004", "100", true, "tin 1-1 thu hoi"),
            ("group", "900", "9003", "8003", "55", false, "tin nhom xoa"),
            ("group", "900", "9002", "8002", "100", true, "tin nhom thu hoi"),
        ] {
            store
                .record(
                    kind,
                    tid,
                    &json!({
                        "id": mid,
                        "client_id": cid,
                        "sender_id": sid,
                        "is_self": is_self,
                        "text": text,
                        "time": now,
                        "raw": {
                            "msgId": mid,
                            "cliMsgId": cid,
                            "uidFrom": sid,
                            "idTo": tid,
                            "msgType": "webchat",
                        }
                    }),
                )
                .unwrap();
        }
    }

    let replies = vec![
        super::mobile_test_harness::FakeSocketReply::send_ack(),
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
    ];
    let (port, fake_sock) = super::mobile_test_harness::spawn_fake_mobile_socket(100, replies).await;
    let session =
        super::mobile_test_harness::session_with_fake_socket_and_http(100, port, None, &[]);
    super::mobile_test_harness::seed_mobile_account(&root, session);
    let app = super::router(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_RECALL_POLL_MS", "50")])
            .unwrap(),
    );
    let cookie = login_ok(&app).await;

    let (c_opts, _, opts) = send(&app, "GET", "/api/auto-delete/options", &cookie, "").await;
    assert_eq!(c_opts, 200, "{opts}");
    assert_eq!(opts["hoi_thoai_ngay"], json!([0, 1, 7, 14]));
    assert_eq!(opts["hoi_thoai_ngay_apk"], json!([0, 1, 7, 30]));

    let (c_bad, _, _) = send(
        &app,
        "POST",
        "/api/thread/42/send",
        &cookie,
        json!({"message": "khong hop le", "ralo_tu_xoa_sau": "bad"}).to_string(),
    )
    .await;
    assert_eq!(c_bad, 400);

    let t0 = crate::auth::now();
    let (c_send, _, r_send) = send(
        &app,
        "POST",
        "/api/thread/42/send",
        &cookie,
        json!({"message": "Mobile ralo 30s", "ralo_tu_xoa_sau": "30s"}).to_string(),
    )
    .await;
    assert_eq!(c_send, 200, "{r_send}");
    let send_job = &r_send["ralo_auto_delete"];
    assert_eq!(send_job["status"], "pending");
    assert_eq!(send_job["mode"], "auto");
    assert_eq!(send_job["type"], "user");
    assert_eq!(send_job["thread_id"], "42");
    let delta = send_job["at"].as_f64().unwrap() - t0;
    assert!((25.0_f64..=35.0_f64).contains(&delta), "delta={delta}");

    let (c_rule, _, r_rule) = send(
        &app,
        "POST",
        "/api/auto-delete/quy_tac",
        &cookie,
        json!({"thread_id": "42", "giu_toi_da": "7d", "che_do": "phia_toi"}).to_string(),
    )
    .await;
    assert_eq!(c_rule, 200, "{r_rule}");
    let (c_hist, _, hist) = send(&app, "GET", "/api/thread/42/history", &cookie, "").await;
    assert_eq!(c_hist, 200, "{hist}");
    let notice = hist["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "system" && m["auto_delete_notice"].is_object())
        .expect("expected auto_delete_notice system message");
    assert_eq!(notice["text"], "Bạn đặt tự xóa của Ralo là 7 ngày.");
    assert_eq!(notice["auto_delete_notice"]["source"], "ralo");
    assert_eq!(notice["auto_delete_notice"]["state"], "on");
    assert_eq!(notice["auto_delete_notice"]["ttl_ms"], 604_800_000_u64);
    assert_eq!(notice["raw"]["action"], "msginfo.actionlist");

    for (kind, tid, mid, mode, expected_result) in [
        ("user", "42", "9001", "phia_toi", "phia_toi"),
        ("user", "42", "9004", "thu_hoi", "thu_hoi"),
        ("group", "900", "9003", "phia_toi", "phia_toi"),
        ("group", "900", "9002", "thu_hoi", "thu_hoi"),
    ] {
        let (cj, _, job) = send(
            &app,
            "POST",
            "/api/auto-delete/hen",
            &cookie,
            json!({
                "type": kind,
                "thread_id": tid,
                "message_id": mid,
                "luc": 0,
                "che_do": mode,
            })
            .to_string(),
        )
        .await;
        assert_eq!(cj, 200, "{kind}/{mid}/{mode}: {job}");
        let jid = job["id"].clone();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let (_, _, all) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
                let found = all["jobs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|j| j["id"] == jid)
                    .unwrap();
                if found["status"] != "pending" {
                    assert_eq!(found["status"], "done", "{found}");
                    assert_eq!(found["result"], expected_result, "{found}");
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
    }

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 5);
        assert_eq!(
            (
                recorded[0].cmd,
                recorded[0].sub_cmd,
                recorded[0].destination,
                recorded[0].destination_type
            ),
            (113, 41, 42, 3)
        );
        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (118, 3));
        let del_user: Value = serde_json::from_slice(&recorded[1].body).unwrap();
        assert_eq!(del_user["il"], 1);
        assert_eq!(del_user["data"][0]["gmi"], "9001");

        assert_eq!(
            (
                recorded[2].cmd,
                recorded[2].sub_cmd,
                recorded[2].destination,
                recorded[2].destination_type
            ),
            (114, 2, 42, 3)
        );
        assert_eq!(recorded[2].body.len(), 28);

        assert_eq!((recorded[3].cmd, recorded[3].sub_cmd), (205, 3));
        let del_grp: Value = serde_json::from_slice(&recorded[3].body).unwrap();
        assert_eq!(del_grp["il"], 1);
        assert_eq!(del_grp["data"][0]["gmi"], "9003");

        assert_eq!(
            (
                recorded[4].cmd,
                recorded[4].sub_cmd,
                recorded[4].destination,
                recorded[4].destination_type
            ),
            (204, 2, 900, 4)
        );
        assert_eq!(recorded[4].body.len(), 28);
    }

    let store = crate::store::Store::open(&root.0, "100").unwrap();
    let (u_hist, _) = store.history("user", "42", 20, 0, None).unwrap();
    assert!(!u_hist.iter().any(|m| m["id"] == "9001"));
    assert_eq!(
        u_hist.iter().find(|m| m["id"] == "9004").unwrap()["recalled"],
        true
    );
    let (g_hist, _) = store.history("group", "900", 20, 0, None).unwrap();
    assert!(!g_hist.iter().any(|m| m["id"] == "9003"));
    assert_eq!(
        g_hist.iter().find(|m| m["id"] == "9002").unwrap()["recalled"],
        true
    );

    fake_sock.peer.abort();
}
