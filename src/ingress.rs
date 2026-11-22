use std::{collections::HashMap, sync::{Arc,Mutex}, time::{Duration,Instant}};
use serde_json::{Value,json};
use crate::{auth, events::EventHub, store::{self,Store,first}, webhooks::Webhooks, zalo::cursor::text};

pub fn parsed(value: &Value) -> Value {
    value.as_str().and_then(|s|serde_json::from_str(s).ok()).unwrap_or_else(||value.clone())
}

pub fn messages(data: &Value, own: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for (key,kind) in [("msgs","user"),("pageMsgs","user"),("groupMsgs","group")] {
        for raw in data[key].as_array().into_iter().flatten().filter(|v|v.is_object()) {
            let mut raw=raw.clone();
            let mut sender=text(&raw["uidFrom"]); let mut peer=text(&raw["idTo"]);
            if ((sender.is_empty() || sender=="0") && (peer.is_empty() || peer=="0")) || (sender=="0" && !own.is_empty()) {
                sender=own.into(); if peer.is_empty() || peer=="0" { peer=own.into(); }
                raw["uidFrom"]=json!(sender); raw["idTo"]=json!(peer);
            }
            let thread=if kind=="group" { if peer.is_empty() { sender.clone() } else { peer } }
                else if !sender.is_empty() && sender!=own { sender.clone() } else if !peer.is_empty() { peer } else { own.into() };
            if thread.is_empty() { continue; }
            let content=&raw["content"]; let params=parsed(&content["params"]);
            let mut text_value=if content.is_object() { first(content,&["msg","title"]) } else { first(&raw,&["message","content","text","body"]) };
            let msg_type=first(&raw,&["msgType","type"]);
            let mut file_name=first(&raw,&["fileName","file_name","title"]);
            let message_kind=match msg_type.as_str() {
                "share.file"|"file"|"sharefile"=>"file", "chat.photo"|"chat.gif"|"photo"|"image"=>"photo",
                "chat.voice"|"voice"|"voicemp3"|"mp3"=>"voice", "chat.video.msg"=>"video",
                "chat.undo"|"chat.sticker"=>"system", _ if !file_name.is_empty()=>"file", _=>"text",
            };
            let file_ext=text(&params["fileExt"]).to_lowercase();
            if matches!(message_kind,"file"|"photo"|"voice"|"video") {
                if file_name.is_empty() { file_name=text(&content["title"]); }
                if !file_name.is_empty() && !file_ext.is_empty() && !file_name.to_lowercase().ends_with(&format!(".{file_ext}")) { file_name.push('.'); file_name.push_str(&file_ext); }
                if !file_name.is_empty() { text_value=file_name.clone(); }
            }
            if msg_type=="chat.undo" { text_value="Một tin nhắn đã được thu hồi".into(); }
            if msg_type=="chat.sticker" && text_value.is_empty() { text_value="[Sticker]".into(); }
            let ts=first(&raw,&["timestamp","createdAt","time","sentAt","ts"]).parse::<f64>().ok().filter(|n|n.is_finite());
            let time=ts.map(|n|if n>1e12 { (n/1000.0) as i64 } else { n as i64 });
            let is_self=!sender.is_empty() && sender==own;
            let url=first(content,&["href"]); let url=if url.is_empty() { first(&raw,&["fileUrl","file_url","href"]) } else { url };
            let msg=json!({"id":first(&raw,&["msgId","msgID","messageId","cliMsgId","cliMsgID","id","msg_id"]),
                "client_id":first(&raw,&["cliMsgId","cliMsgID"]),"global_msg_id":text(&raw["globalMsgId"]),
                "sender_id":sender,"sender_name":text(&raw["dName"]),"text":text_value,"time":time,"kind":message_kind,
                "file_name":file_name,"file_url":if url.is_empty(){Value::Null}else{json!(url)},
                "file_size":params.get("fileSize").cloned().unwrap_or(Value::Null),"file_ext":file_ext,
                "file_checksum":params.get("checksum").cloned().unwrap_or(Value::Null),"f_type":params.get("fType").cloned().unwrap_or(Value::Null),
                "direction":if is_self{"out"}else{"in"},"is_self":is_self,"thread_type":kind,"thread_id":thread,"raw":raw});
            out.push(msg);
        }
    }
    out
}

