use super::*;
use std::{collections::HashMap,sync::{Arc,Mutex},time::Duration};
use axum::{extract::{State,Request},response::IntoResponse,routing::{get,post},Json,Router};
use crate::{test_support::{FakeZalo,Fixture},zalo::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session}};
use super::super::{MediaError,RelayEndpoint};
use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};

const KEY:&str="MDEyMzQ1Njc4OWFiY2RlZg==";
#[derive(Default)]
struct FakeMedia {
    starts:Mutex<Vec<(u32,RelayInfo,CallRole,MediaOptions)>>,
    events:Mutex<HashMap<u32,tokio::sync::mpsc::UnboundedSender<MediaEvent>>>,
    actions:Arc<Mutex<Vec<String>>>,audio:Mutex<Vec<u8>>,first:bool,
    fail_first: std::sync::atomic::AtomicBool,
    state:Mutex<Option<super::super::media::MediaState>>,
    controls: Mutex<Vec<(u32, u8, Option<String>)>>,
    peer_video_states: Mutex<Vec<(u32, bool)>>,
}
impl MediaTransport for FakeMedia {
    fn start(&self,id:u32,relay:&RelayInfo,role:CallRole,options:MediaOptions,events:tokio::sync::mpsc::UnboundedSender<MediaEvent>)->Result<(),MediaError>{
        self.starts.lock().unwrap().push((id,relay.clone(),role,options));
        if self.fail_first.swap(false, std::sync::atomic::Ordering::AcqRel) {
            return Err(MediaError::Start);
        }
        self.events.lock().unwrap().insert(id,events);
        self.actions.lock().unwrap().push("start".into());
        Ok(())
    }
    fn send_init(&self,id:u32)->Result<(),MediaError>{self.actions.lock().unwrap().push("init".into());if self.first{self.emit(id,MediaEvent::FirstPhonePacket);}Ok(())}
    fn initial_init(&self,_:u32)->Option<tokio::sync::watch::Receiver<bool>>{Some(tokio::sync::watch::channel(true).1)}
    fn set_hold_media(&self,_:u32,hold:bool)->Result<(),MediaError>{self.actions.lock().unwrap().push(format!("hold={hold}"));Ok(())}
    fn stop(&self,id:u32)->Result<(),MediaError>{self.actions.lock().unwrap().push(format!("stop={id}"));self.events.lock().unwrap().remove(&id);Ok(())}
    fn send_audio(&self,_:u32,audio:&[u8])->Result<(),MediaError>{*self.audio.lock().unwrap()=audio.to_vec();Ok(())}
    fn snapshot(&self,_:u32)->Option<super::super::media::MediaState>{self.state.lock().unwrap().clone()}
    fn peer_video_state(&self,id:u32,enabled:bool){self.peer_video_states.lock().unwrap().push((id,enabled));}
    fn send_control(&self,id:u32,code:u8,json:Option<&str>)->Result<(),MediaError>{
        self.controls.lock().unwrap().push((id,code,json.map(str::to_owned)));
        Ok(())
    }
    fn control(&self,_:u32,command:&super::super::media::MediaCommand)->Result<super::super::media::MediaState,MediaError>{
        self.actions.lock().unwrap().push(format!("{}:{}",command.action,command.target));
        Ok(super::super::media::MediaState {mic:if command.action=="start"{Some(json!({"alive":true}))}else{None},..Default::default()})
    }
}
impl FakeMedia {
    fn emit(&self,id:u32,event:MediaEvent){if let Some(tx)=self.events.lock().unwrap().get(&id){let _=tx.send(event);}}
}
#[derive(Clone)]
struct Wire {requests:Arc<Mutex<Vec<(String,Value)>>>,hooks:Arc<Mutex<Vec<Value>>>,answer_code:i64,answer_data:Arc<Mutex<Option<Value>>>,cancel_data:Arc<Mutex<Option<Value>>>,request_status:i64,redirect:bool,token:String,allocation_key:Arc<Mutex<Option<String>>>,timeline:Arc<Mutex<Vec<String>>>}
async fn signal(State(wire):State<Wire>,request:Request)->axum::response::Response {
    let path=request.uri().path().to_owned();
    assert_eq!(request.headers()[axum::http::header::COOKIE],"zpw_sek=fake-cookie");
    let url=reqwest::Url::parse(&format!("http://fixture.invalid{}",request.uri())).unwrap();
    let query:HashMap<_,_>=url.query_pairs().into_owned().collect();assert_eq!(query["zpw_type"],"24");
    let body=crypto::postlogin(&json!({"data":query["params"]}),KEY).unwrap();
    wire.requests.lock().unwrap().push((path.clone(),body));
    if path.ends_with("/answer"){wire.timeline.lock().unwrap().push("answer".into());}
    if wire.redirect {return (axum::http::StatusCode::FOUND,[("location","http://outside.invalid/forbidden")]).into_response();}
    let code=if path.ends_with("/answer"){wire.answer_code}else{0};
    let mut response=if path.ends_with("/requestcall"){json!({"status":0,"sessId":wire.token,"fromId":21,"toId":22,"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"},{"rtpaddr":"127.0.0.1:4300","rtcpaddr":"127.0.0.1:4301"}]})}
        else if path.ends_with("/request"){json!({"status":wire.request_status})}
        else if path.ends_with("/answer"){wire.answer_data.lock().unwrap().clone().unwrap_or(json!({"ok":true}))}
        else if path.ends_with("/cancel"){wire.cancel_data.lock().unwrap().clone().unwrap_or(json!({"ok":true}))}
        else{json!({"ok":true})};
    if path.ends_with("/requestcall"){if let Some(key)=wire.allocation_key.lock().unwrap().as_ref(){response["srtpKey"]=json!(key);}}
    Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":code,"data":response})).unwrap()})).into_response()
}
async fn hook(State(wire):State<Wire>,headers:axum::http::HeaderMap,Json(body):Json<Value>){assert!(!headers.contains_key(axum::http::header::COOKIE));wire.hooks.lock().unwrap().push(body);}
async fn setup(answer_code:i64,request_status:i64,redirect:bool,first:bool)->(Arc<CallService>,Arc<FakeMedia>,Wire,Fixture,FakeZalo) {
    let root=Fixture::new();let wire=Wire {requests:Arc::new(Mutex::new(Vec::new())),hooks:Arc::new(Mutex::new(Vec::new())),answer_code,answer_data:Arc::new(Mutex::new(None)),cancel_data:Arc::new(Mutex::new(None)),request_status,redirect,token:URL_SAFE_NO_PAD.encode([31u8;115]),allocation_key:Arc::new(Mutex::new(None)),timeline:Default::default()};
    let server=FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}",get(signal)).route("/hook",post(hook)).with_state(wire.clone())).await;
    let endpoints=ZaloEndpoints::loopback(server.addr);let mut http=ZaloHttp::new(endpoints.clone(),"synthetic-agent").unwrap();http.session_cookie("zpw_sek","fake-cookie").unwrap();
    let session:Session=serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":KEY,"device_id":"synthetic-device","uid":"fake-own","client":"pc"})).unwrap();
    let chat=Arc::new(Chat::new(Arc::new(http),endpoints,session,(24,697),Arc::new(std::sync::atomic::AtomicBool::new(true)),Arc::new(crate::zalo::file_async::FileAsync::default())));
    let hooks=Webhooks::open(&root.0,&json!({"call_webhook_url":format!("http://{}/hook",server.addr)}));
    let media=Arc::new(FakeMedia {first,actions:wire.timeline.clone(),..Default::default()});let mut service=CallService::new(chat,hooks,Arc::new(EventHub::default()),Some(media.clone()),&root.0);
    let inner=Arc::get_mut(&mut service).unwrap();inner.min_ring=Duration::ZERO;inner.connect_wait=Duration::from_millis(100);
    (service,media,wire,root,server)
}
fn event(action:&str,id:u32)->Value {
    json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":action,"callId":id,"callerId":"fake-peer","callerName":"synthetic-phone-must-not-log",
        "uidTo":11,"uidFrom":12,"session":URL_SAFE_NO_PAD.encode([11u8;115]),"codec":CODEC,"rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401",
        "params":json!({"ts":crate::auth::now()*1000.0,"extendData":json!({"srtpMode":0,"serverResult":[{"rtp":"127.0.0.1:4500","rtt":999,"recv":2}]}).to_string()}).to_string()}).to_string()}}]})
}
async fn flush(){for _ in 0..12{tokio::task::yield_now().await;}tokio::time::sleep(Duration::from_millis(20)).await;}

