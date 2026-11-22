use std::{collections::HashMap, path::Path, sync::{Arc, Mutex, atomic::{AtomicU32, Ordering}}, time::{Duration, Instant}};

use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

use super::{CallRole, CallStore, MediaEvent, MediaOptions, MediaTransport, RelayInfo,answer_mode::AnswerModes,trace::CallTrace};
use crate::{events::EventHub, webhooks::Webhooks, zalo::chat::{self, Chat}};

const CODEC: &str = "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]";
const MAX_INCOMING_AGE: f64 = 120.0;
static CALL_COUNTER:AtomicU32=AtomicU32::new(0);


#[derive(Clone, Debug)]
pub struct CallEvent {
    pub action: String,
    pub call_id: u32,
    pub caller_id: String,
    pub caller_name: String,
    pub call_type: i64,
    pub session_id: String,
    pub codec: String,
    pub rtp_address: String,
    pub rtcp_address: String,
    pub timestamp: Option<f64>,
    pub raw: Value,
}

#[derive(Clone, Debug, Default)]
pub struct IncomingOffer {
    pub caller_id: String,
    pub session_id: String,
    pub codec: String,
    pub rtp_address: String,
    pub rtcp_address: String,
    pub call_type: i64,
    pub received_at: f64,
    pub ringring_sent: bool,
}

#[derive(Default)]
struct EventDedup { seen: HashMap<String, Instant> }

pub struct CallService {
    pub store: Arc<CallStore>,
    chat: Arc<Chat>,
    hooks: Arc<Webhooks>,
    events: Arc<EventHub>,
    own: String,
    offers: Mutex<HashMap<u32, IncomingOffer>>,
    incoming_raw:Mutex<HashMap<u32,Value>>,
    event_dedup: Mutex<EventDedup>,
    batch_gate:Mutex<()>,
    answer_gate: AsyncMutex<()>,
    answered_results: Mutex<HashMap<u32, Value>>,
    media: Option<Arc<dyn MediaTransport>>,
    min_ring: Duration,
    connect_wait:Duration,
    ring_timeout:Duration,
    answer_order:u8,
    answer_retry:bool,
    early_p2p:bool,
    modes:Arc<AnswerModes>,
    trace:Arc<CallTrace>,
    media_sessions:Mutex<HashMap<u32,(RelayInfo,CallRole,Arc<()>)>>,
    connected:Mutex<HashMap<u32,tokio::sync::watch::Sender<bool>>>,
    device_options:Mutex<HashMap<u32,Value>>,
    media_state:Mutex<HashMap<u32,super::media::MediaState>>,
}

impl CallService {
    pub fn new(chat: Arc<Chat>, hooks: Arc<Webhooks>, events: Arc<EventHub>, media: Option<Arc<dyn MediaTransport>>,dir:&Path) -> Arc<Self> {
        Arc::new(Self { own: chat.own(), chat, hooks, events, store: Arc::new(CallStore::default()),
            offers: Mutex::new(HashMap::new()),incoming_raw:Mutex::new(HashMap::new()), event_dedup: Mutex::new(EventDedup::default()),batch_gate:Mutex::new(()),
            answer_gate: AsyncMutex::new(()), answered_results: Mutex::new(HashMap::new()), media,
            min_ring:env_seconds("ZALO_PC_INCOMING_MIN_RING_SECONDS",3.0,15.0),connect_wait:env_seconds("ZALO_PC_INCOMING_CONNECT_WAIT",3.0,30.0),ring_timeout:Duration::from_secs(super::RING_TIMEOUT_SECONDS),
            answer_order:[("ZALO_PC_INCOMING_ANSWER_FIRST",1),("ZALO_PC_INCOMING_ANSWER_PARALLEL",2),("ZALO_PC_INCOMING_ANSWER_AFTER_INIT",3)]
                .into_iter().find_map(|(flag,mode)|(std::env::var(flag).as_deref()==Ok("1")).then_some(mode)).unwrap_or(0),
            answer_retry:std::env::var("ZALO_PC_INCOMING_ANSWER_RETRY").as_deref()==Ok("1"),
            early_p2p:std::env::var("ZALO_PC_INCOMING_EARLY_P2P").as_deref()==Ok("1"),
            modes:Arc::new(AnswerModes::new(dir)),trace:Arc::new(CallTrace::new(dir)),media_sessions:Mutex::new(HashMap::new()),connected:Mutex::new(HashMap::new()),device_options:Mutex::new(HashMap::new()),media_state:Mutex::new(HashMap::new()) })
    }

    #[cfg(test)]
    pub fn with_min_ring(self: &Arc<Self>, duration: Duration) -> Arc<Self> {
        Arc::new(Self { own: self.own.clone(), chat: self.chat.clone(), hooks: self.hooks.clone(), events: self.events.clone(),
            store: self.store.clone(), offers: Mutex::new(self.offers.lock().unwrap().clone()),incoming_raw:Mutex::new(self.incoming_raw.lock().unwrap().clone()),
            event_dedup: Mutex::new(EventDedup::default()),batch_gate:Mutex::new(()), answer_gate: AsyncMutex::new(()), answered_results: Mutex::new(HashMap::new()),
            media: self.media.clone(), min_ring: duration,connect_wait:Duration::ZERO,ring_timeout:self.ring_timeout,
            answer_order:self.answer_order,answer_retry:self.answer_retry,early_p2p:self.early_p2p,
            modes:self.modes.clone(),trace:self.trace.clone(),media_sessions:Mutex::new(HashMap::new()),connected:Mutex::new(HashMap::new()),device_options:Mutex::new(HashMap::new()),media_state:Mutex::new(HashMap::new()) })
    }