pub struct Ingress {
    pub store: Arc<Store>, pub events: Arc<EventHub>, pub hooks: Arc<Webhooks>, own: String,
    pub files:Arc<crate::zalo::file_async::FileAsync>,
    pub(crate) reactions: Arc<crate::zalo::reaction::Reactions>,
    pub(crate) voice2text: crate::zalo::voice2text::Results,
    file_downloads: Option<tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>>,
    gate: tokio::sync::Mutex<()>, seen: Mutex<HashMap<String,Instant>>,
    call_service: Mutex<Option<Arc<crate::calls::service::CallService>>>,
    // None: chưa lấy được danh bạ. Không khẳng định người lạ trong trạng thái này.
    pub friends: Mutex<Option<std::collections::HashSet<String>>>,
}

impl Ingress {
    pub fn new(store: Arc<Store>,events: Arc<EventHub>,hooks: Arc<Webhooks>,own: String) -> Self {
        Self {store,events,hooks,own,files:Arc::new(crate::zalo::file_async::FileAsync::default()),gate:tokio::sync::Mutex::new(()),seen:Mutex::new(HashMap::new()),
            call_service:Mutex::new(None),friends:Mutex::new(None),reactions:Arc::default(),voice2text:Default::default(),file_downloads:None}
    }
    pub(crate) fn with_reactions(mut self, dir: &std::path::Path) -> Self {
        self.reactions = Arc::new(crate::zalo::reaction::Reactions::open(dir, &self.own));
        self
    }
    pub(crate) fn with_file_downloads(mut self, sender: tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>) -> Self {
        self.file_downloads = Some(sender);
        self
    }
    pub fn set_call_service(&self, service:Arc<crate::calls::service::CallService>) { *self.call_service.lock().unwrap()=Some(service); }
    fn known(&self,key: &str) -> bool {
        self.seen.lock().unwrap().get(key).is_some_and(|t|t.elapsed()<Duration::from_secs(120))
    }
    fn remember(&self,key: String) {
        let mut seen=self.seen.lock().unwrap(); seen.retain(|_,t|t.elapsed()<Duration::from_secs(120));
        if seen.len()>=4000 { if let Some(oldest)=seen.iter().min_by_key(|(_,t)|**t).map(|(key,_)|key.clone()) { seen.remove(&oldest); } }
        seen.insert(key,Instant::now());
    }
    pub fn stranger(&self,kind: &str,thread: &str) -> bool {
        kind=="user" && thread!=self.own && self.friends.lock().unwrap().as_ref().is_some_and(|ids|!ids.contains(thread))
    }