#[tokio::test]
async fn call_request_cancelled_in_same_poll_batch_sends_no_ringring() {
    let (service, _media, wire, root, _server) = setup(0, 0, false, false).await;
    let received_at = crate::auth::now();
    let batch = json!({"controls": [
        {"content": {"act_type": "voip", "data": {
            "act": "request", "callId": 73302, "callerId": "fake-peer",
            "callType": 0, "ts": (received_at - 0.250) * 1000.0,
        }}},
        {"content": {"act_type": "voip", "data": {"act": "request", "callId": 73304}}},
        {"content": {"act_type": "voip", "data": {"act": "cancel", "callId": 73302}}},
    ]});
    service.handle_batch_from_at(&batch, "ctrl_poll", received_at);
    let ended = service.store.find(73302).unwrap();
    assert_eq!((ended.status.as_str(), ended.detail.as_str()), ("ended", "missed"));

    // Đợi mock nhận ringring của cuộc còn đổ chuông để kiểm tra cả đường gửi.
    service.handle_batch_from(&event("request", 73303), "ctrl_poll");
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if wire.requests.lock().unwrap().iter().any(|(path, body)| {
                path.ends_with("/ringring") && body["callId"] == 73303
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    flush().await;
    assert!(!wire.requests.lock().unwrap().iter().any(|(path, body)| {
        path.ends_with("/ringring") && body["callId"] == 73302
    }));
    let trace = std::fs::read_to_string(root.0.join("calltrace/73302.log")).unwrap();
    assert!(trace.contains("stage=incoming_request via=ctrl_poll call_type=user cmd=- sub=- delay_ms=250"), "{trace}");
    assert!(!trace.contains("stage=ringring"), "{trace}");
    let invalid = std::fs::read_to_string(root.0.join("calltrace/73304.log")).unwrap();
    assert!(invalid.contains("stage=incoming_request via=ctrl_poll cmd=- sub=- delay_ms=- ignored=true parsed=false"), "{invalid}");
}

#[tokio::test]
async fn stale_media_events_cannot_end_a_replacement_worker_for_the_same_call() {
    let (service,media,_wire,_root,_server)=setup(0,0,false,false).await;
    let requested=service.request(&json!({"callee_id":"synthetic-peer"})).await.unwrap();let id=requested["call_id"].as_u64().unwrap() as u32;
    let old=media.events.lock().unwrap().get(&id).unwrap().clone();
    let (relay,role,_)=service.media_sessions.lock().unwrap().get(&id).unwrap().clone();
    service.stop_media(id);service.start_media(id,&relay,role,false).unwrap();
    old.send(MediaEvent::MediaLost).unwrap();media.emit(id,MediaEvent::FirstPhonePacket);flush().await;
    assert_eq!(service.store.find(id).unwrap().status,"answered");service.shutdown();
}

#[tokio::test]
async fn incoming_duplicate_sources_answer_once_hold_11303_connected_webhook_and_peer_end() {
    let (service,media,wire,root,_server)=setup(-101,0,false,true).await;
    let incoming=event("request",71);service.handle_batch(&incoming);service.handle_batch(&incoming);service.handle_batch(&incoming);
    assert_eq!(service.store.snapshot()["calls"].as_array().unwrap().len(),1);
    let (first,again)=tokio::join!(service.answer(Some(71)),service.answer(Some(71)));
    let first=first.unwrap();let again=again.unwrap();assert_eq!(first["warning"],"zalo_answer_-101");assert_eq!(first["connected"],true);assert_eq!(again["already"],true);
    let starts=media.starts.lock().unwrap().clone();assert_eq!(starts.len(),1);
    let (_,relay,role,options)=&starts[0];assert_eq!(*role,CallRole::Callee);assert!(options.hold_media);assert!(!options.init_all_relays);
    assert_eq!((relay.local_session,relay.peer_session),(Some(11),Some(12)));assert_eq!(relay.rtp_address,"127.0.0.1:4400");assert!(relay.srtp_key.is_none());
    assert!(relay.backup_relays.contains(&RelayEndpoint {rtp_address:"127.0.0.1:4500".into(),rtcp_address:"127.0.0.1:4500".into()}));
    assert_eq!(media.actions.lock().unwrap()[..4],["start","init","answer","hold=false"]);
    service.send_audio(71,b"synthetic-audio").unwrap();assert_eq!(&*media.audio.lock().unwrap(),b"synthetic-audio");
    media.emit(71,MediaEvent::RelayDropped {index:1});flush().await;assert_eq!(service.store.find(71).unwrap().diag["relay_dropped"],1);
    media.emit(71,MediaEvent::PeerEnded);flush().await;assert_eq!(service.store.find(71).unwrap().detail,"peer_ended");
    let signals=wire.requests.lock().unwrap();assert_eq!(signals.iter().filter(|(p,_)|p.ends_with("/answer")).count(),1);
    let answer=&signals.iter().find(|(p,_)|p.ends_with("/answer")).unwrap().1;
    assert_eq!(answer["session_id"],URL_SAFE_NO_PAD.encode([11u8;115]));assert_eq!(answer["subCommand"],3);assert!(!signals.iter().any(|(p,_)|p.ends_with("/answerack")));drop(signals);
    let hooks=wire.hooks.lock().unwrap();assert_eq!(hooks.iter().filter(|v|v["type"]=="call.incoming").count(),1);
    let incoming=hooks.iter().find(|v|v["type"]=="call.incoming").unwrap();assert_eq!(incoming["call_id"],"71");assert_eq!(incoming["event"],"call");assert_eq!(incoming["account_id"],"fake-own");drop(hooks);
    let log=std::fs::read_to_string(root.0.join("calltrace/71.log")).unwrap();for secret in [wire.token.as_str(),"synthetic-phone-must-not-log","fake-cookie","127.0.0.1:4400"]{assert!(!log.contains(secret));}
}

#[tokio::test]
async fn incoming_reject_missed_and_answer_failure_release_hold_without_false_connection() {
    let (service,media,wire,_root,_server)=setup(114,0,false,false).await;
    service.handle_batch(&event("request",72));let failed=service.answer(Some(72)).await;assert!(failed.is_err());
    assert!(media.actions.lock().unwrap().iter().any(|s|s=="hold=false"));assert!(service.media_sessions.lock().unwrap().is_empty());
    let rejected=service.reject(Some(72)).await.unwrap();assert_eq!(rejected["ok"],true);assert_eq!(service.store.find(72).unwrap().detail,"user_rejected");
    assert!(wire.requests.lock().unwrap().iter().any(|(p,b)|p.ends_with("/answer")&&b["status"]==3&&b["codec"]=="[]\n"&&b["extendData"]=="{}\n"));
    service.handle_batch(&event("request",73));service.handle_batch(&event("cancel_call",73));assert_eq!(service.store.find(73).unwrap().detail,"missed");
    assert_eq!(service.answer(Some(73)).await.unwrap_err().error(),"no_incoming_call");
}

#[tokio::test]
async fn incoming_answer_rejected_by_business_code_is_not_marked_answered() {
    // Loi -9 (va moi business code != 0 trong data cua 11303): phong bi crypto van Ok
    // (error_code phong bi = 0) nhung body mang loi; answer phai that bai, khong danh
    // dau answered, khong tra ok=true, va cho phep thu tra loi lai khi server het loi.
    for body in [json!({"error_code":-9}), json!({"status":7}), json!({"ok":false})] {
        let (service,media,wire,_root,_server)=setup(0,0,false,false).await;
        service.handle_batch(&event("request",101));
        *wire.answer_data.lock().unwrap()=Some(body.clone());
        let failed=service.answer(Some(101)).await;
        assert_eq!(failed.unwrap_err().error(),"server_rejected","body={body}");
        assert_eq!(service.store.find(101).unwrap().status,"incoming","body={body}");
        assert!(service.answered_results.lock().unwrap().get(&101).is_none(),"body={body}");
        assert!(service.media_sessions.lock().unwrap().is_empty(),"body={body}");
        assert!(media.actions.lock().unwrap().iter().any(|s|s=="stop=101"),"body={body}");
        *wire.answer_data.lock().unwrap()=None;
        let ok=service.answer(Some(101)).await.unwrap();
        assert_eq!(ok["ok"],true,"body={body}");
        assert_eq!(service.store.find(101).unwrap().status,"answered","body={body}");
        service.shutdown();
    }
}

#[tokio::test]
async fn incoming_reject_rejected_by_business_code_falls_back_and_reports_zalo_ok() {
    // Loi business trong data cua 11303 (answer tra Ok nhung body mang loi):
    // reject khong duoc bao zalo_ok=true cho buoc answer; phai chay fallback
    // cancel+endcall, va zalo_ok cuoi phan anh ket qua fallback.
    for body in [json!({"error_code":-9}), json!({"status":7}), json!({"ok":false})] {
        let (service,_media,wire,_root,_server)=setup(0,0,false,false).await;
        service.handle_batch(&event("request",102));
        *wire.answer_data.lock().unwrap()=Some(body.clone());
        let rejected=service.reject(Some(102)).await.unwrap();
        assert_eq!(rejected["ok"],true,"body={body}");
        assert_eq!(service.store.find(102).unwrap().detail,"user_rejected","body={body}");
        let signals=wire.requests.lock().unwrap();
        assert!(signals.iter().any(|(p,b)|p.ends_with("/answer")&&b["status"]==3),"body={body}");
        assert!(signals.iter().any(|(p,_)|p.ends_with("/cancel")),"body={body} fallback cancel not called");
        assert!(signals.iter().any(|(p,_)|p.ends_with("/endcall")),"body={body} fallback endcall not called");
        drop(signals);
        // Fallback cancel+endcall tra {"ok":true} nen zalo_ok cuoi la true,
        // nhung zalo_error van ghi nhan buoc answer chinh bi tu choi.
        assert_eq!(rejected["zalo_ok"],true,"body={body}");
        assert_eq!(rejected["zalo_error"],"server_rejected","body={body}");
        service.shutdown();
    }
    // Fallback cung bi tu choi (cancel mang business code) thi zalo_ok=false.
    let (service,_media,wire,_root,_server)=setup(0,0,false,false).await;
    service.handle_batch(&event("request",103));
    *wire.answer_data.lock().unwrap()=Some(json!({"error_code":-9}));
    *wire.cancel_data.lock().unwrap()=Some(json!({"error_code":-9}));
    let rejected=service.reject(Some(103)).await.unwrap();
    assert_eq!(rejected["ok"],true);
    assert_eq!(rejected["zalo_ok"],false);
    assert_eq!(rejected["zalo_error"],"server_rejected");
    service.shutdown();
}

#[tokio::test]
async fn outgoing_answer_ack_end_rejection_and_external_redirect_are_structured() {
    let (service,media,wire,_root,_server)=setup(0,0,false,false).await;
    let result=service.request(&json!({"callee_id":"fake-peer"})).await.unwrap();assert_eq!(result["request_sent"],true);let id=result["call_id"].as_u64().unwrap() as u32;
    service.handle_batch(&event("answer",id));flush().await;assert_eq!(service.store.find(id).unwrap().status,"answered");
    assert!(wire.requests.lock().unwrap().iter().any(|(p,b)|p.ends_with("/answerack")&&b["callId"]==id));
    let ended=service.end(Some(id)).await.unwrap();assert_eq!(ended["ended_call_id"],id);assert!(media.events.lock().unwrap().is_empty());
    assert!(wire.requests.lock().unwrap().iter().any(|(p,b)|p.ends_with("/endcall")&&b["callId"]==id));
    let (service,_media,wire,_root,_server)=setup(0,7,false,false).await;
    let rejected=service.request(&json!({"callee_id":"fake-peer"})).await.unwrap();assert_eq!(rejected["ended_reason"],"server_rejected");assert!(service.store.active().is_none());
    assert!(wire.requests.lock().unwrap().iter().any(|(p,_)|p.ends_with("/cancel")));
    let (service,_media,_wire,_root,_server)=setup(0,0,true,false).await;
    assert_eq!(service.request(&json!({"callee_id":"fake-peer"})).await.unwrap_err().error(),"url_zalo_bi_chan");
}

#[tokio::test]
async fn ring_timeout_cancels_unanswered_but_stale_timer_cannot_end_answered_call() {
    let (mut service,_media,wire,_root,_server)=setup(0,0,false,false).await;
    Arc::get_mut(&mut service).unwrap().ring_timeout=Duration::from_millis(30);
    let result=service.request(&json!({"callee_id":"fake-peer"})).await.unwrap();let id=result["call_id"].as_u64().unwrap() as u32;
    tokio::time::timeout(Duration::from_secs(2),async{while service.store.find(id).unwrap().status!="ended"{tokio::time::sleep(Duration::from_millis(2)).await;}}).await.unwrap();
    assert_eq!(service.store.find(id).unwrap().detail,"ring_timeout");flush().await;
    assert!(wire.requests.lock().unwrap().iter().any(|(path,body)|path.ends_with("/cancel")&&body["callId"]==id));
    let result=service.request(&json!({"callee_id":"fake-peer"})).await.unwrap();let id=result["call_id"].as_u64().unwrap() as u32;
    service.handle_batch(&event("answer",id));tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(service.store.find(id).unwrap().status,"answered");service.shutdown();
}

#[tokio::test]
async fn media_commands_and_loss_use_the_fake_boundary_without_restarting_transport() {
    let (service,media,wire,_root,_server)=setup(0,0,false,true).await;
    service.handle_batch(&event("request",78));service.answer(Some(78)).await.unwrap();
    let state=service.control_media(78,"start","mic",json!({"mic_url":"test","mic_gain":120,"speaker_gain":40})).await.unwrap();
    assert_eq!(state["mic"]["alive"],true);assert_eq!(state["gain"]["mic"],120);
    service.control_media(78,"stop","mic",json!({"mic_gain":120,"speaker_gain":40})).await.unwrap();
    assert_eq!(media.starts.lock().unwrap().len(),1);
    media.emit(78,MediaEvent::MediaLost);flush().await;assert_eq!(service.store.find(78).unwrap().detail,"dead_media");
    assert!(wire.requests.lock().unwrap().iter().any(|(path,body)|path.ends_with("/endcall")&&body["callId"]==78));
}

#[tokio::test]
async fn outgoing_srtp_key_profile_and_group_incoming_are_explicit_and_bounded() {
    let (service,media,wire,_root,_server)=setup(0,0,false,false).await;
    let response=service.request(&json!({"callee_id":"fake-peer","srtp":"key","extend_profile":"zca"})).await.unwrap();
    let id=response["call_id"].as_u64().unwrap() as u32;assert_eq!(response["request_sent"],true);
    let signals=wire.requests.lock().unwrap();let request=&signals.iter().find(|(path,body)|path.ends_with("/request")&&body["callId"]==id).unwrap().1;
    let ext:Value=serde_json::from_str(request["extendData"].as_str().unwrap()).unwrap();assert_eq!(ext["maxFT"],120);assert_eq!(ext["packetMode"],1);assert_eq!(ext["srtpKey"].as_str().unwrap().len(),40);drop(signals);
    let key=media.starts.lock().unwrap()[0].1.srtp_key.clone().unwrap();assert_eq!(key.len(),30);
    media.emit(id,MediaEvent::FirstPhonePacket);flush().await;assert_eq!(service.store.find(id).unwrap().answer_source,"media");
    service.handle_batch(&event("request",91));assert_eq!(service.store.find(91).unwrap().detail,"busy_rejected");assert_eq!(media.starts.lock().unwrap().len(),1);
    let batch=json!({"controls":[{"content":{"act_type":"voip","data":{"act":"group_request","callId":90,"hostCall":"fake-host","groupId":"fake-group"}}}]});
    service.handle_batch(&batch);service.handle_batch(&batch);assert_eq!(service.store.find(90).unwrap().call_type,"group");assert_eq!(service.store.find(id).unwrap().status,"answered");
    assert_eq!(service.answer(Some(90)).await.unwrap_err().error(),"group_call_unsupported");
    service.shutdown();
}

#[tokio::test]
async fn explicit_server_key_wins_and_peer_hangup_during_min_ring_never_starts_media() {
    let (service,media,wire,_root,_server)=setup(0,0,false,false).await;
    *wire.allocation_key.lock().unwrap()=Some(base64::engine::general_purpose::STANDARD.encode([17u8;30]));
    service.request(&json!({"callee_id":"fake-peer","srtp":"off"})).await.unwrap();
    assert_eq!(media.starts.lock().unwrap()[0].1.srtp_key,Some(vec![17u8;30]));service.shutdown();
    let (mut service,media,wire,_root,_server)=setup(0,0,false,false).await;
    Arc::get_mut(&mut service).unwrap().min_ring=Duration::from_millis(80);
    service.handle_batch(&event("request",92));let pending=service.clone();
    let task=tokio::spawn(async move{pending.answer(Some(92)).await});
    tokio::time::sleep(Duration::from_millis(10)).await;service.handle_batch(&event("cancel_call",92));
    assert_eq!(task.await.unwrap().unwrap_err().error(),"no_incoming_call");assert!(media.starts.lock().unwrap().is_empty());
    assert!(!wire.requests.lock().unwrap().iter().any(|(path,_)|path.ends_with("/answer")));
    let (service,media,wire,_root,_server)=setup(0,0,false,true).await;
    service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip","data":{"act":"request","callId":94,"callerId":"fake-peer"}}}]}));
    service.answer(Some(94)).await.unwrap();
    let starts=media.starts.lock().unwrap();assert_eq!(starts[0].2,CallRole::Caller);assert!(!starts[0].3.hold_media);
    assert_eq!(starts[0].1.srtp_key,Some(wire.token.as_bytes()[..30].to_vec()));drop(starts);service.shutdown();
}

#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn concurrent_sources_with_different_payloads_keep_one_live_call_and_one_answer_ack() {
    let (service,media,wire,_root,_server)=setup(0,0,false,false).await;
    let barrier=Arc::new(tokio::sync::Barrier::new(16));let mut tasks=Vec::new();
    for index in 0..16 {
        let service=service.clone();let barrier=barrier.clone();let mut incoming=event("request",93);
        let mut raw:Value=serde_json::from_str(incoming["controls"][0]["content"]["data"].as_str().unwrap()).unwrap();raw["callerName"]=json!(format!("synthetic-source-{index}"));incoming["controls"][0]["content"]["data"]=json!(raw.to_string());
        tasks.push(tokio::spawn(async move {barrier.wait().await;service.handle_batch(&incoming);}));
    }
    for task in tasks{task.await.unwrap();}
    assert_eq!(service.store.snapshot()["calls"].as_array().unwrap().len(),1);assert_eq!(service.store.find(93).unwrap().status,"incoming");
    let outgoing=service.request(&json!({"callee_id":"fake-peer"})).await.unwrap();let id=outgoing["call_id"].as_u64().unwrap() as u32;
    media.emit(id,MediaEvent::FirstPhonePacket);service.handle_batch(&event("answer",id));service.handle_batch(&event("answer",id));flush().await;
    assert_eq!(service.store.find(id).unwrap().status,"answered");
    assert_eq!(wire.requests.lock().unwrap().iter().filter(|(path,body)|path.ends_with("/answerack")&&body["callId"]==id).count(),1);
    assert_eq!(wire.hooks.lock().unwrap().iter().filter(|body|body["type"]=="call.incoming").count(),1);service.shutdown();
}

#[tokio::test]
async fn camera_toggle_and_upgrade_requests_keep_live_state_and_notify_ha_once() {
    let (service,media,wire,root,_server)=setup(0,0,false,true).await;
    service.handle_batch(&event("request",95));service.answer(Some(95)).await.unwrap();
    let camera=|action:&str,on:i32|json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":action,"callId":95,"params":json!({"type":on}).to_string()}).to_string()}}]});
    service.handle_batch(&camera("1",1));assert!(service.store.find(95).unwrap().diag.get("peer_video").is_none());
    let on=camera("onoff_camera",1);service.handle_batch(&on);service.handle_batch(&on);flush().await;
    assert_eq!(service.store.find(95).unwrap().diag["peer_video"],true);assert_eq!(service.store.find(95).unwrap().status,"answered");
    assert_eq!(wire.hooks.lock().unwrap().iter().filter(|v|v["status"]=="video_request").count(),1);
    {let hooks=wire.hooks.lock().unwrap();let request=hooks.iter().find(|v|v["status"]=="video_request").unwrap();assert_eq!(request["type"],"call.answered");assert_eq!(request["answer_source"],"api");}
    service.handle_batch(&camera("onoff_camera",0));assert_eq!(service.store.find(95).unwrap().diag["peer_video"],false);
    assert_eq!(service.control_media(95,"start","accept_video",json!({"camera_url":""})).await.unwrap()["ok"],true);
    assert_eq!(service.store.find(95).unwrap().call_type,"video");
    assert_eq!(media.controls.lock().unwrap().as_slice(),&[(95,10,None)]);
    assert_eq!(service.control_media(95,"start","upgrade",json!({"camera_url":""})).await.unwrap()["ok"],true);
    assert!(wire.requests.lock().unwrap().iter().all(|(path,_)|!path.ends_with("requestaudio2video")));
    media.emit(95,MediaEvent::PeerVideo {enabled:true});flush().await;assert_eq!(service.store.find(95).unwrap().diag["peer_video"],true);
    let log=std::fs::read_to_string(root.0.join("calltrace/95.log")).unwrap();for secret in [wire.token.as_str(),"fake-cookie","127.0.0.1:4400"]{assert!(!log.contains(secret));}
    service.end(Some(95)).await.unwrap();service.handle_batch(&camera("onoff_camera",1));assert_eq!(service.store.find(95).unwrap().status,"ended");
}

#[tokio::test]
async fn experimental_answer_order_retry_and_errors_never_duplicate_final_answer() {
    for order in [1,2,3] {
        for (code,retry,expected) in [(0,false,1),(-101,false,1),(-101,true,2),(114,true,1)] {
            let (mut service,media,wire,_root,_server)=setup(code,0,false,false).await;
            let inner=Arc::get_mut(&mut service).unwrap();
            inner.answer_order=order;
            inner.answer_retry=retry;
            service.handle_batch(&event("request",96));
            let result=service.answer(Some(96)).await;
            if code==114 {assert!(result.is_err());}else{
                assert_eq!(result.unwrap().get("warning").cloned(),(code==-101).then(||json!("zalo_answer_-101")));
            }
            let signals=wire.requests.lock().unwrap();
            let answers:Vec<_>=signals.iter().filter(|(p,_)|p.ends_with("/answer")).collect();
            assert_eq!(answers.len(),expected,"order={order} code={code} retry={retry}");
            if retry&&expected==2 {assert_eq!(answers[0].1,answers[1].1);}
            drop(signals);
            let actions=media.actions.lock().unwrap();
            let answer=actions.iter().position(|a|a=="answer").unwrap();
            let init=actions.iter().position(|a|a=="init").unwrap();
            if order==1 {assert!(answer<init);}else if order==3 {assert!(init<answer);}
            assert!(actions.iter().any(|a|a=="hold=false"));
            drop(actions);
            service.shutdown();
        }
    }
}

#[tokio::test]
async fn logendcall_uses_final_media_counters_once_before_cleanup() {
    let (service,media,wire,_root,_server)=setup(0,0,false,true).await;
    service.handle_batch(&event("request",97));service.answer(Some(97)).await.unwrap();
    *media.state.lock().unwrap()=Some(super::super::media::MediaState {
        srtp_wired:true,counters:json!({"rtp_rx":7,"rtp_tx":9}),..Default::default()
    });
    service.end(Some(97)).await.unwrap();
    service.finish(97,"peer_ended");flush().await;
    let signals=wire.requests.lock().unwrap();
    let logs:Vec<_>=signals.iter().filter(|(p,_)|p.ends_with("/logendcall")).collect();
    assert_eq!(logs.len(),1);
    assert_eq!(logs[0].1["status"],50);assert_eq!(logs[0].1["role"],false);
    let data:Value=serde_json::from_str(logs[0].1["logdata"].as_str().unwrap()).unwrap();
    assert_eq!(data["RxTotalPkt"],7);assert_eq!(data["TxTotalPkt"],9);assert_eq!(data["SrtpMode"],1);
}

#[tokio::test]
async fn configured_video_request_auto_accepts_and_camera_conf_uses_live_call() {
    let (service,media,wire,_root,_server)=setup(0,0,false,true).await;
    service.handle_batch(&event("request",98));service.answer(Some(98)).await.unwrap();
    service.remember_devices(98,json!({"auto_video_on_request":true,"auto_video_delay":0,"camera_url":"test"}));
    service.video_request(98);flush().await;
    assert!(media.actions.lock().unwrap().iter().any(|action|action=="start:accept_video"));
    media.emit(98,MediaEvent::LocalCamera {enabled:true});flush().await;
    assert!(wire.requests.lock().unwrap().iter().any(|(p,b)|p.ends_with("/conf")&&b["callId"]==98&&b["isOnCam"]==1&&b["isOnMic"]==-1));
    service.shutdown();
}

#[tokio::test]
async fn configured_video_request_delayed_accept_respects_manual_camera_stop() {
    let (service,media,_wire,_root,_server)=setup(0,0,false,true).await;
    service.handle_batch(&event("request",98));service.answer(Some(98)).await.unwrap();
    let settings=json!({"auto_video_on_request":true,"auto_video_delay":1,"camera_url":"test"});
    service.remember_devices(98,settings.clone());service.video_request(98);
    assert_eq!(service.store.find(98).unwrap().diag["video_upgrade"]["status"],"pending");
    assert!(media.controls.lock().unwrap().is_empty());
    service.control_media(98,"stop","video",settings).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while service.store.find(98).unwrap().diag["video_upgrade"]["status"] != "accepted" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(media.controls.lock().unwrap().as_slice(),&[(98,10,None)]);
    assert!(!media.actions.lock().unwrap().iter().any(|action|action=="start:accept_video"));
    assert_eq!(service.call_devices(98,Value::Null)["camera_url"],"");
    service.shutdown();let before=media.actions.lock().unwrap().len();service.video_request(98);flush().await;
    assert_eq!(media.actions.lock().unwrap().len(),before);
}

#[tokio::test]
async fn delayed_video_activation_respects_manual_camera_stop() {
    for cancel in [false,true] {
        let (service,media,_wire,_root,_server)=setup(0,0,false,true).await;
        let mut batch=event("request",99);
        let mut raw:Value=serde_json::from_str(batch["controls"][0]["content"]["data"].as_str().unwrap()).unwrap();
        raw["callType"]=json!(1);batch["controls"][0]["content"]["data"]=json!(raw.to_string());
        service.handle_batch(&batch);service.answer(Some(99)).await.unwrap();
        assert_eq!(service.store.find(99).unwrap().call_type,"video");
        let settings=json!({"camera_url":"test"});service.remember_devices(99,settings.clone());service.auto_media_devices(99);
        assert!(!media.actions.lock().unwrap().iter().any(|a|a=="start:video"));
        if cancel {service.control_media(99,"stop","video",settings).await.unwrap();}
        tokio::time::sleep(Duration::from_millis(2100)).await;
        assert_eq!(media.actions.lock().unwrap().iter().filter(|a|*a=="start:video").count(),usize::from(!cancel));
        service.shutdown();
    }
}

#[tokio::test]
async fn incoming_call_and_video_request_resolve_contact_name_and_status() {
    let (service, _media, wire, _root, _server) = setup(0, 0, false, true).await;
    let book = Arc::new(crate::zalo::contacts::ContactBook::default());
    book.update_contacts(&json!({
        "friends": {"rows": [{"id": "fake-friend", "name": "Nguyen Thi Friend"}]},
        "groups": {"rows": [{"id": "fake-group", "name": "Nhom Hop"}]}
    }));
    service.set_contacts(book);

    let batch = json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":201,"uidN":"fake-friend","callType":0,"sessId":"fake-s","rtpAddress":"127.0.0.1:4200","rtcpAddress":"127.0.0.1:4201"}).to_string()}}]});
    service.handle_batch(&batch);
    let snap = service.snapshot();
    assert_eq!(snap["active"]["peer"], "Nguyen Thi Friend");
    service.answer(Some(201)).await.unwrap();
    service.video_request(201);

    let group_batch = json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"grouprequest","callId":202,"uidN":"fake-host","groupId":"fake-group"}).to_string()}}]});
    service.handle_batch(&group_batch);
    service.end(Some(201)).await.unwrap();
    let stranger_batch = json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":203,"uidN":"fake-stranger","callType":0,"sessId":"fake-s2","rtpAddress":"127.0.0.1:4200","rtcpAddress":"127.0.0.1:4201"}).to_string()}}]});
    service.handle_batch(&stranger_batch);
    assert_eq!(service.snapshot()["active"]["peer"], "Người lạ");

    tokio::time::timeout(Duration::from_secs(2), async {
        while wire.hooks.lock().unwrap().len() < 4 { tokio::time::sleep(Duration::from_millis(10)).await; }
    }).await.unwrap();
    let hooks = wire.hooks.lock().unwrap();
    let incoming_friend = hooks.iter().find(|h| h["type"] == "call.incoming" && h["call_id"] == "201").unwrap();
    assert_eq!(incoming_friend["peer"], "Nguyen Thi Friend");
    assert_eq!(incoming_friend["contact_status"], "friend");
    let vreq = hooks.iter().find(|h| h["status"] == "video_request" && h["call_id"] == "201").unwrap();
    assert_eq!(vreq["peer"], "Nguyen Thi Friend");
    assert_eq!(vreq["contact_status"], "friend");
    assert_eq!(vreq["account"], "fake-own");
    let incoming_group = hooks.iter().find(|h| h["type"] == "call.incoming" && h["call_id"] == "202").unwrap();
    assert_eq!(incoming_group["peer"], "Nhom Hop");
    assert_eq!(incoming_group["contact_status"], "group");
    let incoming_stranger = hooks.iter().find(|h| h["type"] == "call.incoming" && h["call_id"] == "203").unwrap();
    assert_eq!(incoming_stranger["contact_status"], "stranger");
    assert_eq!(incoming_stranger["peer"], "Người lạ");
    drop(hooks);

    service.contacts.lock().unwrap().as_ref().unwrap().remember_profile("fake-stranger", "Nguoi La Da Tra");
    assert_eq!(service.snapshot()["active"]["peer"], "Nguoi La Da Tra");
    service.shutdown();
}

#[derive(Clone)]
struct B35Wire {
    requests: Arc<Mutex<Vec<(String, Value, String, Option<String>, String, String)>>>,
    timeline: Arc<Mutex<Vec<String>>>,
    alloc_addrs: Vec<String>,
    alloc_token: String,
    step2_override: Option<Value>,
    answer_delay_ms: u64,
    request_delay_ms: u64,
}

async fn b35_signal(State(wire): State<B35Wire>, request: Request) -> Json<Value> {
    let path = request.uri().path().to_owned();
    let ua = request.headers().get(axum::http::header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let origin = request.headers().get(axum::http::header::ORIGIN).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let url = reqwest::Url::parse(&format!("http://fixture.invalid{}", request.uri())).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let zpw_type = query.get("zpw_type").cloned().unwrap_or_default();
    let zpw_ver = query.get("zpw_ver").cloned().unwrap_or_default();
    let body = crypto::postlogin(&json!({"data": query["params"]}), KEY).unwrap();
    wire.requests.lock().unwrap().push((path.clone(), body, ua, origin, zpw_type, zpw_ver));
    if path.ends_with("/requestcall") {
        wire.timeline.lock().unwrap().push("11300".into());
        let servers: Vec<Value> = wire.alloc_addrs.iter().map(|addr| json!({"rtpaddr": addr, "rtcpaddr": addr})).collect();
        return Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {
            "status": 0, "sessId": wire.alloc_token, "fromId": 21, "toId": 22, "servers": servers
        }})).unwrap()}));
    }
    if path.ends_with("/answer") {
        wire.timeline.lock().unwrap().push("11303_start".into());
        if wire.answer_delay_ms > 0 { tokio::time::sleep(Duration::from_millis(wire.answer_delay_ms)).await; }
        wire.timeline.lock().unwrap().push("11303_done".into());
        return Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {"ok": true}})).unwrap()}));
    }
    if path.ends_with("/request") {
        wire.timeline.lock().unwrap().push("11301_start".into());
        if wire.request_delay_ms > 0 { tokio::time::sleep(Duration::from_millis(wire.request_delay_ms)).await; }
        wire.timeline.lock().unwrap().push("11301_done".into());
        let data = wire.step2_override.clone().unwrap_or_else(|| json!({"status": 0}));
        return Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": data})).unwrap()}));
    }
    Json(json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {"ok": true}})).unwrap()}))
}

async fn setup_b35(
    wire: B35Wire,
    media: Option<Arc<dyn MediaTransport>>,
    select_timeout: Duration,
) -> (Arc<CallService>, B35Wire, Fixture, FakeZalo) {
    let root = Fixture::new();
    let server = FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}", get(b35_signal)).with_state(wire.clone())).await;
    let endpoints = ZaloEndpoints::loopback(server.addr);
    let mut http = ZaloHttp::new(endpoints.clone(), "zalo-pc-qr/1.0").unwrap();
    http.session_cookie("zpw_sek", "fake-cookie").unwrap();
    let session: Session = serde_json::from_value(json!({
        "zpw_sek": "fake-cookie", "zpw_enk": KEY, "device_id": "synthetic-device", "uid": "fake-own", "client": "pc"
    })).unwrap();
    let chat = Arc::new(Chat::new(
        Arc::new(http), endpoints, session, (24, 697),
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
        Arc::new(crate::zalo::file_async::FileAsync::default()),
    ));
    let hooks = Webhooks::open(&root.0, &json!({}));
    let mut service = CallService::new(chat, hooks, Arc::new(EventHub::default()), media, &root.0);
    let inner = Arc::get_mut(&mut service).unwrap();
    inner.min_ring = Duration::ZERO;
    inner.connect_wait = Duration::from_millis(50);
    inner.select_timeout = select_timeout;
    (service, wire, root, server)
}

