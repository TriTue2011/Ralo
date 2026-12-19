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
        assert_eq!(result.0, 200_u16);
        assert_eq!(result.2.as_object().unwrap().len(), 7_usize);
        assert!(result.2["message"]["ttl"].is_null(), "{}", result.2);
        assert_eq!(result.2["ttl_ap_dung_ms"], 0_u64, "{}", result.2);
        assert_eq!(
            result.2["ttl_canh_bao"],
            json!({
                "xin_ms": 98765_u64,
                "ap_dung_ms": 0_u64,
                "ly_do": if kind == "group" { "nhom" } else { "may_tinh" }
            }),
            "{}",
            result.2
        );
        assert!(
            result.2["warning"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{}",
            result.2
        );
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

    let ai_heading = json!({
        "message": "# Giá",
        "ai_markup": "#{tim}{/tim} **Giá**"
    });
    let (code_h, _, res_h) = send(&app, "POST", "/api/thread/fake-peer/send", &cookie, ai_heading.to_string()).await;
    assert_eq!(code_h, 200);
    assert_eq!(res_h["ai_style"], true);
    {
        let calls = state.calls.lock().unwrap();
        let wire = &calls.last().unwrap().2;
        assert_eq!(wire["message"], "# Giá");
        let tp: Value = serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();
        assert_eq!(tp, json!({"styles":[{"start":2,"len":3,"st":"b"}],"ver":0}));
    }

    let ai_json = json!({
        "message": r##"Cấu hình {"mau":"{canh bao}"}"##,
        "ai_markup": r##"{canh bao}**Cấu hình** {"mau":"{canh bao}"}"##
    });
    let (code_j, _, res_j) = send(&app, "POST", "/api/thread/fake-peer/send", &cookie, ai_json.to_string()).await;
    assert_eq!(code_j, 200);
    assert_eq!(res_j["ai_style"], true);
    {
        let calls = state.calls.lock().unwrap();
        let wire = &calls.last().unwrap().2;
        assert_eq!(wire["message"], r##"Cấu hình {"mau":"{canh bao}"}"##);
        let tp: Value = serde_json::from_str(wire["textProperties"].as_str().unwrap()).unwrap();
        assert_eq!(tp, json!({"styles":[{"start":0,"len":8,"st":"b"}],"ver":0}));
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
        json!({"error": "Máy chủ từ chối thời lượng tự xoá hoặc yêu cầu gửi tin: outer error_code=114"})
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

#[tokio::test]
async fn pc_send_sticker_quote_ralo_auto_delete_and_schedule_disk_failure() {
    let (app, root, _fake, state, cookie) = setup().await;

    let before = state.calls.lock().unwrap().len();
    for (action, payload) in [
        (
            "send_sticker",
            json!({"type":"user","thread_id":"fake-peer","sticker_id":123,"ralo_tu_xoa_sau":"bad"}),
        ),
        (
            "quote_message",
            json!({"type":"user","thread_id":"fake-peer","msg_id":"1","text":"hi","qmsg_owner":"fake-peer","ralo_tu_xoa_sau":"bad"}),
        ),
    ] {
        let (code, _, body) = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(code, 400, "{action}: {body}");
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);

    let t0 = crate::auth::now();
    let (c_stk, _, r_stk) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({"type":"user","thread_id":"fake-peer","sticker_id":123,"cate_id":45,"ralo_tu_xoa_sau":"45s"}).to_string(),
    )
    .await;
    assert_eq!(c_stk, 200, "{r_stk}");
    assert_eq!(r_stk["ok"], true);
    assert_eq!(state.calls.lock().unwrap().last().unwrap().1, "/api/message/sticker");
    assert_eq!(state.calls.lock().unwrap().last().unwrap().2["ttl"], 0);
    let stk_job = &r_stk["ralo_auto_delete"];
    assert_eq!(stk_job["status"], "pending");
    assert_eq!(stk_job["mode"], "auto");
    assert_eq!(stk_job["type"], "user");
    assert_eq!(stk_job["thread_id"], "fake-peer");
    assert_eq!(stk_job["message"]["kind"], "sticker");
    assert_eq!(stk_job["message"]["id"], r_stk["data"]["msgId"]);
    let delta_stk = stk_job["at"].as_f64().unwrap() - t0;
    assert!((40.0_f64..=50.0_f64).contains(&delta_stk), "delta={delta_stk}");

    let (c_qt, _, r_qt) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "group",
            "thread_id": "fake-group",
            "msg_id": "fake-mid",
            "qmsg_owner": "fake-sender",
            "qmsg_cli_id": "123",
            "text": "tra loi ralo",
            "ralo_tu_xoa_sau": "30s",
            "ralo_che_do": "thu_hoi"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_qt, 200, "{r_qt}");
    assert_eq!(r_qt["ok"], true);
    assert_eq!(state.calls.lock().unwrap().last().unwrap().1, "/api/group/quote");
    let qt_job = &r_qt["ralo_auto_delete"];
    assert_eq!(qt_job["status"], "pending");
    assert_eq!(qt_job["mode"], "thu_hoi");
    assert_eq!(qt_job["type"], "group");
    assert_eq!(qt_job["thread_id"], "fake-group");
    assert_eq!(qt_job["message"]["text"], "tra loi ralo");
    assert_eq!(qt_job["message"]["id"], r_qt["data"]["msgId"]);

    let (c_list, _, list) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
    assert_eq!(c_list, 200, "{list}");
    assert_eq!(list["jobs"].as_array().unwrap().len(), 2);

    // Gây lỗi ghi đĩa trên auto_delete.json -> gửi vẫn thành công nhưng trả 503 báo chưa đặt được lịch.
    let ad_path = root.0.join("auto_delete.json");
    if ad_path.exists() {
        std::fs::remove_file(&ad_path).unwrap();
    }
    std::fs::create_dir_all(&ad_path).unwrap();

    for (path, payload) in [
        (
            "/api/thread/fake-peer/send",
            json!({"message":"tin ralo loi dia","ralo_tu_xoa_sau":"30s"}),
        ),
        (
            "/api/thread/fake-peer/send",
            json!({"message":"a".repeat(3001),"ralo_tu_xoa_sau":"30s"}),
        ),
        (
            "/api/svc/send_sticker",
            json!({"type":"user","thread_id":"fake-peer","sticker_id":124,"cate_id":45,"ralo_tu_xoa_sau":"30s"}),
        ),
        (
            "/api/svc/quote_message",
            json!({"type":"group","thread_id":"fake-group","msg_id":"fake-mid","qmsg_owner":"fake-sender","qmsg_cli_id":"123","text":"tra loi loi dia","ralo_tu_xoa_sau":"30s"}),
        ),
    ] {
        let (code, _, res) = send(&app, "POST", path, &cookie, payload.to_string()).await;
        assert_eq!(code, 503, "{path}: {res}");
        assert_eq!(res["ok"], false, "{path}: {res}");
        assert_eq!(res["sent"], true, "{path}: {res}");
        assert_eq!(res["status"], super::send::RALO_SCHEDULE_FAILED_CODE, "{path}: {res}");
        assert_eq!(res["error"], super::send::RALO_SCHEDULE_FAILED_CODE, "{path}: {res}");
        assert_eq!(res["ralo_auto_delete_status"], "failed", "{path}: {res}");
        assert!(res["ralo_auto_delete_error"].as_str().is_some_and(|s| !s.is_empty()), "{path}: {res}");
        assert!(res["warning"].as_str().is_some_and(|s| s.contains("Đã gửi tin")), "{path}: {res}");
    }
}

#[tokio::test]
async fn mobile_send_sticker_and_quote_ralo_auto_delete_schedules_and_disk_failure() {
    let root = Fixture::new();
    let replies = vec![
        super::mobile_test_harness::FakeSocketReply::send_ack(),
        super::mobile_test_harness::FakeSocketReply::send_ack(),
        super::mobile_test_harness::FakeSocketReply::send_ack(),
        super::mobile_test_harness::FakeSocketReply::send_ack(),
        super::mobile_test_harness::FakeSocketReply::send_ack(),
    ];
    let (port, fake_sock) = super::mobile_test_harness::spawn_fake_mobile_socket(100, replies).await;
    let session =
        super::mobile_test_harness::session_with_fake_socket_and_http(100, port, None, &[]);
    super::mobile_test_harness::seed_mobile_account(&root, session);
    let app = super::router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (action, payload) in [
        (
            "send_sticker",
            json!({"type":"user","thread_id":"42","sticker_id":101,"cate_id":12,"ralo_tu_xoa_sau":"bad"}),
        ),
        (
            "quote_message",
            json!({"type":"group","thread_id":"900","msg_id":"666","qmsg_cli_id":"665","qmsg_owner":"303","text":"tra loi","ralo_tu_xoa_sau":"bad"}),
        ),
    ] {
        let (code, _, body) = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(code, 400, "{action}: {body}");
    }
    assert!(fake_sock.recorded.lock().unwrap().is_empty());

    let t0 = crate::auth::now();
    let (c_stk, _, r_stk) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({"type":"user","thread_id":"42","sticker_id":101,"cate_id":12,"ralo_tu_xoa_sau":"60s"}).to_string(),
    )
    .await;
    assert_eq!(c_stk, 200, "{r_stk}");
    assert_eq!(r_stk["ok"], true);
    assert_eq!(r_stk["ralo_auto_delete"]["status"], "pending");
    assert_eq!(r_stk["ralo_auto_delete"]["mode"], "auto");
    assert_eq!(r_stk["ralo_auto_delete"]["type"], "user");
    assert_eq!(r_stk["ralo_auto_delete"]["thread_id"], "42");
    assert_eq!(r_stk["message"]["kind"], "sticker");
    let delta_stk = r_stk["ralo_auto_delete"]["at"].as_f64().unwrap() - t0;
    assert!((55.0_f64..=65.0_f64).contains(&delta_stk), "delta={delta_stk}");

    let (c_qt, _, r_qt) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "group",
            "thread_id": "900",
            "msg_id": "666",
            "qmsg_cli_id": "665",
            "qmsg_owner": "303",
            "text": "tra loi mobile ralo",
            "qmsg_msg_type": "webchat",
            "qmsg": "goc",
            "ralo_tu_xoa_sau": "60s",
            "ralo_che_do": "thu_hoi"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_qt, 200, "{r_qt}");
    assert_eq!(r_qt["ok"], true);
    assert_eq!(r_qt["ralo_auto_delete"]["status"], "pending");
    assert_eq!(r_qt["ralo_auto_delete"]["mode"], "thu_hoi");
    assert_eq!(r_qt["ralo_auto_delete"]["type"], "group");
    assert_eq!(r_qt["ralo_auto_delete"]["thread_id"], "900");
    assert_eq!(r_qt["message"]["text"], "tra loi mobile ralo");

    let (c_list, _, list) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
    assert_eq!(c_list, 200, "{list}");
    assert_eq!(list["jobs"].as_array().unwrap().len(), 2);

    let ad_path = root.0.join("auto_delete.json");
    if ad_path.exists() {
        std::fs::remove_file(&ad_path).unwrap();
    }
    std::fs::create_dir_all(&ad_path).unwrap();

    for (path, payload) in [
        (
            "/api/thread/42/send",
            json!({"message":"mobile loi dia","ralo_tu_xoa_sau":"30s"}),
        ),
        (
            "/api/svc/send_sticker",
            json!({"type":"user","thread_id":"42","sticker_id":102,"cate_id":12,"ralo_tu_xoa_sau":"30s"}),
        ),
        (
            "/api/svc/quote_message",
            json!({
                "type": "group",
                "thread_id": "900",
                "msg_id": "667",
                "qmsg_cli_id": "665",
                "qmsg_owner": "303",
                "text": "tra loi loi dia",
                "qmsg_msg_type": "webchat",
                "qmsg": "goc",
                "ralo_tu_xoa_sau": "30s"
            }),
        ),
    ] {
        let (code, _, res) = send(&app, "POST", path, &cookie, payload.to_string()).await;
        assert_eq!(code, 503, "{path}: {res}");
        assert_eq!(res["ok"], false, "{path}: {res}");
        assert_eq!(res["sent"], true, "{path}: {res}");
        assert_eq!(res["status"], super::send::RALO_SCHEDULE_FAILED_CODE, "{path}: {res}");
        assert_eq!(res["error"], super::send::RALO_SCHEDULE_FAILED_CODE, "{path}: {res}");
        assert_eq!(res["ralo_auto_delete_status"], "failed", "{path}: {res}");
        assert!(res["ralo_auto_delete_error"].as_str().is_some_and(|s| !s.is_empty()), "{path}: {res}");
        assert!(res["warning"].as_str().is_some_and(|s| s.contains("Đã gửi tin")), "{path}: {res}");
    }

    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 5);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_send_sticker_schedules_auto_delete_even_when_store_write_fails() {
    let root = Fixture::new();
    let replies = vec![
        super::mobile_test_harness::FakeSocketReply::send_ack(),
        super::mobile_test_harness::FakeSocketReply::send_ack(),
        super::mobile_test_harness::FakeSocketReply::send_ack(),
    ];
    let (port, fake_sock) = super::mobile_test_harness::spawn_fake_mobile_socket(100, replies).await;
    let session =
        super::mobile_test_harness::session_with_fake_socket_and_http(100, port, None, &[]);
    super::mobile_test_harness::seed_mobile_account(&root, session);
    let app = super::router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code1, _, res1) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({"type":"user","thread_id":"42","sticker_id":101,"cate_id":12}).to_string(),
    )
    .await;
    assert_eq!(code1, 200, "{res1}");
    assert_eq!(res1["ok"], true, "{res1}");
    assert_eq!(res1["storage_status"], "saved", "{res1}");

    {
        let conn = rusqlite::Connection::open(root.0.join("messages.db")).unwrap();
        conn.execute(
            "CREATE TRIGGER fail_messages_insert BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            [],
        )
        .unwrap();
    }

    let (code2, _, res2) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({
            "type": "user",
            "thread_id": "42",
            "sticker_id": 102,
            "cate_id": 12,
            "ralo_tu_xoa_sau": "60s",
            "ralo_che_do": "thu_hoi"
        })
        .to_string(),
    )
    .await;
    assert_eq!(code2, 503, "{res2}");
    assert_eq!(res2["ok"], false, "{res2}");
    assert_eq!(res2["sent"], true, "{res2}");
    assert_eq!(res2["error"], "da_gui_nhung_khong_luu_duoc_tin", "{res2}");
    assert_eq!(res2["status"], "da_gui_nhung_khong_luu_duoc_tin", "{res2}");
    assert_eq!(res2["storage_status"], "failed", "{res2}");
    assert!(res2["storage_error"].as_str().is_some_and(|s| !s.is_empty()), "{res2}");
    assert_eq!(res2["ralo_auto_delete_status"], "scheduled", "{res2}");
    assert_eq!(res2["ralo_auto_delete"]["status"], "pending", "{res2}");
    assert_eq!(res2["ralo_auto_delete"]["mode"], "thu_hoi", "{res2}");
    assert_eq!(res2["ralo_auto_delete"]["thread_id"], "42", "{res2}");
    assert_eq!(
        res2["ralo_auto_delete"]["message"]["client_id"],
        res2["data"]["cliMsgId"],
        "{res2}"
    );

    let (c_list, _, list) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
    assert_eq!(c_list, 200, "{list}");
    assert_eq!(list["jobs"].as_array().unwrap().len(), 1, "{list}");

    let ad_path = root.0.join("auto_delete.json");
    if ad_path.exists() {
        std::fs::remove_file(&ad_path).unwrap();
    }
    std::fs::create_dir_all(&ad_path).unwrap();

    let (code3, _, res3) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        json!({
            "type": "user",
            "thread_id": "42",
            "sticker_id": 103,
            "cate_id": 12,
            "ralo_tu_xoa_sau": "60s"
        })
        .to_string(),
    )
    .await;
    assert_eq!(code3, 503, "{res3}");
    assert_eq!(res3["ok"], false, "{res3}");
    assert_eq!(res3["sent"], true, "{res3}");
    assert_eq!(res3["error"], super::send::RALO_SCHEDULE_FAILED_CODE, "{res3}");
    assert_eq!(res3["storage_status"], "failed", "{res3}");
    assert!(res3["storage_error"].as_str().is_some_and(|s| !s.is_empty()), "{res3}");
    assert_eq!(res3["ralo_auto_delete_status"], "failed", "{res3}");
    assert!(res3["ralo_auto_delete_error"].as_str().is_some_and(|s| !s.is_empty()), "{res3}");
    assert!(
        res3["warning"]
            .as_str()
            .is_some_and(|s| s.contains("kho") && s.contains("lịch")),
        "{res3}"
    );

    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 3);
    fake_sock.peer.abort();
}

