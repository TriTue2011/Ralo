use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration,Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::task::JoinHandle;

use crate::{config::Config, zalo::{http::ZaloEndpoints,
    qr_login::{self, ClientKind, LoginOptions}, session::{Session, SessionStore}}};
use crate::{receive::{Receive,Settings},webhooks::Webhooks};
use super::account_registry::AccountRegistry;

struct State {
    session: Option<Session>,
    client: ClientKind,
    identity: (i64, i64),
    receive: Option<Arc<Receive>>,
    receive_error: String,
    monitor: Option<JoinHandle<()>>,
}

pub(super) struct AccountRuntime {
    state: Mutex<State>,
    store: SessionStore,
    endpoints: ZaloEndpoints,
    computer: String,
    cookie_name: String,
    cipher_key: Option<Vec<u8>>,
    settings: Settings,
    pub(super) hooks: Arc<Webhooks>,
    pub(super) events: Arc<crate::events::EventHub>,
    media:Option<Arc<dyn crate::calls::MediaTransport>>,
    media_slot:Arc<tokio::sync::Semaphore>,
    sync_retry_at:Mutex<Option<Instant>>,
    pub(super) dir:std::path::PathBuf,
    pub(super) devices:Arc<crate::calls::devices::Devices>,
}

impl AccountRuntime {
    pub(super) fn load(config: &Config, dir:&std::path::Path, expected_uid:Option<&str>, endpoints: ZaloEndpoints,
        media:Option<Arc<dyn crate::calls::MediaTransport>>,media_slot:Arc<tokio::sync::Semaphore>,
        events: Arc<crate::events::EventHub>) -> Self {
        let store = SessionStore::new(dir);
        let session = if let Some(uid)=expected_uid {crate::accounts::Accounts::load_session(dir,uid)}else{store.load()}
            .filter(|session|crate::accounts::valid_uid(&session.uid_text()));
        let saved_client = session.as_ref().and_then(Session::client);
        let identity = saved_client.map_or(config.zalo_identity, ClientKind::identity);
        let client = if identity.0 == 24 { ClientKind::Pc } else { ClientKind::Web };
        let mut settings=Settings::from_config(config);settings.dir=dir.into();
        Self {
            state: Mutex::new(State { session, client, identity,receive:None,receive_error:String::new(),monitor:None }),
            store, endpoints, computer: config.zalo_computer.clone(),
            cookie_name: config.zalo_cookie_name.clone(), cipher_key: config.zalo_cipher_key.clone(),
            settings,hooks:Webhooks::open(dir,&config.webhook_seed),
            events,media,media_slot,sync_retry_at:Mutex::new(None),dir:dir.into(),
            devices:Arc::new(crate::calls::devices::Devices::open(dir)),
        }
    }