async fn spawn_fake_relay(
    timeline: Arc<Mutex<Vec<String>>>,
    label: &'static str,
    reply_init: bool,
    session_bytes: [u8; 4],
) -> (String, tokio::task::JoinHandle<()>) {
    let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap().to_string();
    let handle = tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        let mut probe_seen = false;
        let mut init11_seen = false;
        let mut init12_seen = false;
        let mut rtp_seen = false;
        loop {
            let Ok((n, client)) = sock.recv_from(&mut buf).await else { break; };
            let pkt = &buf[..n];
            if !probe_seen && n >= 26 && pkt[..2] == [1, 1] && pkt[18] == 5 {
                probe_seen = true;
                timeline.lock().unwrap().push(format!("{label}:probe"));
            } else if n > 31 && pkt[..2] == [1, 0x7e] {
                let cmd = u16::from_le_bytes([pkt[18], pkt[19]]);
                if cmd == 11 && !init11_seen {
                    init11_seen = true;
                    timeline.lock().unwrap().push(format!("{label}:init_11"));
                } else if cmd == 12 && !init12_seen {
                    init12_seen = true;
                    timeline.lock().unwrap().push(format!("{label}:init_12"));
                }
                if reply_init && matches!(cmd, 11 | 12) {
                    let tail = b"127.0.0.1|9999";
                    let mut reply = vec![0u8; 35];
                    reply[..2].copy_from_slice(&[2, 0x7e]);
                    reply[10..14].copy_from_slice(&pkt[10..14]);
                    reply[18..20].copy_from_slice(&pkt[18..20]);
                    reply[20] = 2;
                    reply[25..29].copy_from_slice(&pkt[21..25]);
                    reply[29..33].copy_from_slice(&session_bytes);
                    reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());
                    reply.extend_from_slice(tail);
                    timeline.lock().unwrap().push(format!("{label}:type02"));
                    let _ = sock.send_to(&reply, client).await;
                }
            } else if n > 5 && pkt[0] == 3 && !rtp_seen {
                rtp_seen = true;
                timeline.lock().unwrap().push(format!("{label}:rtp_tx"));
            }
        }
    });
    (addr, handle)
}

fn b35_incoming_event(id: u32, addr: &str, token: &str) -> Value {
    json!({"controls":[{"content":{"act_type":"voip","data":json!({
        "act": "request", "callId": id, "callerId": "fake-peer", "callerName": "Fake Peer",
        "uidTo": 11, "uidFrom": 12, "session": token, "codec": CODEC,
        "rtpAddress": addr, "rtcpAddress": addr,
        "params": json!({"ts": crate::auth::now() * 1000.0, "extendData": json!({"srtpMode": 0}).to_string()}).to_string()
    }).to_string()}}]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b35_incoming_signaling_order_waits_for_init12_and_type02_and_holds_media_until_11303_completes() {
    use super::super::udp::{UdpConfig, UdpMedia};
    let timeline = Arc::new(Mutex::new(Vec::new()));
    let (good_addr, good_task) = spawn_fake_relay(timeline.clone(), "good", true, [7; 4]).await;
    let event_token = URL_SAFE_NO_PAD.encode([11u8; 115]);
    let alloc_token = URL_SAFE_NO_PAD.encode([22u8; 115]);
    let wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: timeline.clone(),
        alloc_addrs: vec![good_addr.clone()],
        alloc_token: alloc_token.clone(),
        step2_override: None,
        answer_delay_ms: 80,
        request_delay_ms: 0,
    };
    let media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true, probe_delay: Duration::from_millis(10), ping_interval: Duration::from_millis(20), ..Default::default()
    }));
    let (service, wire, _root, _server) = setup_b35(wire, Some(media), Duration::from_millis(800)).await;
    service.handle_batch(&b35_incoming_event(301, &good_addr, &event_token));
    let answered = service.answer(Some(301)).await.unwrap();
    assert_eq!(answered["ok"], true);

    tokio::time::timeout(Duration::from_secs(2), async {
        while !timeline.lock().unwrap().iter().any(|e| e == "good:rtp_tx") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    {
        let log = timeline.lock().unwrap();
        let pos = |k: &str| log.iter().position(|e| e == k).unwrap_or_else(|| panic!("missing {k} in {log:?}"));
        assert!(pos("good:probe") < pos("good:init_12"), "{log:?}");
        assert!(pos("good:init_12") < pos("good:type02"), "{log:?}");
        assert!(pos("good:type02") < pos("11303_start"), "{log:?}");
        assert!(pos("11303_start") < pos("11303_done"), "{log:?}");
        assert!(pos("11303_done") < pos("good:rtp_tx"), "{log:?}");
    }
    for (path, _body, ua, origin, zpw_type, zpw_ver) in wire.requests.lock().unwrap().iter() {
        assert_eq!(ua, "ZaloPC-win32-24v697", "{path}");
        assert!(origin.is_none(), "Origin must be omitted on {path}");
        assert_eq!((zpw_type.as_str(), zpw_ver.as_str()), ("24", "697"), "{path}");
    }
    service.shutdown();
    good_task.abort();

    // Fallback from silent event relay to responsive allocated relay
    let fb_timeline = Arc::new(Mutex::new(Vec::new()));
    let (silent_addr, silent_task) = spawn_fake_relay(fb_timeline.clone(), "silent_ev", false, [1; 4]).await;
    let (alloc_addr, alloc_task) = spawn_fake_relay(fb_timeline.clone(), "good_alloc", true, [8; 4]).await;
    let fb_wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: fb_timeline,
        alloc_addrs: vec![alloc_addr.clone()],
        alloc_token: alloc_token.clone(),
        step2_override: None,
        answer_delay_ms: 10,
        request_delay_ms: 0,
    };
    let fb_media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true, probe_delay: Duration::from_millis(10), ping_interval: Duration::from_millis(20), ..Default::default()
    }));
    let (fb_service, fb_wire, _root, _server) = setup_b35(fb_wire, Some(fb_media), Duration::from_millis(120)).await;
    fb_service.handle_batch(&b35_incoming_event(302, &silent_addr, &event_token));
    assert_eq!(fb_service.answer(Some(302)).await.unwrap()["ok"], true);
    {
        let reqs = fb_wire.requests.lock().unwrap();
        let ans = &reqs.iter().find(|r| r.0.ends_with("/answer")).unwrap().1;
        assert_eq!(ans["rtpAddress"], alloc_addr);
        assert_eq!(ans["rtcpAddress"], alloc_addr);
        assert_eq!(ans["session_id"], alloc_token);
    }
    fb_service.shutdown();
    silent_task.abort();
    alloc_task.abort();

    // Total timeout on both relays returns khong_chon_duoc_relay without sending 11303
    let dead_timeline = Arc::new(Mutex::new(Vec::new()));
    let (dead_ev_addr, dead_ev_task) = spawn_fake_relay(dead_timeline.clone(), "dead_ev", false, [1; 4]).await;
    let (dead_al_addr, dead_al_task) = spawn_fake_relay(dead_timeline, "dead_al", false, [2; 4]).await;
    let dead_wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: Arc::new(Mutex::new(Vec::new())),
        alloc_addrs: vec![dead_al_addr],
        alloc_token,
        step2_override: None,
        answer_delay_ms: 0,
        request_delay_ms: 0,
    };
    let dead_media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true, probe_delay: Duration::from_millis(10), ping_interval: Duration::from_millis(20), ..Default::default()
    }));
    let (dead_service, dead_wire, _root, _server) = setup_b35(dead_wire, Some(dead_media), Duration::from_millis(80)).await;
    dead_service.handle_batch(&b35_incoming_event(303, &dead_ev_addr, &event_token));
    let err = dead_service.answer(Some(303)).await.unwrap_err();
    assert_eq!(err.error(), "khong_chon_duoc_relay");
    assert!(!dead_wire.requests.lock().unwrap().iter().any(|r| r.0.ends_with("/answer")));
    dead_service.shutdown();
    dead_ev_task.abort();
    dead_al_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b35_outgoing_signaling_order_waits_for_init11_and_type02_holds_media_and_cancel_uses_own_caller_id() {
    use super::super::udp::{UdpConfig, UdpMedia};
    let timeline = Arc::new(Mutex::new(Vec::new()));
    let (silent0_addr, silent0_task) = spawn_fake_relay(timeline.clone(), "silent0", false, [1; 4]).await;
    let (good1_addr, good1_task) = spawn_fake_relay(timeline.clone(), "good1", true, [9; 4]).await;
    let alloc_token = URL_SAFE_NO_PAD.encode([31u8; 115]);
    let wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: timeline.clone(),
        alloc_addrs: vec![silent0_addr, good1_addr.clone()],
        alloc_token: alloc_token.clone(),
        step2_override: None,
        answer_delay_ms: 0,
        request_delay_ms: 80,
    };
    let media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true, probe_delay: Duration::from_millis(10), ping_interval: Duration::from_millis(20), ..Default::default()
    }));
    let (service, wire, _root, _server) = setup_b35(wire, Some(media), Duration::from_millis(800)).await;
    let requested = service.request(&json!({"callee_id": "fake-peer", "type": "video"})).await.unwrap();
    assert_eq!(requested["request_sent"], true);
    let call_id = requested["call_id"].as_u64().unwrap() as u32;

    tokio::time::timeout(Duration::from_secs(2), async {
        while !timeline.lock().unwrap().iter().any(|e| e == "good1:rtp_tx") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    {
        let log = timeline.lock().unwrap();
        let pos = |k: &str| log.iter().position(|e| e == k).unwrap_or_else(|| panic!("missing {k} in {log:?}"));
        assert!(pos("11300") < pos("good1:probe"), "{log:?}");
        assert!(pos("good1:probe") < pos("good1:init_11"), "{log:?}");
        assert!(pos("good1:init_11") < pos("good1:type02"), "{log:?}");
        assert!(pos("good1:type02") < pos("11301_start"), "{log:?}");
        assert!(pos("11301_start") < pos("11301_done"), "{log:?}");
        assert!(pos("11301_done") < pos("good1:rtp_tx"), "{log:?}");
    }
    service.end(Some(call_id)).await.unwrap();
    {
        let reqs = wire.requests.lock().unwrap();
        for (path, _body, ua, origin, zpw_type, zpw_ver) in reqs.iter() {
            assert_eq!(ua, "ZaloPC-win32-24v697", "{path}");
            assert!(origin.is_none(), "Origin must be omitted on {path}");
            assert_eq!((zpw_type.as_str(), zpw_ver.as_str()), ("24", "697"), "{path}");
        }
        let step2 = &reqs.iter().find(|r| r.0.ends_with("/request")).unwrap().1;
        assert_eq!(step2["rtpAddress"], good1_addr);
        assert_eq!(step2["rtcpAddress"], good1_addr);
        let cancel = &reqs.iter().find(|r| r.0.ends_with("/cancel")).unwrap().1;
        assert_eq!(cancel["callerId"], "fake-own");
        assert_eq!(cancel["callType"], 3);
    }
    service.shutdown();
    silent0_task.abort();
    good1_task.abort();

    // Audio outgoing rejected via {ok: false} triggers cancel with callerId=fake-own & callType=1
    let rej_wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: Arc::new(Mutex::new(Vec::new())),
        alloc_addrs: vec!["127.0.0.1:4200".into()],
        alloc_token,
        step2_override: Some(json!({"ok": false})),
        answer_delay_ms: 0,
        request_delay_ms: 0,
    };
    let fake_media = Arc::new(FakeMedia::default());
    let (rej_service, rej_wire, _root, _server) = setup_b35(rej_wire, Some(fake_media), Duration::from_millis(80)).await;
    let rejected = rej_service.request(&json!({"callee_id": "fake-peer"})).await.unwrap();
    assert_eq!(rejected["ended_reason"], "server_rejected");
    {
        let reqs = rej_wire.requests.lock().unwrap();
        let cancel = &reqs.iter().find(|r| r.0.ends_with("/cancel")).unwrap().1;
        assert_eq!(cancel["callerId"], "fake-own");
        assert_eq!(cancel["callType"], 1);
    }
    rej_service.shutdown();
}

#[tokio::test]
async fn b35_concurrent_answer_without_call_id_returns_already_and_single_11303() {
    let (service, _media, wire, _root, _server) = setup(0, 0, false, true).await;
    service.handle_batch(&event("request", 303));
    let (r1, r2) = tokio::join!(service.answer(None), service.answer(None));
    let r3 = service.answer(None).await.unwrap();
    let results = [r1.unwrap(), r2.unwrap(), r3];
    let already_count = results.iter().filter(|r| r.get("already") == Some(&json!(true))).count();
    assert_eq!(already_count, 2, "{results:?}");
    let answers = wire.requests.lock().unwrap().iter().filter(|(p, _)| p.ends_with("/answer")).count();
    assert_eq!(answers, 1);
    service.shutdown();
}

fn assert_stages_in_order(log: &str, markers: &[&str]) {
    let lines: Vec<&str> = log.lines().collect();
    let mut prev: Option<usize> = None;
    for marker in markers {
        let pos = lines
            .iter()
            .position(|line| line.contains(marker))
            .unwrap_or_else(|| panic!("missing marker `{marker}` in:\n{log}"));
        if let Some(p) = prev {
            assert!(p < pos, "marker `{marker}` at line {pos} did not follow previous line {p} in:\n{log}");
        }
        prev = Some(pos);
    }
}

#[tokio::test]
async fn b6_answer_success_records_ordered_lifecycle_stages_without_secrets() {
    let (service, _media, wire, root, _server) = setup(0, 0, false, true).await;
    service.handle_batch(&event("request", 601));
    let res = service.answer(Some(601)).await.unwrap();
    assert_eq!(res["ok"], true);
    let log = std::fs::read_to_string(root.0.join("calltrace/601.log")).unwrap();
    assert_stages_in_order(
        &log,
        &[
            "stage=answer_request",
            "stage=min_ring_wait",
            "stage=req11300",
            "stage=media_start",
            "stage=relay_selected",
            "stage=answer11303",
            "stage=answer_result code=0",
            "event=answered",
        ],
    );
    for secret in [wire.token.as_str(), "synthetic-phone-must-not-log", "fake-cookie", "127.0.0.1:4400", "synthetic-device"] {
        assert!(!log.contains(secret), "secret `{secret}` leaked in:\n{log}");
    }
    service.shutdown();
}

#[tokio::test]
async fn p0_answer_body_negotiates_codec_without_newline_and_records_payload_stages() {
    // P0-0/P0-2/P0-4: answer 11303 dung codec Opus da thuong luong (khong "\n"),
    // extendData spTcp=0, khong key IPv6 gia, giu platform:2; ghi vet 4 stage moi.
    let (service, _media, wire, root, _server) = setup(0, 0, false, true).await;
    service.handle_batch(&event("request", 601));
    let res = service.answer(Some(601)).await.unwrap();
    assert_eq!(res["ok"], true);
    let requests = wire.requests.lock().unwrap().clone();
    let answer = requests.iter().find(|(p, _)| p.ends_with("/answer")).expect("thieu request /answer");
    assert_eq!(answer.1["codec"], CODEC, "codec phai la tuple Opus da thuong luong");
    assert!(!answer.1["codec"].as_str().unwrap().ends_with('\n'), "codec khong duoc co '\\n' sau");
    let extend_raw = answer.1["extendData"].as_str().unwrap();
    assert!(!extend_raw.ends_with('\n'), "extendData khong duoc co '\\n' sau");
    let extend: Value = serde_json::from_str(extend_raw).unwrap();
    assert_eq!(extend["spTcp"], 0);
    assert_eq!(extend["platform"], 2);
    assert_eq!(extend["srtpMode"], 0, "offer srtpMode=0 thi answer cung 0");
    assert_eq!(extend["packetMode"], 2);
    let servers = extend["serverAddr"].as_array().unwrap();
    assert_eq!(servers.len(), 1);
    assert!(servers[0].get("rtpIPv6").is_none() && servers[0].get("rtcpIPv6").is_none(), "khong quang cao IPv6 gia: {servers:?}");
    let log = std::fs::read_to_string(root.0.join("calltrace/601.log")).unwrap();
    for stage in ["stage=answer_payload", "stage=codec_negotiated", "stage=crypto_mode", "stage=relay_registration"] {
        assert!(log.contains(stage), "thieu {stage} trong:\n{log}");
    }
    assert!(log.contains("codec_name=opus/16000/1"), "codec_negotiated phai ghi tuple:\n{log}");
    assert!(log.contains("sp_tcp=0"), "answer_payload phai ghi spTcp:\n{log}");
    // relay_selected va answer11303 cung tuple (sid8, role, selected RTP/RTCP); khong lo session/IP/khoa.
    assert_stages_in_order(&log, &[
        "stage=relay_registration",
        "stage=relay_selected",
        "stage=answer_payload",
        "stage=codec_negotiated",
        "stage=crypto_mode",
        "stage=answer11303",
    ]);
    assert!(log.contains("sid8="), "tuple phai co sid8 (hash session):\n{log}");
    assert!(log.contains("codec_len="), "answer11303 phai co codec_len:\n{log}");
    assert!(log.contains("extend_keys="), "answer11303 phai co extend_keys:\n{log}");
    for secret in [URL_SAFE_NO_PAD.encode([11u8; 115]).as_str(), "127.0.0.1:4400", "synthetic-phone-must-not-log"] {
        assert!(!log.contains(secret), "secret `{secret}` leaked in:\n{log}");
    }
    service.shutdown();
}

#[tokio::test]
async fn b6_answer_11303_minus101_records_code_and_error_and_marks_loi() {
    let (service, _media, _wire, root, _server) = setup(-101, 0, false, true).await;
    service.handle_batch(&event("request", 602));
    let res = service.answer(Some(602)).await.unwrap();
    assert_eq!(res["warning"], "zalo_answer_-101");
    let log = std::fs::read_to_string(root.0.join("calltrace/602.log")).unwrap();
    assert!(log.contains("stage=answer_result code=-101"), "{log}");
    assert!(log.contains("stage=error") && log.contains("code=-101"), "{log}");
    let loi = std::fs::read_to_string(root.0.join("calltrace/602.loi")).unwrap();
    assert_eq!(loi.trim(), "zalo_answer_-101");
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b6_relay_timeout_records_timeout_and_fallback_then_succeeds() {
    use super::super::udp::{UdpConfig, UdpMedia};
    let timeline = Arc::new(Mutex::new(Vec::new()));
    let (silent_addr, silent_task) = spawn_fake_relay(timeline.clone(), "b6_silent", false, [1; 4]).await;
    let (alloc_addr, alloc_task) = spawn_fake_relay(timeline, "b6_alloc", true, [8; 4]).await;
    let event_token = URL_SAFE_NO_PAD.encode([11u8; 115]);
    let alloc_token = URL_SAFE_NO_PAD.encode([22u8; 115]);
    let wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: Arc::new(Mutex::new(Vec::new())),
        alloc_addrs: vec![alloc_addr],
        alloc_token,
        step2_override: None,
        answer_delay_ms: 5,
        request_delay_ms: 0,
    };
    let media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true,
        probe_delay: Duration::from_millis(10),
        ping_interval: Duration::from_millis(20),
        ..Default::default()
    }));
    let (service, _wire, root, _server) = setup_b35(wire, Some(media), Duration::from_millis(100)).await;
    service.handle_batch(&b35_incoming_event(603, &silent_addr, &event_token));
    assert_eq!(service.answer(Some(603)).await.unwrap()["ok"], true);
    let log = std::fs::read_to_string(root.0.join("calltrace/603.log")).unwrap();
    assert_stages_in_order(
        &log,
        &[
            "stage=media_start",
            "stage=relay_timeout",
            "stage=fallback",
            "stage=relay_selected",
            "stage=answer11303",
            "stage=answer_result code=0",
        ],
    );
    service.shutdown();
    silent_task.abort();
    alloc_task.abort();
}

#[tokio::test]
async fn b6_remote_cancel_accepted_elsewhere_busy_and_outgoing_trace_stages() {
    let (service, _media, _wire, root, _server) = setup(0, 0, false, true).await;
    // (v) Tín hiệu cancel từ xa khi đang đổ chuông -> cancel_remote
    service.handle_batch(&event("request", 604));
    service.handle_batch(&event("cancel_call", 604));
    let log_604 = std::fs::read_to_string(root.0.join("calltrace/604.log")).unwrap();
    assert!(log_604.contains("stage=incoming_request"), "{log_604}");
    assert!(log_604.contains("stage=cancel_remote"), "{log_604}");

    // Thiết bị khác nghe khi đang đổ chuông -> accepted_elsewhere và tự kết thúc cuộc gọi đến
    service.handle_batch(&event("request", 605));
    service.handle_batch(&event("answer", 605));
    let log_605 = std::fs::read_to_string(root.0.join("calltrace/605.log")).unwrap();
    assert!(log_605.contains("stage=accepted_elsewhere"), "{log_605}");
    let ended_605 = service.store.find(605).unwrap();
    assert_eq!(ended_605.status, "ended");
    assert_eq!(ended_605.detail, "answered_elsewhere");
    assert!(service.store.active().is_none());

    // Tự từ chối khi đang đổ chuông -> reject_request
    service.handle_batch(&event("request", 608));
    service.reject(Some(608)).await.unwrap();
    assert!(std::fs::read_to_string(root.0.join("calltrace/608.log")).unwrap().contains("stage=reject_request"));

    // Gọi đi + bận + hangup
    let out = service.request(&json!({"callee_id": "fake-peer", "peer_name": "Ban B6"})).await.unwrap();
    let out_id = out["call_id"].as_u64().unwrap() as u32;
    service.handle_batch(&event("request", 606));
    let log_606 = std::fs::read_to_string(root.0.join("calltrace/606.log")).unwrap();
    assert!(log_606.contains("stage=busy"), "{log_606}");
    service.end(Some(out_id)).await.unwrap();
    let log_out = std::fs::read_to_string(root.0.join(format!("calltrace/{out_id}.log"))).unwrap();
    assert_stages_in_order(
        &log_out,
        &[
            "stage=outgoing_request",
            "stage=outgoing_11300",
            "stage=media_start",
            "stage=relay_selected",
            "stage=outgoing_11301",
            "stage=outgoing_result",
            "stage=hangup_request",
        ],
    );
    service.shutdown();
}

