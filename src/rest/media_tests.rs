use super::*;
use super::tests::{send,login_ok};
use crate::{storage::write_private_atomic,test_support::{FakeZalo,Fixture},zalo::{chat::Chat,crypto,file_async::FileAsync,http::ZaloHttp,session::Session}};
use std::{collections::HashMap,sync::atomic::AtomicBool,time::Duration};
use axum::{body::Body,extract::Request};
use tokio::sync::mpsc;
const KEY:&str="MDEyMzQ1Njc4OWFiY2RlZg==";
#[derive(Clone)]
struct Media {
    calls:Arc<Mutex<Vec<(String,Value,usize)>>>,
    early:Option<Arc<FileAsync>>,events:mpsc::Sender<Value>,receiver:Arc<tokio::sync::Mutex<mpsc::Receiver<Value>>>,
    event_url:Arc<Mutex<String>>,emit:bool,empty:bool,
}
fn envelope(data:Value)->Response{Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":data})).unwrap()})).into_response()}
async fn media_socket(State(state):State<Media>,upgrade:axum::extract::ws::WebSocketUpgrade)->Response{
    use axum::extract::ws::Message;
    upgrade.on_upgrade(move |mut socket|async move{
        socket.send(Message::Binary(crate::zalo::ws::encode(1,1,&json!({"key":KEY})).into())).await.unwrap();
        while let Some(batch)=state.receiver.lock().await.recv().await{
            let payload=json!({"encrypt":0,"data":json!({"data":batch}).to_string()});
            if socket.send(Message::Binary(crate::zalo::ws::encode(601,0,&payload).into())).await.is_err(){break;}
        }
    })
}
async fn fake(State(state):State<Media>,request:Request)->Response{
    let path=request.uri().path().to_owned();
    if path=="/ctrl/"{let batch=state.receiver.lock().await.recv().await.unwrap_or(json!({}));return envelope(batch);}
    assert_eq!(request.headers()[header::COOKIE],"zpw_sek=fake-cookie");
    let url=reqwest::Url::parse(&format!("http://fake.invalid{}",request.uri())).unwrap();
    let q:HashMap<_,_>=url.query_pairs().into_owned().collect();assert_eq!(q["zpw_type"],"24");
    let ctype=request.headers().get(header::CONTENT_TYPE).and_then(|v|v.to_str().ok()).unwrap_or("").to_owned();
    let bytes=to_bytes(request.into_body(),1024*1024).await.unwrap();
    let encoded=if let Some(params)=q.get("params"){params.clone()}else{
        let url=reqwest::Url::parse(&format!("http://fake.invalid/?{}",std::str::from_utf8(&bytes).unwrap())).unwrap();
        url.query_pairs().find(|(k,_)|k=="params").unwrap().1.into_owned()
    };
    let body=crypto::postlogin(&json!({"data":encoded}),KEY).unwrap();
    if path.ends_with("getConvers"){return envelope(json!({"convers":[{"destId":"fake-peer","ttl":86400000}]}));}
    let mut size=0;
    if ctype.starts_with("multipart/"){
        let parts=attachment::parse(&bytes,&ctype).unwrap();
        let field=if path.ends_with("upload"){"chunkContent"}else{"fileContent"};
        size=parts.files[field].data.len();assert_eq!(parts.files.len(),1);
        if path.ends_with("upload"){
            assert!(size<=256000);assert!(body["clientId"].is_u64());
            for key in ["fileType","isE2EE","checksum"]{assert!(body.get(key).is_none());}
            assert_eq!(q["type"],if path.contains("/group/"){ "11" }else{"2"});
        }
    }
    state.calls.lock().unwrap().push((path.clone(),body.clone(),size));
    if path.ends_with("upload"){
        let id=format!("fake-file-{}",body["clientId"]);
        if body["chunkId"]==body["totalChunk"]&&state.emit {
            let url=state.event_url.lock().unwrap().clone();
            let batch=json!({"controls":[{"content":{"act_type":"file_done","fileId":id,"data":json!({"url":url}).to_string()}}]});
            if let Some(registry)=&state.early{registry.handle(&batch);}else{let events=state.events.clone();tokio::spawn(async move{tokio::time::sleep(Duration::from_millis(20)).await;events.send(batch).await.unwrap();});}
        }
        envelope(json!({"finished":1,"fileId":id,"url":"https://evil.invalid/IGNORE_UPLOAD_URL"}))
    }else if state.empty {envelope(json!({}))}
    else{envelope(json!({"msgId":format!("fake-created-{}",body["clientId"])}))}
}
async fn fake_media(early:Option<Arc<FileAsync>>,emit:bool,empty:bool)->(FakeZalo,Media){
    let (events,receiver)=mpsc::channel(16);
    let state=Media {calls:Arc::new(Mutex::new(Vec::new())),early,events,receiver:Arc::new(tokio::sync::Mutex::new(receiver)),event_url:Arc::new(Mutex::new(String::new())),emit,empty};
    let server=FakeZalo::spawn(Router::new().route("/ws",get(media_socket)).fallback(fake).with_state(state.clone())).await;
    *state.event_url.lock().unwrap()=format!("http://{}/synthetic-media",server.addr);(server,state)
}
fn session(extra:Value)->Session{
    let mut session=json!({"zpw_sek":"fake-cookie","uid":"fake-own","client":"pc","device_id":"fake-device","zpw_enk":KEY});
    for (k,v) in extra.as_object().unwrap(){session[k]=v.clone();}serde_json::from_value(session).unwrap()
}
fn chat(server:&FakeZalo,files:Arc<FileAsync>)->Chat{
    let endpoints=ZaloEndpoints::loopback(server.addr);let mut http=ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap();http.session_cookie("zpw_sek","fake-cookie").unwrap();
    let mut chat=Chat::new(Arc::new(http),endpoints,session(json!({})),(24,697),Arc::new(AtomicBool::new(true)),files);chat.file_timeout=Duration::from_millis(500);chat
}
#[tokio::test]
async fn file_early_and_late_events_chunks_checksum_ttl_and_timeout_stop(){
    for early in [true,false]{
        let registry=Arc::new(FileAsync::default());let (server,state)=fake_media(if early{Some(registry.clone())}else{None},true,false).await;
        let chat=chat(&server,registry.clone());
        let feeder=if !early{let registry=registry.clone();let receiver=state.receiver.clone();Some(tokio::spawn(async move{while let Some(batch)=receiver.lock().await.recv().await{registry.handle(&batch);}}))}else{None};
        for kind in ["user","group"]{
            let sent=chat.send_file(kind,"g-raw-id","fake.TXT",&vec![7;256001],999).await.unwrap();assert!(sent.data["msgId"].is_string());
            let calls=state.calls.lock().unwrap();let wire=&calls.last().unwrap().1;
            assert_eq!(wire["ttl"],999);assert_eq!(wire["extension"],"TXT");assert_eq!(wire["fType"],1);assert_eq!(wire["fileUrl"],*state.event_url.lock().unwrap());
            // hashlib.md5(bytes([7])*256001), kiểm độc lập bằng Python.
            assert_eq!(wire["checksum"],"32e0f76b0a483d70329049633ef65f10");
            assert_eq!(wire[if kind=="group"{"grid"}else{"toid"}],"g-raw-id");assert_eq!(wire.get("imei").is_some(),kind=="user");
            let uploads:Vec<_>=calls.iter().filter(|(p,b,_)|p.ends_with("upload")&&b["clientId"]==wire["clientId"]).collect();assert_eq!(uploads.len(),2);assert_eq!(uploads[0].2,256000);assert_eq!(uploads[1].2,1);
        }
        if let Some(feeder)=feeder{feeder.abort();}
    }
    let registry=Arc::new(FileAsync::default());let (server,state)=fake_media(Some(registry.clone()),false,false).await;let chat=chat(&server,registry);
    assert_eq!(chat.send_file("user","fake","fake.txt",b"fake-data",0).await.err().unwrap().to_string(),"het_thoi_gian_cho_file_done");
    assert!(state.calls.lock().unwrap().iter().all(|(p,_,_)|p.ends_with("upload")));
}
#[tokio::test]
async fn file_done_foreign_url_and_empty_send_response_are_rejected(){
    for (url,empty,expected) in [("https://evil.invalid/fake",false,"url_zalo_bi_chan"),("",true,"zalo_khong_tra_ma_tin")]{
        let registry=Arc::new(FileAsync::default());let (server,state)=fake_media(Some(registry.clone()),true,empty).await;
        if !url.is_empty(){*state.event_url.lock().unwrap()=url.into();}
        let chat=chat(&server,registry);assert_eq!(chat.send_file("user","fake","x.txt",b"fake",0).await.err().unwrap().to_string(),expected);
        if !url.is_empty(){assert_eq!(state.calls.lock().unwrap().len(),1);}
    }
}
pub(super) async fn upload_request(app:&Router,cookie:&str,path:&str,fields:&[(&str,&str)],file:Option<(&str,&str,&[u8])>)->(u16,Value){
    let mut data=Vec::new();for (k,v) in fields{data.extend_from_slice(format!("--test\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());}
    if let Some((name,mime,bytes))=file{data.extend_from_slice(format!("--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n").as_bytes());data.extend_from_slice(bytes);data.extend_from_slice(b"\r\n");}
    data.extend_from_slice(b"--test--\r\n");
    let req=axum::http::Request::builder().method("POST").uri(path).header(header::COOKIE,cookie).header(header::CONTENT_TYPE,"multipart/form-data; boundary=test").body(Body::from(data)).unwrap();
    use tower::ServiceExt;let response=app.clone().oneshot(req).await.unwrap();let code=response.status().as_u16();let raw=to_bytes(response.into_body(),1024*1024).await.unwrap();(code,serde_json::from_slice(&raw).unwrap())
}
#[tokio::test]
async fn multipart_rest_file_via_ctrl_poll_photo_dimensions_album_and_video(){
    let (server,state)=fake_media(None,true,false).await;let root=Fixture::new();
    let session=session(json!({"poll_ctl_urls":[format!("http://{}/ctrl",server.addr)]}));write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&session).unwrap()).unwrap();
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(server.addr));let cookie=login_ok(&app).await;
    let result=tokio::time::timeout(Duration::from_secs(4),upload_request(&app,&cookie,"/api/thread/fake-peer/sendfile",&[],Some(("fake.txt","text/plain",b"fake-content")))).await.unwrap();
    assert_eq!(result.0,200);assert_eq!(result.1["message"]["kind"],"file");assert_eq!(result.1["message"]["file_url"],*state.event_url.lock().unwrap());assert_eq!(state.calls.lock().unwrap().last().unwrap().1["ttl"],86400000);
    let mut png=b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();png.extend(640u32.to_be_bytes());png.extend(360u32.to_be_bytes());
    let result=upload_request(&app,&cookie,"/api/thread/fake-group/sendfile",&[("kind","photo"),("type","group"),("ttl","1000"),("desc","fake-caption"),("groupLayoutId","fake-album"),("totalItemInGroup","2"),("isGroupLayout","1"),("idInGroup","0")],Some(("fake.png","image/png",&png))).await;
    assert_eq!(result.0,200);let wire=state.calls.lock().unwrap().last().unwrap().1.clone();assert_eq!(wire["width"],640);assert_eq!(wire["height"],360);assert_eq!(wire["groupLayoutId"],"fake-album");assert_eq!(wire["ttl"],1000);
    // Automation HA (vd. zalo_call.send_video) không biết kích thước/thời lượng video thật, chỉ gửi tệp — gateway phải tự đo
    // bằng ffprobe như đường chuyển tiếp tệp nhận được, nếu không Zalo từ chối gửi (error_code=114 "Tham số không hợp lệ").
    let real_mp4=tokio::process::Command::new("ffmpeg").args(["-hide_banner","-loglevel","error","-threads","1",
        "-f","lavfi","-i","color=c=black:s=64x48:r=5","-t","0.4","-an","-c:v","mpeg4",
        "-movflags","frag_keyframe+empty_moov","-f","mp4","pipe:1"]).output().await.unwrap().stdout;
    let result=tokio::time::timeout(Duration::from_secs(10),upload_request(&app,&cookie,"/api/thread/fake-group/sendfile",&[("kind","video"),("type","group"),("ttl","1000")],Some(("real.mp4","video/mp4",real_mp4.as_slice())))).await.unwrap();
    assert_eq!(result.0,200);let info:Value=serde_json::from_str(state.calls.lock().unwrap().last().unwrap().1["msgInfo"].as_str().unwrap()).unwrap();
    assert_eq!(info["width"],64);assert_eq!(info["height"],48);assert!(info["duration"].as_u64().is_some_and(|d|(300..=500).contains(&d)),"duration tu do thuc: {info}");
    let result=tokio::time::timeout(Duration::from_secs(4),upload_request(&app,&cookie,"/api/thread/fake-group/sendfile",&[("kind","video"),("type","group"),("ttl","1000"),("width","320"),("height","240"),("duration","1200")],Some(("fake.mp4","video/mp4",b"fake-synthetic-video")))).await.unwrap();
    assert_eq!(result.0,200);let wire=state.calls.lock().unwrap().last().unwrap().1.clone();assert_eq!(wire["msgType"],5);assert!(wire["clientId"].is_string());let info:Value=serde_json::from_str(wire["msgInfo"].as_str().unwrap()).unwrap();assert_eq!(info["width"],320);assert_eq!(info["duration"],1200);
    assert_eq!(send(&app,"GET","/api/thread/fake-peer/history",&cookie,"").await.2["messages"].as_array().unwrap().len(),1);
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}
/// Chú thích ảnh có thẻ @All/@Tên: giao thức zca-js gửi kèm mentionInfo = JSON.stringify([{pos,len,uid,type}]);
/// thiếu nó điện thoại hiện chữ đen thường (ảnh chủ máy 30/11). Chỉ nhóm + ảnh; mentions sai ⇒ 400, không gọi mạng.
#[tokio::test]
async fn group_photo_caption_mentions_all_sent_as_mention_info_like_zalo_pc(){
    let (server,state)=fake_media(None,true,false).await;let root=Fixture::new();
    let session=session(json!({"poll_ctl_urls":[format!("http://{}/ctrl",server.addr)]}));write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&session).unwrap()).unwrap();
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(server.addr));let cookie=login_ok(&app).await;
    let mut png=b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();png.extend(640u32.to_be_bytes());png.extend(360u32.to_be_bytes());
    // «😀 @All cap nhat»: 😀 = 2 đơn vị UTF-16 ⇒ «@All» ở pos 3, len 4 (gồm «@»), uid "-1", type 1.
    let mentions=r#"[{"uid":"-1","pos":3,"len":4}]"#;
    let result=upload_request(&app,&cookie,"/api/thread/fake-group/sendfile",&[("kind","photo"),("type","group"),("ttl","1000"),("desc","😀 @All cap nhat"),("mentions",mentions)],Some(("fake.png","image/png",&png))).await;
    assert_eq!(result.0,200);
    let (path,wire)={let calls=state.calls.lock().unwrap();let last=calls.last().unwrap();(last.0.clone(),last.1.clone())};
    assert!(path.ends_with("/api/group/sendpt"),"{path}");
    assert_eq!(wire["desc"],"😀 @All cap nhat");
    let info:Value=serde_json::from_str(wire["mentionInfo"].as_str().expect("mentionInfo phai la chuoi JSON")).unwrap();
    assert_eq!(info,json!([{"pos":3,"uid":"-1","len":4,"type":1}]));
    // bản ghi tự gửi mang mentions như tin nhận để web tô thẻ
    assert_eq!(result.1["message"]["mentions"],json!([{"pos":3,"uid":"-1","len":4,"type":1}]));
    // chọn theo tên (không pos/len): dò «@Tu» + «@All» trong chú thích
    let result=upload_request(&app,&cookie,"/api/thread/fake-group/sendfile",&[("kind","photo"),("type","group"),("ttl","1000"),("desc","@Tu @All"),("mentions",r#"[{"uid":"u1","name":"Tu"},{"uid":"-1"}]"#)],Some(("fake.png","image/png",&png))).await;
    assert_eq!(result.0,200);
    let wire=state.calls.lock().unwrap().last().unwrap().1.clone();
    assert_eq!(serde_json::from_str::<Value>(wire["mentionInfo"].as_str().unwrap()).unwrap(),json!([{"pos":0,"uid":"u1","len":3,"type":0},{"pos":4,"uid":"-1","len":4,"type":1}]));
    // không gửi mentions ⇒ không có mentionInfo; ảnh 1-1 bỏ qua mentions (chỉ nhóm có thẻ)
    upload_request(&app,&cookie,"/api/thread/fake-group/sendfile",&[("kind","photo"),("type","group"),("ttl","1000"),("desc","@All")],Some(("fake.png","image/png",&png))).await;
    assert!(state.calls.lock().unwrap().last().unwrap().1.get("mentionInfo").is_none());
    upload_request(&app,&cookie,"/api/thread/fake-peer/sendfile",&[("kind","photo"),("ttl","1000"),("desc","@All"),("mentions",r#"[{"uid":"-1","pos":0,"len":4}]"#)],Some(("fake.png","image/png",&png))).await;
    assert!(state.calls.lock().unwrap().last().unwrap().1.get("mentionInfo").is_none());
    // mentions sai (vượt độ dài / không phải JSON / thiếu uid) ⇒ 400, không gọi thêm mạng
    let before=state.calls.lock().unwrap().len();
    for wrong in [r#"[{"uid":"-1","pos":5,"len":4}]"#,"{","[{}]"]{
        let result=upload_request(&app,&cookie,"/api/thread/fake-group/sendfile",&[("kind","photo"),("type","group"),("ttl","1000"),("desc","@All"),("mentions",wrong)],Some(("fake.png","image/png",&png))).await;
        assert_eq!(result.0,400,"{wrong}");
    }
    assert_eq!(state.calls.lock().unwrap().len(),before);
}
#[tokio::test]
async fn multipart_validation_happens_before_any_network(){
    let (server,state)=fake_media(None,false,false).await;let root=Fixture::new();write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&session(json!({}))).unwrap()).unwrap();
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(server.addr));let cookie=login_ok(&app).await;
    for (fields,file) in [(vec![],None),(vec![],Some(("fake.txt","text/plain",b"".as_slice()))),(vec![("kind","photo")],Some(("fake.jpg","image/jpeg",b"not-image".as_slice()))),(vec![("type","wrong")],Some(("fake.txt","text/plain",b"fake".as_slice())))]{
        assert_eq!(upload_request(&app,&cookie,"/api/thread/fake/sendfile",&fields,file).await.0,400);
    }
    use tower::ServiceExt;let req=axum::http::Request::builder().method("POST").uri("/api/thread/fake/sendfile").header(header::COOKIE,&cookie).header(header::CONTENT_LENGTH,200000000).body(Body::empty()).unwrap();
    let response=app.oneshot(req).await.unwrap();assert_eq!(response.status(),400);assert_eq!(serde_json::from_slice::<Value>(&to_bytes(response.into_body(),1024).await.unwrap()).unwrap(),json!({"error":"file qua lon (>100MB)"}));
    assert!(state.calls.lock().unwrap().is_empty());
}
#[tokio::test]
async fn voice_synthetic_aac_forward_string_id_and_empty_response_error(){
    use base64::Engine;
    let aac=base64::engine::general_purpose::STANDARD.decode(include_str!("../../tests/contract/voice-aac.b64").trim()).unwrap();
    for empty in [false,true]{
        let registry=Arc::new(FileAsync::default());let (server,state)=fake_media(Some(registry.clone()),true,empty).await;let chat=chat(&server,registry);
        for kind in ["user","group"]{
            let result=chat.send_voice(kind,"g-raw-id",&aac,86400000).await;
            if empty{assert_eq!(result.err().unwrap().to_string(),"zalo_khong_tra_ma_tin");continue;}
            let (sent,url)=result.unwrap();assert!(sent.data["msgId"].is_string());assert_eq!(url,*state.event_url.lock().unwrap());
            let calls=state.calls.lock().unwrap();let (path,wire,_)=calls.last().unwrap();assert_eq!(path,if kind=="group"{"/api/group/forward"}else{"/api/message/forward"});
            assert_eq!(wire["msgType"],3);assert_eq!(wire["ttl"],86400000);assert_eq!(wire["clientId"],sent.client_id.to_string());assert_eq!(wire[if kind=="group"{"grid"}else{"toId"}],"g-raw-id");
            let info:Value=serde_json::from_str(wire["msgInfo"].as_str().unwrap()).unwrap();assert_eq!(info["voiceUrl"],url);assert_eq!(info["m4aUrl"],url);assert_eq!(info["fileSize"],aac.len());
            assert!(calls.iter().all(|(p,_,_)|!p.contains("voice/upload")&&!p.ends_with("asyncfile/msg")));
        }
    }
}
#[tokio::test]
async fn voice_rest_envelope_ttl_and_local_storage(){
    use base64::Engine;
    let aac=base64::engine::general_purpose::STANDARD.decode(include_str!("../../tests/contract/voice-aac.b64").trim()).unwrap();
    let (server,state)=fake_media(None,true,false).await;let root=Fixture::new();let session=session(json!({"poll_ctl_urls":[format!("http://{}/ctrl",server.addr)]}));
    write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&session).unwrap()).unwrap();let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(server.addr));let cookie=login_ok(&app).await;
    let result=tokio::time::timeout(Duration::from_secs(4),upload_request(&app,&cookie,"/api/thread/fake-peer/sendvoice",&[],Some(("fake.aac","audio/aac",&aac)))).await.unwrap();
    assert_eq!(result.0,200);assert_eq!(result.1["converted_to_aac"],false);assert!(result.1["voice_url"].is_string());assert_eq!(result.1["message"]["file_url"],result.1["voice_url"]);assert!(result.1["note"].is_string());assert_eq!(result.1["message"]["kind"],"voice");assert_eq!(result.1.as_object().unwrap().len(),8_usize);
    assert_eq!(result.1["ttl_ap_dung_ms"],86_400_000_u64);assert!(result.1["ttl_canh_bao"].is_null());
    assert_eq!(state.calls.lock().unwrap().last().unwrap().1["ttl"],86400000);assert_eq!(send(&app,"GET","/api/thread/fake-peer/history",&cookie,"").await.2["messages"].as_array().unwrap().len(),1);
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}
#[tokio::test]
async fn file_done_through_websocket_control_channel_completes_upload(){
    let (server,_state)=fake_media(None,true,false).await;let root=Fixture::new();let session=session(json!({"ws_endpoint":[format!("ws://{}/ws",server.addr)]}));
    write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&session).unwrap()).unwrap();let app=router_with_endpoints(root.config(&[]).unwrap(),ZaloEndpoints::loopback(server.addr));let cookie=login_ok(&app).await;
    let result=tokio::time::timeout(Duration::from_secs(4),upload_request(&app,&cookie,"/api/thread/fake-peer/sendfile",&[("ttl","500")],Some(("fake.txt","text/plain",b"fake-content")))).await.unwrap();
    assert_eq!(result.0,200);send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[tokio::test]
