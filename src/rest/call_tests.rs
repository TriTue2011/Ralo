use std::{sync::{Arc,atomic::{AtomicUsize,Ordering},Mutex},time::Duration};
use axum::{body::Body,extract::{State,ws::{WebSocketUpgrade,Message}},http::{header,HeaderMap,Request as HttpRequest,Uri},routing::{get,post},Json,Router};
use serde_json::{Value,json};
use tower::ServiceExt;

use super::{router_with_endpoints,tests::{login_ok,send}};
use crate::{storage::write_private_atomic,test_support::{FakeZalo,Fixture},zalo::http::ZaloEndpoints};

const CALL_KEY:&str="MDEyMzQ1Njc4OWFiY2RlZg==";
#[derive(Clone,Default)]
struct CallIngressFake {polls:Arc<AtomicUsize>,signals:Arc<AtomicUsize>,webhooks:Arc<Mutex<Vec<Value>>>}
fn call_batch()->Value {json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":777,"callerId":"synthetic-peer","callerName":"Synthetic caller","session":"synthetic-session-must-not-leak",
    "rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401","params":{"ts":crate::auth::now()*1000.0}}).to_string()}}]})}
fn call_envelope(data:Value)->Value {json!({"error_code":0,"data":crate::zalo::crypto::session_encrypt(CALL_KEY,&json!({"error_code":0,"data":data})).unwrap()})}
async fn ctrl_poll(State(fake):State<CallIngressFake>,headers:HeaderMap)->Json<Value>{
    assert_eq!(headers[header::COOKIE],"zpw_sek=fake-cookie");
    let index=fake.polls.fetch_add(1,Ordering::Relaxed);
    Json(call_envelope(if index==0{call_batch()}else{json!({"lastActionId":"synthetic-next"})}))
}
async fn ctrl_ws(State(fake):State<CallIngressFake>,upgrade:WebSocketUpgrade)->axum::response::Response{
    upgrade.on_upgrade(move |mut socket|async move{
        socket.send(Message::Binary(crate::zalo::ws::encode(1,1,&json!({"key":CALL_KEY})).into())).await.unwrap();
        let body=json!({"encrypt":0,"data":json!({"data":call_batch()}).to_string()});
        socket.send(Message::Binary(crate::zalo::ws::encode(501,0,&body).into())).await.unwrap();
        while let Some(Ok(frame))=socket.recv().await {if let Message::Ping(bytes)=frame{let _=socket.send(Message::Pong(bytes)).await;}}
        let _=fake.polls.load(Ordering::Relaxed);
    })
}
async fn voice_signal(State(fake):State<CallIngressFake>,uri:Uri)->Json<Value>{
    if uri.path().ends_with("ringring"){fake.signals.fetch_add(1,Ordering::Relaxed);}
    Json(call_envelope(json!({"ok":true})))
}
async fn call_webhook(State(fake):State<CallIngressFake>,Json(body):Json<Value>)->axum::http::StatusCode{
    fake.webhooks.lock().unwrap().push(body);axum::http::StatusCode::OK
}
async fn until_call(mut condition:impl FnMut()->bool){tokio::time::timeout(Duration::from_secs(5),async{while !condition(){tokio::time::sleep(Duration::from_millis(10)).await;}}).await.unwrap();}