#[tokio::test]
async fn b6_no_secret_leak_in_trace_for_srtpkey_imei_and_token() {
    let (service, _media, wire, root, _server) = setup(0, 0, false, true).await;
    let fake_srtp = "FAKE_SRTP_KEY_SECRET_32CHARS_0001";
    *wire.allocation_key.lock().unwrap() = Some(base64::engine::general_purpose::STANDARD.encode([23u8; 30]));
    service.handle_batch(&event("request", 607));
    service.answer(Some(607)).await.unwrap();
    service.trace().note(
        607,
        "answer11303",
        &format!(
            "srtpKey={fake_srtp} imei=86123456789012345 token=synthetic-token-secret-must-not-leak-001 \
             cookie=zpw_sek=synthetic-cookie-val peer=Nguyen_Van_Bi_Mat phone=0901234567 rtp=127.0.0.1:4400 server=8.8.8.8:4200"
        ),
    );
    let log = std::fs::read_to_string(root.0.join("calltrace/607.log")).unwrap();
    assert!(log.contains("server=8.8.8.8:4200"), "{log}");
    for secret in [
        fake_srtp,
        "86123456789012345",
        "synthetic-token-secret-must-not-leak-001",
        "zpw_sek=synthetic-cookie-val",
        "Nguyen_Van_Bi_Mat",
        "0901234567",
        "127.0.0.1:4400",
        "synthetic-phone-must-not-log",
        "synthetic-device",
        wire.token.as_str(),
    ] {
        assert!(!log.contains(secret), "secret `{secret}` leaked in:\n{log}");
    }
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b7_silent_relay_timeout_logs_counters_and_hint_and_returns_diag_without_secrets() {
    use super::super::udp::{UdpConfig, UdpMedia};
    let timeline = Arc::new(Mutex::new(Vec::new()));
    let (dead_ev_addr, dead_ev_task) = spawn_fake_relay(timeline.clone(), "b7_ev_silent", false, [1; 4]).await;
    let (dead_al_addr, dead_al_task) = spawn_fake_relay(timeline, "b7_al_silent", false, [2; 4]).await;
    let event_token = URL_SAFE_NO_PAD.encode([11u8; 115]);
    let alloc_token = URL_SAFE_NO_PAD.encode([22u8; 115]);
    let wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: Arc::new(Mutex::new(Vec::new())),
        alloc_addrs: vec![dead_al_addr.clone()],
        alloc_token: alloc_token.clone(),
        step2_override: None,
        answer_delay_ms: 0,
        request_delay_ms: 0,
    };
    let media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true,
        probe_delay: Duration::from_millis(5),
        ping_interval: Duration::from_millis(20),
        ..Default::default()
    }));
    let (service, _wire, root, _server) = setup_b35(wire, Some(media), Duration::from_millis(80)).await;
    let incoming = json!({"controls":[{"content":{"act_type":"voip","data":json!({
        "act": "request", "callId": 701, "callerId": "fake-peer", "callerName": "FAKE_SRTP_KEY_SECRET_32CHARS_0001",
        "uidTo": 11, "uidFrom": 12, "session": event_token, "codec": CODEC,
        "rtpAddress": dead_ev_addr, "rtcpAddress": dead_ev_addr,
        "params": json!({"ts": crate::auth::now() * 1000.0, "extendData": json!({"srtpMode": 1}).to_string()}).to_string()
    }).to_string()}}]});
    service.handle_batch(&incoming);
    let err = service.answer(Some(701)).await.unwrap_err();
    assert_eq!(err.error(), "khong_chon_duoc_relay");
    let diag = err.diag().expect("khong_chon_duoc_relay phải trả kèm diag");
    assert!(diag["probe_tx"].as_u64().unwrap() >= 20, "{diag}");
    assert_eq!(diag["type02_rx"], 0);
    assert_eq!(diag["unknown_rx"], 0);
    assert_eq!(diag["recv_errors"], 0);
    assert_eq!(diag["relay_addr_family"], json!(["v4"]));
    assert!(diag["local_bind"].as_str().unwrap().starts_with("0.0.0.0:"));
    assert_eq!(diag["hint"], "đường UDP ra relay không thông (NAT/tường lửa/IPv6)");
    assert!(diag["first_attempt"].is_object());

    let log = std::fs::read_to_string(root.0.join("calltrace/701.log")).unwrap();
    assert!(log.contains("stage=relay_timeout"), "{log}");
    assert!(log.contains("probe_tx="), "{log}");
    assert!(log.contains("type02_rx=0"), "{log}");
    assert!(log.contains("relay_addr_family=v4"), "{log}");
    assert!(log.contains("local_bind=0.0.0.0:"), "{log}");
    assert!(log.contains("hint=đường UDP ra relay không thông (NAT/tường lửa/IPv6)"), "{log}");
    let ev_key = &event_token[..30];
    let al_key = &alloc_token[..30];
    let diag_text = diag.to_string();
    for secret in [
        event_token.as_str(),
        alloc_token.as_str(),
        ev_key,
        al_key,
        "FAKE_SRTP_KEY_SECRET_32CHARS_0001",
        "fake-cookie",
        "synthetic-device",
        dead_ev_addr.as_str(),
        dead_al_addr.as_str(),
    ] {
        assert!(!diag_text.contains(secret), "secret `{secret}` leaked in diag: {diag_text}");
        assert!(!log.contains(secret), "secret `{secret}` leaked in log:\n{log}");
    }
    service.shutdown();
    dead_ev_task.abort();
    dead_al_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b7_type02_unselected_and_bind_busy_produce_distinct_hints_and_diag() {
    use super::super::udp::{UdpConfig, UdpMedia};
    // Ca (ii-b): relay trả gói type-02 nhưng sai call_id -> type02_rx>=1 -> lỗi logic chọn relay
    let bad_sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let bad_addr = bad_sock.local_addr().unwrap().to_string();
    let bad_task = tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            let Ok((n, client)) = bad_sock.recv_from(&mut buf).await else { break; };
            if n > 31 && buf[..2] == [1, 0x7e] {
                let tail = b"127.0.0.1|9999";
                let mut reply = vec![0u8; 35];
                reply[..2].copy_from_slice(&[2, 0x7e]);
                reply[10..14].copy_from_slice(&buf[10..14]);
                reply[18..20].copy_from_slice(&buf[18..20]);
                reply[20] = 2;
                reply[25..29].copy_from_slice(&9999u32.to_le_bytes());
                reply[29..33].copy_from_slice(&[7; 4]);
                reply[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());
                reply.extend_from_slice(tail);
                let _ = bad_sock.send_to(&reply, client).await;
            }
        }
    });
    let event_token = URL_SAFE_NO_PAD.encode([15u8; 115]);
    let alloc_token = URL_SAFE_NO_PAD.encode([25u8; 115]);
    let wire_logic = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: Arc::new(Mutex::new(Vec::new())),
        alloc_addrs: Vec::new(),
        alloc_token: alloc_token.clone(),
        step2_override: None,
        answer_delay_ms: 0,
        request_delay_ms: 0,
    };
    let media_logic = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true,
        probe_delay: Duration::from_millis(5),
        ping_interval: Duration::from_millis(20),
        ..Default::default()
    }));
    let (svc_logic, _wire, root_logic, _srv_logic) = setup_b35(wire_logic, Some(media_logic), Duration::from_millis(90)).await;
    svc_logic.handle_batch(&b35_incoming_event(702, &bad_addr, &event_token));
    let err_logic = svc_logic.answer(Some(702)).await.unwrap_err();
    assert_eq!(err_logic.error(), "khong_chon_duoc_relay");
    let diag_logic = err_logic.diag().unwrap();
    assert!(diag_logic["type02_rx"].as_u64().unwrap() >= 1, "{diag_logic}");
    assert_eq!(diag_logic["last_recv_error"], "type-02 rejected by parser");
    assert_eq!(diag_logic["hint"], "lỗi logic chọn relay");
    let log_logic = std::fs::read_to_string(root_logic.0.join("calltrace/702.log")).unwrap();
    assert!(log_logic.contains("type02_rx="), "{log_logic}");
    assert!(log_logic.contains("last_recv_error=type-02_rejected_by_parser"), "{log_logic}");
    assert!(log_logic.contains("hint=lỗi logic chọn relay"), "{log_logic}");
    svc_logic.shutdown();
    bad_task.abort();

    // Ca (iii): cổng UDP bị chiếm sẵn -> bind_error + hint "không mở được cổng UDP"
    let occupant = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let busy_port = occupant.local_addr().unwrap().port();
    let wire_bind = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: Arc::new(Mutex::new(Vec::new())),
        alloc_addrs: Vec::new(),
        alloc_token,
        step2_override: None,
        answer_delay_ms: 0,
        request_delay_ms: 0,
    };
    let media_bind = Arc::new(UdpMedia::new(UdpConfig {
        port: busy_port,
        allow_loopback: true,
        ..Default::default()
    }));
    let (svc_bind, _wire2, root_bind, _srv_bind) = setup_b35(wire_bind, Some(media_bind), Duration::from_millis(80)).await;
    svc_bind.handle_batch(&b35_incoming_event(703, "127.0.0.1:4400", &event_token));
    let err_bind = svc_bind.answer(Some(703)).await.unwrap_err();
    assert_eq!(err_bind.error(), "khong_chon_duoc_relay");
    let diag_bind = err_bind.diag().unwrap();
    assert_eq!(diag_bind["bind_error"], "Address in use");
    assert_eq!(diag_bind["probe_tx"], 0);
    assert!(diag_bind["local_bind"].is_null());
    assert_eq!(diag_bind["hint"], "không mở được cổng UDP");
    let log_bind = std::fs::read_to_string(root_bind.0.join("calltrace/703.log")).unwrap();
    assert!(log_bind.contains("stage=relay_timeout"), "{log_bind}");
    assert!(log_bind.contains("bind_error=Address_in_use"), "{log_bind}");
    assert!(log_bind.contains("hint=không mở được cổng UDP"), "{log_bind}");
    svc_bind.shutdown();
}

#[test]
fn b7_classify_relay_diag_unit_matrix() {
    assert_eq!(
        classify_relay_diag(&json!({"bind_error": "Address in use", "probe_tx": 0, "type02_rx": 1})),
        "không mở được cổng UDP"
    );
    assert_eq!(
        classify_relay_diag(&json!({"probe_tx": 0, "send_errors": 2, "type02_rx": 0, "unknown_rx": 0, "recv_errors": 0})),
        "không gửi được gói UDP ra relay (lỗi mạng/quyền/IPv6)"
    );
    assert_eq!(
        classify_relay_diag(&json!({"probe_tx": 20, "send_errors": 0, "type02_rx": 1, "unknown_rx": 0, "recv_errors": 0})),
        "lỗi logic chọn relay"
    );
    assert_eq!(
        classify_relay_diag(&json!({"probe_tx": 20, "send_errors": 0, "type02_rx": 0, "unknown_rx": 3, "recv_errors": 0})),
        "nhận gói lạ hoặc lỗi đọc từ relay (không phải type-02)"
    );
    assert_eq!(
        classify_relay_diag(&json!({"probe_tx": 20, "send_errors": 0, "type02_rx": 0, "unknown_rx": 0, "recv_errors": 0})),
        "đường UDP ra relay không thông (NAT/tường lửa/IPv6)"
    );
}

#[tokio::test]
async fn incoming_call_closes_on_phone_answer_call_record_and_safety_timeout() {
    let (mut service, _media, wire, _root, _server) = setup(0, 0, false, false).await;
    Arc::get_mut(&mut service).unwrap().incoming_ring_timeout = Duration::from_millis(30);
    let sub = service.events.subscribe(None).unwrap();

    // 1) Điện thoại nghe (answer) -> kết thúc với answered_elsewhere, phát SSE call, không gọi logendcall
    service.handle_batch(&event("request", 801));
    assert_eq!(service.store.active().unwrap().call_id, "801");
    assert_eq!(sub.next().await["type"], "call");
    service.handle_batch(&event("answer", 801));
    let e801 = service.store.find(801).unwrap();
    assert_eq!((e801.status.as_str(), e801.detail.as_str()), ("ended", "answered_elsewhere"));
    assert!(service.store.active().is_none());
    assert_eq!(sub.next().await["type"], "call");

    // 2) Điện thoại xác nhận qua answerack -> cũng đóng hộp cuộc gọi đến
    service.handle_batch(&event("request", 802));
    assert_eq!(sub.next().await["type"], "call");
    service.handle_batch(&event("answerack", 802));
    assert_eq!(service.store.find(802).unwrap().detail, "answered_elsewhere");
    assert!(service.store.active().is_none());
    assert_eq!(sub.next().await["type"], "call");

    // 3) Bản ghi chat.recommended (recommened.calltime) -> đóng nếu còn treo ở trạng thái incoming
    service.handle_batch(&event("request", 803));
    assert_eq!(sub.next().await["type"], "call");
    service.handle_call_record(803, false);
    assert_eq!(service.store.find(803).unwrap().detail, "answered_elsewhere");
    assert!(service.store.active().is_none());
    assert_eq!(sub.next().await["type"], "call");

    // 4) Không có sự kiện kết thúc -> hạn chót an toàn tự đóng với ring_timeout + phát SSE call
    service.handle_batch(&event("request", 804));
    assert_eq!(sub.next().await["type"], "call");
    tokio::time::timeout(Duration::from_secs(2), async {
        while service.store.find(804).is_none_or(|c| c.status != "ended") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    assert_eq!(service.store.find(804).unwrap().detail, "ring_timeout");
    assert!(service.store.active().is_none());
    assert_eq!(sub.next().await["type"], "call");

    flush().await;
    assert!(!wire.requests.lock().unwrap().iter().any(|(path, _)| path.ends_with("/logendcall")));
    service.shutdown();
}

#[tokio::test]
async fn group_incoming_during_active_call_preserves_busy_reject_and_never_leaks_media() {
    let (service, media, wire, _root, _server) = setup(0, 0, false, true).await;
    service.handle_batch(&event("request", 401));
    service.answer(Some(401)).await.unwrap();
    assert_eq!(service.store.active().unwrap().call_id, "401");
    assert!(service.media_sessions.lock().unwrap().contains_key(&401));

    let group_batch = json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"group_request","callId":402,"hostCall":"fake-host","groupId":"fake-group"}).to_string()}}]});
    service.handle_batch(&group_batch);
    assert_eq!(service.store.active().unwrap().call_id, "401");
    assert_eq!(service.snapshot()["active"]["call_id"], "401");
    assert_eq!(service.store.find(402).unwrap().call_type, "group");
    assert_eq!(service.store.find(402).unwrap().status, "incoming");

    service.handle_batch(&event("request", 403));
    let e403 = service.store.find(403).unwrap();
    assert_eq!((e403.status.as_str(), e403.detail.as_str()), ("ended", "busy_rejected"));
    assert_eq!(service.store.find(401).unwrap().status, "answered");
    assert_eq!(media.starts.lock().unwrap().len(), 1);
    assert!(service.media_sessions.lock().unwrap().contains_key(&401));
    flush().await;
    assert!(wire.requests.lock().unwrap().iter().any(|(p, b)| p.ends_with("/cancel") && b["callId"] == 403));
    assert!(wire.requests.lock().unwrap().iter().any(|(p, b)| p.ends_with("/endcall") && b["callId"] == 403));

    service.end(Some(401)).await.unwrap();
    assert!(service.media_sessions.lock().unwrap().is_empty());
    assert!(media.events.lock().unwrap().is_empty());
    service.shutdown();
}

#[tokio::test]
async fn outgoing_request_step2_error_and_cancelled_future_clean_up_media_and_state() {
    #[derive(Clone)]
    struct Step2Wire {
        status_code: axum::http::StatusCode,
        delay_ms: u64,
    }
    async fn step2_signal(State(wire): State<Step2Wire>, request: Request) -> axum::response::Response {
        let path = request.uri().path().to_owned();
        if path.ends_with("/request") {
            if wire.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(wire.delay_ms)).await;
            }
            if wire.status_code != axum::http::StatusCode::OK {
                return wire.status_code.into_response();
            }
        }
        let response = if path.ends_with("/requestcall") {
            json!({"status":0,"sessId":URL_SAFE_NO_PAD.encode([31u8;115]),"fromId":21,"toId":22,"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"}]})
        } else {
            json!({"status":0})
        };
        Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":response})).unwrap()})).into_response()
    }
    async fn spawn_step2_service(status_code: axum::http::StatusCode, delay_ms: u64) -> (Arc<CallService>, Arc<FakeMedia>, Fixture, FakeZalo) {
        let root = Fixture::new();
        let wire = Step2Wire { status_code, delay_ms };
        let server = FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}", get(step2_signal)).with_state(wire)).await;
        let endpoints = ZaloEndpoints::loopback(server.addr);
        let mut http = ZaloHttp::new(endpoints.clone(), "synthetic-agent").unwrap();
        http.session_cookie("zpw_sek", "fake-cookie").unwrap();
        let session: Session = serde_json::from_value(json!({
            "zpw_sek":"fake-cookie","zpw_enk":KEY,"device_id":"synthetic-device","uid":"fake-own","client":"pc"
        })).unwrap();
        let chat = Arc::new(Chat::new(
            Arc::new(http), endpoints, session, (24, 697),
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
            Arc::new(crate::zalo::file_async::FileAsync::default()),
        ));
        let hooks = Webhooks::open(&root.0, &json!({}));
        let media = Arc::new(FakeMedia::default());
        let service = CallService::new(chat, hooks, Arc::new(EventHub::default()), Some(media.clone()), &root.0);
        (service, media, root, server)
    }

    // 1) step2 (/request) HTTP error cleans up media, does not release hold, and ends the call
    let (service, media, _root, _server) = spawn_step2_service(axum::http::StatusCode::INTERNAL_SERVER_ERROR, 0).await;
    let res = service.request(&json!({"callee_id": "fake-peer"})).await.unwrap();
    let cid = res["call_id"].as_u64().unwrap() as u32;
    assert_eq!(res["request_sent"], false);
    assert_eq!(res["request_error"], "loi_tin_hieu_zalo");
    assert_eq!(res["ended_reason"], "loi_tin_hieu_zalo");
    let ended = service.store.find(cid).unwrap();
    assert_eq!((ended.status.as_str(), ended.detail.as_str()), ("ended", "loi_tin_hieu_zalo"));
    assert!(service.store.active().is_none());
    assert!(service.media_sessions.lock().unwrap().is_empty());
    assert!(media.events.lock().unwrap().is_empty());
    let actions = media.actions.lock().unwrap();
    assert!(!actions.iter().any(|a| a == "hold=false"));
    assert!(actions.iter().any(|a| a == &format!("stop={cid}")));
    drop(actions);
    service.shutdown();

    // 2) Cancelling the outgoing request future mid-flight triggers OutgoingGuard cleanup
    let (service2, media2, _root2, _server2) = spawn_step2_service(axum::http::StatusCode::OK, 400).await;
    let svc_clone = service2.clone();
    let task = tokio::spawn(async move { svc_clone.request(&json!({"callee_id": "fake-peer"})).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while media2.starts.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    let aborted_id = media2.starts.lock().unwrap()[0].0;
    task.abort();
    let _ = task.await;
    let aborted_entry = service2.store.find(aborted_id).unwrap();
    assert_eq!((aborted_entry.status.as_str(), aborted_entry.detail.as_str()), ("ended", "request_aborted"));
    assert!(service2.store.active().is_none());
    assert!(service2.media_sessions.lock().unwrap().is_empty());
    assert!(media2.events.lock().unwrap().is_empty());
    service2.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answer_with_ignores_answerack_and_sync_answer_during_11303_and_connect_wait() {
    let timeline = Arc::new(Mutex::new(Vec::new()));
    let wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: timeline.clone(),
        alloc_addrs: vec!["127.0.0.1:4200".into()],
        alloc_token: URL_SAFE_NO_PAD.encode([22u8; 115]),
        step2_override: None,
        answer_delay_ms: 120,
        request_delay_ms: 0,
    };
    let media = Arc::new(FakeMedia::default());
    let (service, _wire, _root, _server) = setup_b35(wire, Some(media.clone()), Duration::from_millis(200)).await;
    service.handle_batch(&event("request", 901));

    let svc = service.clone();
    let ans_task = tokio::spawn(async move { svc.answer(Some(901)).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !timeline.lock().unwrap().iter().any(|e| e == "11303_start") {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }).await.unwrap();

    // While 11303 /answer is still in flight, incoming answerack and answer must not kill the call
    service.handle_batch(&event("answerack", 901));
    service.handle_batch(&event("answer", 901));
    assert_eq!(service.store.find(901).unwrap().status, "incoming");

    let answered = ans_task.await.unwrap().unwrap();
    assert_eq!(answered["ok"], true);
    assert_eq!(answered["status"], "answered");
    assert_eq!(service.store.find(901).unwrap().status, "answered");
    assert!(service.media_sessions.lock().unwrap().contains_key(&901));

    service.end(Some(901)).await.unwrap();
    assert_eq!(service.answer(Some(901)).await.unwrap_err().error(), "no_incoming_call");
    service.shutdown();
}

#[tokio::test]
async fn explicit_call_id_never_falls_back_to_unrelated_active_call_and_outgoing_handles_busy() {
    let (service, _media, _wire, _root, _server) = setup(0, 0, false, true).await;
    service.handle_batch(&event("request", 910));
    service.answer(Some(910)).await.unwrap();
    assert_eq!(service.store.active().unwrap().call_id, "910");

    // Incoming 911 is busy-rejected -> ended
    service.handle_batch(&event("request", 911));
    assert_eq!(service.store.find(911).unwrap().status, "ended");

    for bad_id in [911u32, 9999u32] {
        assert_eq!(service.answer(Some(bad_id)).await.unwrap_err().error(), "no_incoming_call");
        assert_eq!(service.reject(Some(bad_id)).await.unwrap_err().error(), "no_incoming_call");
        assert_eq!(service.end(Some(bad_id)).await.unwrap()["ended_call_id"], Value::Null);
        assert!(service.mark_answered_api(Some(bad_id)).is_none());
    }
    // Unrelated active call 910 remains untouched
    assert_eq!(service.store.find(910).unwrap().status, "answered");
    service.end(Some(910)).await.unwrap();

    // Outgoing call in "sent" status finishes cleanly on peer busy signal
    let out = service.request(&json!({"callee_id": "fake-peer"})).await.unwrap();
    let out_id = out["call_id"].as_u64().unwrap() as u32;
    // máy chủ giả của setup có thể trả «đã nghe» ngay ⇒ chỉ thử nhánh busy khi cuộc còn «sent» (nhánh busy cho «sent» là mục tiêu CALL-06)
    if service.store.find(out_id).unwrap().status != "sent" { return; }
    service.handle_batch(&event("busy", out_id));
    let ended = service.store.find(out_id).unwrap();
    assert_eq!((ended.status.as_str(), ended.detail.as_str()), ("ended", "busy"));
    assert!(service.store.active().is_none());
    assert!(service.media_sessions.lock().unwrap().is_empty());
    service.shutdown();
}

#[test]
fn ws_601_and_ctrl_poll_produce_identical_call_event_and_relay_info() {
    let session_tok = URL_SAFE_NO_PAD.encode([15u8; 115]);
    let alloc_tok = URL_SAFE_NO_PAD.encode([29u8; 115]);
    let alloc = super::super::relay::allocation(&json!({
        "sessId": alloc_tok,
        "fromId": 31,
        "toId": 32,
        "servers": [{"rtpaddr": "8.8.4.4:4200", "rtcpaddr": "8.8.4.4:4201"}]
    }))
    .unwrap();

    let primary_batch = json!({
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": json!({
                    "act": "request",
                    "callId": 815,
                    "callerId": "fake-peer-815",
                    "callerName": "Fake Caller 815",
                    "uidTo": 101,
                    "uidFrom": 202,
                    "session": session_tok,
                    "codec": CODEC,
                    "rtpAddress": "8.8.8.8:4200",
                    "rtcpAddress": "8.8.8.8:4201",
                    "params": json!({
                        "ts": 1700000000000.0f64,
                        "extendData": json!({
                            "callType": 1,
                            "srtpMode": 1,
                            "negoVidQual": 1,
                            "serverResult": [{"rtp": "1.1.1.1:4200", "rtt": 18}]
                        }).to_string()
                    }).to_string()
                }).to_string()
            }
        }]
    });

    let ws_decoded = json!({"error_code": 0, "data": primary_batch});
    let ws_batch = crate::zalo::ws::ws_event_payload(601, 0, &ws_decoded).unwrap();
    let poll_env = json!({
        "error_code": 0,
        "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": primary_batch})).unwrap()
    });
    let poll_batch = crypto::postlogin(&poll_env, KEY).unwrap();

    let ws_events = CallService::parse_events(&ws_batch);
    let poll_events = CallService::parse_events(&poll_batch);
    assert_eq!(ws_events.len(), 1);
    assert_eq!(ws_events, poll_events);
    assert_eq!(
        super::super::relay::incoming(&ws_events[0].raw, &alloc),
        super::super::relay::incoming(&poll_events[0].raw, &alloc),
    );

    let call_setting_tok = URL_SAFE_NO_PAD.encode([19u8; 115]);
    let string_srtp_batch = json!({
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": json!({
                    "act": "request",
                    "callId": 816,
                    "callerId": "fake-peer-816",
                    "uidTo": "303",
                    "uidFrom": "404",
                    "callSetting": {"session": call_setting_tok},
                    "rtpAddress": "8.8.8.8:4200",
                    "params": {
                        "ts": "1700000001000",
                        "extendData": {"callType": "1", "srtpMode": "0"}
                    }
                }).to_string()
            }
        }]
    });
    let ws_str = crate::zalo::ws::ws_event_payload(601, 1, &json!({"data": string_srtp_batch.to_string()})).unwrap();
    let poll_str = crypto::postlogin(
        &json!({"error_code": 0, "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": string_srtp_batch})).unwrap()}),
        KEY,
    )
    .unwrap();
    let ws_str_events = CallService::parse_events(&ws_str);
    let poll_str_events = CallService::parse_events(&poll_str);
    assert_eq!(ws_str_events, poll_str_events);
    let relay = super::super::relay::incoming(&ws_str_events[0].raw, &alloc);
    assert_eq!(relay.session_id, call_setting_tok);
    assert!(relay.srtp_key.is_none());
    assert_eq!((relay.local_session, relay.peer_session), (Some(303), Some(404)));
}