    pub fn parse_events(batch: &Value) -> Vec<CallEvent> {
        let Some(controls) = batch["controls"].as_array() else { return Vec::new(); };
        let mut out = Vec::new();
        for control in controls {
            let content = &control["content"];
            if !content.is_object() || content["act_type"] != "voip" { continue; }
            let Some(root) = as_object(&content["data"]) else { continue; };
            let layers = super::relay::layers(&root);
            let Some(action) = field(&layers, &["act", "type"]).or_else(|| Some(content["act"].clone())).and_then(|value|value_text(&value)).filter(|s| !s.is_empty()) else { continue; };
            let Some(call_id) = field(&layers, &["callId", "call_id", "id"]).and_then(call_id) else { continue; };
            let caller = field(&layers, &["uidN", "callerId", "uidFrom", "fromId", "hostCall"]).and_then(|value|value_text(&value)).unwrap_or_default();
            if action == "request" && caller.is_empty() { continue; }
            let call_type = event_call_type(&layers);
            let session_id = field(&layers, &["session", "sessId"]).and_then(|value|value_text(&value)).filter(|s| !s.is_empty())
                .or_else(|| layers.iter().find_map(|layer| as_object(&layer["callSetting"]).and_then(|v| value_text(v.get("session")?)))).unwrap_or_default();
            let rtp = event_address(&layers, true);
            let rtcp = event_address(&layers, false);
            let timestamp = field(&layers, &["ts"]).and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok()));
            let dedup_raw = root.clone();
            out.push(CallEvent { action, call_id, caller_id: caller,
                caller_name: field(&layers, &["callerName", "caller_name", "name", "displayName"]).and_then(|value|value_text(&value)).unwrap_or_default(),
                call_type, session_id,
                codec: field(&layers, &["codec"]).and_then(|value|value_text(&value)).unwrap_or_default(),
                rtp_address: rtp.clone(), rtcp_address: if rtcp.is_empty() { rtp } else { rtcp }, timestamp, raw: dedup_raw });
        }
        out
    }

    /// Process call controls identically whether they arrived through WS or either poll.
    pub fn handle_batch(self: &Arc<Self>, batch: &Value) {
        if !self.chat.is_active(){return;}
        let _batch=self.batch_gate.lock().unwrap();
        for event in Self::parse_events(batch) {
            if self.duplicate(&event) { continue; }
            match event.action.replace('_', "").replace('-', "").to_ascii_lowercase().as_str() {
                "request" => self.incoming_request(event),
                "grouprequest"=>{
                    let layers=super::relay::layers(&event.raw);
                    let group=field(&layers,&["groupId","group_id","grid","gid"]).and_then(|value|value_text(&value)).unwrap_or_else(||event.caller_id.clone());
                    if let Some(entry)=self.store.group_incoming(event.call_id,&event.caller_name,&group,crate::auth::now()){self.changed(&entry,"incoming");}
                },
                "answer" => self.peer_answer(event.call_id),
                "onoffcamera"=>{
                    let layers=super::relay::layers(&event.raw);
                    if let Some(on)=layers.iter().rev().find_map(|v|v["type"].as_i64().or_else(||v["type"].as_str()?.parse().ok())).filter(|n|matches!(n,0|1)) {
                        self.peer_video(event.call_id,on==1,true);
                        if let Some(media)=&self.media {
                            let on=media.snapshot(event.call_id).and_then(|state|state.video).is_some_and(|video|video["alive"]==true);
                            let _=media.camera_state(event.call_id,on);
                        }
                    }
                },
                "audiotovideo"|"requestaudio2video"=>{
                    let layers=super::relay::layers(&event.raw);
                    let status=field(&layers,&["status"]).and_then(|v|v.as_i64().or_else(||v.as_str()?.parse().ok())).unwrap_or(1);
                    if status==1{self.video_request(event.call_id);}else if status==2{self.store.diagnostic(event.call_id,json!({"video_accepted":true}));}
                },
                "cancel" | "cancelcall" | "end" | "endcall" | "groupcancel" | "groupcancelcall" | "groupend" | "groupendcall" => self.peer_end(event.call_id, &event.action),
                _ => (),
            }
        }
    }

    fn duplicate(&self, event: &CallEvent) -> bool {
        let key = crate::auth::digest(&format!("{}|{}|{}", event.action, event.call_id, event.raw));
        let mut dedup = self.event_dedup.lock().unwrap();
        dedup.seen.retain(|_, at| at.elapsed() < Duration::from_secs(120));
        if dedup.seen.contains_key(&key) { return true; }
        if dedup.seen.len() >= 4000 {
            if let Some(oldest) = dedup.seen.iter().min_by_key(|(_, at)| **at).map(|(key, _)| key.clone()) { dedup.seen.remove(&oldest); }
        }
        dedup.seen.insert(key, Instant::now()); false
    }

    fn incoming_request(self: &Arc<Self>, event: CallEvent) {
        if self.store.has_call(event.call_id){return;}
        if let Some(ts) = event.timestamp {
            let seconds = if ts > 1e11 { ts / 1000.0 } else { ts };
            let max_age=env_seconds("ZALO_PC_INCOMING_MAX_AGE",MAX_INCOMING_AGE,86400.0).as_secs_f64();
            if max_age>0.0&&seconds > 1e9 && crate::auth::now() - seconds > max_age { return; }
        }
        let now = crate::auth::now();
        let call_type = if event.call_type == 1 { "video" } else { "user" };
        if let Some(active)=self.store.active() {
            let active_id=active.call_id.parse::<u32>().unwrap();
            if matches!(active.status.as_str(),"sent"|"answered")&&self.media_sessions.lock().unwrap().contains_key(&active_id) {
                if let Some(entry)=self.store.busy(event.call_id,&event.caller_name,&event.caller_id,call_type,now) {
                    self.changed(&entry,"ended");let chat=self.chat.clone();
                    tokio::spawn(async move {let _=chat.voicecall("cancel",json!({"callerId":event.caller_id,"callId":event.call_id,"callType":1,"status":0,"imei":chat.device()})).await;let _=chat.voicecall("endcall",json!({"uidTo":event.caller_id,"callId":event.call_id,"status":3,"imei":chat.device()})).await;});
                }return;
            }
            self.finish(active_id,"superseded_by_new_call");
        }
        let Some(entry) = self.store.incoming(event.call_id, &if event.caller_name.is_empty() { event.caller_id.clone() } else { event.caller_name.clone() }, &event.caller_id, call_type, now) else { return; };
        self.answered_results.lock().unwrap().remove(&event.call_id);
        self.incoming_raw.lock().unwrap().insert(event.call_id,event.raw.clone());
        self.offers.lock().unwrap().insert(event.call_id, IncomingOffer { caller_id: event.caller_id.clone(), session_id: event.session_id,
            codec: if event.codec.is_empty() { CODEC.into() } else { event.codec }, rtp_address: event.rtp_address, rtcp_address: event.rtcp_address,
            call_type: event.call_type, received_at: now, ringring_sent: false });
        self.changed(&entry, "incoming");
        let chat = self.chat.clone();
        let caller_id = event.caller_id;
        let call_id = event.call_id;
        let imei = chat.device().to_owned();
        let weak=Arc::downgrade(self);
        tokio::spawn(async move { if chat.voicecall("ringring", json!({"callerId":caller_id,"callId":call_id,"status":0,"imei":imei})).await.is_ok(){if let Some(service)=weak.upgrade(){if let Some(offer)=service.offers.lock().unwrap().get_mut(&call_id){offer.ringring_sent=true;}}} });
    }

    fn peer_answer(self:&Arc<Self>, call_id: u32) {
        self.peer_answer_source(call_id,"sync");
    }

    fn peer_answer_source(self:&Arc<Self>,call_id:u32,source:&str) {
        self.transition_peer_answer(call_id,source,false);
    }

    fn transition_peer_answer(self:&Arc<Self>,call_id:u32,source:&str,allow_incoming:bool) {
        let Some(before) = self.store.find(call_id) else { return; };
        if before.status!="sent"&&!(allow_incoming&&before.status=="incoming") { return; }
        let Some((entry,changed)) = self.store.transition_answered(call_id, source, crate::auth::now()) else { return; };
        if !changed{return;}
        if let Some(media)=&self.media {media.mark_answered(call_id);}
        self.auto_media_devices(call_id);
        self.changed(&entry, "answered");
        if !allow_incoming||before.direction=="out" {
            let chat = self.chat.clone(); let peer = before.thread_id;
            let imei = chat.device().to_owned();
            tokio::spawn(async move { let _ = chat.voicecall("answerack", json!({"calleeId":peer,"callId":call_id,"status":0,"imei":imei})).await; });
        }
    }

    pub fn mark_answered_api(self:&Arc<Self>,requested:Option<u32>)->Option<Value> {
        let target=requested.and_then(|id|self.store.find(id).filter(|call|matches!(call.status.as_str(),"sent"|"answered")))
            .or_else(||self.store.active())?;
        let call_id=target.call_id.parse::<u32>().ok()?;
        self.transition_peer_answer(call_id,"api",true);
        let entry=self.store.find(call_id).filter(|call|call.status=="answered")?;
        Some(json!({"ok":true,"call_id":call_id,"status":entry.status,"answered_at":entry.answered_at,"answer_source":entry.answer_source}))
    }

    fn peer_end(&self, call_id: u32, action: &str) {
        let Some(before) = self.store.find(call_id) else { return; };
        let reason = if before.status == "incoming" { "missed" }
            else if action.to_ascii_lowercase().contains("cancel") { "peer_declined" } else { "peer_ended" };
        self.finish(call_id,reason);
    }

    fn finish(&self,call_id:u32,reason:&str)->Option<super::CallEntry> {
        let entry=self.store.end(call_id,reason,crate::auth::now())?;
        let final_media=self.media.as_ref().and_then(|m|m.snapshot(call_id));
        self.offers.lock().unwrap().remove(&call_id);self.incoming_raw.lock().unwrap().remove(&call_id);
        self.media_sessions.lock().unwrap().remove(&call_id);self.connected.lock().unwrap().remove(&call_id);
        self.device_options.lock().unwrap().remove(&call_id);self.media_state.lock().unwrap().remove(&call_id);
        if let Some(media)=&self.media {let _=media.stop(call_id);}
        self.changed(&entry,"ended");
        if let Some(status)=logend_status(&entry) {
            let chat=self.chat.clone();let partner=entry.thread_id.clone();let role=entry.direction!="in";
            let duration=entry.answered_at.map(|at|(entry.ended_at.unwrap_or(at)-at).max(0.0).round() as u64).unwrap_or(0);
            let state=final_media.unwrap_or_default();
            let logdata=json!({"Codec":["opus/16000/1","20"],"NewZRTC":1,"RxTotalPkt":state.counters["rtp_rx"].as_u64().unwrap_or(0),
                "TxTotalPkt":state.counters["rtp_tx"].as_u64().unwrap_or(0),"SrtpMode":u8::from(state.srtp_wired),"sysInfo":"zalo-rs"}).to_string();
            if let Ok(runtime)=tokio::runtime::Handle::try_current(){runtime.spawn(async move {let _=chat.voicecall("logendcall",json!({"call_id":call_id,"partner_id":partner,"status":status,"logdata":logdata,"duration":duration,"role":role,"imei":chat.device()})).await;});}
        }
        Some(entry)
    }

    pub fn shutdown(&self) {
        for call in self.live_calls(){self.finish(call.call_id.parse().unwrap(),"session_ended");}
    }

    fn live_calls(&self)->Vec<super::CallEntry> {
        self.store.snapshot()["calls"].as_array().into_iter().flatten().filter_map(|v|serde_json::from_value::<super::CallEntry>(v.clone()).ok())
            .filter(|call|super::LIVE_STATUSES.contains(&call.status.as_str())).collect()
    }

    pub fn snapshot(&self)->Value {
        let mut value=self.store.snapshot();
        if let Some(calls)=value["calls"].as_array_mut(){for call in calls {
            if call["status"]=="incoming" {
                let remaining=(call["started_at"].as_f64().unwrap_or(0.0)+self.min_ring.as_secs_f64()-crate::auth::now()).max(0.0);
                call["answer_wait"]=json!((remaining*10.0).round()/10.0);
            }
            if let Some(id)=call["call_id"].as_str().and_then(|s|s.parse::<u32>().ok()) {
                if self.media_sessions.lock().unwrap().contains_key(&id) {
                    let state=self.media.as_ref().and_then(|m|m.snapshot(id)).unwrap_or_else(||self.media_state.lock().unwrap().get(&id).cloned().unwrap_or_default());
                    let settings=self.call_devices(id,super::devices::defaults());
                    call["media"]=json!({"srtp":if state.srtp_wired{"wired"}else{"not-wired"},"mic":state.mic,"speaker":state.speaker,"video":state.video,
                        "gain":{"mic":settings["mic_gain"],"speaker":settings["speaker_gain"]},"settling":false});
                    if let Some(token)=state.audio_token {call["media"]["audio_token"]=json!(token);}
                    if let Some(token)=state.video_token {call["media"]["video_token"]=json!(token);}
                    if let Some(video)=state.peer_video {call["media"]["peer_video"]=video;}
                    if state.counters.is_object(){call["media"]["counters"]=state.counters;}
                }
            }
        }}
        let active_id=value["active"]["call_id"].as_str().map(str::to_owned);
        if let Some(active_id)=active_id {
            if let Some(active)=value["calls"].as_array().and_then(|calls|calls.iter().find(|call|call["call_id"]==active_id)).cloned(){value["active"]=active;}
        }
        value
    }

    fn changed(&self, entry: &super::CallEntry, suffix: &str) {
        self.trace.record(entry,suffix);
        let now = crate::auth::now();
        self.events.publish_for(&self.own,json!({"type":"call","at":now}));
        let mut payload = json!({"event":"call","type":format!("call.{suffix}"),"account_id":self.own,"account":self.own,"sent_at":now as u64,
            "call_id":entry.call_id,"thread_id":entry.thread_id,"peer":entry.peer,"call_type":entry.call_type,
            "status":entry.status,"started_at":entry.started_at,"ended_at":entry.ended_at});
        if !entry.detail.is_empty() { payload["detail"]=json!(entry.detail);payload["end_reason"] = json!(entry.detail); }
        if suffix=="incoming" {payload["contact_status"]=json!("unknown");payload["call_type_raw"]=json!(if entry.call_type=="video"{1}else{0});}
        if entry.call_type=="group"{payload["group"]=json!(true);payload["group_id"]=json!(entry.thread_id);}
        if !entry.answer_source.is_empty() { payload["answer_source"] = json!(entry.answer_source); }
        self.hooks.enqueue("call", payload);
    }

    fn peer_video(self:&Arc<Self>,id:u32,enabled:bool,request:bool) {
        let Some(call)=self.store.find(id).filter(|call|call.status=="answered")else{return;};
        let changed=call.diag["peer_video"]!=json!(enabled);
        self.store.diagnostic(id,json!({"peer_video":enabled}));
        if request {if let Some(media)=&self.media{media.peer_video_state(id,enabled);}}
        if changed {self.events.publish_for(&self.own,json!({"type":"call","at":crate::auth::now()}));if enabled&&request&&call.call_type!="video"{self.video_request(id);}}
    }
    fn video_request(self:&Arc<Self>,id:u32) {
        let Some(call)=self.store.find(id).filter(|call|call.status=="answered")else{return;};
        self.events.publish_for(&self.own,json!({"type":"call","at":crate::auth::now()}));
        self.hooks.enqueue("call",json!({"event":"call","type":"call.answered","account_id":self.own,"sent_at":crate::auth::now() as u64,
            "call_id":call.call_id,"thread_id":call.thread_id,"peer":call.peer,"call_type":call.call_type,"status":"video_request",
            "started_at":call.started_at,"ended_at":call.ended_at,"answer_source":call.answer_source,"contact_status":"unknown"}));
        let settings=self.call_devices(id,Value::Null);
        if settings["auto_video_on_request"]==true {
            let at=call.answered_at;
            let weak=Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(settings["auto_video_delay"].as_u64().unwrap_or(0))).await;
                let Some(service)=weak.upgrade() else{return;};
                if service.store.find(id).is_some_and(|entry|entry.status=="answered"&&entry.answered_at==at) {
                    let settings=service.call_devices(id,Value::Null);
                    let _=service.control_media(id,"start","accept_video",settings).await;
                }
            });
        }
    }

    pub async fn request(self: &Arc<Self>, body: &Value) -> Result<Value, CallServiceError> {
        let callee = body.get("callee_id").and_then(Value::as_str).unwrap_or("").trim();
        if callee.is_empty() { return Err(CallServiceError::Bad("thieu callee_id")); }
        if body.get("type").and_then(Value::as_str).is_some_and(|kind| kind != "user") { return Err(CallServiceError::Unsupported("group_call_unsupported")); }
        CALL_COUNTER.fetch_max(crate::auth::now() as u32,Ordering::Relaxed);
        let call_id=loop {
            let id=CALL_COUNTER.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|old|old.checked_add(1)).map_err(|_|CallServiceError::BadGateway("call_id_exhausted"))?+1;
            if !self.store.has_call(id){break id;}
        };
        let peer = body.get("peer_name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(callee);
        let call_type = if body["video"] == true { "video" } else { "user" };
        let type_request = if call_type == "video" { 3 } else { 1 };
        let codec = body.get("codec").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(CODEC);
        let request_body = json!({"calleeId":callee,"callId":call_id,"codec":codec,"typeRequest":type_request,"imei":self.chat.device()});
        let allocation = match self.chat.voicecall("requestcall", request_body).await {
            Ok(data) => data,
            Err(error) => {
                let mut entry = self.store.error(call_id, peer, callee, call_type, public_error(&error), crate::auth::now());
                entry.error_kind=classify_error(&error).into();self.store.error_kind(call_id,&entry.error_kind);
                self.changed(&entry, "error");
                return Err(CallServiceError::Upstream(error));
            }
        };
        if !self.chat.is_active(){return Err(CallServiceError::Upstream(chat::Error::LoggedOut));}
        if allocation.get("status").and_then(Value::as_i64).is_some_and(|status| status != 0) {
            let mut entry = self.store.error(call_id, peer, callee, call_type, "server_rejected", crate::auth::now());
            entry.error_kind="server_rejected".into();self.store.error_kind(call_id,"server_rejected");
            self.changed(&entry, "error");
            return Err(CallServiceError::BadGateway("server_rejected"));
        }
        for active in self.live_calls(){
            let old_id=active.call_id.parse().unwrap();self.finish(old_id,"superseded_by_new_call");
            if active.call_type!="group"{let _=self.send_end(&active).await;}
        }
        let entry = self.store.outgoing(call_id, peer, callee, call_type, crate::auth::now());
        let shape = describe_shape(&allocation);
        let mut request_sent = false;
        let mut request_error = String::new();
        let mut rejected=false;
        if let Some(mut relay) = super::relay::allocation(&allocation) {
            if relay.session_id.is_empty()||relay.local_session.is_none(){
                self.store.request_result(call_id,false,"thieu_phien_media");self.changed(&self.store.find(call_id).unwrap(),"sent");
                return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":"thieu_phien_media"}));
            }
            let server_key=relay.srtp_key.is_some();
            relay.srtp_key=relay.srtp_key.or_else(||super::relay::key_from_session(&relay.session_id));
            let env_mode=std::env::var("ZALO_PC_SRTP").unwrap_or_default();let mode=body["srtp"].as_str().filter(|s|!s.is_empty()).unwrap_or(if env_mode.is_empty(){"sess"}else{&env_mode});
            if !server_key&&mode=="off"{relay.srtp_key=None;}
            if !server_key&&mode=="key" {let mut key=vec![0u8;30];getrandom::fill(&mut key).map_err(|_|CallServiceError::BadGateway("khong_tao_duoc_khoa_media"))?;relay.srtp_key=Some(key);}
            if self.media.is_some() {if let Err(error)=self.start_media(call_id,&relay,CallRole::Caller,false) {
                self.store.request_result(call_id,false,error.error());self.changed(&self.store.find(call_id).unwrap(),"sent");
                return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":error.error()}));
            }}
            let env_profile=std::env::var("ZALO_PC_EXTEND_PROFILE").unwrap_or_else(|_|"native".into());let profile=body["extend_profile"].as_str().filter(|s|!s.is_empty()).unwrap_or(&env_profile);
            let extend=super::relay::extend(&relay,profile,call_type=="video",false,&Value::Null,!server_key&&mode=="key");
            let request = json!({"calleeId":callee,"rtcpAddress":relay.rtcp_address,"rtpAddress":relay.rtp_address,
                "codec":codec,"session":relay.session_id,"callId":call_id,"imei":self.chat.device(),"extendData":extend,"subCommand":3});
            match self.chat.voicecall("request", request).await {
                Ok(response) => {rejected=response.get("status").and_then(Value::as_i64).is_some_and(|status|status!=0);request_sent=!rejected;if rejected{request_error="server_rejected".into();}},
                Err(error) => {rejected=matches!(error,chat::Error::Crypto(crate::zalo::crypto::Error::Inner(_)|crate::zalo::crypto::Error::Outer(_)));request_error=public_error(&error).into();},
            }
        } else { request_error = "thieu_relay_info".into(); }
        self.store.request_result(call_id, request_sent, &request_error);
        self.changed(&self.store.find(call_id).unwrap_or(entry), "sent");
        if rejected {
            self.finish(call_id,"server_rejected");let before=self.store.find(call_id).unwrap();let _=self.send_cancel(call_id,&before.thread_id).await;
            return Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":false,"request_error":request_error,"ended_reason":"server_rejected"}));
        }
        if request_sent { self.arm_ring_timeout(call_id); }
        Ok(json!({"ok":true,"call_id":call_id,"data_shape":shape,"request_sent":request_sent,"request_error":request_error}))
    }

    fn arm_ring_timeout(self: &Arc<Self>, call_id: u32) {
        let weak = Arc::downgrade(self);
        let delay=self.ring_timeout;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let Some(service) = weak.upgrade() else { return; };
            if service.store.find(call_id).is_none_or(|entry| entry.status != "sent") { return; }
            if let Some(entry) = service.finish(call_id, "ring_timeout") {
                let _=service.send_cancel(call_id,&entry.thread_id).await;
            }
        });
    }

    pub async fn answer(self: &Arc<Self>, requested: Option<u32>) -> Result<Value, CallServiceError> {
        self.answer_with(requested,&Value::Null).await
    }

    pub async fn answer_with(self: &Arc<Self>, requested: Option<u32>,body:&Value) -> Result<Value, CallServiceError> {
        let _guard = self.answer_gate.lock().await;
        if let Some(call_id) = requested {
            if let Some(result) = self.answered_results.lock().unwrap().get(&call_id).cloned() {
                let mut result = result; result["already"] = json!(true); return Ok(result);
            }
        }
        let active = self.store.snapshot()["active"].clone();
        let target = requested.and_then(|id| self.store.find(id)).filter(|call| call.status == "incoming")
            .or_else(|| serde_json::from_value::<super::CallEntry>(active).ok().filter(|call| call.status == "incoming"))
            .ok_or(CallServiceError::Business("no_incoming_call"))?;
        if target.call_type == "group" { return Err(CallServiceError::Unsupported("group_call_unsupported")); }
        let call_id = target.call_id.parse::<u32>().map_err(|_| CallServiceError::Business("no_incoming_call"))?;
        let remaining = (target.started_at + self.min_ring.as_secs_f64() - crate::auth::now()).max(0.0);
        if remaining > 0.0 { tokio::time::sleep(Duration::from_secs_f64(remaining)).await; }
        self.require_incoming(call_id)?;
        let mut offer = self.offers.lock().unwrap().get(&call_id).cloned().ok_or(CallServiceError::Business("no_incoming_call"))?;
        if let Some(codec)=body["codec"].as_str().filter(|s|!s.is_empty()){offer.codec=codec.into();}
        if !offer.ringring_sent {let _=self.chat.voicecall("ringring",json!({"callerId":offer.caller_id,"callId":call_id,"status":0,"imei":self.chat.device()})).await;}
        let raw=self.incoming_raw.lock().unwrap().get(&call_id).cloned().unwrap_or(Value::Null);
        let mode=self.modes.resolve(std::env::var("ZALO_PC_INCOMING_HOLD_MEDIA").ok().as_deref(),std::env::var("ZALO_PC_INCOMING_ANSWER_EARLY_BODY").ok().as_deref());
        let callee_enabled=std::env::var("ZALO_PC_INCOMING_CALLEE").as_deref()!=Ok("0");
        let has_event_relay=callee_enabled&&!offer.rtp_address.is_empty()&&!offer.session_id.is_empty();
        let skip=has_event_relay&&std::env::var("ZALO_PC_INCOMING_SKIP_11300").as_deref()==Ok("1");
        let allocation=if skip{Value::Null}else{self.chat.voicecall("requestcall", json!({"calleeId":offer.caller_id,"callId":call_id,"codec":offer.codec,"typeRequest":1,"imei":self.chat.device()})).await.map_err(CallServiceError::Upstream)?};
        if !self.chat.is_active(){return Err(CallServiceError::Upstream(chat::Error::LoggedOut));}
        self.require_incoming(call_id)?;
        let mut allocated=super::relay::allocation(&allocation).unwrap_or_default();
        // Negotiate the key once, independently of which relay variant starts.
        allocated.srtp_key=super::relay::incoming(&raw,&allocated).srtp_key;
        let event_relay=if has_event_relay {Some(super::relay::incoming(&raw,&allocated))}else{None};
        let use_event=event_relay.is_some()&&std::env::var("ZALO_PC_INCOMING_RELAY").as_deref()!=Ok("alloc");
        let mut relay=if use_event{event_relay.clone().unwrap()}else{allocated.clone()};
        if relay.rtp_address.is_empty(){if let Some(event)=event_relay.clone(){relay=event;}}
        let force=std::env::var("ZALO_PC_INCOMING_SRTP").unwrap_or_default();
        let forced_key=match force.as_str(){"off"=>Some(None),"event"=>Some(super::relay::key_from_session(&offer.session_id)),"alloc"=>Some(super::relay::key_from_session(&allocated.session_id)),_=>None};
        if let Some(key)=&forced_key{relay.srtp_key=key.clone();}
        if relay.rtp_address.is_empty()||relay.rtcp_address.is_empty()||relay.session_id.is_empty(){return Err(CallServiceError::Business("thieu_relay_info"));}
        let mut role=if has_event_relay&&relay.session_id==offer.session_id{CallRole::Callee}else{CallRole::Caller};
        let experiment=if role==CallRole::Callee&&self.media.is_some() {self.answer_order}else{0};
        let make_body=|relay:&RelayInfo,codec:&str,extend:String|json!({"callerId":offer.caller_id,"callId":call_id,"status":0,
            "codec":codec,"rtcpAddress":relay.rtcp_address,"rtpAddress":relay.rtp_address,
            "session_id":relay.session_id,"extendData":extend,"subCommand":3});
        let experimental_body=|relay:&RelayInfo| {
            let codec=if offer.codec.contains("opus"){format!("{CODEC}\n")}else{offer.codec.clone()};
            let mut extend=super::relay::native_extend(relay,target.call_type=="video",true,&raw);
            if self.early_p2p {
                let hosts=super::p2p::hosts();
                if let Some(port)=self.media.as_ref().and_then(|m|m.configure_p2p(call_id,&raw,&hosts)) {
                    let mut data:Value=serde_json::from_str(&extend).unwrap();
                    super::p2p::advertise(&mut data,&hosts,port);
                    extend=format!("{data}\n");
                }
            }
            make_body(relay,&codec,extend)
        };
        let start_transport=|relay:&mut RelayInfo,role:&mut CallRole|->Result<(),CallServiceError>{
            if self.media.is_none(){return Ok(());}
            let hold=has_event_relay&&mode.hold&&!matches!(experiment,1|2);
            if let Err(error)=self.start_media(call_id,relay,*role,hold) {
                let fallback=if *role==CallRole::Callee {(!allocated.rtp_address.is_empty()).then(||allocated.clone())}else{event_relay.clone()};
                let Some(fallback)=fallback else{return Err(error);};
                *role=if fallback.session_id==offer.session_id {CallRole::Callee}else{CallRole::Caller};
                *relay=fallback;
                if let Some(key)=&forced_key{relay.srtp_key=key.clone();}
                self.start_media(call_id,relay,*role,hold)?;
            }
            Ok(())
        };
        let mut early_response=None;
        match experiment {
            1=>{
                early_response=Some(self.experimental_answer(experimental_body(&relay)).await);
                self.require_incoming(call_id)?;
                start_transport(&mut relay,&mut role)?;
            }
            2=>{
                let body=experimental_body(&relay);
                let (early,started)=tokio::join!(self.experimental_answer(body),async{start_transport(&mut relay,&mut role)});
                started?;
                early_response=Some(early);
            }
            3=>{
                start_transport(&mut relay,&mut role)?;
                if let Some(mut sent)=self.media.as_ref().and_then(|m|m.initial_init(call_id)) {
                    if tokio::time::timeout(Duration::from_secs(2),sent.wait_for(|value|*value)).await.is_ok_and(|r|r.is_ok()) {
                        early_response=Some(self.experimental_answer(experimental_body(&relay)).await);
                    }
                }
            }
            _=>start_transport(&mut relay,&mut role)?,
        }
        let codec=if mode.early&&has_event_relay&&offer.codec.contains("opus") {format!("{CODEC}\n")}else{offer.codec.clone()};
        let early=mode.early&&has_event_relay;
        let mut extend=super::relay::native_extend(&relay,target.call_type=="video",early,&raw);
        if role==CallRole::Callee&&early_response.is_none() {
            let hosts=super::p2p::hosts();
            if let Some(port)=self.media.as_ref().and_then(|media|media.configure_p2p(call_id,&raw,&hosts)) {
                let mut data:Value=serde_json::from_str(&extend).unwrap();
                super::p2p::advertise(&mut data,&hosts,port);
                extend=format!("{}{}",data,if early{"\n"}else{""});
            }
        }
        let response = match early_response {
            Some(response)=>response,
            None=>self.experimental_answer(make_body(&relay,&codec,extend)).await,
        };
        // Release on every HTTP result, including errors; Init/ping remain independent.
        if let Some(media)=&self.media {let _=media.set_hold_media(call_id,false);}
        let warning = match response { Ok(_) => None, Err(chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101))) | chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(-101)))) => Some("zalo_answer_-101"),
            Err(error) => {self.stop_media(call_id);return Err(CallServiceError::Upstream(error));} };
        self.modes.record(mode,warning.is_some());
        let start=Instant::now();
        let receiver=self.connected.lock().unwrap().get(&call_id).map(|tx|tx.subscribe());
        let connected=if let Some(mut rx)=receiver {
            if *rx.borrow(){true}else{tokio::time::timeout(self.connect_wait,rx.wait_for(|connected|*connected)).await.is_ok_and(|result|result.is_ok())}
        }else{false};
        let Some(entry) = self.store.answered(call_id, "api", crate::auth::now()) else { self.stop_media(call_id);return Err(CallServiceError::Business("no_incoming_call")); };
        if let Some(media)=&self.media {media.mark_answered(call_id);}
        if warning.is_some(){self.trace.record(&entry,"warning");}
        self.changed(&entry, "answered");
        self.offers.lock().unwrap().remove(&call_id);
        let mut result = json!({"ok":true,"call_id":call_id,"status":entry.status,"answered_at":entry.answered_at,
            "answer_source":entry.answer_source,"connected":connected,"connect_wait_ms":start.elapsed().as_millis() as u64,"answer_mode":mode.step});
        if let Some(warning) = warning { result["warning"] = json!(warning); }
        let mut answered=self.answered_results.lock().unwrap();if answered.len()>=64{if let Some(id)=answered.keys().copied().min(){answered.remove(&id);}}answered.insert(call_id, result.clone());
        Ok(result)
    }

    fn require_incoming(&self,call_id:u32)->Result<(),CallServiceError>{
        if self.store.find(call_id).is_some_and(|entry|entry.status=="incoming"){Ok(())}else{Err(CallServiceError::Business("no_incoming_call"))}
    }

    async fn experimental_answer(&self,body:Value)->Result<Value,chat::Error> {
        match self.chat.voicecall("answer",body.clone()).await {
            Err(chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101))|crate::zalo::crypto::Error::Outer(Some(-101)))) if self.answer_retry=>
                self.chat.voicecall("answer",body).await,
            response=>response,
        }
    }

    fn stop_media(&self,call_id:u32) {
        self.media_sessions.lock().unwrap().remove(&call_id);self.connected.lock().unwrap().remove(&call_id);
        if let Some(media)=&self.media{let _=media.stop(call_id);}
    }

    pub async fn reject(&self, requested: Option<u32>) -> Result<Value, CallServiceError> {
        let target = requested.and_then(|id| self.store.find(id)).filter(|entry| entry.direction == "in" && entry.status == "incoming")
            .or_else(|| self.store.snapshot()["active"].as_object().and_then(|_| serde_json::from_value(self.store.snapshot()["active"].clone()).ok()).filter(|entry: &super::CallEntry| entry.direction == "in"&&entry.status=="incoming"))
            .ok_or(CallServiceError::Business("no_incoming_call"))?;
        let call_id = target.call_id.parse::<u32>().map_err(|_| CallServiceError::Business("no_incoming_call"))?;
        let offer = self.offers.lock().unwrap().remove(&call_id).unwrap_or_default();
        self.finish(call_id,"user_rejected").ok_or(CallServiceError::Business("no_incoming_call"))?;
        let answer = self.chat.voicecall("answer", json!({"callerId":offer.caller_id,"callId":call_id,"status":3,"codec":"[]\n",
            "rtcpAddress":"","rtpAddress":"","session_id":offer.session_id,"extendData":"{}\n","subCommand":3})).await;
        let mut zalo_ok = answer.is_ok(); let mut zalo_error = answer.err().map(|err| public_error(&err)).unwrap_or_default();
        if !zalo_ok {
            let cancelled = self.chat.voicecall("cancel", json!({"callerId":offer.caller_id,"callId":call_id,"callType":1,"status":0,"imei":self.chat.device()})).await;
            let ended_peer = self.chat.voicecall("endcall", json!({"uidTo":offer.caller_id,"callId":call_id,"status":3,"imei":self.chat.device()})).await;
            zalo_ok = cancelled.is_ok() && ended_peer.is_ok();
            if !zalo_ok { zalo_error = public_error(cancelled.as_ref().err().or(ended_peer.as_ref().err()).unwrap()); }
        }
        Ok(json!({"ok":true,"call_id":call_id,"ended_call_id":call_id,"zalo_ok":zalo_ok,"zalo_error":zalo_error}))
    }

    pub async fn end(&self, requested: Option<u32>) -> Result<Value, CallServiceError> {
        let target = requested.and_then(|id| self.store.find(id)).filter(|entry| matches!(entry.status.as_str(),"sent"|"answered"))
            .or_else(|| serde_json::from_value::<super::CallEntry>(self.store.snapshot()["active"].clone()).ok());
        let Some(target) = target else { return Ok(json!({"ok":true,"ended_call_id":null,"zalo_endcall_ok":false,"zalo_error":"no_live_call"})); };
        let call_id = target.call_id.parse::<u32>().map_err(|_| CallServiceError::Business("no_live_call"))?;
        if self.finish(call_id,"user_end").is_none(){return Ok(json!({"ok":true,"ended_call_id":null,"zalo_endcall_ok":false,"zalo_error":"no_live_call"}));}
        let result=self.send_end(&target).await;
        Ok(json!({"ok":true,"ended_call_id":call_id,"zalo_endcall_ok":result.is_ok(),"zalo_error":result.err().map(|err|public_error(&err)).unwrap_or_default()}))
    }

    async fn send_cancel(&self,call_id:u32,peer:&str)->Result<Value,chat::Error>{self.chat.voicecall("cancel",json!({"callerId":peer,"callId":call_id,"callType":1,"status":0,"imei":self.chat.device()})).await}
    async fn send_end(&self,entry:&super::CallEntry)->Result<Value,chat::Error>{
        let call_id=entry.call_id.parse::<u32>().unwrap();
        if entry.status=="sent"{self.send_cancel(call_id,&entry.thread_id).await}
        else{self.chat.voicecall("endcall",json!({"uidTo":entry.thread_id,"callId":call_id,"status":3,"imei":self.chat.device()})).await}
    }

    pub async fn upgrade_video(&self, call_id: u32) -> Result<(), CallServiceError> {
        let call=self.store.find(call_id).filter(|call|call.status=="answered").ok_or(CallServiceError::Business("chua_nghe_may"))?;
        self.chat.voicecall("requestaudio2video",json!({"uidTo":call.thread_id,"callId":call_id,"status":1})).await.map_err(CallServiceError::Upstream)?;
        Ok(())
    }

    pub fn active_call(&self, requested: Option<u32>) -> Option<super::CallEntry> {
        match requested {
            Some(id)=>self.store.find(id).filter(|call|matches!(call.status.as_str(),"sent"|"answered"|"incoming")),
            None=>self.store.active(),
        }
    }

    pub fn trace_list(&self)->Value { self.trace.list(&self.store) }
    pub fn trace_read(&self,call_id:&str)->Option<String> { self.trace.read(call_id) }

    pub fn call_devices(&self,call_id:u32,defaults:Value)->Value {self.device_options.lock().unwrap().get(&call_id).cloned().unwrap_or(defaults)}
    pub fn remember_devices(&self,call_id:u32,settings:Value) {self.device_options.lock().unwrap().insert(call_id,settings);}
    pub fn auto_media_devices(self:&Arc<Self>,call_id:u32) {
        let Some(call)=self.store.find(call_id).filter(|call|call.status=="answered") else{return;};
        let Some(mut settings)=self.device_options.lock().unwrap().get(&call_id).cloned()else{return;};
        if call.call_type=="video"&&settings["camera_url"].as_str().is_some_and(|url|!matches!(url,""|"off")) {
            let camera=settings.clone();
            let at=call.answered_at;
            let weak=Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let Some(service)=weak.upgrade() else{return;};
                if service.store.find(call_id).is_some_and(|entry|entry.status=="answered"&&entry.answered_at==at)
                    &&service.call_devices(call_id,Value::Null)["camera_url"]==camera["camera_url"] {
                    let _=service.control_media(call_id,"start","video",camera).await;
                }
            });
        }
        if settings["auto_mic"]==false {settings["mic_url"]=json!("");}
        settings["camera_url"]=json!(""); // Automatic device activation here is audio-only.
        if !["mic_url","speaker_url"].iter().any(|key|settings[*key].as_str().is_some_and(|s|!s.is_empty()&&s!="off")){return;}
        if let Some(media)=&self.media {if let Ok(state)=media.control(call_id,&super::media::MediaCommand {action:"start".into(),target:"both".into(),settings}){self.media_state.lock().unwrap().insert(call_id,state);}}
    }
    pub async fn control_media(&self,call_id:u32,action:&str,target:&str,settings:Value)->Result<Value,CallServiceError> {
        let call=self.store.find(call_id).filter(|call|matches!(call.status.as_str(),"sent"|"incoming"|"answered")).ok_or(CallServiceError::Business("no_live_call"))?;
        if action=="start"&&call.status!="answered"{return Err(CallServiceError::Business("chua_nghe_may"));}
        if !matches!(action,"status"|"standby") {
            if let Some(media)=&self.media {
                let state=media.control(call_id,&super::media::MediaCommand {action:action.into(),target:target.into(),settings:settings.clone()})
                    .map_err(|_|CallServiceError::Business("media_control_failed"))?;
                self.media_state.lock().unwrap().insert(call_id,state);
            }else if action=="start"{return Err(CallServiceError::Business("media_transport_chua_san_sang"));}
        }
        if action=="start"&&matches!(target,"upgrade"|"accept_video") {
            self.chat.voicecall("requestaudio2video",json!({"uidTo":call.thread_id,"callId":call_id,"status":if target=="upgrade"{1}else{2}})).await.map_err(CallServiceError::Upstream)?;
        }
        let mut remembered=settings.clone();
        if action=="stop"&&matches!(target,"video"|"both") {
            // A manual stop during the two-second automatic start delay cancels it.
            remembered["camera_url"]=json!("");
        }
        self.remember_devices(call_id,remembered);
        let state=self.media.as_ref().and_then(|m|m.snapshot(call_id)).unwrap_or_else(||self.media_state.lock().unwrap().get(&call_id).cloned().unwrap_or_default());
        Ok(json!({"ok":true,"call_id":call_id,"mic":state.mic,"speaker":state.speaker,"video":state.video,
            "gain":{"mic":settings["mic_gain"],"speaker":settings["speaker_gain"]}}))
    }

    pub fn media_start(self: &Arc<Self>, call_id: u32) -> Result<(), CallServiceError> {
        self.store.find(call_id).filter(|call| call.status == "answered").ok_or(CallServiceError::Business("chua_nghe_may"))?;
        if self.media.is_none() { return Err(CallServiceError::Business("media_transport_chua_san_sang")); }
        if !self.media_sessions.lock().unwrap().contains_key(&call_id){return Err(CallServiceError::Business("chua_co_media"));}
        Ok(())
    }

    fn start_media(self: &Arc<Self>, call_id: u32, relay: &RelayInfo, role: CallRole, hold: bool) -> Result<(), CallServiceError> {
        let Some(media) = &self.media else { return Ok(()); };
        let (connected,_)=tokio::sync::watch::channel(false);
        self.connected.lock().unwrap().insert(call_id,connected);
        let generation=Arc::new(());
        self.media_sessions.lock().unwrap().insert(call_id,(relay.clone(),role,generation.clone()));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        if media.start(call_id, relay, role, MediaOptions { enabled: true, hold_media: hold, init_all_relays: std::env::var("ZALO_PC_INCOMING_INIT_ALL").as_deref()==Ok("1") }, tx).is_err(){self.stop_media(call_id);return Err(CallServiceError::BadGateway("media_start_failed"));}
        if media.send_init(call_id).is_err(){self.stop_media(call_id);return Err(CallServiceError::BadGateway("media_init_failed"));}
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                let Some(service) = weak.upgrade() else { return; };
                if !service.media_sessions.lock().unwrap().get(&call_id).is_some_and(|(_,_,active)|Arc::ptr_eq(active,&generation)){return;}
                match event {
                    MediaEvent::FirstPhonePacket => {
                        if let Some(tx)=service.connected.lock().unwrap().get(&call_id){tx.send_replace(true);}
                        if service.store.find(call_id).is_some_and(|entry|entry.direction=="out"){service.peer_answer_source(call_id,"media");}
                    },
                    MediaEvent::PeerEnded => service.peer_end(call_id, "end"),
                    MediaEvent::MediaLost => {
                        let before=service.store.find(call_id);
                        if service.finish(call_id,"dead_media").is_some(){if let Some(before)=before{let _=service.send_end(&before).await;}}
                    }
                    MediaEvent::RelayDropped { index } => { service.store.diagnostic(call_id, json!({"relay_dropped":index})); }
                    MediaEvent::PeerVideo { enabled } => service.peer_video(call_id,enabled,false),
                    MediaEvent::LocalCamera { enabled } => {
                        let Some(call)=service.store.find(call_id).filter(|entry|entry.status=="answered") else{continue;};
                        let chat=service.chat.clone();
                        tokio::spawn(async move {
                            let _=chat.voicecall("conf",json!({"calleeId":call.thread_id,"callId":call_id,
                                "isOnCam":u8::from(enabled),"isOnMic":-1,"data":""})).await;
                        });
                    }
                }
            }
        });
        Ok(())
    }

    pub fn send_audio(&self, call_id: u32, bytes: &[u8]) -> Result<(), CallServiceError> {
        self.store.find(call_id).filter(|call| call.status == "answered").ok_or(CallServiceError::Business("chua_nghe_may"))?;
        let media=self.media.as_ref().ok_or(CallServiceError::Business("media_transport_chua_san_sang"))?;
        media.send_audio(call_id, bytes).map_err(|_| CallServiceError::BadGateway("media_send_failed"))?;
        Ok(())
    }
    pub fn subscribe_audio(&self,token:&str)->Option<tokio::sync::broadcast::Receiver<Vec<u8>>>{self.media.as_ref()?.subscribe_audio(token)}
    pub fn send_pcm(&self,id:u32,pcm:&[u8])->Result<(),super::media::MediaError>{self.media.as_ref().ok_or(super::media::MediaError::Control)?.send_pcm(id,pcm)}
    pub fn video_snapshot(&self,requested:Option<u32>)->Option<Option<Vec<u8>>>{
        let id=self.active_call(requested)?.call_id.parse().unwrap();
        let jpeg=self.media.as_ref().and_then(|media|media.video_snapshot(id)).flatten();
        self.active_call(Some(id))?;
        Some(jpeg)
    }
    pub fn subscribe_video(&self,token:&str)->Option<tokio::sync::watch::Receiver<Option<super::media::VideoPicture>>>{self.media.as_ref()?.subscribe_video(token)}
}