fn session(root:&Fixture){
    write_private_atomic(&root.0.join("session.json"),br#"{"zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","uid":"fake-own","client":"pc","device_id":"synthetic-device"}"#).unwrap();
}

async fn multipart(app:&Router,cookie:&str)->(u16,Value){
    let req=HttpRequest::builder().method("POST").uri("/api/call/say").header(header::COOKIE,cookie)
        .header(header::CONTENT_TYPE,"multipart/form-data; boundary=synthetic")
        .body(Body::from("--synthetic--\r\n")).unwrap();
    let response=app.clone().oneshot(req).await.unwrap();let status=response.status().as_u16();
    let raw=axum::body::to_bytes(response.into_body(),1024).await.unwrap();(status,serde_json::from_slice(&raw).unwrap())
}

#[tokio::test]
async fn calls_routes_enforce_both_sessions_validate_inputs_and_return_python_business_shapes(){
    let fake=FakeZalo::spawn(Router::new().fallback(||async{"{}"})).await;let root=Fixture::new();session(&root);
    let app=router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(fake.addr));let cookie=login_ok(&app).await;
    let (code,_,body)=send(&app,"GET","/api/calls","","").await;assert_eq!((code,body),(401,json!({"error":"chua_dang_nhap_app"})));
    let (code,_,body)=send(&app,"GET","/api/calls",&cookie,"").await;assert_eq!((code,body),(200,json!({"calls":[],"active":null})));
    let (code,_,trace_empty)=send(&app,"GET","/api/calltrace",&cookie,"").await;
    assert_eq!((code,trace_empty),(200,json!({"ok":true,"enabled":true,"keep":30,"calls":[]})));
    for (path,expected) in [("/api/call/answer",json!({"ok":false,"error":"no_incoming_call"})),
        ("/api/call/reject",json!({"ok":false,"error":"no_incoming_call"}))]{
        let (code,_,body)=send(&app,"POST",path,&cookie,"{}").await;assert_eq!((code,body),(200,expected));
    }
    let (code,_,body)=send(&app,"POST","/api/call/end",&cookie,"{}").await;
    assert_eq!((code,body),(200,json!({"ok":true,"ended_call_id":null,"zalo_endcall_ok":false,"zalo_error":"no_live_call"})));
    let (code,_,body)=send(&app,"POST","/api/call/request",&cookie,r#"{"callee_id":12}"#).await;
    assert_eq!((code,body),(400,json!({"error":"thieu callee_id"})));
    let (code,_,body)=send(&app,"POST","/api/call/media",&cookie,r#"{"action":"wrong"}"#).await;
    assert_eq!((code,body),(400,json!({"error":"action_khong_hop_le"})));
    for (invalid,expected) in [(r#"{"action":42}"#,"action_khong_hop_le"),(r#"{"target":false}"#,"target_khong_hop_le")] {
        let (code,_,body)=send(&app,"POST","/api/call/media",&cookie,invalid).await;assert_eq!((code,body),(400,json!({"error":expected})));
    }
    for path in ["/api/call/request","/api/call/answer"] {
        let (code,_,body)=send(&app,"POST",path,&cookie,r#"{"callee_id":"fake-peer","standby_mic_url":42}"#).await;
        assert_eq!((code,body),(400,json!({"error":"mic_url phai la chuoi"})));
    }
    let (code,body)=multipart(&app,&cookie).await;assert_eq!((code,body),(400,json!({"ok":false,"error":"thieu_file"})));
    let (code,_,body)=send(&app,"POST","/api/call/say",&cookie,"{}").await;
    assert_eq!(code,400);assert!(body["error"].is_string());
    let (code,_,devices)=send(&app,"GET","/api/settings/devices",&cookie,"").await;
    assert_eq!(code,200);assert_eq!(devices["active"],"pc");assert_eq!(devices["devices"]["mic_format"],"auto");
    let (code,_,updated)=send(&app,"POST","/api/settings/devices",&cookie,r#"{"mic_gain":25,"mic_url":"/synthetic/mic"}"#).await;
    assert_eq!(code,200);assert_eq!(updated["devices"]["mic_gain"],25);assert_eq!(updated["devices"]["mic_url"],"/synthetic/mic");
    let (code,_,updated)=send(&app,"POST","/api/settings/ha_devices",&cookie,r#"{"mic":[{"id":"sensor.fake","name":"Fake mic","url":"http://127.0.0.1/mic?token=synthetic-secret","format":"auto"}]}"#).await;
    assert_eq!((code,updated),(200,json!({"ok":true,"count":1})));
    let (code,_,catalog)=send(&app,"GET","/api/settings/ha_devices",&cookie,"").await;
    assert_eq!(code,200);assert_eq!(catalog["devices"]["mic"][0],json!({"id":"sensor.fake","name":"Fake mic"}));assert!(!catalog.to_string().contains("synthetic-secret"));
    let (code,_,trace)=send(&app,"GET","/api/calltrace",&cookie,"").await;
    assert_eq!(code,200);
    assert_eq!((trace["ok"].as_bool(),trace["enabled"].as_bool(),trace["keep"].as_u64()),(Some(true),Some(true),Some(30)));
    assert!(trace["calls"].as_array().unwrap().iter().any(|c|c["call_id"]=="_chung"),"{trace}");
    let (code,headers,body)=send(&app,"GET","/api/calltrace/not-an-id",&cookie,"").await;
    assert_eq!((code,body),(404,json!({"error":"khong_co_nhat_ky"})));assert!(!headers.contains_key(header::CONTENT_DISPOSITION));
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[tokio::test]
async fn same_call_event_from_ctrl_poll_and_ws_creates_one_call_webhook_and_trace_without_secrets(){
    let fake=CallIngressFake::default();
    let server=FakeZalo::spawn(Router::new().route("/99101/",get(ctrl_poll)).route("/ws",get(ctrl_ws))
        .route("/api/voicecall/{*path}",get(voice_signal)).route("/hook",post(call_webhook)).with_state(fake.clone())).await;
    let root=Fixture::new();
    let session=serde_json::to_vec(&json!({"uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":CALL_KEY,"device_id":"synthetic-device","client":"pc",
        "ws_endpoint":[format!("ws://{}/ws",server.addr)],"poll_ctl_urls":[format!("http://{}/99101",server.addr)]})).unwrap();
    write_private_atomic(&root.0.join("session.json"),&session).unwrap();
    write_private_atomic(&root.0.join("webhooks.json"),&serde_json::to_vec(&json!({"call_webhook_url":format!("http://{}/hook",server.addr)})).unwrap()).unwrap();
    let app=router_with_endpoints(root.config(&[]).unwrap(),ZaloEndpoints::loopback(server.addr));let cookie=login_ok(&app).await;
    until_call(||fake.polls.load(Ordering::Relaxed)>0&&fake.signals.load(Ordering::Relaxed)>0&&fake.webhooks.lock().unwrap().len()==1).await;
    let (code,_,calls)=send(&app,"GET","/api/calls",&cookie,"").await;
    assert_eq!(code,200);assert_eq!(calls["calls"].as_array().unwrap().len(),1);assert_eq!(calls["active"]["call_id"],"777");assert_eq!(calls["active"]["status"],"incoming");
    let hook=fake.webhooks.lock().unwrap()[0].clone();assert_eq!(hook["event"],"call");assert_eq!(hook["type"],"call.incoming");assert_eq!(hook["call_id"],"777");
    for secret in ["synthetic-session-must-not-leak","fake-cookie","127.0.0.1:4400"] {assert!(!hook.to_string().contains(secret));assert!(!calls.to_string().contains(secret));}
    let trace=std::fs::read_to_string(root.0.join("calltrace/777.log")).unwrap();
    for secret in ["synthetic-session-must-not-leak","fake-cookie","127.0.0.1:4400","Synthetic caller"]{assert!(!trace.contains(secret));}
    assert_eq!(fake.webhooks.lock().unwrap().len(),1);
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[derive(Default)]
struct RestFakeMedia {
    events:Mutex<Option<tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>>>,
    starts:AtomicUsize,commands:Mutex<Vec<(String,String,Value)>>,audio:Mutex<Vec<u8>>,
    controls:Mutex<Vec<(u32,u8,Option<String>)>>,
}
impl crate::calls::MediaTransport for RestFakeMedia {
    fn start(&self,_:u32,_:&crate::calls::RelayInfo,_:crate::calls::CallRole,options:crate::calls::MediaOptions,events:tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>)->Result<(),crate::calls::MediaError>{
        assert!(options.hold_media);assert!(!options.init_all_relays);*self.events.lock().unwrap()=Some(events);self.starts.fetch_add(1,Ordering::Relaxed);Ok(())
    }
    fn send_init(&self,_:u32)->Result<(),crate::calls::MediaError>{self.events.lock().unwrap().as_ref().unwrap().send(crate::calls::MediaEvent::FirstPhonePacket).unwrap();Ok(())}
    fn set_hold_media(&self,_:u32,_:bool)->Result<(),crate::calls::MediaError>{Ok(())}
    fn send_audio(&self,_:u32,audio:&[u8])->Result<(),crate::calls::MediaError>{*self.audio.lock().unwrap()=audio.to_vec();Ok(())}
    fn stop(&self,_:u32)->Result<(),crate::calls::MediaError>{self.events.lock().unwrap().take();Ok(())}
    fn send_control(&self,id:u32,code:u8,json:Option<&str>)->Result<(),crate::calls::MediaError>{
        self.controls.lock().unwrap().push((id,code,json.map(str::to_owned)));
        Ok(())
    }
    fn control(&self,_:u32,command:&crate::calls::media::MediaCommand)->Result<crate::calls::media::MediaState,crate::calls::MediaError>{
        self.commands.lock().unwrap().push((command.action.clone(),command.target.clone(),command.settings.clone()));
        Ok(crate::calls::media::MediaState {mic:if command.action=="start"{Some(json!({"alive":true}))}else{None},..Default::default()})
    }
}

#[tokio::test]
async fn rest_answer_media_gain_standby_upgrade_and_say_forward_only_to_fake_media() {
    let wire=CallIngressFake::default();
    let server=FakeZalo::spawn(Router::new().route("/99101/",get(ctrl_poll)).route("/api/voicecall/{*path}",get(voice_signal)).with_state(wire.clone())).await;
    let root=Fixture::new();write_private_atomic(&root.0.join("session.json"),&serde_json::to_vec(&json!({"uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":CALL_KEY,"device_id":"synthetic-device","client":"pc","poll_ctl_urls":[format!("http://{}/99101",server.addr)]})).unwrap()).unwrap();
    let media=Arc::new(RestFakeMedia::default());let app=super::router_with_call_transport(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(server.addr),Some(media.clone()));let cookie=login_ok(&app).await;
    until_call(||wire.signals.load(Ordering::Relaxed)>0).await;
    let (code,_,answered)=send(&app,"POST","/api/call/answer",&cookie,r#"{"call_id":"777","mic_url":"off","speaker_url":"off","camera_url":"off","standby_mic_url":"test","standby_mic_format":"s16le16k"}"#).await;
    assert_eq!(code,200);assert_eq!(answered["ok"],true);assert_eq!(answered["connected"],true);
    let (_,_,again)=send(&app,"POST","/api/call/answer",&cookie,r#"{"call_id":777}"#).await;assert_eq!(again["already"],true);assert_eq!(media.starts.load(Ordering::Relaxed),1);
    assert!(media.commands.lock().unwrap().is_empty());
    let (code,_,started_from_answer)=send(&app,"POST","/api/call/media",&cookie,r#"{"call_id":777,"action":"start","target":"mic"}"#).await;
    assert_eq!(code,200);assert_eq!(started_from_answer["ok"],true,"{started_from_answer}");
    {let commands=media.commands.lock().unwrap();let settings=&commands.last().unwrap().2;assert_eq!(settings["mic_url"],"test");assert_eq!(settings["mic_format"],"s16le16k");}
    let (_,_,rejected)=send(&app,"POST","/api/call/reject",&cookie,r#"{"call_id":777}"#).await;assert_eq!(rejected,json!({"ok":false,"error":"no_incoming_call"}));
    let commands_before_standby=media.commands.lock().unwrap().len();
    let (code,_,standby)=send(&app,"POST","/api/call/media",&cookie,r#"{"call_id":777,"action":"standby","standby_mic_url":"test"}"#).await;
    assert_eq!(code,200);assert_eq!(standby["standby"],json!(["mic_url"]));assert_eq!(media.commands.lock().unwrap().len(),commands_before_standby);
    let (code,_,started)=send(&app,"POST","/api/call/media",&cookie,r#"{"call_id":777,"action":"start","target":"mic"}"#).await;
    assert_eq!(code,200);assert_eq!(started["mic"]["alive"],true);assert_eq!(media.commands.lock().unwrap().last().unwrap().2["mic_url"],"test");
    let (code,_,gain)=send(&app,"POST","/api/call/media",&cookie,r#"{"call_id":777,"action":"gain","target":"mic","level":140}"#).await;assert_eq!(code,200);assert_eq!(gain["gain"]["mic"],140);
    let (code,_,invalid)=send(&app,"POST","/api/call/media",&cookie,r#"{"call_id":777,"action":"gain","target":"mic","level":"wrong"}"#).await;assert_eq!(code,400);assert!(invalid["error"].is_string());
    for (invalid,expected) in [(r#"{"call_id":777,"ha_device":false}"#,"ha_device phai la chuoi"),(r#"{"call_id":777,"camera_url":"test","width":"sai"}"#,"video.width khong hop le")] {
        let commands=media.commands.lock().unwrap().len();
        let (code,_,body)=send(&app,"POST","/api/call/upgrade_video",&cookie,invalid).await;
        assert_eq!((code,body),(400,json!({"error":expected})));assert_eq!(media.commands.lock().unwrap().len(),commands);
    }
    let (up_code, _, upgrade) = send(&app, "POST", "/api/call/upgrade_video", &cookie, r#"{"call_id":777,"camera_url":"test","width":800,"height":600,"fps":20,"bitrate_kbps":500}"#).await;
    assert_eq!(up_code, 200, "{upgrade}");
    assert_eq!(upgrade["ok"], true);
    assert_eq!(media.controls.lock().unwrap().as_slice(), &[(777, 2, Some(r##"{"reason":"HomeApp"}"##.to_owned()))]);
    let (vid_code, _, video_res) = send(&app, "POST", "/api/call/video", &cookie, r#"{"call_id":777,"camera_url":"test","width":800,"height":600,"fps":20,"bitrate_kbps":500}"#).await;
    assert_eq!(vid_code, 200);
    assert_eq!(video_res["ok"], true);
    assert_eq!(media.commands.lock().unwrap().last().unwrap().2["video"], json!({"width":800,"height":600,"fps":20,"bitrate_kbps":500}));
    let (_,_,snapshot)=send(&app,"GET","/api/calls",&cookie,"").await;
    assert_eq!(snapshot["active"]["status"],"answered");
    assert!(snapshot["active"]["media"].is_object(),"{snapshot}");
    assert!(snapshot["active"]["media"].get("srtp").is_some());
    let raw=b"--fake\r\nContent-Disposition: form-data; name=\"call_id\"\r\n\r\n777\r\n--fake\r\nContent-Disposition: form-data; name=\"file\"; filename=\"tts.wav\"\r\nContent-Type: application/octet-stream\r\n\r\nsynthetic-audio\r\n--fake--\r\n";
    let request=HttpRequest::builder().method("POST").uri("/api/call/say").header(header::COOKIE,&cookie).header(header::CONTENT_TYPE,"multipart/form-data; boundary=fake").body(Body::from(raw.to_vec())).unwrap();
    let response=app.clone().oneshot(request).await.unwrap();assert_eq!(response.status(),200);let value:Value=serde_json::from_slice(&axum::body::to_bytes(response.into_body(),1024).await.unwrap()).unwrap();assert_eq!(value,json!({"ok":true,"call_id":777,"bytes":15}));assert_eq!(&*media.audio.lock().unwrap(),b"synthetic-audio");
    let oversized=HttpRequest::builder().method("POST").uri("/api/call/say").header(header::COOKIE,&cookie).body(Body::from(vec![0u8;8*1024*1024+4097])).unwrap();assert_eq!(app.clone().oneshot(oversized).await.unwrap().status(),413);
    let (_,_,ended)=send(&app,"POST","/api/call/end",&cookie,r#"{"call_id":777}"#).await;assert_eq!(ended["ended_call_id"],777);assert!(media.events.lock().unwrap().is_none());
    let (_,_,requested)=send(&app,"POST","/api/call/request",&cookie,r#"{"callee_id":"synthetic-peer"}"#).await;
    let capture=json!({"snapshot":snapshot,"responses":[{"action":"answer","body":answered},{"action":"answer","body":again},
        {"action":"media","body":standby},{"action":"media","body":started},{"action":"media","body":gain},{"action":"media","body":upgrade},
        {"action":"say","body":value},{"action":"end","body":ended},{"action":"request","body":requested}]});
    std::fs::write("target/m4a-contract.json",serde_json::to_vec(&capture).unwrap()).unwrap();
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn real_udp_snapshot_audio_routes_and_token_revocation_use_python_peer_vector() {
    use crate::calls::{MediaTransport,udp::{UdpMedia,UdpConfig}};
    use futures_util::StreamExt;
    let relay=std::net::UdpSocket::bind("127.0.0.1:0").unwrap();relay.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let address=relay.local_addr().unwrap().to_string();
    let vectors:Value=serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let allocated=json!({"sessId":vectors["token"],"fromId":0x11111111u32,"toId":0x22222222u32,
        "servers":[{"rtpaddr":address,"rtcpaddr":address}]});
    let server=FakeZalo::spawn(Router::new().route("/api/voicecall/requestcall",get(move||{let allocated=allocated.clone();async move{Json(call_envelope(allocated))}}))
        .route("/api/voicecall/{*path}",get(||async{Json(call_envelope(json!({"ok":true})))}))).await;
    let root=Fixture::new();session(&root);
    let media=Arc::new(UdpMedia::new(UdpConfig {allow_loopback:true,probe_delay:Duration::from_millis(5),..Default::default()}));
    let app=super::router_with_call_transport(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(server.addr),Some(media.clone()));
    let cookie=login_ok(&app).await;
    let (code,_,requested)=send(&app,"POST","/api/call/request",&cookie,r#"{"callee_id":"synthetic-peer"}"#).await;
    assert_eq!(code,200);assert_eq!(requested["request_sent"],true);let id=requested["call_id"].as_u64().unwrap() as u32;
    let mut buf=[0;4096];let (init,client)=loop {let (n,addr)=relay.recv_from(&mut buf).unwrap();if n>31&&buf[..2]==[1,0x7e]{break (buf[..n].to_vec(),addr);}};
    let tail=b"127.0.0.1|9999";let mut reply=vec![0;35];reply[..2].copy_from_slice(&[2,0x7e]);reply[10..14].copy_from_slice(&init[10..14]);
    reply[18..20].copy_from_slice(&init[18..20]);reply[20]=2;reply[25..29].copy_from_slice(&init[21..25]);reply[29..33].copy_from_slice(&[7;4]);
    reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());reply.extend(tail);relay.send_to(&reply,client).unwrap();
    // Fixed ciphertext produced by Python, not by Rust's SRTP implementation.
    let hex=vectors["srtp"][0]["encrypted"].as_str().unwrap();let mut phone=vec![4];
    phone.extend(hex.as_bytes().chunks_exact(2).map(|p|u8::from_str_radix(std::str::from_utf8(p).unwrap(),16).unwrap()));relay.send_to(&phone,client).unwrap();
    until_call(||media.snapshot(id).unwrap().counters["rtp_rx"]==1).await;
    let mut snapshot=Value::Null;
    for _ in 0..100 {snapshot=send(&app,"GET","/api/calls",&cookie,"").await.2;if snapshot["active"]["status"]=="answered"{break;}tokio::time::sleep(Duration::from_millis(10)).await;}
    assert_eq!(snapshot["active"]["status"],"answered");assert_eq!(snapshot["active"]["media"]["srtp"],"wired");
    let token=snapshot["active"]["media"]["audio_token"].as_str().unwrap();assert_eq!(token.len(),32);
    let mut streams=Vec::new();
    for kind in ["out","tap"] {
        let response=app.clone().oneshot(HttpRequest::builder().uri(format!("/api/call/audio/{kind}/{token}")).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(),200);assert_eq!(response.headers()[header::CONTENT_TYPE],"audio/wav");let mut stream=response.into_body().into_data_stream();
        assert_eq!(stream.next().await.unwrap().unwrap().as_ref(),crate::calls::audio::wav_header());
        assert_eq!(tokio::time::timeout(Duration::from_secs(1),stream.next()).await.unwrap().unwrap().unwrap().len(),640);streams.push(stream);
    }
    for (auth,bytes,expected) in [(false,640,401),(true,640,200),(true,641,200),(true,64001,413)] {
        let mut request=HttpRequest::builder().method("POST").uri(format!("/api/call/audio/in/{id}"));if auth {request=request.header(header::COOKIE,&cookie);}
        assert_eq!(app.clone().oneshot(request.body(Body::from(vec![0;bytes])).unwrap()).await.unwrap().status(),expected);
    }
    for secret in [vectors["token"].as_str().unwrap(),address.as_str(),"fake-cookie",CALL_KEY] {assert!(!snapshot.to_string().contains(secret));}
    std::fs::write("target/m4b-contract.json",serde_json::to_vec(&snapshot).unwrap()).unwrap();
    assert_eq!(send(&app,"POST","/api/call/end",&cookie,json!({"call_id":id}).to_string()).await.2["ended_call_id"],id);
    for kind in ["out","tap"] {assert_eq!(send(&app,"GET",&format!("/api/call/audio/{kind}/{token}"),"","").await.0,404);}
    for mut stream in streams {tokio::time::timeout(Duration::from_secs(1),async{while stream.next().await.is_some(){}}).await.unwrap();}
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn real_video_snapshot_mjpeg_tokens_upgrade_and_end_contract() {
    use crate::calls::{MediaTransport,udp::{UdpMedia,UdpConfig}};
    use futures_util::StreamExt;
    let relay=std::net::UdpSocket::bind("127.0.0.1:0").unwrap();relay.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let address=relay.local_addr().unwrap().to_string();
    let vectors:Value=serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let allocation=json!({"sessId":vectors["token"],"fromId":0x11111111u32,"toId":0x22222222u32,"servers":[{"rtpaddr":address,"rtcpaddr":address}]});
    let signals=Arc::new(Mutex::new(Vec::<Value>::new()));let recorded=signals.clone();
    let server=FakeZalo::spawn(Router::new().route("/api/voicecall/requestcall",get(move||{let allocation=allocation.clone();async move{Json(call_envelope(allocation))}}))
        .route("/api/voicecall/{*path}",get(move|uri:Uri|{let recorded=recorded.clone();async move {
            if uri.path().ends_with("requestaudio2video") {let url=reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();let encoded=url.query_pairs().find(|(k,_)|k=="params").unwrap().1.into_owned();
                recorded.lock().unwrap().push(crate::zalo::crypto::postlogin(&json!({"data":encoded}),CALL_KEY).unwrap());}
            Json(call_envelope(json!({"ok":true})))
        }}))).await;
    let root=Fixture::new();session(&root);let media=Arc::new(UdpMedia::new(UdpConfig {allow_loopback:true,probe_delay:Duration::from_millis(5),..Default::default()}));
    let app=super::router_with_call_transport(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(server.addr),Some(media.clone()));let cookie=login_ok(&app).await;
    assert_eq!(send(&app,"GET","/api/call/video/snapshot","","").await.0,401);
    assert_eq!(send(&app,"GET","/api/call/video/snapshot",&cookie,"").await.0,404);
    for id in ["not-a-number","4294967296","0"]{assert_eq!(send(&app,"GET",&format!("/api/call/video/snapshot?call_id={id}"),&cookie,"").await.0,400);}
    assert_eq!(send(&app,"GET","/api/call/video/view?token=synthetic-invalid","","").await.0,404);
    let requested=send(&app,"POST","/api/call/request",&cookie,r#"{"callee_id":"synthetic-peer","srtp":"off","mic_url":"test","camera_url":"test","standby_camera_url":"test"}"#).await.2;
    let id=requested["call_id"].as_u64().unwrap() as u32;let snap_path=format!("/api/call/video/snapshot?call_id={id}");
    let (empty_code,_,empty)=send(&app,"GET",&snap_path,&cookie,"").await;assert_eq!(empty_code,204);
    assert_eq!(send(&app,"GET","http://loopback.invalid/api/call/video/snapshot?call_id=-1",&cookie,"").await.0,400);
    assert_eq!(send(&app,"POST","/api/call/media",&cookie,json!({"call_id":id,"target":"accept_video"}).to_string()).await.2["error"],"chua_nghe_may");
    let mut buf=[0;4096];let (init,client)=loop {let (n,addr)=relay.recv_from(&mut buf).unwrap();if n>31&&buf[..2]==[1,0x7e]{break (buf[..n].to_vec(),addr);}};
    let tail=b"127.0.0.1|9999";let mut reply=vec![0;35];reply[..2].copy_from_slice(&[2,0x7e]);reply[10..14].copy_from_slice(&init[10..14]);reply[18..20].copy_from_slice(&init[18..20]);reply[20]=2;
    reply[25..29].copy_from_slice(&init[21..25]);reply[29..33].copy_from_slice(&[7;4]);reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());reply.extend(tail);relay.send_to(&reply,client).unwrap();
    let frames=crate::calls::video::synthetic_frames();let mut seq=1u16;
    for (i,frame) in frames.iter().enumerate(){
        let chunks:Vec<_>=frame.chunks(700).collect();
        for (j,chunk) in chunks.iter().enumerate(){let mut payload=if chunks.len()==1{Vec::new()}else{vec![0x1c,if j==0{0x80}else if j+1==chunks.len(){0x40}else{0}]};payload.extend_from_slice(chunk);
            let mut packet=vec![14,0x80,(if i==0{98}else{97})|if j+1==chunks.len(){128}else{0}];packet.extend(seq.to_be_bytes());packet.extend(((i as u32+1)*18000).to_be_bytes());packet.extend(0x22222222u32.to_be_bytes());packet.extend(payload);relay.send_to(&packet,client).unwrap();seq=seq.wrapping_add(1);}
        tokio::time::sleep(Duration::from_millis(240)).await;
    }
    until_call(||media.video_snapshot(id).flatten().is_some()).await;
    let response=app.clone().oneshot(HttpRequest::builder().uri(&snap_path).header(header::COOKIE,&cookie).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(),200);assert_eq!(response.headers()[header::CONTENT_TYPE],"image/jpeg");assert_eq!(response.headers()[header::CACHE_CONTROL],"no-store");
    let jpeg=axum::body::to_bytes(response.into_body(),crate::calls::video::MAX_JPEG).await.unwrap();assert_eq!(crate::zalo::image_size::image_size(&jpeg),(480,360));
    let snapshot=send(&app,"GET","/api/calls",&cookie,"").await.2;assert_eq!(snapshot["active"]["status"],"answered");assert_eq!(snapshot["active"]["media"]["peer_video"]["frames"],4);
    assert_eq!(snapshot["active"]["media"]["mic"]["alive"],true);
    let token=snapshot["active"]["media"]["video_token"].as_str().unwrap();assert_eq!(token.len(),32);assert_ne!(snapshot["active"]["media"]["audio_token"],token);
    let view_path=format!("/api/call/video/view?token={token}");let mut streams=Vec::new();
    for _ in 0..2 {let response=app.clone().oneshot(HttpRequest::builder().uri(&view_path).body(Body::empty()).unwrap()).await.unwrap();assert_eq!(response.status(),200);
        assert_eq!(response.headers()[header::CONTENT_TYPE],"multipart/x-mixed-replace;boundary=frame");let mut stream=response.into_body().into_data_stream();
        let first=tokio::time::timeout(Duration::from_secs(1),stream.next()).await.unwrap().unwrap().unwrap();assert!(first.starts_with(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length:"));assert!(first.windows(2).any(|p|p==[0xff,0xd8]));streams.push(stream);}
    assert_eq!(send(&app,"GET",&view_path,"","").await.0,404);drop(streams.pop());
    let extra=media.subscribe_video(token).unwrap();drop(extra);
    assert!(tokio::time::timeout(Duration::from_secs(4),streams[0].next()).await.unwrap().is_none());
    drop(streams.remove(0));
    assert_eq!(send(&app,"GET",&snap_path,&cookie,"").await.0,204);
    let ending_view=app.clone().oneshot(HttpRequest::builder().uri(&view_path).body(Body::empty()).unwrap()).await.unwrap();streams.push(ending_view.into_body().into_data_stream());
    let mut req_pkt = [0u8; 29];
    req_pkt[..2].copy_from_slice(&[2, 1]);
    req_pkt[10..14].copy_from_slice(&0x22222222u32.to_le_bytes());
    req_pkt[14..18].copy_from_slice(&[7; 4]);
    req_pkt[18] = 32;
    req_pkt[20] = 2;
    req_pkt[21] = 4;
    relay.send_to(&req_pkt, client).unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let state = send(&app, "GET", "/api/calls", &cookie, "").await.2;
            if state["active"]["diag"]["video_upgrade"]["direction"] == "in"
                && state["active"]["diag"]["video_upgrade"]["status"] == "pending"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    let accepted=send(&app,"POST","/api/call/media",&cookie,json!({"call_id":id,"target":"accept_video"}).to_string()).await.2;assert_eq!(accepted["ok"],true);
    let upgraded=send(&app,"POST","/api/call/upgrade_video",&cookie,json!({"call_id":id,"camera_url":"off"}).to_string()).await.2;assert_eq!(upgraded["ok"],true);
    assert!(signals.lock().unwrap().is_empty());
    let mut saw_ctrl_10 = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        if let Ok((n, _)) = relay.recv_from(&mut buf) {
            if n == 43
                && buf[..2] == [1, 1]
                && buf[18..20] == [32, 0]
                && buf[20] == 10
                && u32::from_le_bytes(buf[21..25].try_into().unwrap()) == 18u32
                && u32::from_le_bytes(buf[25..29].try_into().unwrap()) == 0x22222222u32
                && u32::from_le_bytes(buf[29..33].try_into().unwrap()) == id
                && u32::from_le_bytes(buf[33..37].try_into().unwrap()) == 1u32
                && u16::from_le_bytes([buf[37], buf[38]]) == 0u16
                && u32::from_le_bytes(buf[39..43].try_into().unwrap()) == 10u32
            {
                saw_ctrl_10 = true;
                break;
            }
        }
    }
    assert!(saw_ctrl_10, "expected relay control packet code=10 on UDP");
    let blocked=send(&app,"POST","/api/call/video",&cookie,json!({"call_id":id,"source":"http://synthetic-user:synthetic-camera-password@169.254.169.254/camera"}).to_string()).await.2;
    assert_eq!(blocked["error"],"media_control_failed");
    let camera=send(&app,"POST","/api/call/video",&cookie,json!({"call_id":id,"source":"test"}).to_string()).await.2;
    assert_eq!(camera["ok"],true);
    for secret in [vectors["token"].as_str().unwrap(),address.as_str(),"fake-cookie",CALL_KEY]{assert!(!snapshot.to_string().contains(secret));}
    let stopped=send(&app,"POST","/api/call/media",&cookie,json!({"call_id":id,"action":"stop","target":"video"}).to_string()).await.2;assert_eq!(stopped["ok"],true);
    let ended=send(&app,"POST","/api/call/end",&cookie,json!({"call_id":id}).to_string()).await.2;assert_eq!(ended["ended_call_id"],id);
    assert_eq!(send(&app,"GET",&view_path,"","").await.0,404);let (ended_code,_,ended_snapshot)=send(&app,"GET",&snap_path,&cookie,"").await;assert_eq!(ended_code,404);
    for mut stream in streams {assert!(tokio::time::timeout(Duration::from_secs(1),stream.next()).await.unwrap().is_none());}
    let next_call=send(&app,"POST","/api/call/request",&cookie,r#"{"callee_id":"synthetic-peer","srtp":"off"}"#).await.2;
    let next_id=next_call["call_id"].as_u64().unwrap() as u32;assert_ne!(media.snapshot(next_id).unwrap().video_token.unwrap(),token);assert_eq!(send(&app,"GET",&view_path,"","").await.0,404);
    send(&app,"POST","/api/call/end",&cookie,json!({"call_id":next_id}).to_string()).await;
    let capture=json!({"snapshot":snapshot,"responses":[{"action":"media","body":accepted},{"action":"upgrade_video","body":upgraded},{"action":"media","body":blocked},{"action":"media","body":stopped},{"action":"end","body":ended}],
        "empty":{"code":empty_code,"body":empty},"ended":{"code":ended_code,"body":ended_snapshot},"jpeg":{"width":480,"height":360,"bytes":jpeg.len()}});
    std::fs::write("target/m5-contract.json",serde_json::to_vec(&capture).unwrap()).unwrap();
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}

#[tokio::test]
async fn b6_rest_call_no_incoming_logs_to_chung_lists_and_enforces_auth_without_leaking_secrets() {
    use axum::extract::ConnectInfo;
    use std::net::SocketAddr;

    let fake = FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}", get(|| async {
        Json(call_envelope(json!({"ok": true})))
    }))).await;
    let root = Fixture::new();
    session(&root);
    let cfg = root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_INGRESS", "1")]).unwrap();
    let app = router_with_endpoints(cfg, ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    // 1. Bảo mật & kiểm tra đường dẫn calltrace
    assert_eq!(send(&app, "GET", "/api/calltrace/_chung", "", "").await.0, 401);
    assert_eq!(send(&app, "GET", "/api/calltrace/not-an-id", &cookie, "").await.0, 404);
    assert_eq!(send(&app, "GET", "/api/calltrace/..%2Fsession", &cookie, "").await.0, 404);

    // 2. Thiếu auth & bearer giả -> 401, ghi _chung.log với caller=none|bearer không rò giá trị token
    assert_eq!(send(&app, "POST", "/api/call/answer", "", "{}").await.0, 401);
    let bearer_req = HttpRequest::builder()
        .method("POST")
        .uri("/api/call/answer")
        .header(header::AUTHORIZATION, "Bearer fake-bearer-secret-999999")
        .body(Body::from("{}"))
        .unwrap();
    let mut bearer_req = bearer_req;
    bearer_req.extensions_mut().insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    assert_eq!(app.clone().oneshot(bearer_req).await.unwrap().status(), 401);

    // 3. Có cookie nhưng không có cuộc đến -> 200 no_incoming_call, ghi _chung.log
    let (code, _, ans_none) = send(&app, "POST", "/api/call/answer", &cookie, "{}").await;
    assert_eq!((code, ans_none), (200, json!({"ok": false, "error": "no_incoming_call"})));

    // 4. audio_in tới call_id không tồn tại -> 409, ghi _chung.log
    let mut audio_req = HttpRequest::builder()
        .method("POST")
        .uri("/api/call/audio/in/999999")
        .header(header::COOKIE, &cookie)
        .body(Body::from(vec![0u8; 640]))
        .unwrap();
    audio_req.extensions_mut().insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    assert_eq!(app.clone().oneshot(audio_req).await.unwrap().status(), 409);

    // 5. Qua HA Ingress -> caller=ingress không rò token ingress
    let mut ing_req = HttpRequest::builder()
        .method("POST")
        .uri("/api/call/answer")
        .header("X-Ingress-Path", "/api/hassio_ingress/fake_ing_tok_123456")
        .body(Body::from("{}"))
        .unwrap();
    ing_req.extensions_mut().insert(ConnectInfo("172.30.32.2:50000".parse::<SocketAddr>().unwrap()));
    assert_eq!(app.clone().oneshot(ing_req).await.unwrap().status(), 200);

    // 6. Kiểm tra /api/calltrace liệt kê _chung và /api/calltrace/_chung trả nội dung sạch
    let (code, _, listed) = send(&app, "GET", "/api/calltrace", &cookie, "").await;
    assert_eq!(code, 200);
    assert!(listed["calls"].as_array().unwrap().iter().any(|c| c["call_id"] == "_chung"), "{listed}");

    let mut read_req = HttpRequest::builder()
        .method("GET")
        .uri("/api/calltrace/_chung")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    read_req.extensions_mut().insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    let read_resp = app.clone().oneshot(read_req).await.unwrap();
    assert_eq!(read_resp.status(), 200);
    let chung_text = String::from_utf8(axum::body::to_bytes(read_resp.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
    assert!(chung_text.contains("stage=rest_call"), "{chung_text}");
    assert!(chung_text.contains("caller=none") && chung_text.contains("http_status=401"), "{chung_text}");
    assert!(chung_text.contains("caller=bearer"), "{chung_text}");
    assert!(chung_text.contains("caller=cookie") && chung_text.contains("err=no_incoming_call") && chung_text.contains("outcome=no_incoming_call"), "{chung_text}");
    assert!(chung_text.contains("http_status=409") && chung_text.contains("err=chua_co_media"), "{chung_text}");
    assert!(chung_text.contains("caller=ingress"), "{chung_text}");
    for secret in ["fake-bearer-secret-999999", "fake_ing_tok_123456", "fake-cookie", cookie.as_str()] {
        assert!(!chung_text.contains(secret), "secret `{secret}` leaked in:\n{chung_text}");
    }

    // 7. Cuộc đến bị cancel từ xa rồi bấm answer -> ghi vào <call_id>.log với outcome=call_ended
    let server2 = FakeZalo::spawn(Router::new()
        .route("/99101/", get({
            let polls = Arc::new(AtomicUsize::new(0));
            move || {
                let polls = polls.clone();
                async move {
                    let idx = polls.fetch_add(1, Ordering::Relaxed);
                    let data = if idx == 0 {
                        call_batch()
                    } else if idx == 1 {
                        json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"cancel_call","callId":777}).to_string()}}]})
                    } else {
                        json!({"lastActionId":"done"})
                    };
                    Json(call_envelope(data))
                }
            }
        }))
        .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok":true}))) }))
    ).await;
    let root2 = Fixture::new();
    write_private_atomic(&root2.0.join("session.json"), &serde_json::to_vec(&json!({
        "uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":CALL_KEY,"device_id":"synthetic-device","client":"pc",
        "poll_ctl_urls":[format!("http://{}/99101",server2.addr)]
    })).unwrap()).unwrap();
    let app2 = router_with_endpoints(root2.config(&[("ZALO_PC_WS","0")]).unwrap(), ZaloEndpoints::loopback(server2.addr));
    let cookie2 = login_ok(&app2).await;
    until_call(|| std::fs::read_to_string(root2.0.join("calltrace/777.log")).ok().is_some_and(|s| s.contains("stage=cancel_remote"))).await;
    let (code, _, ans_ended) = send(&app2, "POST", "/api/call/answer", &cookie2, r#"{"call_id":777}"#).await;
    assert_eq!((code, ans_ended), (200, json!({"ok": false, "error": "no_incoming_call"})));
    let log_777 = std::fs::read_to_string(root2.0.join("calltrace/777.log")).unwrap();
    assert!(log_777.contains("stage=cancel_remote"), "{log_777}");
    assert!(log_777.contains("stage=rest_call") && log_777.contains("err=no_incoming_call") && log_777.contains("outcome=call_ended"), "{log_777}");
    send(&app2, "POST", "/api/zalo/logout", &cookie2, "{}").await;
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b7_rest_answer_khong_chon_duoc_relay_returns_http_200_with_diag_and_preserves_auth() {
    use crate::calls::udp::{UdpConfig, UdpMedia};
    let vectors: Value = serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let valid_token = vectors["token"].as_str().unwrap().to_owned();
    let tok_poll = valid_token.clone();
    let tok_alloc = valid_token.clone();
    let polls = Arc::new(AtomicUsize::new(0));
    let server = FakeZalo::spawn(Router::new()
        .route("/99101/", get(move || {
            let polls = polls.clone();
            let tok_poll = tok_poll.clone();
            async move {
                let idx = polls.fetch_add(1, Ordering::Relaxed);
                let data = if idx == 0 {
                    json!({"controls":[{"content":{"act_type":"voip","data":json!({
                        "act":"request","callId":778,"callerId":"synthetic-peer","callerName":"Synthetic caller",
                        "uidTo":0x11111111u32,"uidFrom":0x22222222u32,"session":tok_poll,
                        "rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401",
                        "params":{"ts":crate::auth::now()*1000.0,"extendData":json!({"srtpMode":1}).to_string()}
                    }).to_string()}}]})
                } else {
                    json!({"lastActionId":"synthetic-next"})
                };
                Json(call_envelope(data))
            }
        }))
        .route("/api/voicecall/requestcall", get(move || {
            let tok_alloc = tok_alloc.clone();
            async move {
                Json(call_envelope(json!({
                    "status":0,"sessId":tok_alloc,"fromId":0x11111111u32,"toId":0x22222222u32,
                    "servers":[{"rtpaddr":"127.0.0.1:4400","rtcpaddr":"127.0.0.1:4401"}]
                })))
            }
        }))
        .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok":true}))) }))
    ).await;

    let occupant = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let busy_port = occupant.local_addr().unwrap().port();
    let media = Arc::new(UdpMedia::new(UdpConfig {
        port: busy_port,
        allow_loopback: true,
        ..Default::default()
    }));
    let root = Fixture::new();
    // Phiên phải có địa chỉ thăm dò điều khiển của Zalo giả: thiếu `poll_ctl_urls` thì bộ nhận cuộc gọi báo ctrl=no_endpoints và cuộc gọi 778 không bao giờ tới.
    write_private_atomic(&root.0.join("session.json"), &serde_json::to_vec(&json!({
        "zpw_sek":"fake-cookie","zpw_enk":"MDEyMzQ1Njc4OWFiY2RlZg==","uid":"fake-own","client":"pc","device_id":"synthetic-device",
        "poll_ctl_urls":[format!("http://{}/99101",server.addr)]
    })).unwrap()).unwrap();
    let app = super::router_with_call_transport(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(server.addr), Some(media));

    // Bảo mật: thiếu cookie phải 401
    assert_eq!(send(&app, "POST", "/api/call/answer", "", r#"{"call_id":778}"#).await.0, 401);
    assert_eq!(send(&app, "GET", "/api/calltrace/778", "", "").await.0, 401);

    let cookie = login_ok(&app).await;
    let mut seen = false;
    for _ in 0..200 {
        if send(&app, "GET", "/api/calls", &cookie, "").await.2["active"]["call_id"] == "778" {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(seen, "incoming call 778 never became active");

    let (code, _, body) = send(&app, "POST", "/api/call/answer", &cookie, r#"{"call_id":778}"#).await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "khong_chon_duoc_relay");
    let diag = &body["diag"];
    assert!(diag.is_object(), "{body}");
    assert_eq!(diag["bind_error"], "Address in use");
    assert_eq!(diag["probe_tx"], 0);
    assert_eq!(diag["relay_addr_family"], json!(["v4"]));
    assert_eq!(diag["hint"], "không mở được cổng UDP");

    let trace = std::fs::read_to_string(root.0.join("calltrace/778.log")).unwrap();
    assert!(trace.contains("stage=relay_timeout"), "{trace}");
    assert!(trace.contains("bind_error=Address_in_use"), "{trace}");
    assert!(trace.contains("hint=không mở được cổng UDP"), "{trace}");
    let body_text = body.to_string();
    let srtp_prefix = &valid_token[..30];
    for secret in [valid_token.as_str(), srtp_prefix, "fake-cookie", CALL_KEY, "synthetic-device", "127.0.0.1:4400"] {
        assert!(!body_text.contains(secret), "secret `{secret}` leaked in response: {body_text}");
        assert!(!trace.contains(secret), "secret `{secret}` leaked in trace:\n{trace}");
    }
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn personal_mode_router_behavior() {
    let fake = FakeZalo::spawn(Router::new().fallback(|| async { "{}" })).await;
    let root = Fixture::new();
    session(&root);
    let token = "test-token-1234567890abcdef";
    let config = crate::config::Config::from_values(|k| match k {
        "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
        "ZALO_PC_PERSONAL_TOKEN" => Some(token.into()),
        "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
        "ZALO_PC_WS" => Some("0".into()),
        _ => None,
    }).unwrap();
    let app = router_with_endpoints(config, ZaloEndpoints::loopback(fake.addr));

    // 1. Without token:
    let (status, _, body) = send(&app, "GET", "/api/app/status", "", "").await;
    assert_eq!(status, 200);
    assert_eq!(body["logged_in"], false);
    assert_eq!(body["personal_mode"], true);
    let (status, _, body) = send(&app, "GET", "/api/settings/ha_devices", "", "").await;
    assert_eq!((status, body), (401, json!({"error": "chua_dang_nhap_app"})));

    // 2. With personal token via cookie:
    let cookie = format!("zalo_pc_app={token}");
    let (status, _, body) = send(&app, "GET", "/api/app/status", &cookie, "").await;
    assert_eq!(status, 200);
    assert_eq!(body["logged_in"], true);
    assert_eq!(body["personal_mode"], true);
    assert_eq!(body["can_change_password"], false);

    // 3. WebUI in personal mode: accessing /login redirects to /
    let (status, headers, _) = send(&app, "GET", "/login", "", "").await;
    assert_eq!(status, 302);
    assert_eq!(headers.get("location").unwrap(), "/");

    // 4. HA devices disabled in personal mode:
    let (status, _, body) = send(&app, "GET", "/api/settings/ha_devices", &cookie, "").await;
    assert_eq!(status, 200);
    assert_eq!(body["devices"], json!({"mic":[],"speaker":[],"camera":[]}));

    let (status, _, body) = send(&app, "POST", "/api/settings/ha_devices", &cookie, r#"{"mic":[]}"#).await;
    assert_eq!(status, 400);
    assert_eq!(body["error"], "che_do_may_ca_nhan_khong_dung_ha");

    // 5. Devices in personal mode: defaults to browser
    let (status, _, body) = send(&app, "GET", "/api/settings/devices", &cookie, "").await;
    assert_eq!(status, 200);
    assert_eq!(body["devices"]["mic_url"], "browser");
    assert_eq!(body["devices"]["camera_url"], "browser");

    // 6. Clean up Zalo session and confirm Zalo-scoped device routes still require a Zalo session
    let (status, _, _) = send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    assert_eq!(status, 200);
    let (status, _, body) = send(&app, "GET", "/api/settings/ha_devices", &cookie, "").await;
    assert_eq!((status, body), (401, json!({"error": "chua_dang_nhap"})));
}

#[tokio::test]
async fn personal_mode_blocks_non_personal_call_sources_and_devices_handles_absolute_uri() {
    use axum::extract::ConnectInfo;
    use std::net::SocketAddr;

    let fake = FakeZalo::spawn(Router::new().fallback(|| async { "{}" })).await;
    let root = Fixture::new();
    session(&root);
    let token = "test-token-1234567890abcdef";
    let config = crate::config::Config::from_values(|k| match k {
        "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
        "ZALO_PC_PERSONAL_TOKEN" => Some(token.into()),
        "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
        "ZALO_PC_WS" => Some("0".into()),
        _ => None,
    }).unwrap();
    let app = router_with_endpoints(config, ZaloEndpoints::loopback(fake.addr));
    let cookie = format!("zalo_pc_app={token}");

    for payload in [
        r#"{"callee_id":"synthetic-peer","mic_url":"test"}"#,
        r#"{"callee_id":"synthetic-peer","mic_url":"/etc/passwd"}"#,
        r#"{"callee_id":"synthetic-peer","standby_mic_url":"test"}"#,
    ] {
        let (status, _, _) = send(&app, "POST", "/api/call/request", &cookie, payload).await;
        assert_eq!(status, 400, "payload={payload}");
    }

    let mut req = HttpRequest::builder()
        .uri("http://example.com/api/settings/devices?client=pc")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), 200);

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn speaker_url_ssrf_is_blocked_via_media_devices_and_standby_when_loopback_disabled() {
    use crate::calls::{MediaTransport, udp::{UdpMedia, UdpConfig}};
    let trap = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    trap.set_nonblocking(true).unwrap();
    let trap_url = format!("http://{}/internal", trap.local_addr().unwrap());

    let relay = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    relay.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let address = relay.local_addr().unwrap().to_string();
    let vectors: Value = serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let allocation = json!({"sessId":vectors["token"],"fromId":0x11111111u32,"toId":0x22222222u32,
        "servers":[{"rtpaddr":address,"rtcpaddr":address}]});
    let server = FakeZalo::spawn(Router::new()
        .route("/api/voicecall/requestcall", get(move || { let allocation = allocation.clone(); async move { Json(call_envelope(allocation)) } }))
        .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok":true}))) }))).await;

    let root = Fixture::new();
    session(&root);
    let media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: false,
        allow_loopback_relays: true,
        probe_delay: Duration::from_millis(5),
        ..Default::default()
    }));
    let cfg = root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_ALLOW_LOOPBACK", "0")]).unwrap();
    let app = super::router_with_call_transport(cfg, ZaloEndpoints::loopback(server.addr), Some(media.clone()));
    let cookie = login_ok(&app).await;

    let hex = vectors["srtp"][0]["encrypted"].as_str().unwrap();
    let mut phone = vec![4u8];
    phone.extend(hex.as_bytes().chunks_exact(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()));

    let start_answered_call = |call_app: &Router, call_cookie: &str| {
        let app_ref = call_app.clone();
        let cookie_owned = call_cookie.to_owned();
        let relay_ref = &relay;
        let media_ref = &media;
        let phone_pkt = phone.clone();
        async move {
            relay_ref.set_nonblocking(true).unwrap();
            let mut buf = [0u8; 4096];
            while relay_ref.recv_from(&mut buf).is_ok() {}
            relay_ref.set_nonblocking(false).unwrap();
            relay_ref.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

            let (code, _, req) = send(&app_ref, "POST", "/api/call/request", &cookie_owned, r#"{"callee_id":"synthetic-peer"}"#).await;
            assert_eq!(code, 200);
            let id = req["call_id"].as_u64().unwrap() as u32;
            let (init, client) = loop {
                let (n, addr) = relay_ref.recv_from(&mut buf).unwrap();
                if n > 31 && buf[..2] == [1, 0x7e] { break (buf[..n].to_vec(), addr); }
            };
            let tail = b"127.0.0.1|9999";
            let mut reply = vec![0u8; 35];
            reply[..2].copy_from_slice(&[2, 0x7e]);
            reply[10..14].copy_from_slice(&init[10..14]);
            reply[18..20].copy_from_slice(&init[18..20]);
            reply[20] = 2;
            reply[25..29].copy_from_slice(&init[21..25]);
            reply[29..33].copy_from_slice(&[7; 4]);
            reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());
            reply.extend(tail);
            relay_ref.send_to(&reply, client).unwrap();
            relay_ref.send_to(&phone_pkt, client).unwrap();
            until_call(|| media_ref.snapshot(id).is_some_and(|s| s.counters["rtp_rx"] == 1)).await;
            for _ in 0..100 {
                let snapshot = send(&app_ref, "GET", "/api/calls", &cookie_owned, "").await.2;
                if snapshot["active"]["status"] == "answered" { return id; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("call {id} did not reach answered status");
        }
    };

    // 1 & 2. Direct /api/call/media with metadata and loopback trap URLs must fail without connecting.
    let id1 = start_answered_call(&app, &cookie).await;
    let (_, _, meta_res) = send(&app, "POST", "/api/call/media", &cookie, json!({
        "call_id": id1, "action": "start", "target": "speaker",
        "speaker_url": "http://169.254.169.254/latest/meta-data"
    }).to_string()).await;
    assert_eq!(meta_res["error"], "media_control_failed");

    let (_, _, trap_res) = send(&app, "POST", "/api/call/media", &cookie, json!({
        "call_id": id1, "action": "start", "target": "speaker",
        "speaker_url": trap_url
    }).to_string()).await;
    assert_eq!(trap_res["error"], "media_control_failed");
    assert_eq!(trap.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    let (_, _, end1) = send(&app, "POST", "/api/call/end", &cookie, json!({"call_id": id1}).to_string()).await;
    assert_eq!(end1["ended_call_id"], id1);

    // 3. /api/settings/devices speaker_url fallback must still enforce SSRF block on start without connecting.
    let (dev_code, _, _) = send(&app, "POST", "/api/settings/devices", &cookie, json!({"speaker_url": trap_url}).to_string()).await;
    assert_eq!(dev_code, 200);
    let id2 = start_answered_call(&app, &cookie).await;
    let (_, _, dev_res) = send(&app, "POST", "/api/call/media", &cookie, json!({
        "call_id": id2, "action": "start", "target": "speaker"
    }).to_string()).await;
    assert_eq!(dev_res["error"], "media_control_failed");
    assert_eq!(trap.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    let (_, _, end2) = send(&app, "POST", "/api/call/end", &cookie, json!({"call_id": id2}).to_string()).await;
    assert_eq!(end2["ended_call_id"], id2);

    // 4 & 5. standby_speaker_url fallback must enforce SSRF block; valid public IP succeeds; clean end + logout.
    let (reset_code, _, _) = send(&app, "POST", "/api/settings/devices", &cookie, r#"{"speaker_url":""}"#).await;
    assert_eq!(reset_code, 200);
    let id3 = start_answered_call(&app, &cookie).await;
    let (standby_code, _, standby_res) = send(&app, "POST", "/api/call/media", &cookie, json!({
        "call_id": id3, "action": "standby",
        "standby_speaker_url": "http://169.254.169.254/latest/meta-data"
    }).to_string()).await;
    assert_eq!(standby_code, 200);
    assert_eq!(standby_res["standby"], json!(["speaker_url"]));

    let (_, _, standby_start_res) = send(&app, "POST", "/api/call/media", &cookie, json!({
        "call_id": id3, "action": "start", "target": "speaker", "speaker_url": "off"
    }).to_string()).await;
    assert_eq!(standby_start_res["error"], "media_control_failed");

    let (_, _, ok_res) = send(&app, "POST", "/api/call/media", &cookie, json!({
        "call_id": id3, "action": "start", "target": "speaker",
        "speaker_url": "http://192.168.1.50:8080/speaker"
    }).to_string()).await;
    assert_eq!(ok_res["ok"], true);

    let (_, _, end3) = send(&app, "POST", "/api/call/end", &cookie, json!({"call_id": id3}).to_string()).await;
    assert_eq!(end3["ended_call_id"], id3);
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn devices_route_accepts_absolute_form_uri_without_panicking() {
    let fake = FakeZalo::spawn(Router::new().fallback(|| async { "{}" })).await;
    let root = Fixture::new();
    session(&root);
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    let (code, _, body) = send(&app, "GET", "http://loopback.invalid/api/settings/devices?client=web", &cookie, "").await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["client"], "web");

    let (code, _, body) = send(&app, "GET", "http://loopback.invalid/api/settings/devices", &cookie, "").await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["client"], "pc");

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn personal_mode_blocks_test_and_path_sources_on_call_endpoints() {
    let wire = CallIngressFake::default();
    let server = FakeZalo::spawn(
        Router::new()
            .route("/99101/", get(ctrl_poll))
            .route("/api/voicecall/{*path}", get(voice_signal))
            .with_state(wire.clone()),
    ).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": CALL_KEY,
            "device_id": "synthetic-device",
            "client": "pc",
            "poll_ctl_urls": [format!("http://{}/99101", server.addr)]
        })).unwrap(),
    ).unwrap();
    let token = "personal-token-1234567890abcdef";
    let config = crate::config::Config::from_values(|k| match k {
        "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
        "ZALO_PC_PERSONAL_TOKEN" => Some(token.into()),
        "ZALO_PC_DATA_DIR" => Some(root.0.to_str().unwrap().into()),
        "ZALO_PC_WS" => Some("0".into()),
        _ => None,
    }).unwrap();
    let media = Arc::new(RestFakeMedia::default());
    let app = super::router_with_call_transport(config, ZaloEndpoints::loopback(server.addr), Some(media.clone()));
    let cookie = format!("zalo_pc_app={token}");

    until_call(|| wire.signals.load(Ordering::Relaxed) > 0).await;

    for bad_payload in [
        r#"{"callee_id":"synthetic-peer","mic_url":"test"}"#,
        r#"{"callee_id":"synthetic-peer","camera_url":"/dev/video0"}"#,
        r#"{"callee_id":"synthetic-peer","standby_mic_url":"test"}"#,
        r#"{"callee_id":"synthetic-peer","standby_camera_url":"/tmp/cam.mp4"}"#,
    ] {
        let (code, _, body) = send(&app, "POST", "/api/call/request", &cookie, bad_payload).await;
        assert_eq!(code, 400, "{bad_payload} => {body}");
        assert!(body["error"].is_string(), "{body}");
    }

    for bad_payload in [
        r#"{"call_id":777,"mic_url":"test"}"#,
        r#"{"call_id":777,"camera_url":"/dev/video0"}"#,
        r#"{"call_id":777,"standby_mic_url":"test"}"#,
        r#"{"call_id":777,"standby_camera_url":"/tmp/cam.mp4"}"#,
    ] {
        let (code, _, body) = send(&app, "POST", "/api/call/answer", &cookie, bad_payload).await;
        assert_eq!(code, 400, "{bad_payload} => {body}");
        assert!(body["error"].is_string(), "{body}");
    }

    let (code, _, answered) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        r#"{"call_id":777,"mic_url":"browser","camera_url":"browser","speaker_url":"off"}"#,
    ).await;
    assert_eq!(code, 200, "{answered}");
    assert_eq!(answered["ok"], true, "{answered}");

    for (path, payload) in [
        ("/api/call/media", r#"{"call_id":777,"action":"start","target":"mic","source":"test"}"#),
        ("/api/call/media", r#"{"call_id":777,"action":"start","target":"mic","source":"/tmp/mic.pcm"}"#),
        ("/api/call/media", r#"{"call_id":777,"action":"standby","standby_mic_url":"test"}"#),
        ("/api/call/media", r#"{"call_id":777,"action":"standby","standby_camera_url":"/dev/video0"}"#),
        ("/api/call/video", r#"{"call_id":777,"source":"test"}"#),
        ("/api/call/video", r#"{"call_id":777,"source":"/dev/video0"}"#),
        ("/api/call/upgrade_video", r#"{"call_id":777,"camera_url":"test"}"#),
        ("/api/call/upgrade_video", r#"{"call_id":777,"camera_url":"/dev/video0"}"#),
    ] {
        let commands_before = media.commands.lock().unwrap().len();
        let (code, _, body) = send(&app, "POST", path, &cookie, payload).await;
        assert_eq!(code, 400, "{path} {payload} => {body}");
        assert!(body["error"].is_string(), "{body}");
        assert_eq!(media.commands.lock().unwrap().len(), commands_before);
    }

    send(&app, "POST", "/api/call/end", &cookie, r#"{"call_id":777}"#).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn mjpeg_view_waits_for_fresh_frame_when_cached_picture_is_stale() {
    use crate::calls::media::VideoPicture;
    use futures_util::StreamExt;

    struct StaleVideoFakeMedia {
        token: String,
        tx: tokio::sync::watch::Sender<Option<VideoPicture>>,
        events: Mutex<Option<tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>>>,
    }
    impl crate::calls::MediaTransport for StaleVideoFakeMedia {
        fn start(&self, _: u32, _: &crate::calls::RelayInfo, _: crate::calls::CallRole, _: crate::calls::MediaOptions, events: tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>) -> Result<(), crate::calls::MediaError> {
            *self.events.lock().unwrap() = Some(events);
            Ok(())
        }
        fn send_init(&self, _: u32) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), crate::calls::MediaError> {
            self.events.lock().unwrap().take();
            Ok(())
        }
        fn subscribe_video(&self, token: &str) -> Option<crate::calls::media::VideoViewer> {
            (token == self.token).then(|| crate::calls::media::VideoViewer::standalone(self.tx.subscribe()))
        }
    }

    let vectors: Value = serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let allocated = json!({"sessId": vectors["token"], "fromId": 0x11111111u32, "toId": 0x22222222u32,
        "servers": [{"rtpaddr": "127.0.0.1:4400", "rtcpaddr": "127.0.0.1:4401"}]});
    let server = FakeZalo::spawn(
        Router::new()
            .route("/api/voicecall/requestcall", get(move || {
                let allocated = allocated.clone();
                async move { Json(call_envelope(allocated)) }
            }))
            .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok": true}))) })),
    ).await;
    let root = Fixture::new();
    session(&root);

    let stale_at = std::time::Instant::now().checked_sub(crate::calls::video::FRESH + Duration::from_secs(2)).unwrap();
    let stale_picture = VideoPicture { jpeg: Arc::new(b"\xff\xd8STALE\xff\xd9".to_vec()), at: stale_at };
    let (tx, _rx) = tokio::sync::watch::channel(Some(stale_picture));
    let media = Arc::new(StaleVideoFakeMedia {
        token: "stale-video-token".into(),
        tx: tx.clone(),
        events: Mutex::new(None),
    });
    let app = super::router_with_call_transport(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(server.addr), Some(media));
    let cookie = login_ok(&app).await;

    let (code, _, requested) = send(&app, "POST", "/api/call/request", &cookie, r#"{"callee_id":"synthetic-peer","srtp":"off"}"#).await;
    assert_eq!(code, 200, "{requested}");
    let call_id = requested["call_id"].as_u64().unwrap() as u32;

    let response = app.clone().oneshot(
        HttpRequest::builder()
            .uri("/api/call/video/view?token=stale-video-token")
            .body(Body::empty())
            .unwrap(),
    ).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "multipart/x-mixed-replace;boundary=frame");
    let mut stream = response.into_body().into_data_stream();

    let fresh_jpeg = b"\xff\xd8FRESH\xff\xd9".to_vec();
    let fresh_clone = fresh_jpeg.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        tx.send_replace(Some(VideoPicture { jpeg: Arc::new(fresh_clone), at: std::time::Instant::now() }));
    });

    let first = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("stream timed out waiting for fresh frame")
        .expect("stream ended prematurely on stale cached picture")
        .expect("stream returned error");
    assert!(first.starts_with(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length:"));
    assert!(first.windows(fresh_jpeg.len()).any(|w| w == fresh_jpeg.as_slice()));
    assert!(!first.windows(5).any(|w| w == b"STALE"));

    drop(stream);
    send(&app, "POST", "/api/call/end", &cookie, json!({"call_id": call_id}).to_string()).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn upgrade_video_rest_request_accept_reject_and_account_isolation() {
    #[derive(Default)]
    struct UpgradeFakeMedia {
        events: Mutex<Option<tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>>>,
        commands: Mutex<Vec<(String, String, Value)>>,
        controls: Mutex<Vec<(u32, u8, Option<String>)>>,
    }
    impl crate::calls::MediaTransport for UpgradeFakeMedia {
        fn start(
            &self,
            _: u32,
            _: &crate::calls::RelayInfo,
            _: crate::calls::CallRole,
            _: crate::calls::MediaOptions,
            events: tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>,
        ) -> Result<(), crate::calls::MediaError> {
            *self.events.lock().unwrap() = Some(events);
            Ok(())
        }
        fn send_init(&self, _: u32) -> Result<(), crate::calls::MediaError> {
            if let Some(tx) = self.events.lock().unwrap().as_ref() {
                let _ = tx.send(crate::calls::MediaEvent::FirstPhonePacket);
            }
            Ok(())
        }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), crate::calls::MediaError> {
            self.events.lock().unwrap().take();
            Ok(())
        }
        fn send_control(&self, id: u32, code: u8, json: Option<&str>) -> Result<(), crate::calls::MediaError> {
            self.controls.lock().unwrap().push((id, code, json.map(str::to_owned)));
            Ok(())
        }
        fn control(
            &self,
            _: u32,
            command: &crate::calls::media::MediaCommand,
        ) -> Result<crate::calls::media::MediaState, crate::calls::MediaError> {
            self.commands.lock().unwrap().push((
                command.action.clone(),
                command.target.clone(),
                command.settings.clone(),
            ));
            Ok(crate::calls::media::MediaState::default())
        }
    }

    async fn send_ha(app: &Router, path: &str, cookie: &str, body: &str) -> (u16, Value) {
        let mut req = HttpRequest::builder()
            .method("POST")
            .uri(path)
            .header(header::COOKIE, cookie)
            .header(header::USER_AGENT, "HomeAssistant/2026")
            .body(Body::from(body.to_owned()))
            .unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(
            "127.0.0.1:1234".parse::<std::net::SocketAddr>().unwrap(),
        ));
        let response = app.clone().oneshot(req).await.unwrap();
        let status = response.status().as_u16();
        let raw = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&raw).unwrap())
    }

    for peer_accept in [false, true] {
    // 1. Incoming voice call 777 -> action=request works without camera_url, duplicate returns 409 already_pending, accept sends code 10.
    let polls1 = Arc::new(AtomicUsize::new(0));
    let signals1 = Arc::new(AtomicUsize::new(0));
    let server1 = FakeZalo::spawn(
        Router::new()
            .route("/99101/", get({
                let polls1 = polls1.clone();
                move |headers: HeaderMap| {
                    let polls1 = polls1.clone();
                    async move {
                        assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                        let idx = polls1.fetch_add(1, Ordering::Relaxed);
                        Json(call_envelope(if idx == 0 {
                            call_batch()
                        } else {
                            json!({"lastActionId": "synthetic-next"})
                        }))
                    }
                }
            }))
            .route("/api/voicecall/{*path}", get({
                let signals1 = signals1.clone();
                move |uri: Uri| {
                    let signals1 = signals1.clone();
                    async move {
                        if uri.path().ends_with("ringring") {
                            signals1.fetch_add(1, Ordering::Relaxed);
                        }
                        Json(call_envelope(json!({"ok": true})))
                    }
                }
            })),
    ).await;
    let root1 = Fixture::new();
    let accounts1 = crate::accounts::Accounts::open(&root1.0, None);
    let two_dir = accounts1.prepare_additional("two").unwrap();
    write_private_atomic(
        &root1.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": CALL_KEY,
            "device_id": "synthetic-device",
            "client": "pc",
            "poll_ctl_urls": [format!("http://{}/99101", server1.addr)],
        })).unwrap(),
    ).unwrap();
    write_private_atomic(
        &two_dir.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "two",
            "zpw_sek": "fake-cookie-two",
            "zpw_enk": CALL_KEY,
            "device_id": "synthetic-device-two",
            "client": "pc",
        })).unwrap(),
    ).unwrap();
    let media1 = Arc::new(UpgradeFakeMedia::default());
    let app1 = super::router_with_call_transport(
        root1.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server1.addr),
        Some(media1.clone()),
    );
    let cookie1 = login_ok(&app1).await;
    until_call(|| signals1.load(Ordering::Relaxed) > 0).await;

    let (ans_code, _, answered) = send(
        &app1,
        "POST",
        "/api/call/answer",
        &cookie1,
        r#"{"call_id":777,"mic_url":"off","speaker_url":"off","camera_url":"off"}"#,
    ).await;
    assert_eq!(ans_code, 200, "{answered}");

    // Account isolation with ?account=two -> no live call on account "two", returns chua_nghe_may without touching account 1.
    let (iso_code, iso_body) = send_ha(
        &app1,
        "/api/call/upgrade_video?account=two",
        &cookie1,
        r#"{"call_id":777,"action":"request"}"#,
    ).await;
    assert_eq!(iso_code, 200, "{iso_body}");
    assert_eq!(iso_body, json!({"ok": false, "error": "chua_nghe_may"}));
    assert!(media1.controls.lock().unwrap().is_empty());

    // ?account=fake-own with action="request" (no camera_url needed!) -> 200, sends code 2.
    let (req_code, req_body) = send_ha(
        &app1,
        "/api/call/upgrade_video?account=fake-own",
        &cookie1,
        r#"{"call_id":777,"action":"request"}"#,
    ).await;
    assert_eq!(req_code, 200, "{req_body}");
    assert_eq!(req_body["ok"], true);
    assert_eq!(
        media1.controls.lock().unwrap().as_slice(),
        &[(777, 2, Some(r##"{"reason":"HomeApp"}"##.to_owned()))]
    );

    // Duplicate request returns 409 already_pending.
    let (dup_code, dup_body) = send_ha(
        &app1,
        "/api/call/upgrade_video",
        &cookie1,
        r#"{"call_id":777,"action":"request"}"#,
    ).await;
    assert_eq!(dup_code, 409, "{dup_body}");
    assert_eq!(dup_body["error"], "already_pending");

    // Invalid reject reason returns 400.
    let (bad_rej_code, bad_rej_body) = send_ha(
        &app1,
        "/api/call/upgrade_video",
        &cookie1,
        r#"{"call_id":777,"action":"reject","reason":123}"#,
    ).await;
    assert_eq!(bad_rej_code, 400, "{bad_rej_body}");

    // A local response cannot decide an outgoing request.
    let (wrong_direction, _) = send_ha(&app1, "/api/call/upgrade_video", &cookie1,
        r#"{"call_id":777,"action":"reject"}"#).await;
    assert_eq!(wrong_direction, 409);
    if let Some(tx) = media1.events.lock().unwrap().as_ref() {
        tx.send(crate::calls::MediaEvent::PeerControl { code: 2, json: None }).unwrap();
    }
    for _ in 0..10 { tokio::task::yield_now().await; }
    // Reject the incoming pending request: code 11 + RejectSwitchVideo JSON.
    let (rej_code, rej_body) = send_ha(
        &app1,
        "/api/call/upgrade_video",
        &cookie1,
        r#"{"call_id":777,"action":"reject"}"#,
    ).await;
    assert_eq!(rej_code, 200, "{rej_body}");
    assert_eq!(rej_body["ok"], true);
    assert!(media1.controls.lock().unwrap().contains(&(777, 11, Some(r##"{"reason":"RejectSwitchVideo"}"##.to_owned()))));

    // Request with camera_url and video profile remembers devices before peer accepts (code 10).
    let (req_cam_code, req_cam_body) = send_ha(
        &app1,
        "/api/call/upgrade_video?account=fake-own",
        &cookie1,
        r#"{"call_id":777,"action":"request","camera_url":"test","width":1280}"#,
    ).await;
    assert_eq!(req_cam_code, 200, "{req_cam_body}");
    assert_eq!(req_cam_body["ok"], true);
    if let Some(tx) = media1.events.lock().unwrap().as_ref() {
        tx.send(crate::calls::MediaEvent::PeerControl { code: if peer_accept { 10 } else { 2 }, json: None }).unwrap();
    }
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    if peer_accept {
        assert!(media1.commands.lock().unwrap().iter().any(|(a,t,s)|
            a == "start" && t == "video" && s["camera_url"] == "test" && s["video"]["width"] == 1280));
    }
    // Accept with camera_url="test" sends code 10, upgrades call_type to "video", and starts camera.
    let (acc_code, acc_body) = send_ha(
        &app1,
        "/api/call/upgrade_video?account=fake-own",
        &cookie1,
        r#"{"call_id":777,"action":"accept","camera_url":"test"}"#,
    ).await;
    if peer_accept {
        assert_eq!(acc_code, 409, "{acc_body}");
        assert!(!media1.controls.lock().unwrap().iter().any(|(_,code,_)| *code == 10));
    } else {
        assert_eq!(acc_code, 200, "{acc_body}");
        assert_eq!(acc_body["ok"], true);
        assert!(media1.controls.lock().unwrap().contains(&(777, 10, None)));
        assert!(media1.commands.lock().unwrap().iter().any(|(a,t,s)|
            a == "start" && t == "accept_video" && s["camera_url"] == "test" && s["video"]["width"] == 1280));
    }
    let (duplicate_accept, _) = send_ha(&app1, "/api/call/upgrade_video", &cookie1,
        r#"{"call_id":777,"action":"accept"}"#).await;
    assert_eq!(duplicate_accept, 409);
    let snapshot1 = send(&app1, "GET", "/api/calls?account=fake-own", &cookie1, "").await.2;
    assert_eq!(snapshot1["active"]["type"], "video");

    let trace1 = std::fs::read_to_string(root1.0.join("calltrace/777.log")).unwrap();
    assert!(trace1.contains("stage=video_upgrade via=relay act=request code=2 direction=out role=callee queued=true"), "{trace1}");
    if peer_accept {
        assert!(trace1.contains("stage=video_upgrade via=relay act=accept code=10 direction=out role=callee ok=true"), "{trace1}");
    } else {
        assert!(trace1.contains("stage=video_upgrade via=relay act=accept code=10 direction=in role=callee queued=true"), "{trace1}");
        assert!(trace1.contains("stage=rest_call caller=ha path=/api/call/upgrade_video http_status=200 call_id=777 action=accept target=upgrade"), "{trace1}");
    }

    send(&app1, "POST", "/api/call/end", &cookie1, r#"{"call_id":777}"#).await;
    send(&app1, "POST", "/api/zalo/logout", &cookie1, r#"{"account":"fake-own"}"#).await;
    send(&app1, "POST", "/api/zalo/logout", &cookie1, r#"{"account":"two"}"#).await;
    }
}

#[tokio::test]
async fn web_session_call_request_reaches_voicecall_without_409() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_handler = hits.clone();
    let fake = FakeZalo::spawn(Router::new().route(
        "/api/voicecall/{*path}",
        axum::routing::any(move || {
            let hits_handler = hits_handler.clone();
            async move {
                hits_handler.fetch_add(1, Ordering::Relaxed);
                "{}"
            }
        }),
    ))
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-web-cookie",
            "zpw_enk": CALL_KEY,
            "uid": "fake-own",
            "client": "web",
            "device_id": "synthetic-device",
        }))
        .unwrap(),
    )
    .unwrap();
    crate::accounts::Accounts::open(&root.0, None)
        .set_mode("fake-own", crate::accounts::SessionMode::Web).unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let (req_code, _, req_body) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        r#"{"callee_id":"peer-1"}"#,
    )
    .await;
    assert_ne!(req_code, 409, "{req_body}");
    assert!(hits.load(Ordering::Relaxed) > 0, "{req_code}: {req_body}");
    let trace = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap_or_default();
    let (_, _, traces) = send(&app, "GET", "/api/calltrace", &cookie, "").await;
    assert!(!trace.contains("goi_dien_can_dang_nhap_pc"), "{traces}");
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn web_session_call_routes_and_incoming_are_enabled() {
    let fake = CallIngressFake::default();
    let any_voice_signals = Arc::new(AtomicUsize::new(0));
    let server = FakeZalo::spawn(
        Router::new()
            .route("/99101/", get(ctrl_poll))
            .route(
                "/api/voicecall/{*path}",
                axum::routing::any({
                    let any_voice_signals = any_voice_signals.clone();
                    move || {
                        let any_voice_signals = any_voice_signals.clone();
                        async move {
                            any_voice_signals.fetch_add(1, Ordering::Relaxed);
                            Json(call_envelope(json!({"ok": true})))
                        }
                    }
                }),
            )
            .route("/hook", post(call_webhook))
            .with_state(fake.clone()),
    )
    .await;
    let root = Fixture::new();
    let session = serde_json::to_vec(&json!({
        "uid": "fake-own",
        "zpw_sek": "fake-cookie",
        "zpw_enk": CALL_KEY,
        "device_id": "synthetic-device",
        "client": "web",
        "poll_ctl_urls": [format!("http://{}/99101", server.addr)],
    }))
    .unwrap();
    write_private_atomic(&root.0.join("session.json"), &session).unwrap();
    write_private_atomic(
        &root.0.join("webhooks.json"),
        &serde_json::to_vec(&json!({"call_webhook_url": format!("http://{}/hook", server.addr)})).unwrap(),
    )
    .unwrap();
    crate::accounts::Accounts::open(&root.0, None)
        .set_mode("fake-own", crate::accounts::SessionMode::Web).unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
    );
    let cookie = login_ok(&app).await;

    until_call(|| fake.polls.load(Ordering::Relaxed) > 0 && fake.webhooks.lock().unwrap().len() == 1).await;

    let (code, _, calls) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(calls["calls"].as_array().unwrap().len(), 1);
    assert_eq!(calls["calls"][0]["status"], "incoming");
    assert_eq!(calls["active"]["call_id"], "777");

    let hook = fake.webhooks.lock().unwrap()[0].clone();
    assert_eq!(hook["type"], "call.incoming");
    assert!(hook["web_only"].is_null());

    for (path, payload) in [
        ("/api/call/request", r#"{"callee_id":"synthetic-peer"}"#),
        ("/api/call/answer", r#"{"call_id":777}"#),
        ("/api/call/answered", r#"{"call_id":777}"#),
        ("/api/call/reject", r#"{"call_id":777}"#),
        ("/api/call/end", r#"{"call_id":777}"#),
        ("/api/call/media", r#"{"action":"start","target":"mic"}"#),
        ("/api/call/upgrade_video", r#"{"call_id":777,"camera_url":"test"}"#),
        ("/api/call/video", r#"{"call_id":777,"action":"start"}"#),
    ] {
        let (code, _, body) = send(&app, "POST", path, &cookie, payload).await;
        assert_ne!(body["error"], "goi_dien_can_dang_nhap_pc", "{path}: {code} {body}");
    }
    let (code, say_body) = multipart(&app, &cookie).await;
    assert_ne!(say_body["error"], "goi_dien_can_dang_nhap_pc", "{code} {say_body}");
    assert!(any_voice_signals.load(Ordering::Relaxed) > 0);
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_status_reports_live_video_viewers_and_drop_guard_decrements_on_disconnect() {
    use crate::calls::{MediaTransport, udp::{UdpConfig, UdpMedia}};
    use axum::extract::ConnectInfo;
    use futures_util::StreamExt;
    use std::net::SocketAddr;

    let relay = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    relay.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let address = relay.local_addr().unwrap().to_string();
    let vectors: Value = serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
    let allocation = json!({
        "sessId": vectors["token"],
        "fromId": 0x11111111u32,
        "toId": 0x22222222u32,
        "servers": [{"rtpaddr": address, "rtcpaddr": address}],
    });
    let server = FakeZalo::spawn(
        Router::new()
            .route(
                "/api/voicecall/requestcall",
                get(move || {
                    let allocation = allocation.clone();
                    async move { Json(call_envelope(allocation)) }
                }),
            )
            .route("/api/voicecall/{*path}", get(|| async { Json(call_envelope(json!({"ok": true}))) })),
    )
    .await;
    let root = Fixture::new();
    session(&root);
    let media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true,
        probe_delay: Duration::from_millis(5),
        ..Default::default()
    }));
    let app = super::router_with_call_transport(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
        Some(media.clone()),
    );
    let cookie = login_ok(&app).await;

    let (req_code, _, requested) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        r#"{"callee_id":"synthetic-peer","srtp":"off"}"#,
    )
    .await;
    assert_eq!(req_code, 200, "{requested}");
    let id = requested["call_id"].as_u64().unwrap() as u32;

    let mut buf = [0; 4096];
    let (init, client) = loop {
        let (n, addr) = relay.recv_from(&mut buf).unwrap();
        if n > 31 && buf[..2] == [1, 0x7e] {
            break (buf[..n].to_vec(), addr);
        }
    };
    let tail = b"127.0.0.1|9999";
    let mut reply = vec![0; 35];
    reply[..2].copy_from_slice(&[2, 0x7e]);
    reply[10..14].copy_from_slice(&init[10..14]);
    reply[18..20].copy_from_slice(&init[18..20]);
    reply[20] = 2;
    reply[25..29].copy_from_slice(&init[21..25]);
    reply[29..33].copy_from_slice(&[7; 4]);
    reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());
    reply.extend(tail);
    relay.send_to(&reply, client).unwrap();

    let frames = crate::calls::video::synthetic_frames();
    let mut seq = 1u16;
    for (i, frame) in frames.iter().enumerate() {
        let chunks: Vec<_> = frame.chunks(700).collect();
        for (j, chunk) in chunks.iter().enumerate() {
            let mut payload = if chunks.len() == 1 {
                Vec::new()
            } else {
                vec![0x1c, if j == 0 { 0x80 } else if j + 1 == chunks.len() { 0x40 } else { 0 }]
            };
            payload.extend_from_slice(chunk);
            let mut packet = vec![14, 0x80, (if i == 0 { 98 } else { 97 }) | if j + 1 == chunks.len() { 128 } else { 0 }];
            packet.extend(seq.to_be_bytes());
            packet.extend(((i as u32 + 1) * 18000).to_be_bytes());
            packet.extend(0x22222222u32.to_be_bytes());
            packet.extend(payload);
            relay.send_to(&packet, client).unwrap();
            seq = seq.wrapping_add(1);
        }
        tokio::time::sleep(Duration::from_millis(240)).await;
    }

    until_call(|| {
        media.snapshot(id).is_some_and(|s| {
            s.peer_video
                .as_ref()
                .is_some_and(|pv| pv["frames"].as_u64().unwrap_or(0) >= 4)
        })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(media.video_decoder_stats(id), Some((0, 0)));

    let (status_code, _, status_body) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        json!({"call_id": id, "action": "status"}).to_string(),
    )
    .await;
    assert_eq!(status_code, 200, "{status_body}");
    assert_eq!(status_body["video_viewers"], 0, "{status_body}");

    let (calls_code, _, calls_body) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(calls_code, 200, "{calls_body}");
    assert_eq!(calls_body["active"]["media"]["video_viewers"], 0, "{calls_body}");
    let token = calls_body["active"]["media"]["video_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let raw_send = |method: &'static str, path: String, cookie_hdr: String| {
        let app = app.clone();
        async move {
            let mut req = HttpRequest::builder()
                .method(method)
                .uri(path)
                .header(header::COOKIE, cookie_hdr)
                .body(Body::empty())
                .unwrap();
            req.extensions_mut()
                .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
            app.oneshot(req).await.unwrap()
        }
    };

    let resp1 = raw_send("GET", format!("/api/call/video/view?call_id={id}"), cookie.clone()).await;
    assert_eq!(resp1.status(), 200);
    assert_eq!(
        resp1.headers()[header::CONTENT_TYPE],
        "multipart/x-mixed-replace;boundary=frame"
    );
    let mut stream1 = resp1.into_body().into_data_stream();
    let first1 = tokio::time::timeout(Duration::from_secs(5), stream1.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(first1.starts_with(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length:"));
    assert!(first1.windows(2).any(|p| p == [0xff, 0xd8]));

    let (code, _, st1) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        json!({"call_id": id, "action": "status"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{st1}");
    assert_eq!(st1["video_viewers"], 1, "{st1}");
    let (code, _, calls1) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(code, 200, "{calls1}");
    assert_eq!(calls1["active"]["media"]["video_viewers"], 1, "{calls1}");

    let view_token_path = format!("/api/call/video/view?token={token}");
    let resp2 = raw_send("GET", view_token_path.clone(), String::new()).await;
    assert_eq!(resp2.status(), 200);
    let mut stream2 = resp2.into_body().into_data_stream();
    let first2 = tokio::time::timeout(Duration::from_secs(2), stream2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(first2.windows(2).any(|p| p == [0xff, 0xd8]));

    let (code, _, st2) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        json!({"call_id": id, "action": "status"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{st2}");
    assert_eq!(st2["video_viewers"], 2, "{st2}");

    assert_eq!(
        send(&app, "GET", &format!("/api/call/video/view?call_id={id}"), &cookie, "")
            .await
            .0,
        429
    );
    assert_eq!(send(&app, "GET", &view_token_path, "", "").await.0, 404);

    drop(stream1);
    let (code, _, st_after_1) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        json!({"call_id": id, "action": "status"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{st_after_1}");
    assert_eq!(st_after_1["video_viewers"], 1, "{st_after_1}");

    drop(stream2);
    let (code, _, st_after_2) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        json!({"call_id": id, "action": "status"}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{st_after_2}");
    assert_eq!(st_after_2["video_viewers"], 0, "{st_after_2}");

    until_call(|| media.video_decoder_stats(id).is_some_and(|(active, _)| active == 0)).await;

    let trace = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let resp = raw_send("GET", format!("/api/calltrace/{id}"), cookie.clone()).await;
            if resp.status() == 200 {
                let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
                let text = String::from_utf8(bytes.to_vec()).unwrap();
                if text.contains("stage=video_decode mode=on on=true nguoi_xem=1 reason=nguoi_xem")
                    && text.contains("stage=video_decode mode=off on=false nguoi_xem=0 reason=het_nguoi_xem")
                {
                    break text;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("missing expected video_decode lines in calltrace");
    assert!(
        trace.contains("stage=video_decode mode=on on=true nguoi_xem=1 reason=nguoi_xem"),
        "{trace}"
    );
    assert!(
        trace.contains("stage=video_decode mode=off on=false nguoi_xem=0 reason=het_nguoi_xem"),
        "{trace}"
    );

    let (end_code, _, end_body) = send(
        &app,
        "POST",
        "/api/call/end",
        &cookie,
        json!({"call_id": id}).to_string(),
    )
    .await;
    assert_eq!(end_code, 200, "{end_body}");
    assert_eq!(end_body["ended_call_id"], id);
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn video_mode_auto_reresolves_from_standby_and_excludes_browser_placeholder() {
    let wire = CallIngressFake::default();
    let server = FakeZalo::spawn(
        Router::new()
            .route("/99101/", get(ctrl_poll))
            .route("/api/voicecall/{*path}", get(voice_signal))
            .with_state(wire.clone()),
    )
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": CALL_KEY,
            "device_id": "synthetic-device",
            "client": "pc",
            "poll_ctl_urls": [format!("http://{}/99101", server.addr)]
        }))
        .unwrap(),
    )
    .unwrap();
    let media = Arc::new(RestFakeMedia::default());
    let app = super::router_with_call_transport(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
        Some(media.clone()),
    );
    let cookie = login_ok(&app).await;
    until_call(|| wire.signals.load(Ordering::Relaxed) > 0).await;

    let (code, _, answered) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        r#"{"call_id":777,"mic_url":"off","speaker_url":"off","camera_url":"browser"}"#,
    )
    .await;
    assert_eq!(code, 200, "{answered}");
    assert_eq!(answered["ok"], true, "{answered}");

    // Without standby or default HA camera, mode=auto must fail with chua_co_camera
    // and status must report standby_camera=false even when camera_url is "browser".
    let (code, _, no_cam) = send(
        &app,
        "POST",
        "/api/call/video",
        &cookie,
        r#"{"call_id":777,"action":"start","target":"video","mode":"auto"}"#,
    )
    .await;
    assert_eq!(code, 200, "{no_cam}");
    assert_eq!(no_cam, json!({"ok": false, "error": "chua_co_camera"}));

    let (code, _, status_no_cam) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        r#"{"call_id":777,"action":"status"}"#,
    )
    .await;
    assert_eq!(code, 200, "{status_no_cam}");
    assert_eq!(status_no_cam["ok"], true, "{status_no_cam}");
    assert_eq!(status_no_cam["standby_camera"], false, "{status_no_cam}");

    // Remember a standby camera, switch to "browser", then switch back with mode=auto.
    let (code, _, standby) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        r#"{"call_id":777,"action":"standby","standby_camera_url":"test"}"#,
    )
    .await;
    assert_eq!(code, 200, "{standby}");
    assert_eq!(standby["standby"], json!(["camera_url"]));

    let (code, _, browser_cam) = send(
        &app,
        "POST",
        "/api/call/video",
        &cookie,
        r#"{"call_id":777,"action":"start","target":"video","camera_url":"browser"}"#,
    )
    .await;
    assert_eq!(code, 200, "{browser_cam}");
    assert_eq!(browser_cam["ok"], true, "{browser_cam}");
    assert_eq!(
        media.commands.lock().unwrap().last().unwrap().2["camera_url"],
        "browser"
    );

    let (code, _, auto_cam) = send(
        &app,
        "POST",
        "/api/call/video",
        &cookie,
        r#"{"call_id":777,"action":"start","target":"video","mode":"auto"}"#,
    )
    .await;
    assert_eq!(code, 200, "{auto_cam}");
    assert_eq!(auto_cam["ok"], true, "{auto_cam}");
    assert_eq!(
        media.commands.lock().unwrap().last().unwrap().2["camera_url"],
        "test"
    );

    let (code, _, status_with_cam) = send(
        &app,
        "POST",
        "/api/call/media",
        &cookie,
        r#"{"call_id":777,"action":"status"}"#,
    )
    .await;
    assert_eq!(code, 200, "{status_with_cam}");
    assert_eq!(status_with_cam["standby_camera"], true, "{status_with_cam}");

    send(&app, "POST", "/api/call/end", &cookie, r#"{"call_id":777}"#).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn client_trace_audio_requires_auth_and_writes_calltrace_metrics() {
    let wire = CallIngressFake::default();
    let server = FakeZalo::spawn(
        Router::new()
            .route("/99101/", get(ctrl_poll))
            .route("/api/voicecall/{*path}", get(voice_signal))
            .with_state(wire.clone()),
    )
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": CALL_KEY,
            "device_id": "synthetic-device",
            "client": "pc",
            "poll_ctl_urls": [format!("http://{}/99101", server.addr)]
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
    );
    let cookie = login_ok(&app).await;
    until_call(|| wire.signals.load(Ordering::Relaxed) > 0).await;

    let payload = r#"{"kind":"audio","call_id":777,"audio_stage":"periodic","spk_buf_ms":80,"spk_underruns":1}"#;
    let (unauth_code, _, unauth_body) = send(&app, "POST", "/api/call/client_trace", "", payload).await;
    assert_eq!((unauth_code, unauth_body), (401, json!({"error": "chua_dang_nhap_app"})));

    let (ok_code, _, ok_body) = send(&app, "POST", "/api/call/client_trace", &cookie, payload).await;
    assert_eq!((ok_code, ok_body), (200, json!({"ok": true})));

    let trace_body = std::fs::read_to_string(root.0.join("calltrace/777.log")).unwrap();
    assert!(trace_body.contains("stage=client_audio"), "{trace_body}");
    assert!(trace_body.contains("audio_stage=periodic"), "{trace_body}");
    assert!(trace_body.contains("spk_buf_ms=80"), "{trace_body}");
    assert!(trace_body.contains("spk_underruns=1"), "{trace_body}");

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn audio_in_rejects_second_client_with_mic_in_use_and_allows_takeover() {
    #[derive(Default)]
    struct PcmFakeMedia {
        events: Mutex<Option<tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>>>,
    }
    impl crate::calls::MediaTransport for PcmFakeMedia {
        fn start(
            &self,
            _: u32,
            _: &crate::calls::RelayInfo,
            _: crate::calls::CallRole,
            _: crate::calls::MediaOptions,
            events: tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>,
        ) -> Result<(), crate::calls::MediaError> {
            *self.events.lock().unwrap() = Some(events);
            Ok(())
        }
        fn send_init(&self, _: u32) -> Result<(), crate::calls::MediaError> {
            self.events
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .send(crate::calls::MediaEvent::FirstPhonePacket)
                .unwrap();
            Ok(())
        }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), crate::calls::MediaError> {
            self.events.lock().unwrap().take();
            Ok(())
        }
        fn snapshot(&self, _: u32) -> Option<crate::calls::media::MediaState> {
            Some(crate::calls::media::MediaState::default())
        }
        fn send_pcm(&self, _: u32, _: &[u8]) -> Result<(), crate::calls::MediaError> { Ok(()) }
    }

    let wire = CallIngressFake::default();
    let server = FakeZalo::spawn(
        Router::new()
            .route("/99101/", get(ctrl_poll))
            .route("/api/voicecall/{*path}", get(voice_signal))
            .with_state(wire.clone()),
    )
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": CALL_KEY,
            "device_id": "synthetic-device",
            "client": "pc",
            "poll_ctl_urls": [format!("http://{}/99101", server.addr)]
        }))
        .unwrap(),
    )
    .unwrap();
    let media = Arc::new(PcmFakeMedia::default());
    let app = super::router_with_call_transport(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
        Some(media),
    );
    let cookie = login_ok(&app).await;
    until_call(|| wire.signals.load(Ordering::Relaxed) > 0).await;

    let (code, _, answered) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        r#"{"call_id":777,"mic_url":"off","speaker_url":"off","camera_url":"off"}"#,
    )
    .await;
    assert_eq!(code, 200, "{answered}");

    let post_pcm = |client: &str, takeover: bool| {
        let app = app.clone();
        let cookie = cookie.clone();
        let client = client.to_owned();
        async move {
            let mut builder = HttpRequest::builder()
                .method("POST")
                .uri("/api/call/audio/in/777")
                .header(header::COOKIE, cookie)
                .header("x-ralo-mic-client", client);
            if takeover {
                builder = builder.header("x-ralo-mic-takeover", "1");
            }
            let req = builder.body(Body::from(vec![1u8; 640])).unwrap();
            let resp = app.oneshot(req).await.unwrap();
            let status = resp.status().as_u16();
            let raw = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
            (status, serde_json::from_slice::<Value>(&raw).unwrap())
        }
    };

    let (code, body) = post_pcm("phone-1", false).await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["frames"], 1, "{body}");

    let (code, body) = post_pcm("pc-1", false).await;
    assert_eq!((code, body), (409, json!({"error": "mic_in_use"})));

    let (code, body) = post_pcm("pc-1", true).await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["frames"], 1, "{body}");

    let (code, body) = post_pcm("phone-1", false).await;
    assert_eq!((code, body), (409, json!({"error": "mic_in_use"})));

    let trace_body = std::fs::read_to_string(root.0.join("calltrace/777.log")).unwrap();
    assert!(trace_body.contains("mic_in_use"), "{trace_body}");

    send(&app, "POST", "/api/call/end", &cookie, r#"{"call_id":777}"#).await;
    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}

#[tokio::test]
async fn client_trace_late_final_updates_ended_call_media_summary() {
    #[derive(Default)]
    struct DiagnosticsFakeMedia {
        events: Mutex<Option<tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>>>,
    }
    impl crate::calls::MediaTransport for DiagnosticsFakeMedia {
        fn start(
            &self,
            _: u32,
            _: &crate::calls::RelayInfo,
            _: crate::calls::CallRole,
            _: crate::calls::MediaOptions,
            events: tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>,
        ) -> Result<(), crate::calls::MediaError> {
            *self.events.lock().unwrap() = Some(events);
            Ok(())
        }
        fn send_init(&self, _: u32) -> Result<(), crate::calls::MediaError> {
            self.events
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .send(crate::calls::MediaEvent::FirstPhonePacket)
                .unwrap();
            Ok(())
        }
        fn set_hold_media(&self, _: u32, _: bool) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn send_audio(&self, _: u32, _: &[u8]) -> Result<(), crate::calls::MediaError> { Ok(()) }
        fn stop(&self, _: u32) -> Result<(), crate::calls::MediaError> {
            self.events.lock().unwrap().take();
            Ok(())
        }
        fn diagnostics(&self, _: u32) -> Option<Value> {
            Some(json!({"rtp_rx": 18, "rtp_tx": 12}))
        }
    }

    let wire = CallIngressFake::default();
    let server = FakeZalo::spawn(
        Router::new()
            .route("/99101/", get(ctrl_poll))
            .route("/api/voicecall/{*path}", get(voice_signal))
            .with_state(wire.clone()),
    )
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": CALL_KEY,
            "device_id": "synthetic-device",
            "client": "pc",
            "poll_ctl_urls": [format!("http://{}/99101", server.addr)]
        }))
        .unwrap(),
    )
    .unwrap();
    let media = Arc::new(DiagnosticsFakeMedia::default());
    let app = super::router_with_call_transport(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(server.addr),
        Some(media),
    );
    let cookie = login_ok(&app).await;
    until_call(|| wire.signals.load(Ordering::Relaxed) > 0).await;

    let (code, _, answered) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        r#"{"call_id":777,"mic_url":"off","speaker_url":"off","camera_url":"off"}"#,
    )
    .await;
    assert_eq!(code, 200, "{answered}");

    let (end_code, _, end_body) = send(&app, "POST", "/api/call/end", &cookie, r#"{"call_id":777}"#).await;
    assert_eq!(end_code, 200, "{end_body}");

    let initial_log = std::fs::read_to_string(root.0.join("calltrace/777.log")).unwrap();
    let initial_summary = initial_log
        .lines()
        .rev()
        .find(|line| line.contains("stage=media_summary"))
        .unwrap();
    assert!(initial_summary.contains("rtp_rx=18"), "{initial_summary}");
    assert!(!initial_summary.contains("spk_underruns="), "{initial_summary}");

    let final_payload = r#"{"kind":"audio","call_id":777,"audio_stage":"final","spk_buf_ms":64,"spk_underruns":3,"spk_silence_ms":140}"#;
    let (ok_code, _, ok_body) = send(&app, "POST", "/api/call/client_trace", &cookie, final_payload).await;
    assert_eq!((ok_code, ok_body), (200, json!({"ok": true})));

    let updated_log = std::fs::read_to_string(root.0.join("calltrace/777.log")).unwrap();
    let updated_summary = updated_log
        .lines()
        .rev()
        .find(|line| line.contains("stage=media_summary"))
        .unwrap();
    assert!(updated_summary.contains("rtp_rx=18"), "{updated_summary}");
    assert!(updated_summary.contains("spk_buf_ms=64"), "{updated_summary}");
    assert!(updated_summary.contains("spk_underruns=3"), "{updated_summary}");
    assert!(updated_summary.contains("spk_silence_ms=140"), "{updated_summary}");

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
}