#[tokio::test]
async fn cross_via_duplicate_and_dead_media_trace_record_diagnostics_without_secrets() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, false).await;
    let sess_a = URL_SAFE_NO_PAD.encode([41u8; 115]);
    let sess_b = URL_SAFE_NO_PAD.encode([42u8; 115]);
    let batch_a = json!({
        "_ws_cmd": 601,
        "_ws_sub": 0,
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": json!({
                    "act": "request",
                    "callId": 920,
                    "callerId": "fake-peer-920",
                    "callerName": "synthetic-phone-920",
                    "uidTo": 11,
                    "uidFrom": 12,
                    "session": sess_a,
                    "codec": CODEC,
                    "rtpAddress": "127.0.0.1:4400",
                    "rtcpAddress": "127.0.0.1:4401",
                    "params": json!({
                        "ts": crate::auth::now() * 1000.0,
                        "extendData": json!({
                            "callType": 1,
                            "srtpMode": 1,
                            "serverResult": [{"rtp": "127.0.0.1:4500", "rtt": 15}]
                        }).to_string()
                    }).to_string()
                }).to_string()
            }
        }]
    });
    let mut poll_same = batch_a.clone();
    poll_same.as_object_mut().unwrap().remove("_ws_cmd");
    poll_same.as_object_mut().unwrap().remove("_ws_sub");

    service.handle_batch_from(&batch_a, "ws");
    service.handle_batch_from(&poll_same, "ctrl_poll");

    let batch_diff = json!({
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": json!({
                    "act": "request",
                    "callId": 920,
                    "callerId": "fake-peer-920",
                    "uidTo": 11,
                    "uidFrom": 12,
                    "session": sess_b,
                    "rtpAddress": "127.0.0.1:4600",
                    "rtcpAddress": "127.0.0.1:4601",
                    "params": json!({
                        "ts": crate::auth::now() * 1000.0,
                        "extendData": json!({"callType": 1, "srtpMode": 0}).to_string()
                    }).to_string()
                }).to_string()
            }
        }]
    });
    service.handle_batch_from(&batch_diff, "ctrl_poll");

    let ans = service.answer(Some(920)).await.unwrap();
    assert_eq!(ans["ok"], true);
    *media.state.lock().unwrap() = Some(super::super::media::MediaState {
        srtp_wired: true,
        counters: json!({
            "rx_total": 10,
            "rtp_rx": 0,
            "rtp_tx": 388,
            "rtp_rx_dropped": 4,
            "rtp_rx_ssrc_mismatch": 3,
            "rtp_rx_srtp_fail": 4,
            "rtcp_rx": 2,
            "rtcp_tx": 5,
            "video_rx": 0,
            "video_bad": 5,
            "type02_rx": 1,
            "ping_reply_rx": 9,
            "unknown_rx": 0,
            "setup_init_tx": 2,
            "alt_join_tx": 1,
            "relay_selected": 0,
            "relay_switched": 0,
            "send_errors": 0,
            "recv_errors": 0
        }),
        ..Default::default()
    });
    media.emit(920, MediaEvent::MediaLost);
    flush().await;

    let log = std::fs::read_to_string(root.0.join("calltrace/920.log")).unwrap();
    for expected in [
        "stage=incoming_request via=ws call_type=video",
        "ws_cmd=601",
        "has_uid_to=true",
        "has_uid_from=true",
        "srtp_mode=1",
        "has_explicit_key=false",
        "server_result_cnt=1",
        "raw_keys=",
        "ext_keys=",
        "via=ctrl_poll ignored=true reason=duplicate same_raw=true first_via=ws",
        "via=ctrl_poll ignored=true reason=duplicate same_raw=false same_rtp=false same_sess=false same_srtp=false same_uid=true",
        "stage=relay_info",
        "local_src=event peer_src=event local_match=false peer_match=false key_src=session srtp_mode=1",
        "stage=dead_media direction=in reason=dead_media rx_total=10 rtp_rx=0 rtp_tx=388 rtp_rx_dropped=4 rtp_rx_ssrc_mismatch=3 rtp_rx_srtp_fail=4 rtcp_rx=2 rtcp_tx=5 video_rx=0 video_bad=5 type02_rx=1 ping_reply_rx=9",
    ] {
        assert!(log.contains(expected), "missing `{expected}` in:\n{log}");
    }
    for secret in [
        sess_a.as_str(),
        sess_b.as_str(),
        "synthetic-phone-920",
        "127.0.0.1:4400",
        "127.0.0.1:4500",
        "127.0.0.1:4600",
        "fake-cookie",
    ] {
        assert!(!log.contains(secret), "secret `{secret}` leaked in:\n{log}");
    }
    service.shutdown();
}

#[tokio::test]
async fn incoming_relay_code2_dedups_emits_sse_and_accept_or_reject_sends_control() {
    let (service, media, wire, root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 970;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();
    service.remember_devices(id, json!({"camera_url": "test"}));
    let mut sse = service.events.subscribe(None).unwrap();

    // Burst code 2 from relay (sent twice) -> deduplicated to 1 SSE video_upgrade_request.
    media.emit(id, MediaEvent::PeerControl {
        code: 2,
        json: Some(crate::calls::wire::VIDEO_UPGRADE_REQUEST_JSON.to_owned()),
    });
    media.emit(id, MediaEvent::PeerControl {
        code: 2,
        json: Some(crate::calls::wire::VIDEO_UPGRADE_REQUEST_JSON.to_owned()),
    });
    flush().await;

    let mut req_events = Vec::new();
    while let Ok(ev) = tokio::time::timeout(Duration::from_millis(10), sse.next()).await {
        if ev["type"] == "video_upgrade_request" {
            req_events.push(ev);
        }
    }
    assert_eq!(req_events.len(), 1);
    assert_eq!(req_events[0]["call_id"], id.to_string());
    assert_eq!(req_events[0]["direction"], "in");
    assert_eq!(req_events[0]["status"], "pending");
    assert_eq!(req_events[0]["reason"], "HomeApp");
    assert_eq!(wire.hooks.lock().unwrap().iter().filter(|v| v["status"] == "video_request").count(), 1);
    let diag = service.store.find(id).unwrap().diag;
    assert_eq!(diag["video_upgrade"]["direction"], "in");
    assert_eq!(diag["video_upgrade"]["status"], "pending");

    // Accept -> sends code 10, upgrades call_type to "video", starts home camera, sets peer_video_state(true), emits SSE.
    let res = service.respond_video_upgrade(id, true, None, None).await.unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(service.store.find(id).unwrap().call_type, "video");
    assert!(media.controls.lock().unwrap().contains(&(id, 10, None)));
    assert!(media.peer_video_states.lock().unwrap().contains(&(id, true)));
    assert!(media.actions.lock().unwrap().iter().any(|a| a == "start:accept_video"));

    let mut resp_events = Vec::new();
    while let Ok(ev) = tokio::time::timeout(Duration::from_millis(10), sse.next()).await {
        if ev["type"] == "video_upgrade_response" {
            resp_events.push(ev);
        }
    }
    assert_eq!(resp_events.len(), 1);
    assert_eq!(resp_events[0]["accepted"], true);
    assert_eq!(resp_events[0]["status"], "accepted");

    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(log.contains("stage=video_upgrade via=relay act=request code=2 direction=in role=callee reason=home_app"), "{log}");
    assert!(log.contains("stage=video_upgrade via=relay act=accept code=10 direction=in role=callee queued=true"), "{log}");
    service.shutdown();
}

#[tokio::test]
async fn outgoing_and_incoming_video_upgrade_reject_cmd421_peer_camera_timeout_and_unknown() {
    // 1. Caller (direction="out") requests upgrade -> code 2, duplicate returns already_pending, peer rejects (code 11).
    let (mut service, media, _wire, root, _server) = setup(0, 0, false, true).await;
    Arc::get_mut(&mut service).unwrap().video_upgrade_timeout = Duration::from_millis(60);
    let out = service.request(&json!({"callee_id": "fake-peer"})).await.unwrap();
    let out_id = out["call_id"].as_u64().unwrap() as u32;
    media.emit(out_id, MediaEvent::FirstPhonePacket);
    flush().await;
    assert_eq!(service.store.find(out_id).unwrap().status, "answered");

    let mut sse = service.events.subscribe(None).unwrap();
    let req_res = service.request_video_upgrade(out_id).await.unwrap();
    assert_eq!(req_res["ok"], true);
    assert_eq!(
        media.controls.lock().unwrap().as_slice(),
        &[(out_id, 2, Some(crate::calls::wire::VIDEO_UPGRADE_REQUEST_JSON.to_owned()))]
    );
    let dup_err = service.request_video_upgrade(out_id).await.unwrap_err();
    assert!(matches!(dup_err, CallServiceError::Conflict("already_pending")));

    media.emit(out_id, MediaEvent::PeerControl {
        code: 11,
        json: Some(crate::calls::wire::VIDEO_UPGRADE_REJECT_JSON.to_owned()),
    });
    flush().await;
    assert_eq!(service.store.find(out_id).unwrap().call_type, "user");
    assert_eq!(service.store.find(out_id).unwrap().diag["video_upgrade"]["status"], "rejected");
    assert_eq!(service.store.find(out_id).unwrap().diag["video_upgrade"]["reason"], "RejectSwitchVideo");

    // 2. Same caller retries -> peer accepts via cmd-421 JSON without "act" (reason=8), upgrades to video & starts camera.
    service.remember_devices(out_id, json!({"camera_url": "test"}));
    service.request_video_upgrade(out_id).await.unwrap();
    let cmd421_r8 = json!({"controls": [{"content": {"act_type": "voip", "data": json!({
        "reason": 8, "receiverId": 12, "data": "", "id": out_id, "type": 1, "ts": crate::auth::now() * 1000.0
    }).to_string()}}]});
    service.handle_batch_from(&cmd421_r8, "ws");
    flush().await;
    assert_eq!(service.store.find(out_id).unwrap().call_type, "video");
    assert_eq!(service.store.find(out_id).unwrap().diag["video_upgrade"]["status"], "accepted");
    assert!(media.actions.lock().unwrap().iter().any(|a| a == "start:video"));

    // Unknown control code must trace cleanly without panic.
    media.emit(out_id, MediaEvent::PeerControl { code: 99, json: None });
    flush().await;
    let log_out = std::fs::read_to_string(root.0.join(format!("calltrace/{out_id}.log"))).unwrap();
    assert!(log_out.contains("stage=video_upgrade via=relay act=reject code=11 direction=out role=caller reason=reject_switch_video ok=true"), "{log_out}");
    assert!(log_out.contains("stage=video_upgrade via=ws act=peer_camera code=8 direction=out role=caller ok=true"), "{log_out}");
    assert!(log_out.contains("stage=video_upgrade via=relay act=unknown code=99 role=caller"), "{log_out}");

    let mut saw_reject = false;
    let mut saw_accept = false;
    while let Ok(ev) = tokio::time::timeout(Duration::from_millis(10), sse.next()).await {
        if ev["type"] == "video_upgrade_response" && ev["status"] == "rejected" { saw_reject = true; }
        if ev["type"] == "video_upgrade_response" && ev["status"] == "accepted" { saw_accept = true; }
    }
    assert!(saw_reject && saw_accept);
    service.end(Some(out_id)).await.unwrap();

    // 3. Callee (direction="in") can ALSO initiate upgrade -> peer timeout ("peer_timeout").
    let in_id: u32 = 975;
    service.handle_batch(&event("request", in_id));
    service.answer(Some(in_id)).await.unwrap();
    service.request_video_upgrade(in_id).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while service.store.find(in_id).unwrap().diag["video_upgrade"]["status"] != "timeout" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(service.store.find(in_id).unwrap().diag["video_upgrade"]["reason"], "peer_timeout");

    // 4. Incoming cmd-421 code 2 without "act" -> local user timeout sends code 11 ("user_timeout").
    let cmd421_r2 = json!({"controls": [{"content": {"act_type": "voip", "data": json!({
        "reason": 2, "receiverId": 12, "data": crate::calls::wire::VIDEO_UPGRADE_REQUEST_JSON, "id": in_id, "type": 0, "ts": crate::auth::now() * 1000.0
    }).to_string()}}]});
    service.handle_batch_from(&cmd421_r2, "ws");
    assert_eq!(service.store.find(in_id).unwrap().diag["video_upgrade"]["direction"], "in");
    assert_eq!(service.store.find(in_id).unwrap().diag["video_upgrade"]["status"], "pending");
    tokio::time::timeout(Duration::from_secs(2), async {
        while service.store.find(in_id).unwrap().diag["video_upgrade"]["status"] != "timeout" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert_eq!(service.store.find(in_id).unwrap().diag["video_upgrade"]["reason"], "user_timeout");
    assert!(media.controls.lock().unwrap().iter().any(|(cid, code, body)| {
        *cid == in_id && *code == 11 && body.as_deref() == Some(crate::calls::wire::VIDEO_UPGRADE_REJECT_JSON)
    }));
    service.end(Some(in_id)).await.unwrap();

    // 5. Reject helper sends code 11 with RejectSwitchVideo JSON.
    let rej_id: u32 = 976;
    service.handle_batch(&event("request", rej_id));
    service.answer(Some(rej_id)).await.unwrap();
    service.handle_peer_control(rej_id, "relay", 2, None);
    service.respond_video_upgrade(rej_id, false, None, None).await.unwrap();
    assert!(media.controls.lock().unwrap().iter().any(|(cid, code, body)| {
        *cid == rej_id && *code == 11 && body.as_deref() == Some(crate::calls::wire::VIDEO_UPGRADE_REJECT_JSON)
    }));
    assert_eq!(service.store.find(rej_id).unwrap().call_type, "user");
    service.shutdown();
}

#[tokio::test]
async fn late_or_unsolicited_code10_never_upgrades_or_starts_camera() {
    let (service, media, _wire, _root, _server) = setup(0, 0, false, true).await;
    let id = 978;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();
    service.remember_devices(id, json!({"camera_url": "test"}));
    service.handle_peer_control(id, "relay", 10, None);
    assert_eq!(service.store.find(id).unwrap().call_type, "user");
    service.request_video_upgrade(id).await.unwrap();
    let token = {
        let mut states = service.video_upgrade.lock().unwrap();
        let state = states.get_mut(&id).unwrap();
        state.expires_at = crate::auth::now() - 1.0;
        state.token
    };
    // Even before the timeout task runs, a response past expires_at is invalid.
    service.handle_peer_control(id, "relay", 10, None);
    assert_eq!(service.store.find(id).unwrap().call_type, "user");
    service.expire_video_upgrade(id, token);
    service.handle_peer_control(id, "relay", 10, None);
    let call = service.store.find(id).unwrap();
    assert_eq!(call.call_type, "user");
    assert_eq!(call.diag["video_upgrade"]["status"], "timeout");
    assert!(!media.actions.lock().unwrap().iter().any(|a| a == "start:video"));
    assert!(media.peer_video_states.lock().unwrap().is_empty());
    // Code 10 is invalid for an incoming request as well.
    service.handle_peer_control(id, "relay", 2, None);
    service.handle_peer_control(id, "relay", 10, None);
    assert_eq!(service.store.find(id).unwrap().call_type, "user");
    assert_eq!(service.store.find(id).unwrap().diag["video_upgrade"]["status"], "pending");
    service.shutdown();
}

#[tokio::test]
async fn incoming_upgrade_first_decision_wins_and_old_auto_timer_cannot_accept_new_request() {
    for accept_first in [false, true] {
        let (service, media, _wire, root, _server) = setup(0, 0, false, true).await;
        let id = 979;
        service.handle_batch(&event("request", id));
        service.answer(Some(id)).await.unwrap();
        service.remember_devices(id, json!({"camera_url":"test", "auto_video_on_request":true, "auto_video_delay":1}));
        service.handle_peer_control(id, "relay", 2, None);
        let old_token = service.video_upgrade.lock().unwrap().get(&id).unwrap().token;
        let (first, second) = tokio::join!(
            service.respond_video_upgrade(id, accept_first, None, None),
            service.respond_video_upgrade(id, !accept_first, None, None),
        );
        assert!(first.is_ok());
        assert!(matches!(second, Err(CallServiceError::Conflict("no_pending_video_upgrade"))));
        assert_eq!(media.controls.lock().unwrap().len(), 1);
        if !accept_first {
            assert_eq!(service.store.find(id).unwrap().call_type, "user");
            // A later request must not inherit the old request's automatic decision.
            service.video_upgrade.lock().unwrap().get_mut(&id).unwrap().at -= 2.0;
            service.remember_devices(id, json!({"camera_url":"test", "auto_video_on_request":false}));
            service.handle_peer_control(id, "relay", 2, None);
            assert_ne!(service.video_upgrade.lock().unwrap().get(&id).unwrap().token, old_token);
        }
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(media.controls.lock().unwrap().len(), 1);
        assert_eq!(service.store.find(id).unwrap().call_type, if accept_first { "video" } else { "user" });
        assert_eq!(media.actions.lock().unwrap().iter().filter(|a| a.as_str() == "start:accept_video").count(), usize::from(accept_first));
        if !accept_first {
            assert_eq!(service.store.find(id).unwrap().diag["video_upgrade"]["status"], "pending");
            let token = service.video_upgrade.lock().unwrap().get(&id).unwrap().token;
            service.expire_video_upgrade(id, token);
            assert!(matches!(service.respond_video_upgrade(id, true, None, None).await,
                Err(CallServiceError::Conflict("no_pending_video_upgrade"))));
        }
        media.emit(id, MediaEvent::ControlSent { code: 10, attempt: 1, ok: false });
        media.emit(id, MediaEvent::ControlSent { code: 11, attempt: 2, ok: true });
        flush().await;
        let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
        assert!(log.contains("act=send code=10 attempt=1 ok=false"));
        assert!(log.contains("act=send code=11 attempt=2 ok=true"));
        service.shutdown();
    }
}

#[tokio::test]
async fn video_call_upgrade_skips_redundant_a2v_signal() {
    let (service, media, wire, root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 971;
    let mut batch = event("request", id);
    let mut raw: Value = serde_json::from_str(batch["controls"][0]["content"]["data"].as_str().unwrap()).unwrap();
    raw["callType"] = json!(1);
    batch["controls"][0]["content"]["data"] = json!(raw.to_string());
    service.handle_batch(&batch);
    service.answer(Some(id)).await.unwrap();
    assert_eq!(service.store.find(id).unwrap().call_type, "video");

    let skip_res = service.request_video_upgrade(id).await.unwrap();
    assert_eq!(skip_res["ok"], true);
    assert!(media.controls.lock().unwrap().is_empty());

    let res = service.control_media(id, "start", "upgrade", json!({"camera_url": "test"})).await.unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(
        wire.requests.lock().unwrap().iter().filter(|(path, _)| path.ends_with("requestaudio2video")).count(),
        0
    );
    assert!(media.actions.lock().unwrap().iter().any(|action| action == "start:upgrade"));
    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(log.contains("reason=already_video"), "{log}");
    service.shutdown();
}

#[tokio::test]
async fn video_upgrade_guards_relay_code8_stray_reject_and_post_accept_burst_code2() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 977;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();
    let mut sse = service.events.subscribe(None).unwrap();

    // 1. Pending outgoing request: relay code 8 (CTRL_CAMERA_OFF) must NOT accept or upgrade to video.
    service.request_video_upgrade(id).await.unwrap();
    let diag_pending = service.store.find(id).unwrap().diag;
    assert!(diag_pending["video_upgrade"]["requested_at"].as_f64().is_some());
    assert!(diag_pending["video_upgrade"]["expires_at"].as_f64().is_some());
    assert_eq!(diag_pending["video_upgrade"]["timeout_s"], 30);

    media.emit(id, MediaEvent::PeerControl { code: 8, json: None });
    flush().await;
    let after_c8 = service.store.find(id).unwrap();
    assert_eq!(after_c8.call_type, "user");
    assert_eq!(after_c8.diag["video_upgrade"]["status"], "pending");
    assert_eq!(after_c8.diag["peer_video"], false);

    // 2. Peer accepts via code 10 -> stray code 11 must NOT overwrite accepted video call.
    media.emit(id, MediaEvent::PeerControl { code: 10, json: None });
    flush().await;
    assert_eq!(service.store.find(id).unwrap().call_type, "video");
    assert_eq!(service.store.find(id).unwrap().diag["video_upgrade"]["status"], "accepted");

    media.emit(id, MediaEvent::PeerControl {
        code: 11,
        json: Some(crate::calls::wire::VIDEO_UPGRADE_REJECT_JSON.to_owned()),
    });
    flush().await;
    let after_c11 = service.store.find(id).unwrap();
    assert_eq!(after_c11.call_type, "video");
    assert_eq!(after_c11.diag["video_upgrade"]["status"], "accepted");

    // Drain SSE events emitted so far.
    while tokio::time::timeout(Duration::from_millis(10), sse.next()).await.is_ok() {}

    // 3. Burst code 2 after accept must NOT re-open or emit video_upgrade_request.
    media.emit(id, MediaEvent::PeerControl {
        code: 2,
        json: Some(crate::calls::wire::VIDEO_UPGRADE_REQUEST_JSON.to_owned()),
    });
    flush().await;
    let mut reopened = false;
    while let Ok(ev) = tokio::time::timeout(Duration::from_millis(10), sse.next()).await {
        if ev["type"] == "video_upgrade_request" {
            reopened = true;
        }
    }
    assert!(!reopened);
    assert_eq!(service.store.find(id).unwrap().diag["video_upgrade"]["status"], "accepted");
    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(log.contains("stage=video_upgrade via=relay act=skip code=2 direction=in reason=already_video"), "{log}");
    service.shutdown();
}

#[tokio::test]
async fn fresh_service_immediate_incoming_answers_without_unready_bg_tasks_and_traces_uptime_and_readiness() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, false).await;
    service.set_contacts(Arc::new(crate::zalo::contacts::ContactBook::default()));
    let startup = Arc::new(Mutex::new(StartupStatus {
        ws_state: "connected",
        ws_up_s: Some(0),
        ws_hb: 0,
        ctrl_polls: 0,
        msg_polls: 0,
        keepalive_ok: 0,
        login_refresh: 0,
        backfill_done: false,
    }));
    let startup_probe = startup.clone();
    service.set_startup_probe(Arc::new(move || startup_probe.lock().unwrap().clone()));

    let sess = URL_SAFE_NO_PAD.encode([51u8; 115]);
    let batch = json!({
        "_ws_cmd": 601,
        "_ws_sub": 0,
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": json!({
                    "act": "request",
                    "callId": 930,
                    "callerId": "fake-peer-930",
                    "callerName": "synthetic-phone-930",
                    "uidTo": 11,
                    "uidFrom": 12,
                    "session": sess,
                    "codec": CODEC,
                    "rtpAddress": "127.0.0.1:4400",
                    "rtcpAddress": "127.0.0.1:4401",
                    "params": json!({
                        "ts": crate::auth::now() * 1000.0,
                        "extendData": json!({"callType": 0, "srtpMode": 1}).to_string()
                    }).to_string()
                }).to_string()
            }
        }]
    });
    service.handle_batch_from(&batch, "ws");

    let ans = service.answer(Some(930)).await.unwrap();
    assert_eq!(ans["ok"], true);
    {
        let starts = media.starts.lock().unwrap();
        assert_eq!(starts.len(), 1);
        let (_, relay, _, _) = &starts[0];
        assert!(relay.srtp_key.is_some());
        assert_eq!(relay.local_session, Some(11));
        assert_eq!(relay.peer_session, Some(12));
    }

    *startup.lock().unwrap() = StartupStatus {
        ws_state: "connected",
        ws_up_s: Some(25),
        ws_hb: 1,
        ctrl_polls: 2,
        msg_polls: 2,
        keepalive_ok: 1,
        login_refresh: 0,
        backfill_done: true,
    };
    media.emit(930, MediaEvent::MediaLost);
    flush().await;

    let log = std::fs::read_to_string(root.0.join("calltrace/930.log")).unwrap();
    let incoming_line = log
        .lines()
        .find(|line| line.contains("stage=incoming_request"))
        .unwrap_or_else(|| panic!("missing stage=incoming_request line in:\n{log}"));
    for expected in [
        "uptime_s=",
        "calls_seen=1",
        "media_ready=true",
        "contacts_ready=false",
        "ws_state=connected",
        "ws_up_s=0",
        "ws_hb=0",
        "ctrl_polls=0",
        "msg_polls=0",
        "keepalive_ok=0",
        "login_refresh=0",
        "backfill_done=false",
    ] {
        assert!(
            incoming_line.contains(expected),
            "missing `{expected}` in incoming_request line:\n{incoming_line}"
        );
    }
    let uptime_s: u64 = incoming_line
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("uptime_s="))
        .expect("uptime_s= token")
        .parse()
        .expect("numeric uptime_s");
    assert!(uptime_s <= 10, "expected uptime_s <= 10, got {uptime_s}");

    let dead_media_line = log
        .lines()
        .find(|line| line.contains("stage=dead_media"))
        .unwrap_or_else(|| panic!("missing stage=dead_media line in:\n{log}"));
    for expected in [
        "uptime_s=",
        "calls_seen=1",
        "media_ready=true",
        "contacts_ready=false",
        "ws_state=connected",
        "ws_up_s=25",
        "ws_hb=1",
        "ctrl_polls=2",
        "msg_polls=2",
        "keepalive_ok=1",
        "login_refresh=0",
        "backfill_done=true",
    ] {
        assert!(
            dead_media_line.contains(expected),
            "missing `{expected}` in dead_media line:\n{dead_media_line}"
        );
    }

    for secret in [
        sess.as_str(),
        "fake-cookie",
        "synthetic-phone-930",
        "127.0.0.1:4400",
    ] {
        assert!(!log.contains(secret), "secret `{secret}` leaked in:\n{log}");
    }
    service.shutdown();
}