    pub async fn handle(&self,data: Value) -> Result<usize,store::Error> {
        self.files.handle(&data);
        let call_service=self.call_service.lock().unwrap().clone();
        if let Some(service)=call_service { service.handle_batch(&data); }
        let _gate=self.gate.lock().await;
        let mut count=0;
        for msg in messages(&data,&self.own) {
            let kind=text(&msg["thread_type"]); let thread=text(&msg["thread_id"]);
            let digest=auth::digest(&format!("{kind}|{thread}|{}|{}",store::dedup_key(&msg),text(&msg["raw"]["msgType"])));
            if self.known(&digest) { continue; }
            let store=self.store.clone(); let m=msg.clone(); let k=kind.clone(); let t=thread.clone();
            let (fresh,changed)=tokio::task::spawn_blocking(move || {
                match m["raw"]["msgType"].as_str() {
                    Some("chat.delete") => Ok((false,store.change_message(&k,&t,&m["raw"]["content"],true)?)),
                    Some("chat.undo") => {let ids=store.change_message(&k,&t,&m["raw"]["content"],false)?;if !ids.is_empty(){Ok((false,ids))}else{Ok((store.record(&k,&t,&m)?,Vec::new()))}}
                    _=>Ok::<_,store::Error>((store.record(&k,&t,&m)?,Vec::new())),
                }
            }).await.map_err(|_|store::Error::Database)??;
            self.remember(digest);
            if !changed.is_empty(){self.events.publish_for(&self.own,json!({"type":if msg["raw"]["msgType"]=="chat.delete"{"delete"}else{"recall"},"thread_type":kind,"thread_id":thread,"msg_ids":changed,"at":auth::now()}));}
            if !fresh { continue; }
            count+=1;
            if let Some(sender) = &self.file_downloads
                && let Some(file) = crate::zalo::file_inbox::Attachment::from_message(&kind, &thread, &text(&msg["id"]), msg.clone())
                && file.auto_download() {
                let _ = sender.try_send(file);
            }
            let stranger=self.stranger(&kind,&thread);
            self.events.publish_for(&self.own,json!({"type":"message","thread_type":kind,"thread_id":thread,"msg":msg,"stranger":stranger,"received_at":auth::now()}));
            if msg["is_self"]!=true {
                let mut payload=json!({"event":"message","type":"message.received","account_id":self.own,"account":self.own,"sent_at":auth::now() as u64,
                    "thread_id":thread,"thread_type":if kind=="group"{1}else{0},"sender_id":msg["sender_id"],"message_id":msg["id"],
                    "content":msg["text"],"is_self":false,"sender_name":msg["sender_name"],"zalo_time":msg["time"],"received_at":auth::now(),"is_stranger":stranger,"kind":msg["kind"]});
                for (from,to) in [("cliMsgId","cli_msg_id"),("uidFrom","uid_from"),("ts","msg_ts"),("msgType","zalo_msg_type")] {
                    if !msg["raw"][from].is_null() { payload[to]=json!(text(&msg["raw"][from])); }
                }
                for key in ["file_url","file_name","file_ext","file_size"] { if !msg[key].is_null() && msg[key]!="" { payload[key]=msg[key].clone(); } }
                if msg["kind"]=="voice" { payload["voice_url"]=msg["file_url"].clone(); }
                self.hooks.enqueue("message",payload);
            }
        }
        for ctrl in data["controls"].as_array().into_iter().flatten() {
            let content=&ctrl["content"];
            if content["act_type"] == "voice2text" {
                if let Some(mut payload) = self.voice2text.record(&parsed(&content["data"])) {
                    payload["event"] = json!("voice2text");
                    payload["type"] = json!("voice2text.result");
                    payload["account_id"] = json!(self.own);
                    payload["account"] = json!(self.own);
                    payload["sent_at"] = json!(auth::now() as u64);
                    self.hooks.enqueue("message", payload);
                }
                continue;
            }
            if content["act_type"]!="group" { continue; }
            let inner=parsed(&content["data"]);
            let group=first(&inner,&["groupId","group_id","idTo"]); let group=if group.is_empty(){first(content,&["groupId","group_id","idTo"])}else{group};
            let act=first(&inner,&["act","type"]); let act=if act.is_empty(){first(content,&["act","type"])}else{act};
            if group.is_empty() || act.is_empty(){continue;}
            let event=json!({"threadId":group,"group_id":group,"type":act,"act":act,"data":if inner.is_object(){inner}else{content.clone()}});
            self.control_event("group_event",&event,json!({"event":"group_event","type":format!("group_event.{act}"),"thread_id":group,"group_event":event}));
        }
        let mut reactions = Vec::new();
        for key in ["reactions","reacts","reactGroups"] {
            for item in data[key].as_array().into_iter().flatten() {
                let thread=first(item,&["idTo","uidFrom","threadId","groupId"]);
                let nested=parsed(&item["content"]);
                let entries=nested["rMsg"].as_array().or_else(||item["reactions"].as_array()).cloned().unwrap_or_else(||vec![item.clone()]);
                for entry in entries {
                    let mid=first(&entry,&["rMsgId","msgId"]); let mid=if mid.is_empty(){first(item,&["rMsgId","msgId"])}else{mid};
                    let sender=first(&entry,&["uidFrom"]); let sender=if sender.is_empty(){first(item,&["uidFrom"])}else{sender};
                    let icon=first(&entry,&["rIcon","icon"]); let icon=if icon.is_empty(){first(item,&["rIcon","icon"])}else{icon};
                    if thread.is_empty() || mid.is_empty() || sender.is_empty(){continue;}
                    let kind = if key == "reactGroups" { "group" } else { "user" };
                    reactions.push([kind.into(), thread.clone(), mid.clone(), sender.clone(), icon.clone()]);
                    let event=json!({"thread_id":thread,"message_id":mid,"sender_id":sender,"icon":icon,"thread_type":if key=="reactGroups"{1}else{0}});
                    let mut payload=event.clone(); payload["event"]=json!("reaction");payload["type"]=json!("reaction.received");
                    self.control_event("reaction",&event,payload);
                }
            }
        }
        if !reactions.is_empty() {
            let store = self.reactions.clone();
            let _ = tokio::task::spawn_blocking(move || store.update(reactions)).await;
        }
        Ok(count)
    }
    fn control_event(&self,kind: &str,event: &Value,mut payload: Value) {
        let key=format!("{kind}:{}",auth::digest(&event.to_string())); if self.known(&key){return;}
        self.remember(key);payload["account_id"]=json!(self.own);payload["account"]=json!(self.own);payload["sent_at"]=json!(auth::now() as u64);
        self.events.publish_for(&self.own,json!({"type":kind,"data":event}));self.hooks.enqueue(kind,payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_message_shapes_self_page_group_media_and_timestamp() {
        let data=json!({"msgs":[{"uidFrom":"0","idTo":"fake-peer","msgId":"fake-out","content":"fake-self","ts":"1700000000123"}],
            "pageMsgs":[{"uidFrom":"fake-page","idTo":"0","msgId":"fake-page-id","content":{"msg":"fake-page-message"}}],
            "groupMsgs":[{"uidFrom":"fake-peer","idTo":"fake-group","msgId":"fake-group-id","msgType":"share.file","content":{"title":"fake-file","href":"https://example.invalid/fake","params":"{\"fileExt\":\"txt\",\"fileSize\":4}"}}]});
        let msgs=messages(&data,"fake-own"); assert_eq!(msgs.len(),3); assert_eq!(msgs[0]["is_self"],true);assert_eq!(msgs[0]["thread_id"],"fake-peer");assert_eq!(msgs[0]["time"],1700000000);
        assert_eq!(msgs[1]["thread_id"],"fake-page");assert_eq!(msgs[2]["thread_type"],"group"); assert_eq!(msgs[2]["file_name"],"fake-file.txt");
    }

    #[tokio::test]
    async fn recall_delete_control_and_reaction_dedup_preserve_python_events() {
        let root=crate::test_support::Fixture::new();let store=Arc::new(Store::open(&root.0,"fake-own").unwrap());
        let hub=Arc::new(EventHub::default());let sub=hub.subscribe(None).unwrap();let hooks=Webhooks::open(&root.0,&json!({}));
        let ingress=Ingress::new(store.clone(),hub,hooks,"fake-own".into());
        ingress.handle(json!({"msgs":[{"msgId":"fake-original","cliMsgId":"fake-client","uidFrom":"fake-peer","idTo":"fake-own","content":"fake-private-text","ts":1700000000}]})).await.unwrap();
        assert_eq!(sub.next().await["type"],"message");
        let recall=json!({"msgs":[{"msgId":"fake-original","uidFrom":"fake-peer","idTo":"fake-own","msgType":"chat.undo","content":{"globalMsgId":"fake-original"}}]});
        ingress.handle(recall.clone()).await.unwrap();ingress.handle(recall).await.unwrap();
        assert_eq!(sub.next().await["type"],"recall");let (history,_)=store.history("user","fake-peer",50,0,None).unwrap();
        assert_eq!(history.len(),1);assert_eq!(history[0]["recalled"],true);assert!(!history[0].to_string().contains("fake-private-text"));
        let delete=json!({"msgs":[{"msgId":"fake-delete-event","uidFrom":"fake-peer","idTo":"fake-own","msgType":"chat.delete","content":[{"globalDelMsgId":"fake-original","clientDelMsgId":"fake-client"}]}]});
        ingress.handle(delete.clone()).await.unwrap();ingress.handle(delete).await.unwrap();
        assert_eq!(sub.next().await["type"],"delete");assert_eq!(store.usage().unwrap()["messages"],0);
        let controls=json!({"controls":[{"content":{"act_type":"group","data":"{\"groupId\":\"fake-group\",\"act\":\"join\"}"}}],
            "reacts":[{"uidFrom":"fake-peer","idTo":"0","content":"{\"rMsg\":[{\"rMsgId\":\"fake-message\",\"rIcon\":\"fake-icon\"}]}"}]});
        for _ in 0..3{ingress.handle(controls.clone()).await.unwrap();}
        assert_eq!(sub.next().await["type"],"group_event");assert_eq!(sub.next().await["type"],"reaction");
        assert!(tokio::time::timeout(Duration::from_millis(30),sub.next()).await.is_err());
    }
}
