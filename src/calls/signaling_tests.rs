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
    state:Mutex<Option<super::super::media::MediaState>>,
}
impl MediaTransport for FakeMedia {
    fn start(&self,id:u32,relay:&RelayInfo,role:CallRole,options:MediaOptions,events:tokio::sync::mpsc::UnboundedSender<MediaEvent>)->Result<(),MediaError>{
        self.starts.lock().unwrap().push((id,relay.clone(),role,options));self.events.lock().unwrap().insert(id,events);self.actions.lock().unwrap().push("start".into());Ok(())
    }
    fn send_init(&self,id:u32)->Result<(),MediaError>{self.actions.lock().unwrap().push("init".into());if self.first{self.emit(id,MediaEvent::FirstPhonePacket);}Ok(())}
    fn initial_init(&self,_:u32)->Option<tokio::sync::watch::Receiver<bool>>{Some(tokio::sync::watch::channel(true).1)}
    fn set_hold_media(&self,_:u32,hold:bool)->Result<(),MediaError>{self.actions.lock().unwrap().push(format!("hold={hold}"));Ok(())}
    fn stop(&self,id:u32)->Result<(),MediaError>{self.actions.lock().unwrap().push(format!("stop={id}"));self.events.lock().unwrap().remove(&id);Ok(())}
    fn send_audio(&self,_:u32,audio:&[u8])->Result<(),MediaError>{*self.audio.lock().unwrap()=audio.to_vec();Ok(())}
    fn snapshot(&self,_:u32)->Option<super::super::media::MediaState>{self.state.lock().unwrap().clone()}
    fn control(&self,_:u32,command:&super::super::media::MediaCommand)->Result<super::super::media::MediaState,MediaError>{
        self.actions.lock().unwrap().push(format!("{}:{}",command.action,command.target));
        Ok(super::super::media::MediaState {mic:if command.action=="start"{Some(json!({"alive":true}))}else{None},..Default::default()})
    }
}
impl FakeMedia {
    fn emit(&self,id:u32,event:MediaEvent){if let Some(tx)=self.events.lock().unwrap().get(&id){let _=tx.send(event);}}
}
#[derive(Clone)]
struct Wire {requests:Arc<Mutex<Vec<(String,Value)>>>,hooks:Arc<Mutex<Vec<Value>>>,answer_code:i64,request_status:i64,redirect:bool,token:String,allocation_key:Arc<Mutex<Option<String>>>,timeline:Arc<Mutex<Vec<String>>>}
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
        else if path.ends_with("/request"){json!({"status":wire.request_status})}else{json!({"ok":true})};
    if path.ends_with("/requestcall"){if let Some(key)=wire.allocation_key.lock().unwrap().as_ref(){response["srtpKey"]=json!(key);}}
    Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":code,"data":response})).unwrap()})).into_response()
}
async fn hook(State(wire):State<Wire>,headers:axum::http::HeaderMap,Json(body):Json<Value>){assert!(!headers.contains_key(axum::http::header::COOKIE));wire.hooks.lock().unwrap().push(body);}
async fn setup(answer_code:i64,request_status:i64,redirect:bool,first:bool)->(Arc<CallService>,Arc<FakeMedia>,Wire,Fixture,FakeZalo) {
    let root=Fixture::new();let wire=Wire {requests:Arc::new(Mutex::new(Vec::new())),hooks:Arc::new(Mutex::new(Vec::new())),answer_code,request_status,redirect,token:URL_SAFE_NO_PAD.encode([31u8;115]),allocation_key:Arc::new(Mutex::new(None)),timeline:Default::default()};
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
    for target in ["accept_video","upgrade"] {assert_eq!(service.control_media(95,"start",target,json!({"camera_url":""})).await.unwrap()["ok"],true);}
    let requests=wire.requests.lock().unwrap();let upgrades:Vec<_>=requests.iter().filter(|(path,_)|path.ends_with("requestaudio2video")).collect();
    assert_eq!(upgrades.len(),2);assert_eq!(upgrades[0].1,json!({"uidTo":"fake-peer","callId":95,"status":2}));assert_eq!(upgrades[1].1["status"],1);drop(requests);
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
    let settings=json!({"auto_video_on_request":true,"auto_video_delay":1,"camera_url":"test"});
    service.remember_devices(98,settings.clone());service.video_request(98);
    service.control_media(98,"stop","video",settings).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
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