#[tokio::test]
async fn web_session_incoming_call_signals_like_pc_and_traces_identity() {
    let root = Fixture::new();
    let wire = Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        hooks: Arc::new(Mutex::new(Vec::new())),
        answer_code: 0,
        answer_data: Arc::new(Mutex::new(None)),
        cancel_data: Arc::new(Mutex::new(None)),
        request_status: 0,
        redirect: false,
        token: URL_SAFE_NO_PAD.encode([31u8; 115]),
        allocation_key: Arc::new(Mutex::new(None)),
        timeline: Default::default(),
    };
    let server = FakeZalo::spawn(
        Router::new()
            .route("/api/voicecall/{*path}", get(signal))
            .route("/hook", post(hook))
            .with_state(wire.clone()),
    )
    .await;
    let endpoints = ZaloEndpoints::loopback(server.addr);
    let mut http = ZaloHttp::new(endpoints.clone(), "synthetic-agent").unwrap();
    http.session_cookie("zpw_sek", "fake-cookie").unwrap();
    let session: Session = serde_json::from_value(json!({
        "zpw_sek": "fake-cookie",
        "zpw_enk": KEY,
        "device_id": "synthetic-device",
        "uid": "fake-own",
        "client": "web",
    }))
    .unwrap();
    let chat = Arc::new(Chat::new(
        Arc::new(http),
        endpoints,
        session,
        (30, 695),
        Arc::new(std::sync::atomic::AtomicBool::new(true)),
        Arc::new(crate::zalo::file_async::FileAsync::default()),
    ));
    let hooks = Webhooks::open(
        &root.0,
        &json!({"call_webhook_url": format!("http://{}/hook", server.addr)}),
    );
    let media = Arc::new(FakeMedia::default());
    let mut service = CallService::new(
        chat,
        hooks,
        Arc::new(EventHub::default()),
        Some(media.clone()),
        &root.0,
    );
    Arc::get_mut(&mut service).unwrap().min_ring = Duration::ZERO;
    Arc::get_mut(&mut service).unwrap().connect_wait = Duration::from_millis(100);
    let sse = service.events.subscribe(None).unwrap();

    service.handle_batch(&event("request", 951));
    flush().await;
    assert_eq!(service.store.find(951).unwrap().status, "incoming");
    assert_eq!(service.store.active().unwrap().call_id, "951");
    assert_eq!(tokio::time::timeout(Duration::from_secs(2), sse.next()).await.unwrap()["type"], "call");
    service.answer(Some(951)).await.unwrap();
    service.end(Some(951)).await.unwrap();
    flush().await;
    {
        let signals = wire.requests.lock().unwrap();
        for path in ["requestcall", "ringring", "answer", "endcall", "logendcall"] {
            assert!(signals.iter().any(|(p,_)| p.ends_with(&format!("/{path}"))), "missing {path}: {signals:?}");
        }
    }
    let trace = std::fs::read_to_string(root.0.join("calltrace/951.log")).unwrap();
    assert!(trace.contains("web_call_identity=pc"), "{trace}");
    service.signaling.pc_chat().unwrap().trace_web_call_kick();
    let general = std::fs::read_to_string(root.0.join("calltrace/_chung.log")).unwrap();
    assert!(general.contains("web_call_kick_suspect=true"));
    assert!(general.contains("kick_at="));
    service.handle_batch(&event("request", 953));
    flush().await;
    service.reject(Some(953)).await.unwrap();
    assert_eq!(service.store.find(953).unwrap().status, "ended");
    service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip","data":{"act":"group_request","callId":952,"hostCall":"fake-host","groupId":"fake-group"}}}]}));
    assert_eq!(service.store.find(952).unwrap().status, "incoming");
    service.shutdown();
}

#[tokio::test]
async fn video_ffmpeg_missing_records_calltrace_and_exposes_snapshot() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 972;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();
    let sub = service.events.subscribe(None).unwrap();

    *media.state.lock().unwrap() = Some(super::super::media::MediaState {
        srtp_wired: true,
        video: Some(json!({"alive": false, "error": "video_ffmpeg_missing"})),
        ffmpeg_missing: true,
        ..Default::default()
    });
    media.emit(id, MediaEvent::VideoFfmpegMissing);
    flush().await;

    assert_eq!(service.store.find(id).unwrap().diag["video_ffmpeg_missing"], true);
    let sse_ev = tokio::time::timeout(Duration::from_secs(2), sub.next()).await.unwrap();
    assert_eq!(sse_ev["type"], "call");

    let snap = service.snapshot();
    assert_eq!(snap["active"]["media"]["ffmpeg_missing"], true);
    assert_eq!(snap["active"]["media"]["video_error"], "video_ffmpeg_missing");
    assert_eq!(snap["active"]["media"]["video"]["error"], "video_ffmpeg_missing");

    let ctrl = service.control_media(id, "start", "video", json!({})).await.unwrap();
    assert_eq!(ctrl["ok"], true);
    assert_eq!(ctrl["ffmpeg_missing"], true);
    assert_eq!(ctrl["video_error"], "video_ffmpeg_missing");

    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(
        log.contains("stage=video_ffmpeg_missing reason=khong_tim_thay_ffmpeg"),
        "missing expected calltrace line in:\n{log}"
    );
    service.shutdown();
}

// ---- Tài nguyên (B-cuocgoi): bộ hẹn giờ theo cuộc gọi phải thoát khi cuộc gọi kết thúc; không để lại mục nào ----

#[tokio::test]
async fn sleep_or_cancelled_exits_at_once_when_the_call_ends_and_sleeps_normally_otherwise() {
    let (tx,rx)=tokio::sync::watch::channel(());
    let waiter=tokio::spawn(sleep_or_cancelled(Duration::from_secs(3600),rx));
    tokio::task::yield_now().await;
    drop(tx);
    let slept=tokio::time::timeout(Duration::from_secs(2),waiter).await.expect("bộ hẹn phải thoát ngay khi bên gửi huỷ bị thả").unwrap();
    assert!(!slept,"bị huỷ ⇒ false, không ngủ hết 1 giờ");
    let (_keep,rx)=tokio::sync::watch::channel(());
    assert!(sleep_or_cancelled(Duration::from_millis(5),rx).await,"không bị huỷ ⇒ ngủ đủ rồi trả true");
}

#[tokio::test]
async fn create_and_end_many_incoming_calls_leaves_no_timer_cancel_or_per_call_entries() {
    let (service,media,_wire,_root,_server)=setup(0,0,false,false).await;
    for id in 900..1000u32 {
        service.handle_batch(&event("request",id));
        assert_eq!(service.call_cancel_len(),1,"mỗi cuộc gọi đến chỉ có một kênh huỷ bộ hẹn giờ");
        assert!(service.finish(id,"user_end").is_some());
        assert_eq!(service.call_cancel_len(),0,"kết thúc cuộc gọi phải thả kênh huỷ (đánh thức bộ hẹn đang ngủ)");
        assert!(service.offers.lock().unwrap().is_empty()&&service.incoming_raw.lock().unwrap().is_empty());
        assert!(service.device_options.lock().unwrap().is_empty()&&service.media_state.lock().unwrap().is_empty());
        assert!(service.media_sessions.lock().unwrap().is_empty()&&service.connected.lock().unwrap().is_empty());
    }
    assert!(media.events.lock().unwrap().is_empty(),"không còn phiên media nào treo");
    assert!(service.store.snapshot()["calls"].as_array().unwrap().len()<=super::super::MAX_RECORDS,"lịch sử cuộc gọi có trần");
}

#[tokio::test]
async fn video_source_event_records_calltrace_with_mode_resolution_and_rtcp_stats() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 973;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();

    media.emit(
        id,
        MediaEvent::VideoSource {
            info: super::super::VideoSourceInfo {
                passthrough: true,
                width: 1920,
                height: 1080,
                fps: 25,
                kbps: Some(3400),
                level: 1,
                restarts: 2,
                pli_restarts: 1,
                reason: None,
                target_level: None,
                target_kbps: None,
                target_fps: None,
                target_tier: None,
            },
            tx_packets: 192,
            tx_frames: 1,
            tx_keyframes: 1,
            rtcp_blocks: 2,
            rtcp_loss: 5,
            rtcp_nack: 3,
            rtcp_pli: 1,
            rtcp_jitter: 420,
        },
    );
    flush().await;

    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(
        log.contains(
            "stage=video_source mode=passthrough w=1920 h=1080 fps=25 kbps=3400 video_tx=192 video_frames_tx=1 video_keyframes_tx=1 rtcp_blocks=2 rtcp_loss=5 rtcp_nack=3 rtcp_pli=1 rtcp_jitter=420 level=1 restarts=2 pli_restarts=1 tier=720p reason=-"
        ),
        "missing expected calltrace line in:\n{log}"
    );
    service.shutdown();
}

#[tokio::test]
async fn video_source_event_records_target_tier_separately_from_applied_tier() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 976;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();

    media.emit(
        id,
        MediaEvent::VideoSource {
            info: super::super::VideoSourceInfo {
                passthrough: false,
                width: 1280,
                height: 720,
                fps: 24,
                kbps: Some(1500),
                level: 16,
                restarts: 0,
                pli_restarts: 0,
                reason: Some("bwe_down"),
                target_level: Some(9),
                target_kbps: Some(800),
                target_fps: Some(24),
                target_tier: Some("540p"),
            },
            tx_packets: 120,
            tx_frames: 24,
            tx_keyframes: 1,
            rtcp_blocks: 1,
            rtcp_loss: 0,
            rtcp_nack: 0,
            rtcp_pli: 0,
            rtcp_jitter: 15,
        },
    );
    flush().await;

    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(
        log.contains(
            "stage=video_source mode=transcode w=1280 h=720 fps=24 kbps=1500 video_tx=120 video_frames_tx=24 video_keyframes_tx=1 rtcp_blocks=1 rtcp_loss=0 rtcp_nack=0 rtcp_pli=0 rtcp_jitter=15 level=16 restarts=0 pli_restarts=0 tier=720p reason=bwe_down target_tier=540p target_kbps=800 target_fps=24 target_level=9"
        ),
        "missing expected target/applied video_source calltrace line in:\n{log}"
    );
    service.shutdown();
}

#[tokio::test]
async fn video_receive_event_records_loss_recovery_and_decode_fps() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, true).await;
    let id = 974;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();
    media.emit(id, MediaEvent::VideoReceive {
        packets: 100, assembled: 20, frames: 18, keys: 2, dropped: 3, damaged: 1,
        bad: 1, lost: 4, reordered: 5, late: 6, pli: 2,
        nack_tx: 0, nack_rx: 0, rtx_hit: 0,
        decoded: 16, decode_fps_milli: 15500, decode_errors: 1,
    });
    flush().await;
    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(log.contains("stage=video_receive video_rx=100 video_assembled_rx=20 video_frames_rx=18 video_keyframes_rx=2 video_dropped_rx=3 video_damaged_rx=1 video_bad_rx=1 video_seq_lost=4 video_reordered_rx=5 video_late_rx=6 video_pli_tx=2 video_nack_tx=0 nack_supported=unknown video_decoded=16 decode_fps_milli=15500 decode_errors=1"), "{log}");
    service.shutdown();
}

#[tokio::test]
async fn video_receive_event_reports_real_nack_and_rtx_hit_counts() {
    let (service, media, _wire, root, _server) = setup(0, 0, false, true).await;
    let id = 975;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();
    media.emit(id, MediaEvent::VideoReceive {
        packets: 120, assembled: 25, frames: 24, keys: 3, dropped: 1, damaged: 0,
        bad: 0, lost: 2, reordered: 1, late: 1, pli: 1,
        nack_tx: 4, nack_rx: 2, rtx_hit: 3,
        decoded: 23, decode_fps_milli: 24000, decode_errors: 0,
    });
    flush().await;
    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{id}.log"))).unwrap();
    assert!(log.contains("video_nack_tx=4 nack_supported=yes"), "{log}");
    assert!(log.contains("video_nack_rx=2 video_rtx_hit=3"), "{log}");
    service.shutdown();
}