fn env_seconds(key:&str,default:f64,max:f64)->Duration {
    Duration::from_secs_f64(std::env::var(key).ok().and_then(|v|v.parse::<f64>().ok()).filter(|n|n.is_finite()).unwrap_or(default).clamp(0.0,max))
}

fn logend_status(entry:&super::CallEntry)->Option<u16> {
    if entry.call_type=="group"||entry.detail.starts_with("superseded")||entry.detail=="busy_rejected"{return None;}
    if entry.answered_at.is_some(){return Some(50);}
    if entry.direction=="in" {return entry.detail.starts_with("user_rejected").then_some(160);}
    Some(if entry.detail.starts_with("peer_declined"){160}else{103})
}

#[derive(Debug)]
pub enum CallServiceError { Bad(&'static str), Unsupported(&'static str), Business(&'static str), BadGateway(&'static str), Upstream(chat::Error) }

impl CallServiceError {
    pub fn error(&self) -> &str { match self { Self::Bad(code)|Self::Unsupported(code)|Self::Business(code)|Self::BadGateway(code)=>code,Self::Upstream(error)=>public_error(error) } }
}

fn public_error(error: &chat::Error) -> &'static str {
    match error {
        chat::Error::LoggedOut => "chua_dang_nhap",
        chat::Error::Http(crate::zalo::http::Error::BlockedUrl) => "url_zalo_bi_chan",
        chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(-101))) | chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101))) => "zalo_answer_-101",
        _ => "loi_tin_hieu_zalo",
    }
}

