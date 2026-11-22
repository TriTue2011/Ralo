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
    assert_eq!((code,trace),(200,json!({"ok":true,"enabled":true,"keep":3,"calls":[]})));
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
}
impl crate::calls::MediaTransport for RestFakeMedia {
    fn start(&self,_:u32,_:&crate::calls::RelayInfo,_:crate::calls::CallRole,options:crate::calls::MediaOptions,events:tokio::sync::mpsc::UnboundedSender<crate::calls::MediaEvent>)->Result<(),crate::calls::MediaError>{
        assert!(options.hold_media);assert!(!options.init_all_relays);*self.events.lock().unwrap()=Some(events);self.starts.fetch_add(1,Ordering::Relaxed);Ok(())
    }
    fn send_init(&self,_:u32)->Result<(),crate::calls::MediaError>{self.events.lock().unwrap().as_ref().unwrap().send(crate::calls::MediaEvent::FirstPhonePacket).unwrap();Ok(())}
    fn set_hold_media(&self,_:u32,_:bool)->Result<(),crate::calls::MediaError>{Ok(())}
    fn send_audio(&self,_:u32,audio:&[u8])->Result<(),crate::calls::MediaError>{*self.audio.lock().unwrap()=audio.to_vec();Ok(())}
    fn stop(&self,_:u32)->Result<(),crate::calls::MediaError>{self.events.lock().unwrap().take();Ok(())}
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
    let (_,_,upgrade)=send(&app,"POST","/api/call/upgrade_video",&cookie,r#"{"call_id":777,"camera_url":"test","width":800,"height":600,"fps":20,"bitrate_kbps":500}"#).await;assert_eq!(upgrade["ok"],true);
    assert_eq!(media.commands.lock().unwrap().last().unwrap().2["video"],json!({"width":800,"height":600,"fps":20,"bitrate_kbps":500}));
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
    for (auth,bytes,expected) in [(false,640,401),(true,640,200),(true,641,409),(true,64001,413)] {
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
    let (empty_code,_,empty)=send(&app,"GET",&snap_path,&cookie,"").await;assert_eq!(empty_code,409);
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
    assert_eq!(send(&app,"GET",&snap_path,&cookie,"").await.0,409);
    let ending_view=app.clone().oneshot(HttpRequest::builder().uri(&view_path).body(Body::empty()).unwrap()).await.unwrap();streams.push(ending_view.into_body().into_data_stream());
    let accepted=send(&app,"POST","/api/call/media",&cookie,json!({"call_id":id,"target":"accept_video"}).to_string()).await.2;assert_eq!(accepted["ok"],true);
    let upgraded=send(&app,"POST","/api/call/upgrade_video",&cookie,json!({"call_id":id,"camera_url":"off"}).to_string()).await.2;assert_eq!(upgraded["ok"],true);
    assert_eq!(signals.lock().unwrap().as_slice(),[json!({"uidTo":"synthetic-peer","callId":id,"status":2}),json!({"uidTo":"synthetic-peer","callId":id,"status":1})]);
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