    pub(super) fn start_receiving(self:&Arc<Self>, accounts: Weak<Mutex<AccountRegistry>>) {
        let mut state=self.state.lock().unwrap();
        if state.receive.is_some(){return;}
        let Some(session)=&state.session else{return;};
        let media=self.media.as_ref().map(|media|Arc::new(crate::calls::account_media::AccountMedia::new(media.clone(),self.media_slot.clone())) as Arc<dyn crate::calls::MediaTransport>);
        match Receive::start(&self.settings,session,self.endpoints.clone(),state.identity,self.hooks.clone(),self.events.clone(),media) {
            Ok(receive)=>{
                let receive=Arc::new(receive);let valid=receive.valid.clone();state.receive=Some(receive.clone());state.receive_error.clear();
                let weak=Arc::downgrade(self);let receiver=Arc::downgrade(&receive);
                state.monitor=Some(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        if valid.load(std::sync::atomic::Ordering::Acquire){continue;}
                        let (Some(runtime), Some(receive), Some(accounts)) =
                            (weak.upgrade(), receiver.upgrade(), accounts.upgrade()) else { return; };
                        let mut accounts = accounts.lock().unwrap();
                        let mut state = runtime.state.lock().unwrap();
                        if state.receive.as_ref().is_some_and(|current|Arc::ptr_eq(current,&receive)) {
                            // A legacy root may have no accounts.json yet. Keep its ownership
                            // recoverable after removing a revoked session, including after restart.
                            let saved = if Arc::ptr_eq(&runtime, &accounts.root) {
                                accounts.metadata.remember_root(&state.session.as_ref().unwrap().uid_text())
                            } else { Ok(()) };
                            if saved.is_err() {
                                state.receive_error = "khong_luu_duoc_tai_khoan".into();
                            } else if runtime.store.clear().is_err() {
                                state.receive_error = "khong_xoa_duoc_phien_zalo".into();
                            }
                            receive.stop();state.receive=None;state.session=None;
                        }
                        return;
                    }
                }));
            }
            Err(error)=>state.receive_error=error.into(),
        }
    }

    pub(super) fn receive(&self)->Option<Arc<Receive>> {
        self.state.lock().unwrap().receive.as_ref().filter(|r|r.valid.load(std::sync::atomic::Ordering::Acquire)).cloned()
    }

    pub(super) fn sync_retry_cooldown(&self)->Result<(),u64> {
        const COOLDOWN:Duration=Duration::from_secs(30);
        let mut last=self.sync_retry_at.lock().unwrap();
        if let Some(at)=*last {
            let elapsed=at.elapsed();
            if elapsed<COOLDOWN{return Err(COOLDOWN.as_secs()-elapsed.as_secs());}
        }
        *last=Some(Instant::now());Ok(())
    }

    pub(super) fn receive_status(&self)->Value {
        let state=self.state.lock().unwrap();
        state.receive.as_ref().map(|r|r.status()).unwrap_or_else(||json!({"sync":"idle","sync_error":state.receive_error,"ctrl":"idle","ctrl_error":"","ws":{},"health":{}}))
    }

    pub(super) fn sibling(&self,config:&Config,dir:&std::path::Path,uid:&str)->Self {
        Self::load(config,dir,Some(uid),self.endpoints.clone(),self.media.clone(),self.media_slot.clone(),self.events.clone())
    }

    pub(super) fn uid(&self)->Option<String> {
        self.state.lock().unwrap().session.as_ref().map(Session::uid_text)
    }

    pub(super) fn login_options(&self, chosen: Option<ClientKind>, add: bool)->Result<LoginOptions,qr_login::Error> {
        let state = self.state.lock().unwrap();
        let client = chosen.unwrap_or(state.client);
        let identity = chosen.map_or(state.identity, ClientKind::identity);
        let current = state.session.as_ref().filter(|_| !add);
        let device_id = match current.map(|s| &s.device_id).filter(|id| !id.is_empty()) {
            Some(id) => id.clone(),
            None => qr_login::new_device_id()?,
        };
        let computer = if self.computer.is_empty() { computer_name(&device_id) } else { self.computer.clone() };
        let logged_uid = current.map(|s| s.uid.clone());
        Ok(LoginOptions { client, identity, device_id, computer, logged_uid,
            cookie_name: self.cookie_name.clone(), cipher_key: self.cipher_key.clone() })
    }

    pub(super) fn install(&self,session:Session,protocol:(i64,i64))->Result<(),&'static str> {
        if !crate::accounts::valid_uid(&session.uid_text()){return Err("uid_khong_hop_le");}
        let mut state = self.state.lock().unwrap();
        self.store.save(&session).map_err(|_|"khong_luu_duoc_phien_zalo")?;
        if let Some(receive)=&state.receive{receive.stop();}
        state.receive=None;
        if let Some(monitor)=state.monitor.take(){monitor.abort();}
        if let Some(client)=session.client(){state.client=client;}
        state.identity=protocol;
        state.session=Some(session);state.receive_error.clear();
        Ok(())
    }

    pub(super) fn has_session(&self) -> bool {
        let state=self.state.lock().unwrap();state.session.is_some() && state.receive.as_ref().is_none_or(|r|r.valid.load(std::sync::atomic::Ordering::Acquire))
    }

    pub(super) fn summary(&self) -> (bool, String, String, &'static str) {
        let state = self.state.lock().unwrap();
        match &state.session {
            Some(session) if state.receive.as_ref().is_none_or(|r|r.valid.load(std::sync::atomic::Ordering::Acquire)) => (true, session.uid_text(), session.phonenum.clone(), state.client.name()),
            _ => (false, String::new(), String::new(), state.client.name()),
        }
    }

    pub(super) fn logout(&self) -> std::io::Result<()> {
        let mut state = self.state.lock().unwrap();
        self.store.clear()?;
        if let Some(monitor)=state.monitor.take(){monitor.abort();}
        if let Some(receive)=&state.receive{receive.stop();}
        state.receive=None;
        state.session = None;
        Ok(())
    }
}

fn computer_name(device_id: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ0123456789";
    let digest = Sha256::digest(format!("zalo-pc-qr|{device_id}"));
    let suffix: String = digest[..7].iter().map(|&b| char::from(ALPHABET[usize::from(b) % ALPHABET.len()])).collect();
    format!("DESKTOP-{suffix}")
}