fn classify_error(error:&chat::Error)->&'static str {
    match error {
        chat::Error::Crypto(crate::zalo::crypto::Error::Inner(Some(-101))|crate::zalo::crypto::Error::Outer(Some(-101)))=>"already_answered",
        chat::Error::Crypto(crate::zalo::crypto::Error::Inner(_)|crate::zalo::crypto::Error::Outer(_))=>"server_rejected",
        chat::Error::Http(crate::zalo::http::Error::Timeout)=>"timeout",
        chat::Error::Http(crate::zalo::http::Error::Network)=>"network",_=>"unknown",
    }
}

fn describe_shape(value: &Value) -> String {
    match value {
        Value::Object(object) => format!("object({})", object.keys().cloned().collect::<Vec<_>>().join(",")),
        Value::Array(array) => format!("array({})", array.len()), Value::String(text) => format!("string({})", text.len()),
        Value::Null => "null".into(), Value::Bool(_) => "bool".into(), Value::Number(_) => "number".into(),
    }
}

fn as_object(value: &Value) -> Option<Value> {
    if value.is_object() { return Some(value.clone()); }
    value.as_str().and_then(|raw| serde_json::from_str::<Value>(raw).ok()).filter(Value::is_object)
}

fn value_text(value: &Value) -> Option<String> {
    match value { Value::String(text) => Some(text.clone()), Value::Number(number) => Some(number.to_string()), _ => None }
}

