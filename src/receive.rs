use std::{path::PathBuf,sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}},time::Duration};
use serde_json::{Value,json};
use tokio::{sync::mpsc,task::JoinHandle};
use crate::{config::Config,events::EventHub,ingress::Ingress,store::Store,webhooks::Webhooks,
    zalo::{contacts::Contacts,cursor::{Channel,CursorStore},http::{ZaloEndpoints,ZaloHttp},poll::{self,Poller},session::Session,ws}};

#[derive(Clone)]
pub struct Settings { pub dir:PathBuf,pub cookie_name:String,pub ws_enabled:bool,pub ping:Duration }
impl Settings {pub fn from_config(config:&Config)->Self {Self {dir:config.data_dir.clone(),cookie_name:config.zalo_cookie_name.clone(),ws_enabled:config.ws_enabled,ping:Duration::from_secs(config.ws_ping_seconds)}}}

pub struct Receive {
    pub ingress:Arc<Ingress>,pub contacts:Contacts,pub valid:Arc<AtomicBool>,
    pub chat:Arc<crate::zalo::chat::Chat>,pub calls:Arc<crate::calls::service::CallService>,
    pub(crate) file_inbox: Arc<crate::zalo::file_inbox::FileInbox>,
    ws:Arc<Mutex<ws::Status>>,msg:Arc<Mutex<poll::Status>>,ctrl:Arc<Mutex<poll::Status>>,workers:Vec<JoinHandle<()>>,
    msg_worker:Mutex<Option<JoinHandle<()>>>,ctrl_worker:Mutex<Option<JoinHandle<()>>>,msg_restart:Mutex<()>,
    msg_config:PollConfig,ctrl_config:PollConfig,
}

struct PollConfig {
    urls:Vec<String>,seconds:u64,endpoints:ZaloEndpoints,http:Arc<ZaloHttp>,key:String,identity:(i64,i64),
    uid:String,cursors:Arc<CursorStore>,
}

fn spawn_poll_worker(config:&PollConfig,channel:Channel,ingress:Arc<Ingress>,status:Arc<Mutex<poll::Status>>,valid:Arc<AtomicBool>)->JoinHandle<()> {
    let poll=Poller::new(config.urls.clone(),config.seconds,config.endpoints.clone(),config.http.clone(),config.key.clone(),
        config.identity,config.cursors.load(channel,&config.uid));
    tokio::spawn(poll.run(channel,config.uid.clone(),config.cursors.clone(),ingress,status,valid))
}