async fn pc_sendfile_ralo_bao_gio_xoa_photo_caption_no_caption_and_album_3() {
    let (server, state) = fake_media(None, true, false).await;
    let root = Fixture::new();
    let session = session(json!({"poll_ctl_urls": [format!("http://{}/ctrl", server.addr)]}));
    write_private_atomic(&root.0.join("session.json"), &serde_json::to_vec(&session).unwrap()).unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
    );
    let cookie = login_ok(&app).await;

    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(640_u32.to_be_bytes());
    png.extend(360_u32.to_be_bytes());

    // 1. Ảnh không chú thích => 2 lệnh gửi (sendpt + sendmsg) + job tin báo cùng `at` và `mode`
    let before = state.calls.lock().unwrap().len();
    let (c1, r1) = tokio::time::timeout(
        Duration::from_secs(4_u64),
        upload_request(
            &app,
            &cookie,
            "/api/thread/fake-group/sendfile",
            &[
                ("kind", "photo"),
                ("type", "group"),
                ("ralo_tu_xoa_sau", "45s"),
                ("ralo_che_do", "hai_phia"),
                ("ralo_bao_gio_xoa", "true"),
            ],
            Some(("anh1.png", "image/png", &png)),
        ),
    )
    .await
    .unwrap();
    assert_eq!(c1, 200_u16, "{r1}");
    assert_eq!(r1["ralo_auto_delete"]["mode"], "hai_phia");
    let note1 = &r1["ralo_bao_gio_xoa"];
    let note1_text = note1["text"].as_str().expect("ralo_bao_gio_xoa.text");
    assert!(note1_text.starts_with("🕒 Tin trên tự xoá lúc "), "{note1}");
    assert!(note1["note_msg_id"].as_str().is_some_and(|s| !s.is_empty()), "{note1}");
    assert_eq!(note1["job"]["mode"], "hai_phia");
    assert_eq!(note1["job"]["strategy_preview"]["strategy"], "xoa_moi_nguoi");
    assert_eq!(note1["job"]["at"], r1["ralo_auto_delete"]["at"]);
    {
        let calls = state.calls.lock().unwrap();
        let sends: Vec<_> = calls[before..]
            .iter()
            .filter(|(p, _, _)| !p.ends_with("upload"))
            .collect();
        assert_eq!(sends.len(), 2_usize);
        assert!(sends[0].0.ends_with("/api/group/sendpt"), "{}", sends[0].0);
        assert!(sends[1].0.ends_with("/api/group/sendmsg"), "{}", sends[1].0);
        assert_eq!(sends[1].1["message"], note1_text);
    }

    // 2. Ảnh có chú thích => 1 lệnh gửi (sendpt) + desc nối dòng giờ
    let before = state.calls.lock().unwrap().len();
    let (c2, r2) = tokio::time::timeout(
        Duration::from_secs(4_u64),
        upload_request(
            &app,
            &cookie,
            "/api/thread/fake-group/sendfile",
            &[
                ("kind", "photo"),
                ("type", "group"),
                ("desc", "Anh buoi sang"),
                ("ralo_tu_xoa_sau", "45s"),
                ("ralo_bao_gio_xoa", "1"),
            ],
            Some(("anh2.png", "image/png", &png)),
        ),
    )
    .await
    .unwrap();
    assert_eq!(c2, 200_u16, "{r2}");
    let line2 = r2["ralo_bao_gio_xoa"]["text"].as_str().unwrap();
    assert!(line2.starts_with("🕒 Tự xoá lúc "), "{line2}");
    assert!(r2["ralo_bao_gio_xoa"]["note_msg_id"].is_null());
    assert!(r2["ralo_bao_gio_xoa"]["job"].is_null());
    {
        let calls = state.calls.lock().unwrap();
        let sends: Vec<_> = calls[before..]
            .iter()
            .filter(|(p, _, _)| !p.ends_with("upload"))
            .collect();
        assert_eq!(sends.len(), 1_usize);
        assert!(sends[0].0.ends_with("/api/group/sendpt"), "{}", sends[0].0);
        assert_eq!(sends[0].1["desc"], format!("Anh buoi sang\n{line2}"));
    }

    // 3. Album 3 ảnh không chú thích => đúng 1 tin báo sau ảnh cuối
    let before = state.calls.lock().unwrap().len();
    let mut last_album = Value::Null;
    for idx in 0_u64..3_u64 {
        let idx_str = idx.to_string();
        let (ca, ra) = tokio::time::timeout(
            Duration::from_secs(4_u64),
            upload_request(
                &app,
                &cookie,
                "/api/thread/fake-group/sendfile",
                &[
                    ("kind", "photo"),
                    ("type", "group"),
                    ("groupLayoutId", "alb-1"),
                    ("totalItemInGroup", "3"),
                    ("isGroupLayout", "1"),
                    ("idInGroup", &idx_str),
                    ("ralo_tu_xoa_sau", "60s"),
                    ("ralo_che_do", "thu_hoi"),
                    ("ralo_bao_gio_xoa", "true"),
                ],
                Some(("alb.png", "image/png", &png)),
            ),
        )
        .await
        .unwrap();
        assert_eq!(ca, 200_u16, "idx={idx} resp={ra}");
        assert_eq!(ra["ralo_auto_delete"]["mode"], "thu_hoi");
        if idx < 2_u64 {
            assert!(ra.get("ralo_bao_gio_xoa").is_none(), "idx={idx} resp={ra}");
        } else {
            last_album = ra;
        }
    }
    assert!(
        last_album["ralo_bao_gio_xoa"]["text"]
            .as_str()
            .unwrap()
            .starts_with("🕒 Tin trên tự xoá lúc ")
    );
    assert!(
        last_album["ralo_bao_gio_xoa"]["note_msg_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert_eq!(last_album["ralo_bao_gio_xoa"]["job"]["mode"], "thu_hoi");
    assert_eq!(
        last_album["ralo_bao_gio_xoa"]["job"]["at"],
        last_album["ralo_auto_delete"]["at"]
    );
    {
        let calls = state.calls.lock().unwrap();
        let sends: Vec<_> = calls[before..]
            .iter()
            .filter(|(p, _, _)| !p.ends_with("upload"))
            .collect();
        assert_eq!(sends.len(), 4_usize);
        assert!(sends[0].0.ends_with("/api/group/sendpt"));
        assert!(sends[1].0.ends_with("/api/group/sendpt"));
        assert!(sends[2].0.ends_with("/api/group/sendpt"));
        assert!(sends[3].0.ends_with("/api/group/sendmsg"));
        assert_eq!(
            sends[3].1["message"],
            last_album["ralo_bao_gio_xoa"]["text"]
        );
    }

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}