fn field(layers: &[Value], keys: &[&str]) -> Option<Value> {
    layers.iter().flat_map(|layer| keys.iter().filter_map(|key| layer.get(*key))).find(|value| !value.is_null() && value.as_str() != Some("")).cloned()
}

fn call_id(value: Value) -> Option<u32> {
    value.as_u64().or_else(||value.as_str()?.trim().parse::<u64>().ok()).filter(|id| (1..=u32::MAX as u64).contains(id)).map(|id|id as u32)
}

fn event_call_type(layers: &[Value]) -> i64 {
    for layer in layers {
        if let Some(extend) = layer.get("extendData").and_then(|v| v.as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).or_else(||Some(v.clone()))) {
            if let Some(kind) = extend.get("callType").and_then(|v|v.as_i64().or_else(||v.as_str()?.parse::<i64>().ok())) { return kind; }
        }
        if let Some(kind) = layer.get("callType").and_then(|v|v.as_i64().or_else(||v.as_str()?.parse::<i64>().ok())) { return kind; }
    }
    0
}

fn event_address(layers: &[Value], rtp: bool) -> String {
    let names = if rtp { ["rtpAddress", "rtpIP", "rtpServer"] } else { ["rtcpAddress", "rtcpIP", "rtcpServer"] };
    if let Some(value) = field(layers, &names).and_then(|value|value_text(&value)).filter(|value|!value.is_empty()) { return value; }
    for layer in layers {
        for key in ["servers", "serverAddr", "server", "rtp"] {
            if let Some(items) = layer.get(key).and_then(Value::as_array) {
                for item in items {
                    if item.is_object() {
                        let value = if rtp { item.get("rtpaddr").or_else(||item.get("rtp")).or_else(||item.get("ip")).or_else(||item.get("addr")) }
                            else { item.get("rtcpaddr").or_else(||item.get("rtcp")).or_else(||item.get("ip")).or_else(||item.get("addr")) };
                        if let Some(value) = value.and_then(value_text).filter(|value|!value.is_empty()) { return value; }
                    } else if let Some(value) = value_text(item).filter(|value|!value.is_empty()) { return value; }
                }
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::{State,Request},response::IntoResponse,routing::get,Json,Router};
    use crate::{test_support::{FakeZalo,Fixture},zalo::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session}};

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    #[derive(Clone,Default)]
    struct Wire { requests: Arc<Mutex<Vec<(String,Value,String,String)>>> }

    async fn fake_signal(State(wire):State<Wire>, request:Request)->axum::response::Response {
        let uri=request.uri().clone();
        let cookie=request.headers().get(axum::http::header::COOKIE).unwrap().to_str().unwrap().to_owned();
        let parsed=reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
        let query:HashMap<_,_>=parsed.query_pairs().into_owned().collect();
        let params=query["params"].clone();
        let body=crypto::postlogin(&json!({"data":params}),KEY).unwrap();
        let path=uri.path().to_owned();
        wire.requests.lock().unwrap().push((path.clone(),body,query.get("zpw_type").cloned().unwrap_or_default(),cookie));
        let response=if path.ends_with("requestcall") { json!({"sessId":"synthetic-relay-session","fromId":21,"toId":22,"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"}]}) } else { json!({"ok":true}) };
        Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":response})).unwrap()})).into_response()
    }

    async fn service()->(Arc<CallService>,Wire,Fixture,FakeZalo) {
        let root=Fixture::new();
        let wire=Wire::default();
        let server=FakeZalo::spawn(Router::new().route("/api/voicecall/{*path}",get(fake_signal)).with_state(wire.clone())).await;
        let endpoints=ZaloEndpoints::loopback(server.addr);
        let mut http=ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap();http.session_cookie("zpw_sek","fake-cookie").unwrap();
        let session:Session=serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":KEY,"device_id":"synthetic-device","uid":"fake-own","client":"pc"})).unwrap();
        let chat=Arc::new(Chat::new(Arc::new(http),endpoints,session,(24,697),Arc::new(std::sync::atomic::AtomicBool::new(true)),Arc::new(crate::zalo::file_async::FileAsync::default())));
        let hooks=Webhooks::open(&root.0,&json!({}));
        let service=CallService::new(chat,hooks,Arc::new(EventHub::default()),None,&root.0);
        (service,wire,root,server)
    }

    #[test]
    fn parses_nested_ctrl_events_and_relay_info_without_guessing_ids() {
        let batch=json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","params":json!({"callId":"123","callerId":"fake-peer","callerName":"Caller","session":"synthetic-session","codec":"synthetic-codec","rtpAddress":"127.0.0.1:4200","rtcpAddress":"127.0.0.1:4201","extendData":{"callType":1}}).to_string()}).to_string()}}]});
        let parsed=CallService::parse_events(&batch);assert_eq!(parsed.len(),1);
        assert_eq!((parsed[0].call_id,parsed[0].caller_id.as_str(),parsed[0].call_type),(123,"fake-peer",1));
        assert_eq!(parsed[0].rtp_address,"127.0.0.1:4200");assert_eq!(parsed[0].session_id,"synthetic-session");
        assert!(CallService::parse_events(&json!({"controls":[{"content":{"act_type":"voip","data":"{\"act\":\"request\",\"callId\":0,\"callerId\":\"fake\"}"}}]})).is_empty());
        let relay=super::super::relay::allocation(&json!({"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"}],"sessId":"synthetic-session"})).unwrap();
        assert_eq!(relay.rtcp_address,"127.0.0.1:4201");
    }

    #[tokio::test]
    async fn outgoing_then_incoming_answer_and_peer_end_use_fake_voicecall_signals() {
        let (service,wire,_root,_server)=service().await;
        let outgoing=service.request(&json!({"callee_id":"fake-outgoing-peer","peer_name":"Synthetic peer"})).await.unwrap();
        let outgoing_id=outgoing["call_id"].as_u64().unwrap();assert!(outgoing_id<=u32::MAX as u64);assert_eq!(outgoing["request_sent"],true);
        let incoming=json!({"controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":77,"callerId":"fake-incoming-peer","callerName":"Synthetic caller","session":"synthetic-session","codec":CODEC,"rtpAddress":"127.0.0.1:4300","rtcpAddress":"127.0.0.1:4301"}).to_string()}}]});
        service.handle_batch(&incoming);service.handle_batch(&incoming);
        assert_eq!(service.store.snapshot()["calls"].as_array().unwrap().iter().filter(|call|call["call_id"]=="77").count(),1);
        let answer=service.with_min_ring(Duration::ZERO).answer(Some(77)).await.unwrap();
        assert_eq!(answer["ok"],true);assert_eq!(answer["connected"],false);
        service.handle_batch(&json!({"controls":[{"content":{"act_type":"voip","data":"{\"act\":\"end_call\",\"callId\":77}"}}]}));
        assert_eq!(service.store.find(77).unwrap().detail,"peer_ended");
        tokio::time::timeout(Duration::from_secs(2),async {loop {
            if wire.requests.lock().unwrap().iter().any(|(path,_,_,_)|path.ends_with("logendcall")){break;}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }}).await.unwrap();
        let signals=wire.requests.lock().unwrap().clone();
        let history:Vec<_>=signals.iter().filter(|(path,_,_,_)|path.ends_with("logendcall")).collect();assert_eq!(history.len(),1);
        assert_eq!(history[0].1["call_id"],77);assert_eq!(history[0].1["status"],50);assert_eq!(history[0].1["role"],false);
        let counters:Value=serde_json::from_str(history[0].1["logdata"].as_str().unwrap()).unwrap();assert_eq!(counters["RxTotalPkt"],0);assert_eq!(counters["TxTotalPkt"],0);
        assert!(signals.iter().any(|(path,body,identity,cookie)|path.ends_with("requestcall")&&body["calleeId"]=="fake-outgoing-peer"&&identity=="24"&&cookie=="zpw_sek=fake-cookie"));
        assert!(signals.iter().any(|(path,body,_,_)|path.ends_with("request")&&body["callId"]==outgoing_id));
        assert!(signals.iter().any(|(path,body,_,_)|path.ends_with("answer")&&body["callId"]==77&&body["session_id"]=="synthetic-session"));
        assert!(signals.iter().any(|(path,body,_,_)|path.ends_with("ringring")&&body["callId"]==77));
        assert!(signals.iter().filter(|(path,_,_,_)|path.ends_with("requestcall")).all(|(_,body,_,_)|!body.to_string().contains("synthetic-session")));
    }
}

#[cfg(test)]
#[path="signaling_tests.rs"]
mod signaling_tests;