fn ensure_poll_worker(config:&PollConfig,channel:Channel,ingress:Arc<Ingress>,status:Arc<Mutex<poll::Status>>,
    valid:Arc<AtomicBool>,worker:&Mutex<Option<JoinHandle<()>>>)->bool {
    if !valid.load(Ordering::Acquire){return false;}
    if config.urls.is_empty(){return false;}
    let mut state=status.lock().unwrap();
    if state.auth_failed||state.state=="auth_failed"{return false;}
    let mut worker=worker.lock().unwrap();
    if worker.as_ref().is_some_and(|task|!task.is_finished())&&state.state!="persistent_errors" {
        return true;
    }
    if let Some(task)=worker.as_ref().filter(|task|!task.is_finished()){task.abort();}
    state.state="running";state.last_error.clear();state.errors=0;state.auth_failed=false;
    drop(state);
    *worker=Some(spawn_poll_worker(config,channel,ingress,status,valid));
    true
}
impl Receive {
    pub fn start(settings:&Settings,session:&Session,endpoints:ZaloEndpoints,identity:(i64,i64),hooks:Arc<Webhooks>,events:Arc<EventHub>,media:Option<Arc<dyn crate::calls::MediaTransport>>)->Result<Self,&'static str> {
        let store=Arc::new(Store::open(&settings.dir,&session.uid_text()).map_err(|_|"khong_mo_duoc_kho_tin")?);
        let mut http=ZaloHttp::new(endpoints.clone(),&session.client().unwrap_or_default().user_agent(identity)).map_err(|_|"khong_tao_duoc_http_nhan")?;
        http.session_cookie(&settings.cookie_name,session.cookie()).map_err(|_|"cookie_zalo_khong_hop_le")?;
        let http=Arc::new(http);let cursors=Arc::new(CursorStore::open(&settings.dir));
        let ws=Arc::new(Mutex::new(ws::Status::default()));let msg=Arc::new(Mutex::new(poll::Status::default()));let ctrl=Arc::new(Mutex::new(poll::Status::default()));
        let valid=Arc::new(AtomicBool::new(true));let mut workers=Vec::new();
        let file_inbox = Arc::new(crate::zalo::file_inbox::FileInbox::new(&settings.dir, &session.uid_text(), endpoints.clone(),
            &format!("{}={}", settings.cookie_name, session.cookie()), &session.client().unwrap_or_default().user_agent(identity), valid.clone()));
        let (file_sender, mut file_receiver) = mpsc::channel::<crate::zalo::file_inbox::Attachment>(32);
        let downloads = file_inbox.clone();
        workers.push(tokio::spawn(async move {
            while let Some(file) = file_receiver.recv().await { let _ = downloads.download(file).await; }
        }));
        let ingress=Arc::new(Ingress::new(store,events.clone(),hooks.clone(),session.uid_text()).with_reactions(&settings.dir).with_file_downloads(file_sender));
        let chat=Arc::new(crate::zalo::chat::Chat::new(http.clone(),endpoints.clone(),session.clone(),identity,valid.clone(),ingress.files.clone()));
        let calls=crate::calls::service::CallService::new(chat.clone(),hooks,events,media,&settings.dir);
        ingress.set_call_service(calls.clone());
        let poll_config=|channel|{let (urls,seconds)=session.poll(channel);PollConfig {urls:urls.to_vec(),seconds,endpoints:endpoints.clone(),http:http.clone(),
            key:session.encryption_key().into(),identity,uid:session.uid_text(),cursors:cursors.clone()}};
        let msg_config=poll_config(Channel::Msg);let ctrl_config=poll_config(Channel::Ctrl);
        let msg_worker=Mutex::new(Some(spawn_poll_worker(&msg_config,Channel::Msg,ingress.clone(),msg.clone(),valid.clone())));
        let ctrl_worker=Mutex::new(Some(spawn_poll_worker(&ctrl_config,Channel::Ctrl,ingress.clone(),ctrl.clone(),valid.clone())));
        if settings.ws_enabled {
            let (sender,mut receiver)=mpsc::channel(200);
            let options=ws::Options::new(session.ws_urls(),format!("{}={}",settings.cookie_name,session.cookie()),session.client().unwrap_or_default().user_agent(identity),identity,settings.ping);
            workers.push(tokio::spawn(ws::listen(endpoints.clone(),options,sender,ws.clone())));
            let ingress=ingress.clone();let ws=ws.clone();
            workers.push(tokio::spawn(async move {
                while let Some(data)=receiver.recv().await {
                    if ingress.handle(data).await.is_err(){ws.lock().unwrap().last_error="khong_luu_duoc_batch_ws".into();}
                }
            }));
        }else{ws.lock().unwrap().state="disabled";}
        let prune_store=ingress.store.clone();
        workers.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(120)).await;
            loop {let store=prune_store.clone();let _=tokio::task::spawn_blocking(move ||store.prune(crate::auth::now())).await;
                tokio::time::sleep(Duration::from_secs(6*3600)).await;}
        }));
        let contacts=Contacts::new(http,endpoints,session.clone(),identity);
        Ok(Self {ingress,contacts,chat,calls,file_inbox,valid,ws,msg,ctrl,workers,msg_worker,ctrl_worker,msg_restart:Mutex::new(()),msg_config,ctrl_config})
    }

    pub fn retry_sync(&self)->Value {
        let _restart=self.msg_restart.lock().unwrap();
        let sync=ensure_poll_worker(&self.msg_config,Channel::Msg,self.ingress.clone(),self.msg.clone(),self.valid.clone(),&self.msg_worker);
        if sync {ensure_poll_worker(&self.ctrl_config,Channel::Ctrl,self.ingress.clone(),self.ctrl.clone(),self.valid.clone(),&self.ctrl_worker);}
        let status=self.msg.lock().unwrap();
        json!({"ok":sync&&status.state=="running","sync":status.state,"sync_error":status.last_error})
    }
    pub fn status(&self)->Value {
        let msg=self.msg.lock().unwrap();let ctrl=self.ctrl.lock().unwrap();let ws=self.ws.lock().unwrap();
        json!({"sync":msg.state,"sync_error":msg.last_error,"ctrl":ctrl.state,"ctrl_error":ctrl.last_error,"ws":*ws,
            "health":{"receive_valid":self.valid.load(Ordering::Acquire),"webhook_dropped":self.ingress.hooks.dropped.load(Ordering::Relaxed),
                "webhook_delivered":self.ingress.hooks.delivered.load(Ordering::Relaxed),"webhook_failed":self.ingress.hooks.failed.load(Ordering::Relaxed)}})
    }
    pub fn stop(&self){self.valid.store(false,Ordering::Release);self.calls.shutdown();self.ingress.files.close();
        if let Some(worker)=self.msg_worker.lock().unwrap().as_ref(){worker.abort();}
        if let Some(worker)=self.ctrl_worker.lock().unwrap().as_ref(){worker.abort();}
        for worker in &self.workers{worker.abort();}}
}
impl Drop for Receive {
    fn drop(&mut self){self.stop();}
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json,Router,extract::State,routing::get};
    use serde_json::json;
    use std::sync::atomic::AtomicUsize;
    use crate::{test_support::{FakeZalo,Fixture},zalo::{crypto,http::ZaloEndpoints,session::Session}};

    const KEY:&str="MDEyMzQ1Njc4OWFiY2RlZg==";

    async fn poll(State(hits):State<Arc<AtomicUsize>>,headers:axum::http::HeaderMap)->Json<Value>{
        assert_eq!(headers[axum::http::header::COOKIE],"zpw_sek=fake-cookie");
        hits.fetch_add(1,Ordering::Relaxed);
        Json(json!({"error_code":0,"data":crypto::session_encrypt(KEY,&json!({"error_code":0,"data":{"lastActionId":"2"}})).unwrap()}))
    }

    #[tokio::test]
    async fn sync_retry_restarts_stopped_message_poller_without_replacing_call_state(){
        let hits=Arc::new(AtomicUsize::new(0));
        let fake=FakeZalo::spawn(Router::new().route("/msg/",get(poll)).with_state(hits.clone())).await;
        let root=Fixture::new();let config=root.config(&[("ZALO_PC_WS","0")]).unwrap();
        let session:Session=serde_json::from_value(json!({"uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":KEY,
            "poll_msg_urls":[format!("http://{}/msg",fake.addr)]})).unwrap();
        let receive=Receive::start(&Settings::from_config(&config),&session,ZaloEndpoints::loopback(fake.addr),(24,697),
            Webhooks::open(&root.0,&json!({})),Arc::new(EventHub::default()),None).unwrap();
        tokio::time::timeout(Duration::from_secs(2),async{while hits.load(Ordering::Relaxed)==0{tokio::time::sleep(Duration::from_millis(5)).await;}}).await.unwrap();
        let calls=receive.calls.clone();let before=hits.load(Ordering::Relaxed);
        receive.msg_worker.lock().unwrap().as_ref().unwrap().abort();
        tokio::time::timeout(Duration::from_secs(2),async{while !receive.msg_worker.lock().unwrap().as_ref().unwrap().is_finished(){tokio::time::sleep(Duration::from_millis(5)).await;}}).await.unwrap();
        receive.msg.lock().unwrap().state="persistent_errors";
        assert_eq!(receive.retry_sync(),json!({"ok":true,"sync":"running","sync_error":""}));
        tokio::time::timeout(Duration::from_secs(2),async{while hits.load(Ordering::Relaxed)<=before{tokio::time::sleep(Duration::from_millis(5)).await;}}).await.unwrap();
        assert!(Arc::ptr_eq(&calls,&receive.calls));
        receive.stop();
    }
}