#[tokio::test]
async fn pc_send_text_and_file_schedule_auto_delete_when_store_write_fails() {
    use axum::body::{Body, to_bytes};
    use axum::http::Request as HttpRequest;
    use tower::ServiceExt;

    let (app, root, _fake, state, cookie) = setup().await;

    let (c_ok, _, r_ok) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "pc binhthuong"}).to_string(),
    )
    .await;
    assert_eq!(c_ok, 200, "{r_ok}");
    assert_eq!(r_ok["ok"], true, "{r_ok}");

    {
        let conn = rusqlite::Connection::open(root.0.join("messages.db")).unwrap();
        conn.execute(
            "CREATE TRIGGER fail_messages_insert BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            [],
        )
        .unwrap();
    }

    let (c_txt, _, r_txt) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({
            "message": "pc text loi kho",
            "ralo_tu_xoa_sau": "60s",
            "ralo_che_do": "thu_hoi"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_txt, 503, "{r_txt}");
    assert_eq!(r_txt["ok"], false, "{r_txt}");
    assert_eq!(r_txt["sent"], true, "{r_txt}");
    assert_eq!(r_txt["error"], super::send::STORAGE_FAILED_CODE, "{r_txt}");
    assert_eq!(r_txt["status"], super::send::STORAGE_FAILED_CODE, "{r_txt}");
    assert_eq!(r_txt["storage_status"], "failed", "{r_txt}");
    assert!(
        r_txt["storage_error"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "{r_txt}"
    );
    assert_eq!(r_txt["ralo_auto_delete_status"], "scheduled", "{r_txt}");
    assert_eq!(r_txt["ralo_auto_delete"]["status"], "pending", "{r_txt}");
    assert_eq!(r_txt["ralo_auto_delete"]["mode"], "thu_hoi", "{r_txt}");
    assert_eq!(r_txt["ralo_auto_delete"]["thread_id"], "fake-peer", "{r_txt}");
    assert_eq!(
        r_txt["ralo_auto_delete"]["message"]["id"],
        r_txt["data"]["msgId"],
        "{r_txt}"
    );
    assert!(
        r_txt["warning"]
            .as_str()
            .is_some_and(|s| s.contains("kho") && s.contains("lịch")),
        "{r_txt}"
    );

    let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9";
    let mut mp = Vec::new();
    for (k, v) in [
        ("kind", "photo"),
        ("width", "10"),
        ("height", "10"),
        ("ralo_tu_xoa_sau", "60s"),
        ("ralo_che_do", "thu_hoi"),
    ] {
        mp.extend_from_slice(
            format!("--r\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    mp.extend_from_slice(
        b"--r\r\nContent-Disposition: form-data; name=\"file\"; filename=\"pic.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n",
    );
    mp.extend_from_slice(jpeg);
    mp.extend_from_slice(b"\r\n--r--\r\n");

    let req = HttpRequest::builder()
        .method("POST")
        .uri("/api/thread/fake-peer/sendfile")
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=r")
        .body(Body::from(mp))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let c_file = resp.status().as_u16();
    let raw_file = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let r_file: Value = serde_json::from_slice(&raw_file).unwrap();
    assert_eq!(c_file, 503, "{r_file}");
    assert_eq!(r_file["ok"], false, "{r_file}");
    assert_eq!(r_file["sent"], true, "{r_file}");
    assert_eq!(r_file["error"], super::send::STORAGE_FAILED_CODE, "{r_file}");
    assert_eq!(r_file["status"], super::send::STORAGE_FAILED_CODE, "{r_file}");
    assert_eq!(r_file["storage_status"], "failed", "{r_file}");
    assert!(
        r_file["storage_error"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "{r_file}"
    );
    assert_eq!(r_file["ralo_auto_delete_status"], "scheduled", "{r_file}");
    assert_eq!(r_file["ralo_auto_delete"]["status"], "pending", "{r_file}");
    assert_eq!(r_file["ralo_auto_delete"]["mode"], "thu_hoi", "{r_file}");
    assert_eq!(r_file["ralo_auto_delete"]["thread_id"], "fake-peer", "{r_file}");
    assert_eq!(r_file["ralo_auto_delete"]["message"]["kind"], "photo", "{r_file}");
    assert_eq!(
        r_file["ralo_auto_delete"]["message"]["id"],
        r_file["data"]["msgId"],
        "{r_file}"
    );

    let (c_list, _, list) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
    assert_eq!(c_list, 200, "{list}");
    assert_eq!(list["jobs"].as_array().unwrap().len(), 2, "{list}");

    let ad_path = root.0.join("auto_delete.json");
    if ad_path.exists() {
        std::fs::remove_file(&ad_path).unwrap();
    }
    std::fs::create_dir_all(&ad_path).unwrap();

    let (c_both, _, r_both) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({
            "message": "pc loi ca hai",
            "ralo_tu_xoa_sau": "60s"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_both, 503, "{r_both}");
    assert_eq!(r_both["ok"], false, "{r_both}");
    assert_eq!(r_both["sent"], true, "{r_both}");
    assert_eq!(
        r_both["error"],
        super::send::RALO_SCHEDULE_FAILED_CODE,
        "{r_both}"
    );
    assert_eq!(r_both["storage_status"], "failed", "{r_both}");
    assert!(
        r_both["storage_error"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "{r_both}"
    );
    assert_eq!(r_both["ralo_auto_delete_status"], "failed", "{r_both}");
    assert!(
        r_both["ralo_auto_delete_error"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "{r_both}"
    );
    assert!(
        r_both["warning"]
            .as_str()
            .is_some_and(|s| s.contains("kho") && s.contains("lịch")),
        "{r_both}"
    );

    assert_eq!(state.calls.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn mobile_auto_delete_hai_phia_group_delete_for_everyone_and_error_reasons() {
    let root = Fixture::new();
    {
        let store = crate::store::Store::open(&root.0, "100").unwrap();
        let now = crate::auth::now();
        for (kind, tid, mid, cid, sid, is_self, text, msg_type) in [
            ("group", "900001796", "9101", "8101", "100", true, "tin cua minh 1", "webchat"),
            ("group", "900001796", "", "8108", "100", true, "tin cua minh moi gui", "webchat"),
            ("group", "900001796", "9103", "8103", "100", true, "tin cua minh auto fallback", "webchat"),
            ("group", "900001796", "9102", "8102", "100", true, "tin nhom thu hoi", "webchat"),
            ("user", "42", "9104", "8104", "100", true, "tin 1-1 thu hoi", "webchat"),
            ("group", "900001796", "9105", "8105", "2500000000", false, "tin nguoi khac photo", "chat.photo"),
            ("group", "900001796", "9106", "8106", "55", false, "tin nguoi khac loi 219", "webchat"),
            ("group", "900001796", "9107", "8107", "55", false, "tin nguoi khac loi 114", "webchat"),
        ] {
            let doc_id = if mid.is_empty() { cid } else { mid };
            store
                .record(
                    kind,
                    tid,
                    &json!({
                        "id": doc_id,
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
                            "msgType": msg_type,
                        }
                    }),
                )
                .unwrap();
        }
    }

    let replies = vec![
        // Case 1: own group 9101 + hai_phia -> 205/3 (il=2)
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        // Case 2: own group freshly-sent 8108 + hai_phia -> 205/3 (il=2, gmi="")
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        // Case 3: own group 9103 + auto -> 205/3 (il=2) fails -219, fallback 205/3 (il=1)
        super::mobile_test_harness::FakeSocketReply::Json(json!({
            "error_code": -219,
            "error_message": "Invalid data"
        })),
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        // Case 4: own group 9102 + thu_hoi -> 204/2
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        // Case 5: own user 9104 + thu_hoi -> 114/2
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        // Case 6: other group 9105 + hai_phia -> 205/3 (il=2)
        super::mobile_test_harness::FakeSocketReply::Json(json!({"error_code": 0})),
        // Case 7: other group 9106 + hai_phia -> 205/3 fails -219
        super::mobile_test_harness::FakeSocketReply::Json(json!({
            "error_code": -219,
            "error_message": "Invalid data"
        })),
        // Case 8: other group 9107 + hai_phia -> 205/3 fails 114
        super::mobile_test_harness::FakeSocketReply::Json(json!({
            "error_code": 114,
            "error_message": "Permission denied"
        })),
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

    let run_job = |kind: &'static str, tid: &'static str, mid: &'static str, mode: &'static str| {
        let app = app.clone();
        let cookie = cookie.clone();
        async move {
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
                        .unwrap()
                        .clone();
                    if found["status"] != "pending" {
                        return found;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
            })
            .await
            .unwrap()
        }
    };

    // 1. Own group 9101 + hai_phia -> 205/3 delete for everyone (xoa_moi_nguoi).
    let j1 = run_job("group", "900001796", "9101", "hai_phia").await;
    assert_eq!(j1["status"], "done", "{j1}");
    assert_eq!(j1["result"], "xoa_moi_nguoi", "{j1}");

    // 2. Own group freshly-sent 8108 (raw.msgId == "") + hai_phia -> 205/3 with gmi == "".
    let j2 = run_job("group", "900001796", "8108", "hai_phia").await;
    assert_eq!(j2["status"], "done", "{j2}");
    assert_eq!(j2["result"], "xoa_moi_nguoi", "{j2}");

    // 3. Own group 9103 + auto -> 205/3 il=2 fails -219, falls back to 205/3 il=1 (phia_toi).
    let j3 = run_job("group", "900001796", "9103", "auto").await;
    assert_eq!(j3["status"], "done", "{j3}");
    assert_eq!(j3["result"], "phia_toi", "{j3}");

    // 4. Own group 9102 + thu_hoi -> 204/2 recall.
    let j4 = run_job("group", "900001796", "9102", "thu_hoi").await;
    assert_eq!(j4["status"], "done", "{j4}");
    assert_eq!(j4["result"], "thu_hoi", "{j4}");

    // 4b. Own 1-1 user + hai_phia -> fails immediately with 0 socket calls.
    let calls_before_user_two_sided = fake_sock.recorded.lock().unwrap().len();
    let j_user_two_sided = run_job("user", "42", "9104", "hai_phia").await;
    assert_eq!(j_user_two_sided["status"], "failed", "{j_user_two_sided}");
    assert!(
        j_user_two_sided["result"]
            .as_str()
            .unwrap()
            .contains("Chat riêng không xoá cho người kia được"),
        "{j_user_two_sided}"
    );
    assert_eq!(
        fake_sock.recorded.lock().unwrap().len(),
        calls_before_user_two_sided
    );

    // 5. Own 1-1 user 9104 + thu_hoi -> 114/2 recall.
    let j5 = run_job("user", "42", "9104", "thu_hoi").await;
    assert_eq!(j5["status"], "done", "{j5}");
    assert_eq!(j5["result"], "thu_hoi", "{j5}");

    // 6. Other group 9105 (sender_id 2500000000, chat.photo) + hai_phia -> 205/3 il=2.
    let j6 = run_job("group", "900001796", "9105", "hai_phia").await;
    assert_eq!(j6["status"], "done", "{j6}");
    assert_eq!(j6["result"], "xoa_moi_nguoi", "{j6}");

    // 7. Other group 9106 + hai_phia -> -219 error without claiming admin permission.
    let j7 = run_job("group", "900001796", "9106", "hai_phia").await;
    assert_eq!(j7["status"], "failed", "{j7}");
    let j7_res = j7["result"].as_str().unwrap();
    assert!(j7_res.contains("-219"), "{j7}");
    assert!(!j7_res.contains("quản trị"), "{j7}");

    // 8. Other group 9107 + hai_phia -> 114 error mentioning admin permission.
    let j8 = run_job("group", "900001796", "9107", "hai_phia").await;
    assert_eq!(j8["status"], "failed", "{j8}");
    let j8_res = j8["result"].as_str().unwrap();
    assert!(j8_res.contains("114"), "{j8}");
    assert!(j8_res.contains("quản trị"), "{j8}");

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 9);

        // Call 0: Case 1 (own group 9101 + hai_phia -> 205/3 il=2)
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd), (205, 3));
        let del0: Value = serde_json::from_slice(&recorded[0].body).unwrap();
        assert_eq!(del0["il"], 2);
        assert_eq!(del0["data"][0]["t"], 3);
        assert_eq!(del0["data"][0]["ti"], 900001796_i64);
        assert_eq!(del0["data"][0]["si"], 100_i64);
        assert_eq!(del0["data"][0]["di"], 900001796_i64);
        assert_eq!(del0["data"][0]["cmi"], "8101");
        assert_eq!(del0["data"][0]["gmi"], "9101");
        assert_eq!(del0["data"][0]["mt"], 1_i64);

        // Call 1: Case 2 (own group freshly-sent 8108 + hai_phia -> 205/3 il=2, gmi == "")
        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (205, 3));
        let del1: Value = serde_json::from_slice(&recorded[1].body).unwrap();
        assert_eq!(del1["il"], 2);
        assert_eq!(del1["data"][0]["t"], 3);
        assert_eq!(del1["data"][0]["ti"], 900001796_i64);
        assert_eq!(del1["data"][0]["si"], 100_i64);
        assert_eq!(del1["data"][0]["di"], 900001796_i64);
        assert_eq!(del1["data"][0]["cmi"], "8108");
        assert_eq!(del1["data"][0]["gmi"], "");
        assert_eq!(del1["data"][0]["mt"], 1_i64);

        // Calls 2 & 3: Case 3 (own group 9103 + auto -> 205/3 il=2, fallback 205/3 il=1, never 204/2)
        assert_eq!((recorded[2].cmd, recorded[2].sub_cmd), (205, 3));
        let del2: Value = serde_json::from_slice(&recorded[2].body).unwrap();
        assert_eq!(del2["il"], 2);
        assert_eq!(del2["data"][0]["gmi"], "9103");

        assert_eq!((recorded[3].cmd, recorded[3].sub_cmd), (205, 3));
        let del3: Value = serde_json::from_slice(&recorded[3].body).unwrap();
        assert_eq!(del3["il"], 1);
        assert_eq!(del3["data"][0]["gmi"], "9103");

        // Call 4: Case 4 (own group 9102 + thu_hoi -> 204/2 recall)
        assert_eq!(
            (
                recorded[4].cmd,
                recorded[4].sub_cmd,
                recorded[4].msg_type,
                recorded[4].destination,
                recorded[4].destination_type
            ),
            (204, 2, 2, 900001796, 4)
        );
        assert_eq!(
            recorded[4].body,
            crate::mobile::chat::recall_body(900001796, 8102, 9102, 1, 100)
        );

        // Call 5: Case 5 (own user 9104 + thu_hoi -> 114/2 recall)
        assert_eq!(
            (
                recorded[5].cmd,
                recorded[5].sub_cmd,
                recorded[5].msg_type,
                recorded[5].destination,
                recorded[5].destination_type
            ),
            (114, 2, 2, 42, 3)
        );
        assert_eq!(
            recorded[5].body,
            crate::mobile::chat::recall_body(42, 8104, 9104, 1, 100)
        );

        // Call 6: Case 6 (other group 9105 chat.photo + hai_phia -> 205/3 il=2, positive si)
        assert_eq!((recorded[6].cmd, recorded[6].sub_cmd), (205, 3));
        let del6: Value = serde_json::from_slice(&recorded[6].body).unwrap();
        assert_eq!(del6["il"], 2);
        assert_eq!(del6["data"][0]["t"], 3);
        assert_eq!(del6["data"][0]["ti"], 900001796_i64);
        assert_eq!(del6["data"][0]["si"], 2_500_000_000_i64);
        assert_eq!(del6["data"][0]["di"], 900001796_i64);
        assert_eq!(del6["data"][0]["cmi"], "8105");
        assert_eq!(del6["data"][0]["gmi"], "9105");
        assert_eq!(del6["data"][0]["mt"], 32_i64);

        // Call 7: Case 7 (other group 9106 + hai_phia -> 205/3 il=2, -219)
        assert_eq!((recorded[7].cmd, recorded[7].sub_cmd), (205, 3));
        let del7: Value = serde_json::from_slice(&recorded[7].body).unwrap();
        assert_eq!(del7["il"], 2);
        assert_eq!(del7["data"][0]["gmi"], "9106");

        // Call 8: Case 8 (other group 9107 + hai_phia -> 205/3 il=2, 114)
        assert_eq!((recorded[8].cmd, recorded[8].sub_cmd), (205, 3));
        let del8: Value = serde_json::from_slice(&recorded[8].body).unwrap();
        assert_eq!(del8["il"], 2);
        assert_eq!(del8["data"][0]["gmi"], "9107");
    }

    let store = crate::store::Store::open(&root.0, "100").unwrap();
    let (u_hist, _) = store.history("user", "42", 20, 0, None).unwrap();
    assert_eq!(
        u_hist.iter().find(|m| m["id"] == "9104").unwrap()["recalled"],
        true
    );

    let (g_hist, _) = store.history("group", "900001796", 20, 0, None).unwrap();
    assert!(!g_hist.iter().any(|m| m["id"] == "9101"));
    assert!(!g_hist.iter().any(|m| m["id"] == "8108" || m["client_id"] == "8108"));
    assert!(!g_hist.iter().any(|m| m["id"] == "9103"));
    assert_eq!(
        g_hist.iter().find(|m| m["id"] == "9102").unwrap()["recalled"],
        true
    );
    assert!(!g_hist.iter().any(|m| m["id"] == "9105"));
    let kept_9106 = g_hist.iter().find(|m| m["id"] == "9106").unwrap();
    assert_ne!(kept_9106.get("recalled"), Some(&json!(true)));
    let kept_9107 = g_hist.iter().find(|m| m["id"] == "9107").unwrap();
    assert_ne!(kept_9107.get("recalled"), Some(&json!(true)));

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_stop_disappearing_resets_ttl_and_next_send_has_no_ttl() {
    use std::{
        collections::VecDeque,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use axum::{body::Body, http::Request as HttpRequest};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use futures_util::StreamExt as _;
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
        sync::{Notify, mpsc},
    };
    use tower::ServiceExt as _;
    use crate::mobile::{
        constants::{CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA},
        crypto::{SocketCrypto, pack_chat_element_frame, unpack_chat_element_frame},
    };
    use super::mobile_test_harness::{
        CapturedSocketCall, FakeSocketReply, seed_mobile_account,
        session_with_fake_socket_and_http,
    };

    let root = Fixture::new();
    {
        let store = crate::store::Store::open(&root.0, "100").unwrap();
        store
            .set_conversation_ttl("group", "900001796", 86_400_000_i64, 1_730_538_000.0_f64)
            .unwrap();
        store
            .record(
                "group",
                "900001796",
                &json!({
                    "id": "7200",
                    "client_id": "3200",
                    "sender_id": "100",
                    "is_self": true,
                    "text": "tin truoc khi ngung tu xoa",
                    "time": crate::auth::now(),
                    "ttl": 86_400_000_i64,
                    "raw": {
                        "msgId": "7200",
                        "cliMsgId": "3200",
                        "uidFrom": "100",
                        "idTo": "900001796",
                        "msgType": "webchat",
                        "ttl": 86_400_000_i64,
                    }
                }),
            )
            .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let queue = Arc::new(Mutex::new(VecDeque::from(vec![
        FakeSocketReply::send_ack(),
    ])));
    let recorded = Arc::new(Mutex::new(Vec::<CapturedSocketCall>::new()));
    let (push_tx, mut push_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let connected_count = Arc::new(AtomicUsize::new(0));
    let connected_notify = Arc::new(Notify::new());

    let queue_srv = Arc::clone(&queue);
    let recorded_srv = Arc::clone(&recorded);
    let conn_count_srv = Arc::clone(&connected_count);
    let conn_notify_srv = Arc::clone(&connected_notify);

    let peer = tokio::spawn(async move {
        let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(Duration::from_secs(30), listener.accept()).await
        else {
            return;
        };
        let Ok(Some(bytes)) = tokio::time::timeout(Duration::from_secs(30), async {
            let mut preamble = Vec::new();
            while !preamble.ends_with(b"\r\n\r\n") {
                preamble.push(socket.read_u8().await.ok()?);
            }
            let size = socket.read_u32_le().await.ok()? as usize;
            if size < 4 {
                return None;
            }
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            socket.read_exact(&mut bytes[4..]).await.ok()?;
            Some(bytes)
        })
        .await
        else {
            return;
        };
        let (auth, _, _) =
            SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32]))
                .unwrap();
        let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
        let crypto = Arc::new(
            SocketCrypto::new("ks_test_00000001", &STANDARD.encode([0x61_u8; 32])).unwrap(),
        );
        let ack = pack_chat_element_frame(
            b"",
            100,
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
        socket
            .write_all(&crypto.seal_data_frame(&ack).unwrap())
            .await
            .unwrap();
        conn_count_srv.fetch_add(1, Ordering::SeqCst);
        conn_notify_srv.notify_waiters();

        let (mut read_half, mut write_half) = socket.into_split();
        let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let writer_crypto = Arc::clone(&crypto);
        let writer_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    maybe_wire = outbound_rx.recv() => {
                        let Some(wire) = maybe_wire else { break; };
                        if write_half.write_all(&wire).await.is_err() {
                            break;
                        }
                        let _ = write_half.flush().await;
                    }
                    maybe_push = push_rx.recv() => {
                        let Some(body) = maybe_push else { break; };
                        let ce = pack_chat_element_frame(
                            &body,
                            100,
                            3,
                            3,
                            201,
                            83,
                            9001,
                            0,
                            0,
                            0,
                            0,
                            0,
                            CHAT_ELEMENT_VERSION,
                            SOCKET_KEY_DATA,
                        );
                        if let Ok(wire) = writer_crypto.seal_data_frame(&ce) {
                            if write_half.write_all(&wire).await.is_err() {
                                break;
                            }
                            let _ = write_half.flush().await;
                        }
                    }
                }
            }
        });

        loop {
            let Ok(Ok(size)) =
                tokio::time::timeout(Duration::from_secs(30), read_half.read_u32_le()).await
            else {
                break;
            };
            let size = size as usize;
            if size < 4 {
                break;
            }
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            let Ok(Ok(_)) = tokio::time::timeout(
                Duration::from_secs(10),
                read_half.read_exact(&mut bytes[4..]),
            )
            .await
            else {
                break;
            };
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&bytes).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if matches!(frame.cmd, 2 | 121 | 122 | 224) || (frame.cmd == 202 && frame.sub_cmd == 3) {
                continue;
            }
            recorded_srv.lock().unwrap().push(CapturedSocketCall {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                msg_type: frame.msg_type,
                destination: frame.des_id,
                destination_type: frame.des_type,
                client_id: frame.global_msg_id,
                body: frame.decoded_body_data.clone(),
            });
            let reply = queue_srv
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra socket command");
            let (resp_msg_type, resp_ret, body_bytes) = match reply {
                FakeSocketReply::Json(val) => (3_i8, 0_i32, serde_json::to_vec(&val).unwrap()),
                FakeSocketReply::DelayedJson(delay, val) => {
                    tokio::time::sleep(delay).await;
                    (3_i8, 0_i32, serde_json::to_vec(&val).unwrap())
                }
                FakeSocketReply::RawAck {
                    ret_code,
                    msg_type,
                    body,
                } => (msg_type, ret_code, body),
            };
            let resp = pack_chat_element_frame(
                &body_bytes,
                100,
                3,
                resp_msg_type,
                frame.cmd,
                frame.sub_cmd,
                frame.seq_id,
                0,
                frame.des_id,
                frame.des_type,
                frame.global_msg_id,
                resp_ret,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            if let Ok(wire) = crypto.seal_data_frame(&resp) {
                let _ = outbound_tx.send(wire);
            }
        }
        writer_handle.abort();
    });

    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);
    let app = super::router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let notified = connected_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if connected_count.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    })
    .await
    .unwrap();

    let (c_before, _, conv_before) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_before, 200, "{conv_before}");
    let thr_before = conv_before["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread_type"] == "group" && t["thread_id"] == "900001796")
        .expect("expected group 900001796 before stopping disappearing");
    assert_eq!(thr_before["auto_delete_ttl"], 86_400_000_i64, "{thr_before}");

    let sse_resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/api/events")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut sse_stream = sse_resp.into_body().into_data_stream();
    let mut sse_buf = String::new();
    let first_chunk = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    sse_buf.push_str(&String::from_utf8_lossy(&first_chunk));

    let stop_payload = json!({
        "id": 7201_i64,
        "cliMsgId": 3201_i64,
        "fromU": 100_i64,
        "to": 900001796_i64,
        "ts": 1_730_538_903_000_i64,
        "msgType": "webchat",
        "layoutType": 1_i64,
        "ttl": 86_400_000_i64,
        "attach": {
            "action": "msginfo.actionlist",
            "ttl_section": 2_i64,
            "ttl": 86_400_000_i64,
            "params": {
                "msg": {
                    "vi": "Bạn ngừng Tin nhắn tự xóa.",
                    "en": "You turned off disappearing messages."
                },
                "actions": [
                    {
                        "actionType": "action.open.setting.disappear.msg",
                        "actionLabel": "Thay đổi",
                        "actionLabelv2": { "vi": "Thay đổi", "en": "Change" }
                    }
                ]
            }
        }
    });
    push_tx.send(stop_payload.to_string().into_bytes()).unwrap();

    let sse_ttl = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            while let Some(pos) = sse_buf.find("\n\n") {
                let block = sse_buf[..pos].to_owned();
                sse_buf.drain(..pos + 2);
                if block.lines().any(|l| l.trim() == "event: auto_delete_ttl") {
                    if let Some(data_line) = block.lines().find_map(|l| l.strip_prefix("data: ")) {
                        return serde_json::from_str::<Value>(data_line).unwrap();
                    }
                }
            }
            let chunk = sse_stream.next().await.unwrap().unwrap();
            sse_buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await
    .unwrap();
    assert_eq!(sse_ttl["thread_type"], "group");
    assert_eq!(sse_ttl["thread_id"], "900001796");
    assert_eq!(sse_ttl["ttl"], 0_i64);

    {
        let store = crate::store::Store::open(&root.0, "100").unwrap();
        assert_eq!(
            store.get_conversation_ttl("group", "900001796"),
            Ok(Some(0_i64))
        );
    }

    let (c_after, _, conv_after) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_after, 200, "{conv_after}");
    let thr_after = conv_after["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread_type"] == "group" && t["thread_id"] == "900001796")
        .expect("expected group 900001796 after stopping disappearing");
    assert!(
        thr_after.get("auto_delete_ttl").is_none(),
        "auto_delete_ttl must be cleared after stop: {thr_after}"
    );

    let (c_send, _, res_send) = send(
        &app,
        "POST",
        "/api/thread/900001796/send",
        &cookie,
        json!({"type": "group", "message": "tin sau khi ngung tu xoa"}).to_string(),
    )
    .await;
    assert_eq!(c_send, 200, "{res_send}");
    assert!(
        res_send["message"].get("ttl").is_none(),
        "sent message must not have ttl: {res_send}"
    );
    assert!(
        res_send["message"]["raw"].get("ttl").is_none(),
        "sent message raw must not have ttl: {res_send}"
    );

    {
        let rec = recorded.lock().unwrap();
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].cmd, 201);
        assert_eq!(rec[0].body, b"tin sau khi ngung tu xoa");
    }

    {
        let store = crate::store::Store::open(&root.0, "100").unwrap();
        let (hist, _) = store.history("group", "900001796", 20, 0, None).unwrap();
        let saved = hist
            .iter()
            .find(|m| m["text"] == "tin sau khi ngung tu xoa")
            .expect("expected sent message in store history");
        assert!(saved.get("ttl").is_none(), "stored msg must not have ttl: {saved}");
        assert!(saved["raw"].get("ttl").is_none(), "stored msg.raw must not have ttl: {saved}");
    }

    peer.abort();
}