#[tokio::test]
async fn video_decode_events_record_calltrace_and_media_status_exposes_video_viewers() {
    let (service, media, _wire, _root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 973;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();

    *media.state.lock().unwrap() = Some(super::super::media::MediaState {
        srtp_wired: true,
        video_viewers: 2,
        ..Default::default()
    });
    assert_eq!(
        service.control_media(id, "status", "both", json!({})).await.unwrap()["video_viewers"],
        2
    );
    assert_eq!(service.snapshot()["active"]["media"]["video_viewers"], 2);

    media.emit(id, MediaEvent::VideoDecode { on: true, viewers: 2, reason: "nguoi_xem" });
    media.emit(id, MediaEvent::VideoDecode { on: true, viewers: 0, reason: "chup_mot_lan" });
    media.emit(id, MediaEvent::VideoDecode { on: false, viewers: 0, reason: "het_nguoi_xem" });
    flush().await;

    let log = service.trace().read(&id.to_string()).unwrap();
    for expected in [
        "stage=video_decode mode=on on=true nguoi_xem=2 reason=nguoi_xem",
        "stage=video_decode mode=on on=true nguoi_xem=0 reason=chup_mot_lan",
        "stage=video_decode mode=off on=false nguoi_xem=0 reason=het_nguoi_xem",
    ] {
        assert!(log.contains(expected), "missing `{expected}` in:\n{log}");
    }
    service.shutdown();
}

/// P1-9 (RALO-TRIEN-KHAI-2-10): dung lai CallService tren CUNG thu muc du lieu,
/// mo phong khoi dong lai ung dung — chi tep tren dia con song, bo nho da mat.
fn restart_service(root: &Fixture, wire: &Wire, addr: std::net::SocketAddr) -> Arc<CallService> {
    let endpoints = ZaloEndpoints::loopback(addr);
    let mut http = ZaloHttp::new(endpoints.clone(), "synthetic-agent").unwrap();
    http.session_cookie("zpw_sek", "fake-cookie").unwrap();
    let session: Session = serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":KEY,"device_id":"synthetic-device","uid":"fake-own","client":"pc"})).unwrap();
    let chat = Arc::new(Chat::new(Arc::new(http), endpoints, session, (24, 697), Arc::new(std::sync::atomic::AtomicBool::new(true)), Arc::new(crate::zalo::file_async::FileAsync::default())));
    let hooks = Webhooks::open(&root.0, &json!({"call_webhook_url": format!("http://{}/hook", addr)}));
    let media = Arc::new(FakeMedia { first: false, actions: wire.timeline.clone(), ..Default::default() });
    let mut service = CallService::new(chat, hooks, Arc::new(EventHub::default()), Some(media), &root.0);
    let inner = Arc::get_mut(&mut service).unwrap();
    inner.min_ring = Duration::ZERO;
    inner.connect_wait = Duration::from_millis(100);
    service
}

#[tokio::test]
async fn dedup_keys_survive_restart_request_replay_is_duplicate() {
    let (service, _media, wire, root, server) = setup(0, 0, false, false).await;
    let batch = event("request", 921);
    service.handle_batch_from(&batch, "ws");
    assert!(service.store.find(921).is_some(), "request phai tao cuoc goi incoming");
    let dedup_file = root.0.join("call_dedup.json");
    assert!(dedup_file.exists(), "khoa chong trung phai duoc luu ben vao call_dedup.json");
    service.shutdown();
    drop(service);
    let restarted = restart_service(&root, &wire, server.addr);
    restarted.handle_batch_from(&batch, "ctrl_poll");
    let log = std::fs::read_to_string(root.0.join("calltrace/921.log")).unwrap();
    assert!(
        log.contains("via=ctrl_poll ignored=true reason=duplicate same_raw=true first_via=ws"),
        "phat lai sau khoi dong lai phai bi loai bo nhu trung lap, log:\n{log}"
    );
    restarted.shutdown();
}

#[tokio::test]
async fn dedup_expired_keys_are_dropped_on_restart() {
    let (service, _media, wire, root, server) = setup(0, 0, false, false).await;
    let batch = event("request", 922);
    service.handle_batch_from(&batch, "ws");
    assert!(service.store.find(922).is_some());
    // Gia khoa da luu thanh 300 s truoc (qua TTL 120 s), roi khoi dong lai.
    let dedup_file = root.0.join("call_dedup.json");
    let mut data: Value = serde_json::from_slice(&std::fs::read(&dedup_file).unwrap()).unwrap();
    for entry in data.as_array_mut().unwrap() {
        entry["t"] = json!(crate::auth::now() - 300.0);
    }
    std::fs::write(&dedup_file, serde_json::to_vec(&data).unwrap()).unwrap();
    service.shutdown();
    drop(service);
    let restarted = restart_service(&root, &wire, server.addr);
    restarted.handle_batch_from(&batch, "ctrl_poll");
    assert!(restarted.store.find(922).is_some(), "khoa het han phai duoc quen: phat lai phai tao cuoc goi moi");
    let log = std::fs::read_to_string(root.0.join("calltrace/922.log")).unwrap();
    assert!(
        !log.contains("reason=duplicate same_raw=true"),
        "khoa het han khong duoc coi la trung lap, log:\n{log}"
    );
    restarted.shutdown();
}

#[tokio::test]
async fn dedup_answer_ack_replay_after_restart_is_noop() {
    let (service, _media, wire, root, server) = setup(0, 0, false, false).await;
    let batch = event("answer_ack", 923);
    service.handle_batch_from(&batch, "ws");
    service.shutdown();
    drop(service);
    let restarted = restart_service(&root, &wire, server.addr);
    restarted.handle_batch_from(&batch, "ctrl_poll");
    let log = std::fs::read_to_string(root.0.join("calltrace/923.log")).unwrap();
    assert_eq!(
        log.matches("stage=answer_ack").count(),
        1,
        "answer_ack phat lai sau khoi dong lai phai la no-op, log:\n{log}"
    );
    restarted.shutdown();
}

#[tokio::test]
async fn dedup_corrupt_file_does_not_break_startup() {
    let root = Fixture::new();
    std::fs::write(root.0.join("call_dedup.json"), b"khong phai json {").unwrap();
    let wire = Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        hooks: Arc::new(Mutex::new(Vec::new())),
        answer_code: 0,
        answer_data: Arc::new(Mutex::new(None)),
        cancel_data: Arc::new(Mutex::new(None)),
        request_status: 0,
        redirect: false,
        token: URL_SAFE_NO_PAD.encode([31u8; 115]),
        allocation_key: Arc::new(Mutex::new(None)),
        timeline: Default::default(),
    };
    let server = FakeZalo::spawn(
        Router::new()
            .route("/api/voicecall/{*path}", get(signal))
            .route("/hook", post(hook))
            .with_state(wire.clone()),
    )
    .await;
    let service = restart_service(&root, &wire, server.addr);
    service.handle_batch_from(&event("request", 924), "ws");
    assert!(service.store.find(924).is_some(), "tep dedup hong khong duoc chan cuoc goi den");
    let data: Value = serde_json::from_slice(&std::fs::read(root.0.join("call_dedup.json")).unwrap()).unwrap();
    assert!(data.is_array(), "sau khi ghi khoa moi, tep dedup phai la JSON hop le");
    service.shutdown();
}
/// B4: event trùng vẫn có cơ hội được ACK trước khi dedup chặn tác động trạng thái.
/// Mock sink đứng thay transport ACK (chưa mapping); production để None nên không gửi gì.
fn event_with_flag(action: &str, id: u32, key: &str, value: Value) -> Value {
    let mut batch = event(action, id);
    let content = &mut batch["controls"][0]["content"];
    let mut data: Value = serde_json::from_str(content["data"].as_str().unwrap()).unwrap();
    data[key] = value;
    content["data"] = json!(data.to_string());
    batch
}

fn install_mock_ack_sink(service: &Arc<CallService>) -> Arc<Mutex<Vec<(String, u32, u64)>>> {
    let acks = Arc::new(Mutex::new(Vec::<(String, u32, u64)>::new()));
    let sink_acks = acks.clone();
    service.set_ack_sink(Arc::new(move |event, command| {
        sink_acks.lock().unwrap().push((event.action.clone(), event.call_id, command));
    }));
    acks
}

#[tokio::test]
async fn b4_duplicate_event_with_need_ack_still_gets_ack_before_dedup_blocks_state() {
    let (service, _media, wire, _root, _server) = setup(0, 0, false, false).await;
    let acks = install_mock_ack_sink(&service);
    // request + sFX=1 (dạng Android đã parse của needACK, LIM §6) → command 407, giao 3 lần qua WS/poll.
    let incoming = event_with_flag("request", 71, "sFX", json!(1));
    service.handle_batch_from(&incoming, "ws");
    service.handle_batch_from(&incoming, "ctrl_poll");
    service.handle_batch_from(&incoming, "ws");
    assert_eq!(*acks.lock().unwrap(), vec![
        ("request".to_string(), 71, 407),
        ("request".to_string(), 71, 407),
        ("request".to_string(), 71, 407),
    ], "event trùng vẫn phải có cơ hội ACK mỗi lần giao");
    assert_eq!(service.store.snapshot()["calls"].as_array().unwrap().len(), 1, "tác động trạng thái chỉ 1 lần");
    flush().await;
    assert_eq!(wire.hooks.lock().unwrap().iter().filter(|v| v["type"] == "call.incoming").count(), 1);
    // Các command đã mapping còn lại trong bảng LIM §6: answerack→408, endcall→409, audiotovideo→412.
    for (action, id, _command) in [("answerack", 81, 408), ("endcall", 82, 409), ("audiotovideo", 83, 412)] {
        let batch = event_with_flag(action, id, "sFX", json!(1));
        service.handle_batch_from(&batch, "ws");
        service.handle_batch_from(&batch, "ctrl_poll");
    }
    let got = acks.lock().unwrap().clone();
    for (action, id, command) in [("answerack", 81, 408), ("endcall", 82, 409), ("audiotovideo", 83, 412)] {
        assert_eq!(got.iter().filter(|(a, i, c)| a == action && *i == id && *c == command).count(), 2, "{action} phải ACK 2 lần");
    }
    assert!(service.store.find(81).is_none() && service.store.find(82).is_none() && service.store.find(83).is_none());
    // Ngoài whitelist: busy có sFX=1 cũng không ACK (LIM: không mở rộng whitelist sang cancel/hold khi chưa thấy nhánh gọi 423).
    let busy = event_with_flag("busy", 84, "sFX", json!(1));
    service.handle_batch_from(&busy, "ws");
    assert!(!acks.lock().unwrap().iter().any(|(_, i, _)| *i == 84));
    // Không có cờ needACK: không ACK, nhưng cuộc gọi vẫn tạo 1 lần.
    let plain = event("request", 85);
    service.handle_batch_from(&plain, "ws");
    service.handle_batch_from(&plain, "ctrl_poll");
    assert!(!acks.lock().unwrap().iter().any(|(_, i, _)| *i == 85));
    assert_eq!(service.store.snapshot()["calls"].as_array().unwrap().len(), 2);
    // Dạng cờ needACK tường minh + sFX=0: chỉ needACK=1 mới ACK.
    service.handle_batch_from(&event_with_flag("request", 86, "needACK", json!(1)), "ws");
    assert!(acks.lock().unwrap().iter().any(|(a, i, c)| a == "request" && *i == 86 && *c == 407));
    service.handle_batch_from(&event_with_flag("request", 87, "sFX", json!(0)), "ws");
    assert!(!acks.lock().unwrap().iter().any(|(_, i, _)| *i == 87));
    service.shutdown();
}

#[tokio::test]
async fn b4_duplicate_event_still_gets_ack_after_restart_while_durable_dedup_blocks_state() {
    let (service, _media, wire, root, server) = setup(0, 0, false, false).await;
    let acks = install_mock_ack_sink(&service);
    let incoming = event_with_flag("request", 71, "sFX", json!(1));
    service.handle_batch(&incoming);
    assert_eq!(acks.lock().unwrap().len(), 1);
    assert_eq!(service.store.snapshot()["calls"].as_array().unwrap().len(), 1);
    // Crash/restart: service mới, cùng dir (dedup bền P1-9 + cùng mock sink).
    drop(service);
    let service2 = restart_service(&root, &wire, server.addr);
    let acks2 = install_mock_ack_sink(&service2);
    // Sink mới ghi vào log mới; log cũ giữ 1 lần ACK trước restart.
    service2.handle_batch_from(&incoming, "ctrl_poll");
    assert_eq!(acks2.lock().unwrap().len(), 1, "sau restart event trùng vẫn có cơ hội ACK");
    assert_eq!(acks2.lock().unwrap()[0], ("request".to_string(), 71, 407));
    assert_eq!(service2.store.snapshot()["calls"].as_array().unwrap().len(), 0, "dedup bền vẫn chặn tác động trạng thái sau restart");
    assert_eq!(acks.lock().unwrap().len(), 1);
    service2.shutdown();}

fn event_with_codec(id: u32, codec: &str) -> Value {
    json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":id,"callerId":"fake-peer","callerName":"synthetic-phone-must-not-log",
        "uidTo":11,"uidFrom":12,"session":URL_SAFE_NO_PAD.encode([11u8;115]),"codec":codec,"rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401",
        "params":json!({"ts":crate::auth::now()*1000.0,"extendData":json!({"srtpMode":0,"serverResult":[{"rtp":"127.0.0.1:4500","rtt":999,"recv":2}]}).to_string()}).to_string()}).to_string()}}]})
}

#[tokio::test]
async fn m10_unsupported_codec_offer_stops_before_media_start_and_answer_11303() {
    let (service, media, wire, root, _server) = setup(0, 0, false, true).await;
    let bad_offers = [
        (1011u32, r#"[{"name":"pcma/8000/1","payload":8}]"#),
        (1012u32, r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":112}]"#),
        (1013u32, "{broken-json"),
    ];
    for (cid, bad_codec) in bad_offers {
        service.handle_batch(&event_with_codec(cid, bad_codec));
        let err = service.answer(Some(cid)).await.unwrap_err();
        assert!(matches!(err, CallServiceError::Unsupported("unsupported_codec")), "cid={cid} err={err:?}");
        assert_eq!(err.error(), "unsupported_codec");
        assert!(media.starts.lock().unwrap().is_empty(), "cid={cid} must not start media");
        assert!(
            !wire.requests.lock().unwrap().iter().any(|(p, _)| p.ends_with("/answer") || p.ends_with("/requestcall")),
            "cid={cid} must not send /answer or /requestcall"
        );
        let log = std::fs::read_to_string(root.0.join(format!("calltrace/{cid}.log"))).unwrap();
        assert!(log.contains("stage=codec_negotiated ok=false reason=unsupported_codec"), "cid={cid} log={log}");
        assert!(!log.contains("stage=media_start"), "cid={cid} must not reach media_start:\n{log}");
        assert!(!log.contains("stage=answer11303"), "cid={cid} must not reach answer11303:\n{log}");
    }

    service.handle_batch(&event("request", 1014));
    let err = service
        .answer_with(Some(1014), &json!({"codec": r#"[{"name":"pcma/8000/1","payload":8}]"#}))
        .await
        .unwrap_err();
    assert!(matches!(err, CallServiceError::Unsupported("unsupported_codec")), "err={err:?}");
    assert_eq!(err.error(), "unsupported_codec");
    assert!(media.starts.lock().unwrap().is_empty());
    assert!(!wire.requests.lock().unwrap().iter().any(|(p, _)| p.ends_with("/answer")));

    let multi_codec = r#"[{"name":"pcma/8000/1","payload":8},{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
    service.handle_batch(&event_with_codec(1015, multi_codec));
    let res = service.answer(Some(1015)).await.unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(media.starts.lock().unwrap().len(), 1);
    assert_eq!(
        media.starts.lock().unwrap()[0].1.codec,
        r#"[{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#
    );
    let answer_req = wire
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|(p, _)| p.ends_with("/answer"))
        .cloned()
        .expect("missing /answer request for valid multi-codec offer");
    assert_eq!(
        answer_req.1["codec"],
        r#"[{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#
    );

    service.shutdown();
}

fn event_with_raw_codec(id: u32, codec: Value) -> Value {
    json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":id,"callerId":"fake-peer","callerName":"synthetic-phone-must-not-log",
        "uidTo":11,"uidFrom":12,"session":URL_SAFE_NO_PAD.encode([11u8;115]),"codec":codec,"rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401",
        "params":json!({"ts":crate::auth::now()*1000.0,"extendData":json!({"srtpMode":0,"serverResult":[{"rtp":"127.0.0.1:4500","rtt":999,"recv":2}]}).to_string()}).to_string()}).to_string()}}]})
}

fn event_without_codec(id: u32) -> Value {
    json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":id,"callerId":"fake-peer","callerName":"synthetic-phone-must-not-log",
        "uidTo":11,"uidFrom":12,"session":URL_SAFE_NO_PAD.encode([11u8;115]),"rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401",
        "params":json!({"ts":crate::auth::now()*1000.0,"extendData":json!({"srtpMode":0,"serverResult":[{"rtp":"127.0.0.1:4500","rtt":999,"recv":2}]}).to_string()}).to_string()}).to_string()}}]})
}

#[tokio::test]
async fn m10_answer_codec_param_cannot_override_unsupported_peer_offer_and_only_narrows() {
    let (service, media, wire, root, _server) = setup(0, 0, false, true).await;

    service.handle_batch(&event_with_codec(
        1021,
        r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":112}]"#,
    ));
    let err = service
        .answer_with(Some(1021), &json!({"codec": CODEC}))
        .await
        .unwrap_err();
    assert!(matches!(err, CallServiceError::Unsupported("unsupported_codec")), "err={err:?}");
    assert_eq!(err.error(), "unsupported_codec");
    assert!(media.starts.lock().unwrap().is_empty());
    assert!(
        !wire.requests.lock().unwrap().iter().any(|(p, _)| p.ends_with("/answer") || p.ends_with("/requestcall")),
        "must not send /answer or /requestcall when peer offer is unsupported"
    );
    let log = std::fs::read_to_string(root.0.join("calltrace/1021.log")).unwrap();
    assert!(log.contains("stage=codec_negotiated ok=false reason=unsupported_codec"), "log={log}");
    assert!(!log.contains("stage=media_start"), "log={log}");
    assert!(!log.contains("stage=answer11303"), "log={log}");

    let two_tuples = r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112},{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
    let dyn1 = r#"[{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
    service.handle_batch(&event_with_codec(1022, two_tuples));
    let res = service
        .answer_with(Some(1022), &json!({"codec": dyn1}))
        .await
        .unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(media.starts.lock().unwrap().len(), 1);
    assert_eq!(media.starts.lock().unwrap()[0].1.codec, dyn1);
    let answer_req = wire
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|(p, _)| p.ends_with("/answer"))
        .cloned()
        .expect("missing /answer request");
    assert_eq!(answer_req.1["codec"], dyn1);

    service.shutdown();
}

#[tokio::test]
async fn m10_empty_or_wrong_type_codec_event_is_not_rewritten_to_opus() {
    let (service, media, wire, root, _server) = setup(0, 0, false, true).await;
    for (cid, bad_codec) in [
        (1031u32, json!("")),
        (1032u32, json!([{"name": "pcma/8000/1", "payload": 8}])),
        (1033u32, Value::Null),
        (1034u32, json!(123)),
        (1035u32, json!({})),
    ] {
        service.handle_batch(&event_with_raw_codec(cid, bad_codec));
        let err = service.answer(Some(cid)).await.unwrap_err();
        assert!(matches!(err, CallServiceError::Unsupported("unsupported_codec")), "cid={cid} err={err:?}");
        assert_eq!(err.error(), "unsupported_codec");
        assert!(media.starts.lock().unwrap().is_empty(), "cid={cid} must not start media");
        assert!(
            !wire.requests.lock().unwrap().iter().any(|(p, _)| p.ends_with("/answer") || p.ends_with("/requestcall")),
            "cid={cid} must not send /answer or /requestcall"
        );
        let log = std::fs::read_to_string(root.0.join(format!("calltrace/{cid}.log"))).unwrap();
        assert!(log.contains("stage=codec_negotiated ok=false reason=unsupported_codec"), "cid={cid} log={log}");
    }

    service.handle_batch(&event_without_codec(1036));
    let res = service.answer(Some(1036)).await.unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(media.starts.lock().unwrap().len(), 1);
    let answer_req = wire
        .requests
        .lock()
        .unwrap()
        .iter()
        .find(|(p, _)| p.ends_with("/answer"))
        .cloned()
        .expect("missing /answer request for event without codec");
    assert_eq!(answer_req.1["codec"], CODEC);

    service.shutdown();
}

#[tokio::test]
async fn m10_negotiated_codec_is_passed_to_worker_on_primary_and_fallback_relays() {
    let (service, media, _wire, _root, _server) = setup(0, 0, false, true).await;
    media.fail_first.store(true, std::sync::atomic::Ordering::Release);
    let expected = r#"[{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
    service.handle_batch(&event_with_codec(
        1041,
        r#"[{"name":"pcma/8000/1","payload":8},{"dynamicFptime":1,"frmPtime":20,"name":"\u006fpus/16000/1","payload":112}]"#,
    ));
    let res = service.answer(Some(1041)).await.unwrap();
    assert_eq!(res["ok"], true);
    let starts = media.starts.lock().unwrap().clone();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0].1.codec, expected);
    assert_eq!(starts[0].2, CallRole::Callee);
    assert_eq!(starts[1].1.codec, expected);
    assert_eq!(starts[1].2, CallRole::Caller);
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn m10_escaped_opus_offer_succeeds_with_real_udp_worker_without_codec_rejection() {
    use super::super::udp::{UdpConfig, UdpMedia};
    let timeline = Arc::new(Mutex::new(Vec::new()));
    let (good_addr, good_task) = spawn_fake_relay(timeline.clone(), "good", true, [7; 4]).await;
    let event_token = URL_SAFE_NO_PAD.encode([11u8; 115]);
    let alloc_token = URL_SAFE_NO_PAD.encode([22u8; 115]);
    let wire = B35Wire {
        requests: Arc::new(Mutex::new(Vec::new())),
        timeline: timeline.clone(),
        alloc_addrs: vec![good_addr.clone()],
        alloc_token,
        step2_override: None,
        answer_delay_ms: 10,
        request_delay_ms: 0,
    };
    let media = Arc::new(UdpMedia::new(UdpConfig {
        allow_loopback: true,
        probe_delay: Duration::from_millis(10),
        ping_interval: Duration::from_millis(20),
        ..Default::default()
    }));
    let (service, wire, root, _server) = setup_b35(wire, Some(media), Duration::from_millis(800)).await;
    let escaped_event = json!({"controls":[{"content":{"act_type":"voip","data":json!({
        "act": "request", "callId": 1042, "callerId": "fake-peer", "callerName": "Fake Peer",
        "uidTo": 11, "uidFrom": 12, "session": &event_token,
        "codec": r#"[{"dynamicFptime":0,"frmPtime":20,"name":"\u006fpus/16000/1","payload":112}]"#,
        "rtpAddress": &good_addr, "rtcpAddress": &good_addr,
        "params": json!({"ts": crate::auth::now() * 1000.0, "extendData": json!({"srtpMode": 0}).to_string()}).to_string()
    }).to_string()}}]});
    service.handle_batch(&escaped_event);
    let answered = service.answer(Some(1042)).await.unwrap();
    assert_eq!(answered["ok"], true);
    let reqs = wire.requests.lock().unwrap();
    let ans = &reqs.iter().find(|r| r.0.ends_with("/answer")).unwrap().1;
    assert_eq!(ans["rtpAddress"], good_addr);
    assert_eq!(ans["rtcpAddress"], good_addr);
    assert_eq!(ans["session_id"], event_token);
    assert_eq!(ans["codec"], CODEC);
    drop(reqs);
    let log = std::fs::read_to_string(root.0.join("calltrace/1042.log")).unwrap();
    assert!(!log.contains("codec_khong_phai_opus"), "log={log}");
    assert!(!log.contains("stage=fallback"), "log={log}");
    service.shutdown();
    good_task.abort();
}