#[tokio::test]
async fn pc_send_ralo_bao_gio_xoa_text_link_contact_noop_and_note_error() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (app, _root, _fake, state, cookie) = setup().await;

    // 1. Noop: ralo_bao_gio_xoa=true không có ralo_tu_xoa_sau, và ralo_bao_gio_xoa=false
    let before = state.calls.lock().unwrap().len();
    let (c_noop, _, r_noop) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "tin noop", "ralo_bao_gio_xoa": true}).to_string(),
    )
    .await;
    assert_eq!(c_noop, 200_u16, "{r_noop}");
    assert!(r_noop.get("ralo_auto_delete").is_none(), "{r_noop}");
    assert!(r_noop.get("ralo_bao_gio_xoa").is_none(), "{r_noop}");
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1_usize);
        assert_eq!(calls.last().unwrap().2["message"], "tin noop");
    }

    let before = state.calls.lock().unwrap().len();
    let (c_off, _, r_off) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "tin tat", "ralo_tu_xoa_sau": "45s", "ralo_bao_gio_xoa": false}).to_string(),
    )
    .await;
    assert_eq!(c_off, 200_u16, "{r_off}");
    assert_eq!(r_off["ralo_auto_delete"]["mode"], "auto");
    assert!(r_off.get("ralo_bao_gio_xoa").is_none(), "{r_off}");
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1_usize);
        assert_eq!(calls.last().unwrap().2["message"], "tin tat");
    }

    // 2. Tin chữ cùng ngày (45s => HH:MM) & khác ngày (30h => HH:MM dd/MM)
    let before = state.calls.lock().unwrap().len();
    let (c_same, _, r_same) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "tin cung ngay", "ralo_tu_xoa_sau": "45s", "ralo_bao_gio_xoa": true}).to_string(),
    )
    .await;
    assert_eq!(c_same, 200_u16, "{r_same}");
    let same_line = r_same["ralo_bao_gio_xoa"]["text"]
        .as_str()
        .expect("ralo_bao_gio_xoa.text");
    let same_stamp = same_line.strip_prefix("🕒 Tự xoá lúc ").unwrap();
    assert_eq!(same_stamp.len(), 5_usize, "{same_line}");
    assert!(!same_stamp.contains('/'), "{same_line}");
    assert!(r_same["ralo_bao_gio_xoa"]["note_msg_id"].is_null());
    assert!(r_same["ralo_bao_gio_xoa"]["job"].is_null());
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1_usize);
        assert_eq!(calls.last().unwrap().2["message"], format!("tin cung ngay\n{same_line}"));
    }

    let before = state.calls.lock().unwrap().len();
    let (c_30h, _, r_30h) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/send",
        &cookie,
        json!({"message": "tin 30h", "ralo_tu_xoa_sau": "30h", "ralo_bao_gio_xoa": "1"}).to_string(),
    )
    .await;
    assert_eq!(c_30h, 200_u16, "{r_30h}");
    let line_30h = r_30h["ralo_bao_gio_xoa"]["text"].as_str().unwrap();
    let stamp_30h = line_30h.strip_prefix("🕒 Tự xoá lúc ").unwrap();
    assert!(stamp_30h.contains('/'), "{line_30h}");
    assert_eq!(stamp_30h.len(), 11_usize, "{line_30h}");
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1_usize);
        assert_eq!(calls.last().unwrap().2["message"], format!("tin 30h\n{line_30h}"));
    }

    // 3. sendlink: có message / chỉ có desc / không chữ
    let before = state.calls.lock().unwrap().len();
    let (c_lm, _, r_lm) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/sendlink",
        &cookie,
        json!({
            "link": "https://example.com/a",
            "message": "Xem link",
            "ralo_tu_xoa_sau": "45s",
            "ralo_bao_gio_xoa": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_lm, 200_u16, "{r_lm}");
    let lm_line = r_lm["ralo_bao_gio_xoa"]["text"].as_str().unwrap();
    assert!(lm_line.starts_with("🕒 Tự xoá lúc "), "{lm_line}");
    assert!(r_lm["ralo_bao_gio_xoa"]["note_msg_id"].is_null());
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1_usize);
        let last = calls.last().unwrap();
        assert_eq!(last.1, "/api/message/link");
        assert_eq!(last.2["msg"], format!("Xem link\n{lm_line}"));
    }

    let before = state.calls.lock().unwrap().len();
    let (c_ld, _, r_ld) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/sendlink",
        &cookie,
        json!({
            "link": "https://example.com/b",
            "desc": "Mo ta link",
            "ralo_tu_xoa_sau": "45s",
            "ralo_bao_gio_xoa": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_ld, 200_u16, "{r_ld}");
    let ld_line = r_ld["ralo_bao_gio_xoa"]["text"].as_str().unwrap();
    assert!(ld_line.starts_with("🕒 Tự xoá lúc "), "{ld_line}");
    assert!(r_ld["ralo_bao_gio_xoa"]["note_msg_id"].is_null());
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 1_usize);
        let last = calls.last().unwrap();
        assert_eq!(last.1, "/api/message/link");
        assert_eq!(last.2["msg"], "");
        assert_eq!(last.2["desc"], format!("Mo ta link\n{ld_line}"));
    }

    let before = state.calls.lock().unwrap().len();
    let (c_ln, _, r_ln) = send(
        &app,
        "POST",
        "/api/thread/fake-group/sendlink",
        &cookie,
        json!({
            "type": "group",
            "link": "https://example.com/c",
            "ralo_tu_xoa_sau": "45s",
            "ralo_che_do": "phia_toi",
            "ralo_bao_gio_xoa": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_ln, 200_u16, "{r_ln}");
    let ln_note = &r_ln["ralo_bao_gio_xoa"];
    let ln_text = ln_note["text"].as_str().unwrap();
    assert!(ln_text.starts_with("🕒 Tin trên tự xoá lúc "), "{ln_note}");
    assert!(ln_note["note_msg_id"].as_str().is_some_and(|s| !s.is_empty()), "{ln_note}");
    assert_eq!(ln_note["job"]["mode"], "phia_toi");
    assert_eq!(ln_note["job"]["at"], r_ln["ralo_auto_delete"]["at"]);
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 2_usize);
        assert_eq!(calls[before].1, "/api/group/sendlink");
        assert_eq!(calls[before + 1_usize].1, "/api/group/sendmsg");
        assert_eq!(calls[before + 1_usize].2["message"], ln_text);
    }

    // 4. sendcontact => 2 lệnh + job tin báo cùng `at` và `mode`
    let before = state.calls.lock().unwrap().len();
    let (c_cnt, _, r_cnt) = send(
        &app,
        "POST",
        "/api/thread/fake-peer/sendcontact",
        &cookie,
        json!({
            "contact_id": "200001",
            "name": "Ban B",
            "ralo_tu_xoa_sau": "45s",
            "ralo_che_do": "thu_hoi",
            "ralo_bao_gio_xoa": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_cnt, 200_u16, "{r_cnt}");
    let cnt_note = &r_cnt["ralo_bao_gio_xoa"];
    let cnt_text = cnt_note["text"].as_str().unwrap();
    assert!(cnt_text.starts_with("🕒 Tin trên tự xoá lúc "), "{cnt_note}");
    assert!(cnt_note["note_msg_id"].as_str().is_some_and(|s| !s.is_empty()), "{cnt_note}");
    assert_eq!(cnt_note["job"]["mode"], "thu_hoi");
    assert_eq!(cnt_note["job"]["at"], r_cnt["ralo_auto_delete"]["at"]);
    {
        let calls = state.calls.lock().unwrap();
        assert_eq!(calls.len(), before + 2_usize);
        assert_eq!(calls[before].1, "/api/message/contact");
        assert_eq!(calls[before + 1_usize].1, "/api/message/sms");
        assert_eq!(calls[before + 1_usize].2["message"], cnt_text);
    }

    // 5. Lỗi khi gửi tin báo => phản hồi chính vẫn 200, giữ ralo_auto_delete, gắn error vào ralo_bao_gio_xoa
    #[derive(Clone)]
    struct FailSecondSend {
        sends: Arc<AtomicUsize>,
    }
    async fn fail_second_send(State(st): State<FailSecondSend>, request: Request) -> Response {
        let path = request.uri().path().to_owned();
        if path.ends_with("/conv/autodelete/getConvers") {
            return Json(json!({
                "error_code": 0,
                "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {"convers": []}})).unwrap()
            }))
            .into_response();
        }
        let query = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
        let q: std::collections::HashMap<_, _> = query.query_pairs().into_owned().collect();
        let encoded = if request.method() == Method::GET || q.contains_key("params") {
            q["params"].clone()
        } else {
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let form = reqwest::Url::parse(&format!(
                "http://fake.invalid/?{}",
                String::from_utf8(bytes.to_vec()).unwrap()
            ))
            .unwrap();
            form.query_pairs()
                .find(|(k, _)| k == "params")
                .unwrap()
                .1
                .into_owned()
        };
        let body = crypto::postlogin(&json!({"data": encoded}), KEY).unwrap();
        if st.sends.fetch_add(1_usize, Ordering::Relaxed) >= 1_usize {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({}))).into_response();
        }
        let response = json!({"msgId": format!("fake-msg-{}", body["clientId"])});
        Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": response})).unwrap()
        }))
        .into_response()
    }
    let fail_fake = FakeZalo::spawn(
        Router::new()
            .fallback(fail_second_send)
            .with_state(FailSecondSend {
                sends: Arc::new(AtomicUsize::new(0_usize)),
            }),
    )
    .await;
    let fail_root = Fixture::new();
    saved(&fail_root);
    let fail_app = router_with_endpoints(
        fail_root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fail_fake.addr),
    );
    let fail_cookie = login_ok(&fail_app).await;
    let (c_err, _, r_err) = send(
        &fail_app,
        "POST",
        "/api/thread/fake-peer/sendcontact",
        &fail_cookie,
        json!({
            "contact_id": "200001",
            "name": "Ban Loi",
            "ralo_tu_xoa_sau": "45s",
            "ralo_bao_gio_xoa": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_err, 200_u16, "{r_err}");
    assert_eq!(r_err["ralo_auto_delete"]["status"], "pending");
    assert!(
        r_err["ralo_bao_gio_xoa"]["text"]
            .as_str()
            .unwrap()
            .starts_with("🕒 Tin trên tự xoá lúc ")
    );
    assert!(r_err["ralo_bao_gio_xoa"]["note_msg_id"].is_null());
    assert!(r_err["ralo_bao_gio_xoa"]["job"].is_null());
    assert!(
        r_err["ralo_bao_gio_xoa"]["error"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
}

#[tokio::test]
async fn mobile_group_ralo_bao_gio_xoa_note_uses_205_3_and_inherits_giu_ban_luu() {
    use super::mobile_test_harness::{
        FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
        spawn_fake_mobile_socket,
    };
    use crate::store::{ExpiredVisibility, Store};

    let root = Fixture::new();
    let replies = vec![
        FakeSocketReply::send_ack(),
        FakeSocketReply::send_ack(),
        FakeSocketReply::Json(json!({"error_code": 0})),
        FakeSocketReply::Json(json!({"error_code": 0})),
    ];
    let (port, fake_sock) = spawn_fake_mobile_socket(100_i32, replies).await;
    let session = session_with_fake_socket_and_http(100_i64, port, None, &[]);
    seed_mobile_account(&root, session);
    let app = super::router(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_RECALL_POLL_MS", "50")])
            .unwrap(),
    );
    let cookie = login_ok(&app).await;

    let (c_keep, _, r_keep) = send(
        &app,
        "POST",
        "/api/thread/900/auto_delete_keep",
        &cookie,
        json!({"type": "group", "giu_ban_luu": true}).to_string(),
    )
    .await;
    assert_eq!(c_keep, 200_u16, "{r_keep}");
    assert_eq!(r_keep["giu_ban_luu"], true, "{r_keep}");

    let (c_send, _, r) = send(
        &app,
        "POST",
        "/api/thread/900/sendcontact",
        &cookie,
        json!({
            "type": "group",
            "contact_id": "200002",
            "name": "Ban Nhom",
            "ralo_tu_xoa_sau": "1s",
            "ralo_che_do": "hai_phia",
            "ralo_bao_gio_xoa": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_send, 200_u16, "{r}");
    assert_eq!(r["ralo_auto_delete"]["mode"], "hai_phia", "{r}");
    assert_eq!(
        r["ralo_auto_delete"]["strategy_preview"]["strategy"],
        "xoa_moi_nguoi",
        "{r}"
    );
    assert_eq!(r["ralo_bao_gio_xoa"]["job"]["mode"], "hai_phia", "{r}");
    assert_eq!(
        r["ralo_bao_gio_xoa"]["job"]["strategy_preview"]["strategy"],
        "xoa_moi_nguoi",
        "{r}"
    );
    assert_eq!(
        r["ralo_bao_gio_xoa"]["job"]["at"],
        r["ralo_auto_delete"]["at"],
        "{r}"
    );
    let note_text = r["ralo_bao_gio_xoa"]["text"]
        .as_str()
        .expect("ralo_bao_gio_xoa.text")
        .to_owned();
    assert!(
        note_text.starts_with("🕒 Tin trên tự xoá lúc "),
        "{r}"
    );

    let main_jid = r["ralo_auto_delete"]["id"].clone();
    let note_jid = r["ralo_bao_gio_xoa"]["job"]["id"].clone();

    let (main_job, note_job) = tokio::time::timeout(std::time::Duration::from_secs(5_u64), async {
        loop {
            let (_, _, all) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
            let jobs = all["jobs"].as_array().unwrap();
            let main_found = jobs.iter().find(|j| j["id"] == main_jid).cloned();
            let note_found = jobs.iter().find(|j| j["id"] == note_jid).cloned();
            if let (Some(m), Some(n)) = (main_found, note_found) {
                if m["status"] != "pending" && n["status"] != "pending" {
                    break (m, n);
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(25_u64)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(main_job["status"], "done", "{main_job}");
    assert_eq!(main_job["result"], "xoa_moi_nguoi", "{main_job}");
    assert_eq!(note_job["status"], "done", "{note_job}");
    assert_eq!(note_job["result"], "xoa_moi_nguoi", "{note_job}");

    {
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 4_usize);
        assert_eq!(
            (
                recorded[1].cmd,
                recorded[1].sub_cmd,
                recorded[1].destination,
                recorded[1].destination_type,
            ),
            (201_i16, 1_i8, 900_i32, 4_i8)
        );
        assert_eq!(
            std::str::from_utf8(&recorded[1].body).unwrap(),
            note_text
        );
        for call in [&recorded[2], &recorded[3]] {
            assert_eq!((call.cmd, call.sub_cmd), (205_i16, 3_i8));
            let del: Value = serde_json::from_slice(&call.body).unwrap();
            assert_eq!(del["il"], 2_i64, "{del}");
        }
    }

    let store = Store::open(&root.0, "100").unwrap();
    assert!(
        store
            .history("group", "900", 20_usize, 0_usize, None)
            .unwrap()
            .0
            .is_empty()
    );
    let kept_hist = store
        .history_with_visibility(
            "group",
            "900",
            20_usize,
            0_usize,
            None,
            ExpiredVisibility {
                include_server_ttl: false,
                include_ralo_deleted: true,
            },
        )
        .unwrap()
        .0;
    assert_eq!(kept_hist.len(), 2_usize, "{kept_hist:?}");
    for msg in &kept_hist {
        assert_eq!(msg["ralo_deleted"], true, "{msg}");
        assert_eq!(msg["ralo_deleted_mode"], "hai_phia", "{msg}");
        assert_eq!(msg["ralo_deleted_result"], "xoa_moi_nguoi", "{msg}");
    }
    assert!(
        kept_hist.iter().any(|m| m["text"] == note_text),
        "{kept_hist:?}"
    );

    fake_sock.peer.abort();
}

#[tokio::test]
async fn ttl_may_chu_pc_nhom_va_1to1_luon_theo_han_hoi_thoai() {
    #[derive(Clone)]
    struct PcTtlFake {
        calls: Arc<Mutex<Vec<(String, String, Value)>>>,
    }
    async fn handle_pc_ttl(State(st): State<PcTtlFake>, request: Request) -> Response {
        let method = request.method().to_string();
        let path = request.uri().path().to_owned();
        if path.ends_with("/conv/autodelete/getConvers") {
            let payload = json!({
                "convers": [
                    {"destId": "grp-1ngay", "ttl": 86_400_000_u64},
                    {"destId": "peer-7ngay", "ttl": 604_800_000_u64}
                ]
            });
            return Json(json!({
                "error_code": 0,
                "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": payload})).unwrap()
            }))
            .into_response();
        }
        let query = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
        let q: std::collections::HashMap<_, _> = query.query_pairs().into_owned().collect();
        let encoded = if request.method() == Method::GET || q.contains_key("params") {
            q["params"].clone()
        } else {
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let form = reqwest::Url::parse(&format!(
                "http://fake.invalid/?{}",
                String::from_utf8(bytes.to_vec()).unwrap()
            ))
            .unwrap();
            form.query_pairs()
                .find(|(k, _)| k == "params")
                .unwrap()
                .1
                .into_owned()
        };
        let body = crypto::postlogin(&json!({"data": encoded}), KEY).unwrap();
        let response = json!({"msgId": format!("fake-msg-{}", body["clientId"])});
        st.calls.lock().unwrap().push((method, path, body));
        Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": response})).unwrap()
        }))
        .into_response()
    }

    let calls = Arc::new(Mutex::new(Vec::new()));
    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(handle_pc_ttl)
            .with_state(PcTtlFake {
                calls: Arc::clone(&calls),
            }),
    )
    .await;
    let root = Fixture::new();
    saved(&root);
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    // 1. PC nhóm bật 1 ngày, xin 30s -> wire giữ 30s, lưu & trả hạn 1 ngày, cảnh báo ly_do="nhom"
    let (c1, _, r1) = send(
        &app,
        "POST",
        "/api/thread/grp-1ngay/send",
        &cookie,
        json!({"message": "nhom 1 ngay", "type": "group", "ttl": 30_000_u64}).to_string(),
    )
    .await;
    assert_eq!(c1, 200_u16, "{r1}");
    assert_eq!(calls.lock().unwrap().last().unwrap().2["ttl"], 30_000_u64);
    assert_eq!(r1["message"]["ttl"], 86_400_000_u64, "{r1}");
    assert_eq!(r1["ttl_ap_dung_ms"], 86_400_000_u64, "{r1}");
    assert_eq!(
        r1["ttl_canh_bao"],
        json!({"xin_ms": 30_000_u64, "ap_dung_ms": 86_400_000_u64, "ly_do": "nhom"}),
        "{r1}"
    );
    assert!(r1["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r1}");

    // 2. PC nhóm tắt tự xoá, xin 30s -> wire giữ 30s, lưu null, ap_dung_ms=0, cảnh báo ly_do="nhom"
    let (c2, _, r2) = send(
        &app,
        "POST",
        "/api/thread/grp-tat/send",
        &cookie,
        json!({"message": "nhom tat", "type": "group", "ttl": 30_000_u64}).to_string(),
    )
    .await;
    assert_eq!(c2, 200_u16, "{r2}");
    assert_eq!(calls.lock().unwrap().last().unwrap().2["ttl"], 30_000_u64);
    assert!(r2["message"]["ttl"].is_null(), "{r2}");
    assert_eq!(r2["ttl_ap_dung_ms"], 0_u64, "{r2}");
    assert_eq!(
        r2["ttl_canh_bao"],
        json!({"xin_ms": 30_000_u64, "ap_dung_ms": 0_u64, "ly_do": "nhom"}),
        "{r2}"
    );
    assert!(r2["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r2}");

    // 3. PC 1-1 tắt tự xoá, xin 30s -> wire giữ 30s, lưu null, ap_dung_ms=0, cảnh báo ly_do="may_tinh"
    let (c3, _, r3) = send(
        &app,
        "POST",
        "/api/thread/peer-tat/send",
        &cookie,
        json!({"message": "peer tat", "ttl": 30_000_u64}).to_string(),
    )
    .await;
    assert_eq!(c3, 200_u16, "{r3}");
    assert_eq!(calls.lock().unwrap().last().unwrap().2["ttl"], 30_000_u64);
    assert!(r3["message"]["ttl"].is_null(), "{r3}");
    assert_eq!(r3["ttl_ap_dung_ms"], 0_u64, "{r3}");
    assert_eq!(
        r3["ttl_canh_bao"],
        json!({"xin_ms": 30_000_u64, "ap_dung_ms": 0_u64, "ly_do": "may_tinh"}),
        "{r3}"
    );
    assert!(r3["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r3}");

    // 4. PC 1-1 bật 7 ngày, xin 30s -> wire giữ 30s, lưu & trả 7 ngày, cảnh báo ly_do="may_tinh"
    let (c4, _, r4) = send(
        &app,
        "POST",
        "/api/thread/peer-7ngay/send",
        &cookie,
        json!({"message": "peer 7 ngay", "ttl": 30_000_u64}).to_string(),
    )
    .await;
    assert_eq!(c4, 200_u16, "{r4}");
    assert_eq!(calls.lock().unwrap().last().unwrap().2["ttl"], 30_000_u64);
    assert_eq!(r4["message"]["ttl"], 604_800_000_u64, "{r4}");
    assert_eq!(r4["ttl_ap_dung_ms"], 604_800_000_u64, "{r4}");
    assert_eq!(
        r4["ttl_canh_bao"],
        json!({"xin_ms": 30_000_u64, "ap_dung_ms": 604_800_000_u64, "ly_do": "may_tinh"}),
        "{r4}"
    );
    assert!(r4["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r4}");

    // 5. PC 1-1 bật 7 ngày, xin đúng 7 ngày và không xin ttl -> đều lưu 7 ngày, không cảnh báo
    for body in [
        json!({"message": "peer khop han", "ttl": 604_800_000_u64}),
        json!({"message": "peer mac dinh"}),
    ] {
        let (code, _, res) = send(
            &app,
            "POST",
            "/api/thread/peer-7ngay/send",
            &cookie,
            body.to_string(),
        )
        .await;
        assert_eq!(code, 200_u16, "{res}");
        assert_eq!(res["message"]["ttl"], 604_800_000_u64, "{res}");
        assert_eq!(res["ttl_ap_dung_ms"], 604_800_000_u64, "{res}");
        assert!(res["ttl_canh_bao"].is_null(), "{res}");
        assert!(res["warning"].is_null(), "{res}");
    }

    // 6. PC nhóm sendlink grp-1ngay xin 30s -> wire giữ 30s, lưu 1 ngày, cảnh báo ly_do="nhom"
    let (c6, _, r6) = send(
        &app,
        "POST",
        "/api/thread/grp-1ngay/sendlink",
        &cookie,
        json!({
            "type": "group",
            "link": "https://example.com/pc",
            "ttl": 30_000_u64
        })
        .to_string(),
    )
    .await;
    assert_eq!(c6, 200_u16, "{r6}");
    assert_eq!(calls.lock().unwrap().last().unwrap().2["ttl"], 30_000_u64);
    assert_eq!(r6["message"]["ttl"], 86_400_000_u64, "{r6}");
    assert_eq!(r6["ttl_ap_dung_ms"], 86_400_000_u64, "{r6}");
    assert_eq!(
        r6["ttl_canh_bao"],
        json!({"xin_ms": 30_000_u64, "ap_dung_ms": 86_400_000_u64, "ly_do": "nhom"}),
        "{r6}"
    );
    assert!(r6["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r6}");

    // 7. Lịch sử lưu trong kho khớp hạn từng hội thoại
    let (ch1, _, h_grp) = send(&app, "GET", "/api/thread/grp-1ngay/history?type=group", &cookie, "").await;
    assert_eq!(ch1, 200_u16, "{h_grp}");
    let grp_msgs = h_grp["messages"].as_array().unwrap();
    assert_eq!(grp_msgs.len(), 2_usize, "{h_grp}");
    for msg in grp_msgs {
        assert_eq!(msg["ttl"], 86_400_000_u64, "{msg}");
    }

    let (ch2, _, h_peer) = send(&app, "GET", "/api/thread/peer-7ngay/history", &cookie, "").await;
    assert_eq!(ch2, 200_u16, "{h_peer}");
    let peer_msgs = h_peer["messages"].as_array().unwrap();
    assert_eq!(peer_msgs.len(), 3_usize, "{h_peer}");
    for msg in peer_msgs {
        assert_eq!(msg["ttl"], 604_800_000_u64, "{msg}");
    }
}