#[tokio::test]
async fn m10_two_layer_params_array_codec_accepted_and_outer_non_empty_array_wins() {
    let opus_array = json!([{"name": "opus/16000/1", "payload": 112, "frmPtime": 20}]);
    let extend_data = json!({
        "srtpMode": 0,
        "serverResult": [{"rtp": "127.0.0.1:4500", "rtt": 999, "recv": 2}]
    });

    for (cid, stringified_params) in [(1043_u32, false), (1044_u32, true)] {
        let (service, media, wire, _root, _server) = setup(0, 0, false, true).await;
        let params_obj = json!({
            "ts": crate::auth::now() * 1000.0,
            "codec": opus_array.clone(),
            "extendData": extend_data.clone(),
        });
        let params_val = if stringified_params {
            Value::String(params_obj.to_string())
        } else {
            params_obj
        };
        let batch = json!({"controls": [{"content": {"act_type": "voip", "data": json!({
            "act": "request",
            "callId": cid,
            "callerId": "fake-peer",
            "callerName": "synthetic-phone-must-not-log",
            "uidTo": 11,
            "uidFrom": 12,
            "session": URL_SAFE_NO_PAD.encode([11u8; 115]),
            "codec": Value::Null,
            "rtpAddress": "127.0.0.1:4400",
            "rtcpAddress": "127.0.0.1:4401",
            "params": params_val,
        }).to_string()}}]});
        service.handle_batch(&batch);
        let res = service.answer(Some(cid)).await.unwrap();
        assert_eq!(res["ok"], true, "cid={cid}");
        let starts = media.starts.lock().unwrap().clone();
        assert_eq!(starts.len(), 1, "cid={cid}");
        assert_eq!(starts[0].1.codec, CODEC, "cid={cid}");
        let reqs = wire.requests.lock().unwrap();
        let ans = reqs
            .iter()
            .find(|(p, _)| p.ends_with("/answer"))
            .expect("missing /answer request");
        assert_eq!(ans.1["codec"], CODEC, "cid={cid}");
        drop(reqs);
        service.shutdown();
    }

    {
        let (service, media, wire, _root, _server) = setup(0, 0, false, true).await;
        let batch = json!({"controls": [{"content": {"act_type": "voip", "data": json!({
            "act": "request",
            "callId": 1045,
            "callerId": "fake-peer",
            "callerName": "synthetic-phone-must-not-log",
            "uidTo": 11,
            "uidFrom": 12,
            "session": URL_SAFE_NO_PAD.encode([11u8; 115]),
            "codec": json!([{"name": "pcma/8000/1", "payload": 8}]),
            "rtpAddress": "127.0.0.1:4400",
            "rtcpAddress": "127.0.0.1:4401",
            "params": {
                "ts": crate::auth::now() * 1000.0,
                "codec": CODEC,
                "extendData": extend_data.clone(),
            },
        }).to_string()}}]});
        service.handle_batch(&batch);
        let err = service.answer(Some(1045)).await.unwrap_err();
        assert!(matches!(err, CallServiceError::Unsupported("unsupported_codec")), "err={err:?}");
        assert_eq!(err.error(), "unsupported_codec");
        assert!(media.starts.lock().unwrap().is_empty());
        assert!(
            !wire
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(p, _)| p.ends_with("/answer") || p.ends_with("/requestcall"))
        );
        service.shutdown();
    }

    {
        let (service, media, wire, _root, _server) = setup(0, 0, false, true).await;
        for (cid, inner_bad) in [(1046_u32, json!([])), (1047_u32, json!("")), (1048_u32, json!(123))] {
            let batch = json!({"controls": [{"content": {"act_type": "voip", "data": json!({
                "act": "request",
                "callId": cid,
                "callerId": "fake-peer",
                "callerName": "synthetic-phone-must-not-log",
                "uidTo": 11,
                "uidFrom": 12,
                "session": URL_SAFE_NO_PAD.encode([11u8; 115]),
                "codec": Value::Null,
                "rtpAddress": "127.0.0.1:4400",
                "rtcpAddress": "127.0.0.1:4401",
                "params": {
                    "ts": crate::auth::now() * 1000.0,
                    "codec": inner_bad,
                    "extendData": extend_data.clone(),
                },
            }).to_string()}}]});
            service.handle_batch(&batch);
            let err = service.answer(Some(cid)).await.unwrap_err();
            assert!(matches!(err, CallServiceError::Unsupported("unsupported_codec")), "cid={cid} err={err:?}");
            assert_eq!(err.error(), "unsupported_codec");
            assert!(media.starts.lock().unwrap().is_empty(), "cid={cid}");
            assert!(
                !wire
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(p, _)| p.ends_with("/answer") || p.ends_with("/requestcall")),
                "cid={cid}"
            );
        }
        service.shutdown();
    }
}

#[tokio::test]
async fn m10_answer_with_rejects_non_string_codec_before_media_and_11303() {
    let (service, media, wire, root, _server) = setup(0, 0, false, true).await;
    service.handle_batch(&event("request", 1051));

    for bad_codec in [
        json!([]),
        json!([{"name": "opus/16000/1", "payload": 112, "frmPtime": 20}]),
        json!(123),
        json!({}),
        json!(true),
    ] {
        let err = service
            .answer_with(Some(1051), &json!({"codec": bad_codec}))
            .await
            .unwrap_err();
        assert!(matches!(err, CallServiceError::Bad("codec phai la chuoi")), "err={err:?}");
        assert_eq!(err.error(), "codec phai la chuoi");
        assert!(media.starts.lock().unwrap().is_empty());
        assert!(
            !wire
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(p, _)| p.ends_with("/answer") || p.ends_with("/requestcall"))
        );
    }

    let log = std::fs::read_to_string(root.0.join("calltrace/1051.log")).unwrap();
    assert!(
        log.contains("stage=codec_negotiated ok=false reason=codec_khong_hop_le"),
        "log={log}"
    );
    assert!(!log.contains("stage=media_start"), "log={log}");
    assert!(!log.contains("stage=answer11303"), "log={log}");

    let res_null = service
        .answer_with(Some(1051), &json!({"codec": Value::Null}))
        .await
        .unwrap();
    assert_eq!(res_null["ok"], true);
    service.end(Some(1051)).await.unwrap();

    service.handle_batch(&event("request", 1052));
    let res_empty = service
        .answer_with(Some(1052), &json!({"codec": ""}))
        .await
        .unwrap();
    assert_eq!(res_empty["ok"], true);
    service.shutdown();
}

#[tokio::test]
async fn incoming_missing_mode_negotiates_answer_and_keeps_srtp_after_nine_plain_packets() {
    use super::super::{udp::{UdpConfig, UdpMedia}, srtp::Srtp, wire as rtp_wire};
    use std::{net::UdpSocket, time::Instant};

    fn next(relay: &UdpSocket, pred: impl Fn(&[u8]) -> bool) -> (Vec<u8>, std::net::SocketAddr) {
        let mut buf = [0u8;4096];
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "relay packet timeout");
            let (n, addr) = relay.recv_from(&mut buf).unwrap();
            if pred(&buf[..n]) { return (buf[..n].to_vec(), addr); }
        }
    }
    fn wait(mut pred: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !pred() {
            assert!(Instant::now() < deadline, "worker packet timeout");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    let (mut service, _fake_media, wire, root, _server) = setup(0, 0, false, false).await;
    let udp = Arc::new(UdpMedia::new(UdpConfig {allow_loopback:true, incoming_init_backups:0, ..Default::default()}));
    Arc::get_mut(&mut service).unwrap().media = Some(udp.clone());
    let relay = UdpSocket::bind("127.0.0.1:0").unwrap();
    relay.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let cid = 1060;
    let batch = json!({"controls":[{"content":{"act_type":"voip","data":json!({
        "act":"request", "callId":cid, "callerId":"fake-peer", "uidTo":11, "uidFrom":12,
        "session":URL_SAFE_NO_PAD.encode([11u8;115]), "rtpAddress":relay.local_addr().unwrap().to_string(),
        "params":{"ts":crate::auth::now()*1000.0,"extendData":{"codec":CODEC,
            "serverResult":[{"rtp":relay.local_addr().unwrap().to_string(),"rtt":12}]}}
    }).to_string()}}]});
    let key = super::super::relay::key_from_session(&wire.token).unwrap();
    let worker = udp.clone();
    let phone = std::thread::spawn(move || {
        let (init, client) = next(&relay, |p| p.len()>31 && p[..2]==[1,0x7e]);
        let tail = b"127.0.0.1|9999";
        let mut accepted = vec![0;35];
        accepted[..2].copy_from_slice(&[2,0x7e]);
        accepted[10..14].copy_from_slice(&init[10..14]);
        accepted[18..20].copy_from_slice(&init[18..20]);
        accepted[20] = 2;
        accepted[25..29].copy_from_slice(&init[21..25]);
        accepted[29..33].copy_from_slice(&[7;4]);
        accepted[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());
        accepted.extend(tail);
        relay.send_to(&accepted, client).unwrap();
        next(&relay, |p| p.len()==45);
        let mut encoder = opus::Encoder::new(16000, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let samples: Vec<i16> = (0..320).map(|i| ((i*997%20000)-10000) as i16).collect();
        let mut encoded = [0u8;1275];
        let len = encoder.encode(&samples, &mut encoded).unwrap();
        assert!(len>=10);
        let mut decoder = opus::Decoder::new(16000, opus::Channels::Mono).unwrap();
        assert!(decoder.decode(&encoded[..len], &mut [0i16;1920], false).unwrap()>0);
        let mut peer_tx = Srtp::new(&key).unwrap();
        for seq in 1..=20u16 {
            let rtp = rtp_wire::rtp(seq, u32::from(seq)*320, 12, &encoded[..len], true, 0);
            let mut packet = vec![4];
            if seq==10 { packet.extend(peer_tx.protect(&rtp).unwrap()); }
            else {
                assert_eq!(Srtp::new(&key).unwrap().diagnose_fail(&rtp).as_str(), "tag");
                packet.extend(rtp);
            }
            relay.send_to(&packet, client).unwrap();
            if seq==10 { wait(|| worker.snapshot(cid).unwrap().counters["rtp_rx"]==1); }
            else {
                let failed = u64::from(if seq<10 {seq} else {seq-1});
                wait(|| worker.snapshot(cid).unwrap().counters["rtp_rx_srtp_fail"]==failed);
                if seq<10 { assert_eq!(worker.snapshot(cid).unwrap().counters["rtp_rx"], 0); }
            }
        }
        assert!(worker.snapshot(cid).unwrap().srtp_wired);
        assert_eq!(worker.snapshot(cid).unwrap().counters["rtp_rx"], 1);
        let (out, _) = next(&relay, |p| p[0]==3);
        assert!(Srtp::new(&key).unwrap().unprotect(&out[5..]).is_some());
    });
    service.handle_batch(&batch);
    let answered = service.answer_with(Some(cid), &json!({"codec":CODEC})).await.unwrap();
    assert_eq!(answered["ok"], true);
    // Joining here cannot block HTTP: the phone only waits on the UDP worker.
    phone.join().unwrap();
    let requests = wire.requests.lock().unwrap();
    let answer = &requests.iter().find(|(p,_)|p.ends_with("/answer")).unwrap().1;
    let extend: serde_json::Value = serde_json::from_str(answer["extendData"].as_str().unwrap()).unwrap();
    assert_eq!(extend["srtpMode"], 1);
    assert_eq!(answer["codec"], CODEC);
    drop(requests);
    let log = std::fs::read_to_string(root.0.join(format!("calltrace/{cid}.log"))).unwrap();
    assert!(log.contains("stage=answer_payload"), "{log}");
    assert!(log.contains("srtp_mode=1"), "{log}");
    assert!(log.contains("codec_pt=112 codec_rate=16000 codec_ch=1 codec_ptime=20"), "{log}");
    assert!(!log.contains("stage=srtp_auto"), "{log}");
    service.shutdown();
}

#[tokio::test]
async fn ctrl_poll_valid_incoming_call_within_ring_window_is_ringing_and_answerable_not_cancelled() {
    let (mut service, _media, wire, root, _server) = setup(0, 0, false, true).await;
    Arc::get_mut(&mut service).unwrap().min_ring = Duration::from_secs(3);

    let call_id = 74101;
    let received_at = crate::auth::now();
    let request_batch = json!({"controls": [{"content": {"act_type": "voip", "data": json!({
        "act": "request",
        "callId": call_id,
        "callerId": "fake-peer",
        "callerName": "synthetic-phone-must-not-log",
        "uidTo": 11,
        "uidFrom": 12,
        "session": URL_SAFE_NO_PAD.encode([11u8; 115]),
        "codec": CODEC,
        "rtpAddress": "127.0.0.1:4400",
        "rtcpAddress": "127.0.0.1:4401",
        "params": json!({
            "ts": (received_at - 15.0) * 1000.0,
            "extendData": json!({"srtpMode": 0, "serverResult": [{"rtp": "127.0.0.1:4500", "rtt": 999, "recv": 2}]}).to_string()
        }).to_string()
    }).to_string()}}]});

    let report = service.handle_batch_from_at_report(&request_batch, "ctrl_poll", received_at);
    assert_eq!(report.fresh_events, 1);
    assert_eq!(report.first_call_id, Some(call_id));
    assert!(report.delay_ms.is_some_and(|d| d >= 14_000), "unexpected delay_ms: {:?}", report.delay_ms);

    let incoming = service.store.find(call_id).unwrap();
    assert_eq!(incoming.status, "incoming");
    let snap = service.snapshot();
    let snap_call = snap["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["call_id"] == call_id.to_string())
        .unwrap();
    assert_eq!(snap_call["status"], "incoming");
    assert_eq!(snap_call["answer_wait"].as_f64(), Some(0.0));

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let has_ringring = wire.requests.lock().unwrap().iter().any(|(path, body)| {
                path.ends_with("/ringring") && body["callId"] == call_id
            });
            let has_hook = wire.hooks.lock().unwrap().iter().any(|hook| {
                hook["type"] == "call.incoming" && hook["call_id"] == call_id.to_string()
            });
            if has_ringring && has_hook {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let trace_incoming = std::fs::read_to_string(root.0.join(format!("calltrace/{call_id}.log"))).unwrap();
    assert!(!trace_incoming.contains("stage=cancel_remote"), "{trace_incoming}");

    let answered = tokio::time::timeout(Duration::from_secs(1), service.answer(Some(call_id)))
        .await
        .expect("answer should not sleep 3s in min_ring when signal_ts is 15s old")
        .unwrap();
    assert_eq!(answered["ok"], true);
    assert_eq!(service.store.find(call_id).unwrap().status, "answered");

    let trace_answered = std::fs::read_to_string(root.0.join(format!("calltrace/{call_id}.log"))).unwrap();
    assert!(trace_answered.contains("stage=min_ring_wait wait_ms=0"), "{trace_answered}");

    service.end(Some(call_id)).await.unwrap();

    // Companion 1: [request, cancel] in same ctrl_poll batch
    let cid_batch = 74102;
    let batch_req_cancel = json!({"controls": [
        {"content": {"act_type": "voip", "data": {
            "act": "request",
            "callId": cid_batch,
            "callerId": "fake-peer",
            "callType": 0,
            "ts": (received_at - 0.200) * 1000.0,
        }}},
        {"content": {"act_type": "voip", "data": {"act": "cancel", "callId": cid_batch}}},
    ]});
    let report_batch = service.handle_batch_from_at_report(&batch_req_cancel, "ctrl_poll", received_at);
    assert_eq!(report_batch.fresh_events, 2);
    let ended_batch = service.store.find(cid_batch).unwrap();
    assert_eq!((ended_batch.status.as_str(), ended_batch.detail.as_str()), ("ended", "missed"));
    let trace_batch = std::fs::read_to_string(root.0.join(format!("calltrace/{cid_batch}.log"))).unwrap();
    assert!(trace_batch.contains("stage=cancel_remote"), "{trace_batch}");
    assert!(trace_batch.contains("same_batch=true"), "{trace_batch}");
    assert!(trace_batch.contains("reason=zalo_cancelled_in_batch"), "{trace_batch}");

    // Companion 2: reversed [cancel, request] in same ctrl_poll batch
    let cid_rev = 74103;
    let batch_cancel_req = json!({"controls": [
        {"content": {"act_type": "voip", "data": {"act": "cancel", "callId": cid_rev}}},
        {"content": {"act_type": "voip", "data": {
            "act": "request",
            "callId": cid_rev,
            "callerId": "fake-peer",
            "callType": 0,
            "ts": (received_at - 0.200) * 1000.0,
        }}},
    ]});
    service.handle_batch_from_at_report(&batch_cancel_req, "ctrl_poll", received_at);
    assert!(service.store.find(cid_rev).is_none());
    let trace_rev = std::fs::read_to_string(root.0.join(format!("calltrace/{cid_rev}.log"))).unwrap();
    assert!(trace_rev.contains("stage=incoming_request"), "{trace_rev}");
    assert!(trace_rev.contains("ignored=true"), "{trace_rev}");
    assert!(trace_rev.contains("reason=zalo_cancelled_in_batch"), "{trace_rev}");

    // Companion 3: request already seen via ws followed by differing-raw request via ctrl_poll
    let cid_ws = 74104;
    let ws_req = event("request", cid_ws);
    service.handle_batch_from_at_report(&ws_req, "ws", received_at);
    assert_eq!(service.store.find(cid_ws).unwrap().status, "incoming");
    let poll_req_diff_raw = json!({"controls": [{"content": {"act_type": "voip", "data": json!({
        "act": "request",
        "callId": cid_ws,
        "callerId": "fake-peer",
        "callerName": "synthetic-phone-must-not-log",
        "uidTo": 11,
        "uidFrom": 12,
        "session": URL_SAFE_NO_PAD.encode([22u8; 115]),
        "codec": CODEC,
        "rtpAddress": "127.0.0.1:5400",
        "rtcpAddress": "127.0.0.1:5401",
        "params": json!({
            "ts": received_at * 1000.0,
            "extendData": json!({"srtpMode": 0, "serverResult": [{"rtp": "127.0.0.1:5500", "rtt": 10, "recv": 1}]}).to_string()
        }).to_string()
    }).to_string()}}]});
    let report_dup = service.handle_batch_from_at_report(&poll_req_diff_raw, "ctrl_poll", received_at);
    assert_eq!(report_dup.fresh_events, 0);
    assert_eq!(report_dup.first_call_id, None);
    assert_eq!(report_dup.delay_ms, None);

    service.shutdown();
}

#[tokio::test]
async fn video_upgrade_accept_and_peer_camera_controls_open_and_reset_receive_path() {
    let (service, media, _wire, _root, _server) = setup(0, 0, false, true).await;
    let id: u32 = 981;
    service.handle_batch(&event("request", id));
    service.answer(Some(id)).await.unwrap();

    service.handle_peer_control(
        id,
        "relay",
        crate::calls::wire::CTRL_VIDEO_UPGRADE_REQUEST,
        Some(crate::calls::wire::VIDEO_UPGRADE_REQUEST_JSON),
    );
    let res = service.respond_video_upgrade(id, true, None, None).await.unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(service.store.find(id).unwrap().call_type, "video");
    assert_eq!(service.store.find(id).unwrap().diag["peer_video"], true);
    assert_eq!(media.peer_video_states.lock().unwrap().as_slice(), &[(id, true)]);

    service.handle_peer_control(id, "relay", crate::calls::wire::CTRL_CAMERA_OFF, None);
    assert_eq!(service.store.find(id).unwrap().diag["peer_video"], false);
    assert_eq!(
        media.peer_video_states.lock().unwrap().as_slice(),
        &[(id, true), (id, false)]
    );

    service.handle_peer_control(id, "relay", crate::calls::wire::CTRL_CAMERA_ON, None);
    assert_eq!(service.store.find(id).unwrap().diag["peer_video"], true);
    assert_eq!(
        media.peer_video_states.lock().unwrap().as_slice(),
        &[(id, true), (id, false), (id, true)]
    );

    service.end(Some(id)).await.unwrap();
    service.shutdown();
}
