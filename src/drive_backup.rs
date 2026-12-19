//! Google Drive backup. Private state, bounded streaming and no permanent archive cache.
use std::{fs, io::{self, Read, Write}, path::{Path, PathBuf}, sync::Arc, time::Duration};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::Mutex;

type Result<T> = std::result::Result<T, &'static str>;
pub(crate) static LOCK: Mutex<()> = Mutex::const_new(());
const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const BLOCK: usize = 65536;
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub device_id: String,
    pub bootstrapped: bool,
    pub sequence: u64,
    pub readers: std::collections::BTreeMap<String,u64>,
    pub pull_done: usize,
    pub pull_total: usize,
    pub cache_bytes: u64,
    pub enabled: bool,
    pub delete_local: bool,
    pub media: std::collections::BTreeMap<String,MediaEntry>,
    pub interval_minutes: u64,
    pub retry_count: u32,
    pub retry_at: f64,
    pub keep: usize,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub refresh_token: String,
    pub password: String,
    pub folder: String,
    pub last_run: f64,
    pub last_full_date: String,
    pub last_status: String,
    pub last_error: String,
    pub cursor: i64,
    pub base: String,
    pub pending_state: String,
}
impl Config {
    pub fn load(dir: &Path) -> Self {
        fs::read(dir.join("drive.json")).ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_else(|| Self { interval_minutes:30, keep:7, redirect_uri:"http://localhost:8080".into(), ..Self::default() })
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        crate::storage::write_private_atomic(&dir.join("drive.json"), &serde_json::to_vec(self).map_err(|_| "drive_config")?).map_err(|_| "drive_config")
    }
    pub fn public(&self) -> Value {
        json!({"device_id":self.device_id,"pull_done":self.pull_done,"pull_total":self.pull_total,"cache_bytes":if self.cache_bytes==0{256*1024*1024}else{self.cache_bytes},"enabled":self.enabled,"delete_local":self.delete_local,"interval_minutes":self.interval_minutes,"keep":self.keep,
            "key_hint":if self.client_id.is_empty(){String::new()}else{format!("…{}",self.client_id.chars().rev().take(8).collect::<String>().chars().rev().collect::<String>())},"redirect_uri":self.redirect_uri,"connected":!self.refresh_token.is_empty(),
            "encrypted":!self.password.is_empty(),"last_run":self.last_run,"last_status":self.last_status,"last_error":self.last_error,"cursor":self.cursor})
    }
    pub fn patch(&mut self, v: &Value) -> Result<()> {
        if let Some(n)=v.get("cache_bytes"){self.cache_bytes=n.as_u64().filter(|n|*n>=1024*1024 && *n<=100*1024*1024*1024).ok_or("drive_cache_limit")?;}
        if let Some(b)=v.get("delete_local"){self.delete_local=b.as_bool().ok_or("drive_delete_local")?;}
        if let Some(b) = v.get("enabled") { self.enabled=b.as_bool().ok_or("drive_enabled")?; }
        if let Some(n) = v.get("interval_minutes") { self.interval_minutes=n.as_u64().filter(|n| (1..=1440).contains(n)).ok_or("drive_interval")?; }
        if let Some(n) = v.get("keep") { self.keep=n.as_u64().filter(|n| (1..=30).contains(n)).ok_or("drive_keep")? as usize; }
        if let Some(uri)=v.get("redirect_uri").and_then(Value::as_str) {
            let u=reqwest::Url::parse(uri).map_err(|_| "drive_redirect")?;
            if u.scheme()!="https" && !(u.scheme()=="http" && matches!(u.host_str(),Some("localhost"|"127.0.0.1"))) { return Err("drive_redirect"); }
            self.redirect_uri=uri.into();
        }
        if v.get("password").is_some_and(|v|v.as_str()!=Some(self.password.as_str())) && !self.media.is_empty(){return Err("drive_password_media_exists");}
        if v.get("client_id").is_some_and(|v|v.as_str()!=Some(self.client_id.as_str())) && !self.refresh_token.is_empty(){return Err("drive_client_already_connected");}
        if v.get("password").is_some(){self.base.clear();}
        for (key,target) in [("client_id",&mut self.client_id),("client_secret",&mut self.client_secret),("password",&mut self.password)] {
            if let Some(value)=v.get(key) { *target=value.as_str().ok_or("drive_config")?.to_owned(); }
        }
        Ok(())
    }
}

pub struct Temp { pub path: PathBuf }
impl Temp {
    pub fn new(dir: &Path) -> Result<Self> {
        let path=dir.join(format!(".drive-{}",crate::auth::random_token().map_err(|_| "drive_random")?));
        fs::create_dir(&path).map_err(|_| "drive_temp")?;
        crate::storage::private_dir(&path).map_err(|_| "drive_temp")?;
        Ok(Self{path})
    }
}
impl Drop for Temp { fn drop(&mut self) { let _=fs::remove_dir_all(&self.path); } }

// Frames authenticate their index; an authenticated empty frame terminates the stream.
// Salt is random per archive; PBKDF2 derives a fresh AES key; nonce = 0^32 || frame index.
fn cipher(password: &str, salt: &[u8]) -> Aes256Gcm {
    let mut key=[0;32]; pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(),salt,600_000,&mut key);
    Aes256Gcm::new_from_slice(&key).unwrap()
}
pub fn seal(mut input: impl Read, mut out: impl Write, password: &str) -> Result<()> {
    let mut salt=[0;16]; getrandom::fill(&mut salt).map_err(|_| "drive_random")?;
    out.write_all(b"RALOAE01").and_then(|_| out.write_all(&salt)).map_err(|_| "drive_io")?;
    let aes=cipher(password,&salt); let mut index=0u64;
    loop {
        let mut buf=vec![0;BLOCK]; let mut n=0;
        while n<BLOCK { let k=input.read(&mut buf[n..]).map_err(|_| "drive_io")?; if k==0 {break;} n+=k; }
        let mut nonce=[0;12]; nonce[4..].copy_from_slice(&index.to_be_bytes());
        let encrypted=aes.encrypt(Nonce::from_slice(&nonce),&buf[..n]).map_err(|_| "drive_encrypt")?;
        out.write_all(&(encrypted.len() as u32).to_be_bytes()).and_then(|_|out.write_all(&encrypted)).map_err(|_| "drive_io")?;
        if n==0 { break; } index=index.checked_add(1).ok_or("drive_size")?;
    }
    Ok(())
}
pub fn unseal(mut input: impl Read, mut out: impl Write, password: &str) -> Result<()> {
    let mut header=[0;24]; input.read_exact(&mut header).map_err(|_| "drive_format")?;
    if &header[..8]!=b"RALOAE01" { return Err("drive_format"); }
    let aes=cipher(password,&header[8..]); let mut index=0u64;
    loop {
        let mut len=[0;4]; input.read_exact(&mut len).map_err(|_| "drive_truncated")?;
        let n=u32::from_be_bytes(len) as usize; if !(16..=BLOCK+16).contains(&n) {return Err("drive_format");}
        let mut buf=vec![0;n]; input.read_exact(&mut buf).map_err(|_| "drive_truncated")?;
        let mut nonce=[0;12]; nonce[4..].copy_from_slice(&index.to_be_bytes());
        let plain=aes.decrypt(Nonce::from_slice(&nonce),buf.as_slice()).map_err(|_| "drive_password_or_integrity")?;
        if plain.is_empty() { let mut end=[0;1]; if input.read(&mut end).map_err(|_| "drive_io")?!=0 {return Err("drive_format");} return Ok(()); }
        out.write_all(&plain).map_err(|_| "drive_io")?; index=index.checked_add(1).ok_or("drive_size")?;
    }
}

#[derive(Clone)]
pub struct Drive { http:reqwest::Client, api:String, upload:String, token:String }
impl Drive {
    pub fn google() -> Self {
        static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
        let http = CLIENT
            .get_or_init(|| {
                reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(600))
                    .build()
                    .unwrap()
            })
            .clone();
        Self { http,api:"https://www.googleapis.com/drive/v3".into(),upload:"https://www.googleapis.com/upload/drive/v3".into(),token:"https://oauth2.googleapis.com/token".into() }
    }
    async fn send(&self,request:reqwest::RequestBuilder)->Result<reqwest::Response> {
        for attempt in 0..3 {
            let req=request.try_clone().ok_or("drive_request")?;
            match req.send().await {
                Ok(r) if r.status().as_u16()!=429 && !r.status().is_server_error()=>return Ok(r),
                _ if attempt==2=>return Err("drive_http"),
                _=>tokio::time::sleep(Duration::from_millis(250 << attempt)).await,
            }
        }
        Err("drive_http")
    }
    async fn response(r:reqwest::Response) -> Result<Value> {
        if !r.status().is_success() {return Err("drive_http");} r.json().await.map_err(|_| "drive_response")
    }
    pub async fn exchange(&self, cfg:&mut Config, code:&str, state:&str) -> Result<()> {
        if cfg.pending_state.is_empty() || state!=cfg.pending_state {return Err("drive_oauth_state");}
        let v=Self::response(self.http.post(&self.token).form(&[("client_id",cfg.client_id.as_str()),("client_secret",&cfg.client_secret),("redirect_uri",&cfg.redirect_uri),("code",code),("grant_type","authorization_code")]).send().await.map_err(|_| "drive_oauth")?).await?;
        cfg.refresh_token=v["refresh_token"].as_str().filter(|v|!v.is_empty()).ok_or("drive_refresh_token")?.into(); cfg.pending_state.clear(); Ok(())
    }
    pub async fn access(&self,cfg:&Config) -> Result<String> {
        let v=Self::response(self.http.post(&self.token).form(&[("client_id",cfg.client_id.as_str()),("client_secret",&cfg.client_secret),("refresh_token",&cfg.refresh_token),("grant_type","refresh_token")]).send().await.map_err(|_| "drive_oauth")?).await?;
        Ok(v["access_token"].as_str().ok_or("drive_access_token")?.into())
    }
    pub async fn list(&self,token:&str,folder:&str) -> Result<Vec<Value>> {
        if !valid_id(folder) {return Err("drive_folder");}
        let mut files=Vec::new(); let mut page=String::new();
        loop {
            let v=Self::response(self.send(self.http.get(format!("{}/files",self.api)).bearer_auth(token).query(&[("q",format!("'{folder}' in parents and trashed = false")),("fields","nextPageToken,files(id,name,createdTime,appProperties,size)".into()),("pageSize","1000".into()),("pageToken",page)])).await?).await?;
            files.extend(v["files"].as_array().ok_or("drive_response")?.iter().cloned());
            page=v["nextPageToken"].as_str().unwrap_or("").into(); if page.is_empty(){break;}
        } Ok(files)
    }
    pub async fn find_folder(&self,token:&str,uid:&str)->Result<Option<String>> {
        let name=format!("Ralo {uid}").replace('\\',"\\\\").replace('\'',"\\'");
        let v=Self::response(self.send(self.http.get(format!("{}/files",self.api)).bearer_auth(token)
            .query(&[("q",format!("name = '{name}' and mimeType = 'application/vnd.google-apps.folder' and trashed = false")),("fields","files(id,createdTime)".into()),("orderBy","createdTime".into()),("pageSize","1000".into())])
            ).await?).await?;
        Ok(v["files"].as_array().ok_or("drive_response")?.first().and_then(|f|f["id"].as_str()).filter(|s|valid_id(s)).map(str::to_owned))
    }
    pub async fn folder(&self,token:&str,uid:&str) -> Result<String> {
        if let Some(id)=self.find_folder(token,uid).await?{return Ok(id);}
        let v=Self::response(self.http.post(format!("{}/files",self.api)).bearer_auth(token).json(&json!({"name":format!("Ralo {uid}"),"mimeType":"application/vnd.google-apps.folder"})).send().await.map_err(|_| "drive_http")?).await?;
        Ok(v["id"].as_str().filter(|v|valid_id(v)).ok_or("drive_response")?.into())
    }
    pub async fn upload(&self,token:&str,metadata:Value,path:&Path) -> Result<String> {
        for attempt in 0..3 {
            // A lost acknowledgement may still have committed the content blob.
            if attempt>0 && metadata["appProperties"]["hash"].is_string() {
                if let Some(folder)=metadata["parents"][0].as_str(){
                    if let Ok(files)=self.list(token,folder).await {
                        for f in files.iter().filter(|f|f["appProperties"]["hash"]==metadata["appProperties"]["hash"]){
                            if let (Some(id),Ok(m))=(f["id"].as_str(),fs::metadata(path)){
                                if self.verify(token,id,m.len()).await.is_ok(){return Ok(id.to_owned());}
                            }
                        }
                    }
                }
            }
            match self.upload_once(token,metadata.clone(),path).await {
                Ok(id)=>return Ok(id),
                Err(e) if attempt==2=>return Err(e),
                Err(_)=>tokio::time::sleep(Duration::from_millis(250 << attempt)).await,
            }
        }
        Err("drive_upload")
    }
    async fn verify(&self,token:&str,id:&str,len:u64)->Result<()> {
        if !valid_id(id){return Err("drive_id");}
        let v=Self::response(self.send(self.http.get(format!("{}/files/{id}",self.api)).bearer_auth(token)
            .query(&[("fields","id,size")])).await?).await?;
        if v["id"]!=id || v["size"].as_str().and_then(|s|s.parse::<u64>().ok())!=Some(len){return Err("drive_size_mismatch");}
        Ok(())
    }
    async fn upload_once(&self,token:&str,metadata:Value,path:&Path) -> Result<String> {
        let file=tokio::fs::File::open(path).await.map_err(|_| "drive_io")?;
        let len=file.metadata().await.map_err(|_| "drive_io")?.len();
        let r=self.http.post(format!("{}/files?uploadType=resumable",self.upload)).bearer_auth(token).header("X-Upload-Content-Length",len).json(&metadata).send().await.map_err(|_| "drive_http")?;
        if !r.status().is_success(){return Err("drive_upload");}
        let location=r.headers().get("location").and_then(|v|v.to_str().ok()).ok_or("drive_upload_location")?;
        let url=reqwest::Url::parse(location).map_err(|_| "drive_upload_location")?;
        let origin=reqwest::Url::parse(&self.upload).unwrap();
        if url.origin()!=origin.origin(){return Err("drive_upload_origin");}
        let body=futures_util::stream::try_unfold(file,|mut file|async move {
            use tokio::io::AsyncReadExt;
            let mut buf=vec![0;BLOCK]; let n=file.read(&mut buf).await?;
            Ok::<_,io::Error>(if n==0{None}else{buf.truncate(n);Some((buf,file))})
        });
        let v=Self::response(self.http.put(url).bearer_auth(token).header("Content-Length",len).body(reqwest::Body::wrap_stream(body)).send().await.map_err(|_| "drive_upload")?).await?;
        let id=v["id"].as_str().filter(|v|valid_id(v)).ok_or("drive_response")?;
        self.verify(token,id,len).await?;
        Ok(id.into())
    }
    pub async fn download(&self,token:&str,id:&str,path:&Path) -> Result<()> {
        if path.exists(){return Err("drive_io");}
        for attempt in 0..3 {
            match self.download_once(token,id,path).await {
                Ok(())=>return Ok(()),
                Err(e)=>{
                    let _=tokio::fs::remove_file(path).await;
                    if attempt==2{return Err(e);}
                    tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
                }
            }
        }
        Err("drive_download")
    }
    async fn download_once(&self,token:&str,id:&str,path:&Path) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        if !valid_id(id){return Err("drive_id");}
        let mut r=self.send(self.http.get(format!("{}/files/{id}?alt=media",self.api)).bearer_auth(token)).await?;
        if !r.status().is_success(){return Err("drive_download");}
        let mut options=tokio::fs::OpenOptions::new();options.write(true).create_new(true);
        #[cfg(unix)] options.mode(0o600);
        let mut f=options.open(path).await.map_err(|_| "drive_io")?;
        while let Some(chunk)=r.chunk().await.map_err(|_| "drive_download")? { f.write_all(&chunk).await.map_err(|_| "drive_io")?; }
        f.sync_all().await.map_err(|_| "drive_io")
    }
    pub async fn delete(&self,token:&str,id:&str) -> Result<()> {
        if !valid_id(id){return Err("drive_id");}
        let r=self.send(self.http.delete(format!("{}/files/{id}",self.api)).bearer_auth(token)).await?;
        if r.status().is_success(){Ok(())}else{Err("drive_delete")}
    }
}
fn valid_id(v:&str)->bool { !v.is_empty() && v.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'_' || b==b'-') }
pub fn authorization(cfg:&mut Config) -> Result<String> {
    if cfg.client_id.is_empty(){return Err("drive_client_id");}
    cfg.pending_state=crate::auth::random_token().map_err(|_| "drive_random")?;
    let mut url=reqwest::Url::parse("https://accounts.google.com/o/oauth2/v2/auth").unwrap();
    url.query_pairs_mut().extend_pairs([("client_id",cfg.client_id.as_str()),("redirect_uri",&cfg.redirect_uri),("response_type","code"),("scope",SCOPE),("access_type","offline"),("prompt","consent"),("state",&cfg.pending_state)]);
    Ok(url.into())
}

pub fn rotation(files:&[Value],keep:usize)->Vec<String> {
    let mut full:Vec<_>=files.iter().filter(|f|f["appProperties"]["kind"]=="full").collect();
    full.sort_by_key(|f|f["name"].as_str().unwrap_or(""));
    let bases:Vec<_>=full.iter().rev().take(keep.max(1)).filter_map(|f|f["id"].as_str()).collect();
    let mut removed:Vec<String>=files.iter().filter(|f| { let p=&f["appProperties"]; (p["kind"]=="full" && !bases.contains(&f["id"].as_str().unwrap_or(""))) || (p["kind"]=="delta" && !bases.contains(&p["base"].as_str().unwrap_or(""))) }).filter_map(|f|f["id"].as_str().map(str::to_owned)).collect();
    let live:Vec<_>=files.iter().filter(|f|!removed.iter().any(|id|f["id"]==id.as_str())).filter_map(|f|f["appProperties"]["manifest"].as_str()).collect();
    removed.extend(files.iter().filter(|f|f["appProperties"]["kind"]=="manifest" && !live.contains(&f["id"].as_str().unwrap_or(""))).filter_map(|f|f["id"].as_str().map(str::to_owned)));
    removed
}

pub async fn run(store:Arc<crate::store::Store>,full:bool)->Result<Value> {
    let _guard=LOCK.lock().await;
    let dir=store.dir().to_owned(); let mut cfg=Config::load(&dir);
    let result=run_inner(&store,&mut cfg,full).await;
    cfg.last_run=crate::auth::now(); cfg.last_status=if result.is_ok(){"ok"}else{"error"}.into(); cfg.last_error=result.as_ref().err().copied().unwrap_or("").into();
    if result.is_ok(){cfg.retry_count=0;cfg.retry_at=0.0;}
    else{cfg.retry_count=cfg.retry_count.saturating_add(1);cfg.retry_at=cfg.last_run+(30u64 << cfg.retry_count.min(7)) as f64;}
    cfg.save(&dir)?; result
}
async fn run_inner(store:&Arc<crate::store::Store>,cfg:&mut Config,full:bool)->Result<Value> {
    run_with(store,cfg,full,&Drive::google()).await
}
async fn run_with(store:&Arc<crate::store::Store>,cfg:&mut Config,full:bool,drive:&Drive)->Result<Value> {
    let token=drive.access(cfg).await?;
    let folder=drive.folder(&token,store.uid()).await?;
    if cfg.folder!=folder{cfg.folder=folder;cfg.base.clear();cfg.cursor=0;cfg.readers.clear();cfg.save(store.dir())?;}
    let temp=Temp::new(store.dir())?;
    shared::password_check(cfg,drive,&token,&temp).await?;
    if cfg.device_id.is_empty(){cfg.device_id=crate::auth::random_token().map_err(|_|"drive_random")?;cfg.base.clear();cfg.cursor=0;cfg.save(store.dir())?;}
    shared::pull(store,cfg,drive,&token,&temp,None).await?;
    let date=crate::backup::load_config(store.dir());
    let now=crate::auth::now(); let (y,m,d,hh,mm,_)=crate::backup::local_ymd_hms(now as i64,date.tz_offset_min);
    let today=format!("{y:04}-{m:02}-{d:02}");
    let scheduled=format!("{hh:02}:{mm:02}")>=date.time;
    let full=full || cfg.base.is_empty() || (cfg.last_full_date!=today && scheduled);
    let path=temp.path.clone(); let st=store.clone();let cursor=cfg.cursor;let password=cfg.password.clone();
    let next=tokio::task::spawn_blocking(move || {
        let raw=path.join("raw");
        let next=st.drive_delta(if full{0}else{cursor},&raw).map_err(|_| "drive_delta")?;
        let packed=path.join("gzip");
        let mut gzip=flate2::write::GzEncoder::new(fs::File::create(&packed).map_err(|_| "drive_io")?,flate2::Compression::default());
        io::copy(&mut fs::File::open(&raw).map_err(|_| "drive_io")?,&mut gzip).map_err(|_| "drive_io")?;gzip.finish().map_err(|_| "drive_io")?;
        if !password.is_empty(){seal(fs::File::open(&packed).map_err(|_| "drive_io")?,fs::File::create(path.join("upload")).map_err(|_| "drive_io")?,&password)?;}else{fs::rename(packed,path.join("upload")).map_err(|_| "drive_io")?;}
        fs::remove_file(raw).map_err(|_|"drive_io")?;
        let _=fs::remove_file(path.join("gzip"));
        Ok::<i64,&'static str>(next)
    }).await.map_err(|_| "drive_worker")??;
    // Media and its portable manifest must be durable before advancing the message cursor.
    sync_media(store,cfg,drive,&token,&temp).await?;
    let manifest_path=temp.path.join("manifest");
    let media=shared::portable_media(cfg);let password=cfg.password.clone();let output=manifest_path.clone();
    tokio::task::spawn_blocking(move||{
        let manifest=serde_json::to_vec(&media).map_err(|_|"drive_manifest")?;
        if password.is_empty(){fs::write(output,manifest).map_err(|_|"drive_io")}
        else{seal(manifest.as_slice(),fs::File::create(output).map_err(|_|"drive_io")?,&password)}
    }).await.map_err(|_|"drive_worker")??;
    // Reserve sequence before publishing: a crash cannot reuse an acknowledged segment number.
    cfg.sequence=cfg.sequence.checked_add(1).ok_or("drive_sequence")?;cfg.save(store.dir())?;
    let manifest_id=drive.upload(&token,json!({"name":format!("ralo-{now:020.6}-media"),"parents":[cfg.folder],"appProperties":{"kind":"manifest","device":cfg.device_id}}),&manifest_path).await?;
    fs::remove_file(&manifest_path).map_err(|_|"drive_io")?;
    let kind=if full{"full"}else{"delta"};
    let id=drive.upload(&token,json!({"name":format!("ralo-{}-{:020}-{kind}",cfg.device_id,cfg.sequence),"parents":[cfg.folder],"appProperties":{"kind":kind,"segment":"2","device":cfg.device_id,"sequence":cfg.sequence.to_string(),"uid":store.uid(),"manifest":manifest_id,"base":if full{""}else{&cfg.base},"from":cursor.to_string(),"cursor":next.to_string(),"encrypted":(!cfg.password.is_empty()).to_string()}}),&temp.path.join("upload")).await?;
    fs::remove_file(temp.path.join("upload")).map_err(|_|"drive_io")?;
    // Commit cursor only after the server confirms the complete archive.
    cfg.cursor=next;cfg.bootstrapped=true;if full{cfg.base=id.clone();cfg.last_full_date=today;}cfg.save(store.dir())?;
    let files=drive.list(&token,&cfg.folder).await?;
    let own:Vec<_>=files.into_iter().filter(|f|f["appProperties"]["device"]==cfg.device_id).collect();
    for id in rotation(&own,cfg.keep){drive.delete(&token,&id).await?;}
    Ok(json!({"id":id,"kind":kind,"cursor":next}))
}

pub async fn scheduled(store:Arc<crate::store::Store>) {
    let cfg=Config::load(store.dir());
    let now=crate::auth::now();
    if !cfg.refresh_token.is_empty() && now>=cfg.retry_at &&
        (!cfg.bootstrapped || (cfg.enabled && now-cfg.last_run>=cfg.interval_minutes.max(1) as f64*60.0)) {let _=run(store,false).await;}

}

fn unpack(source:&Path,target:&Path,password:&str,encrypted:bool)->Result<()> {
    let packed=target.with_extension("packed");
    if encrypted {unseal(fs::File::open(source).map_err(|_|"drive_io")?,fs::File::create(&packed).map_err(|_|"drive_io")?,password)?;}else{fs::copy(source,&packed).map_err(|_|"drive_io")?;}
    let mut gzip=flate2::read::GzDecoder::new(fs::File::open(packed).map_err(|_|"drive_io")?);
    let mut out=fs::File::create(target).map_err(|_|"drive_io")?;
    // Prevent a malicious archive exhausting the disk (same 1 GiB DB ceiling as Store).
    let n=io::copy(&mut (&mut gzip).take(1024*1024*1024+1),&mut out).map_err(|_|"drive_gzip")?;
    if n>1024*1024*1024{return Err("drive_size");}Ok(())
}
pub async fn restore(store:Arc<crate::store::Store>,id:&str,password:String)->Result<()> {
    let _guard=LOCK.lock().await;
    let dir=store.dir().to_owned();let mut cfg=Config::load(&dir);let drive=Drive::google();
    restore_with(store,id,password,&drive,&mut cfg).await
}
async fn restore_with(store:Arc<crate::store::Store>,id:&str,password:String,drive:&Drive,cfg:&mut Config)->Result<()> {
    let dir=store.dir().to_owned();let token=drive.access(cfg).await?;
    if cfg.folder.is_empty(){cfg.folder=drive.find_folder(&token,store.uid()).await?.ok_or("drive_not_found")?;}
    let files=drive.list(&token,&cfg.folder).await?;
    let selected=files.iter().find(|f|f["id"]==id).ok_or("drive_not_found")?;
    if selected["appProperties"]["segment"]=="2" {
        let previous=cfg.password.clone();cfg.password=password;
        let temp=Temp::new(&dir)?;
        let result=async {shared::password_check(cfg,drive,&token,&temp).await?;shared::pull(&store,cfg,drive,&token,&temp,Some(id)).await}.await;
        if result.is_err(){cfg.password=previous;}return result;
    }
    let base=if selected["appProperties"]["kind"]=="full"{id}else{selected["appProperties"]["base"].as_str().ok_or("drive_chain")?};
    let full=files.iter().find(|f|f["id"]==base && f["appProperties"]["kind"]=="full").ok_or("drive_chain")?;
    let mut chain=vec![full.clone()];
    if base!=id {
        let mut deltas:Vec<_>=files.iter().filter(|f| f["appProperties"]["kind"]=="delta" && f["appProperties"]["base"]==base && f["name"].as_str()<=selected["name"].as_str()).cloned().collect();
        deltas.sort_by_key(|v|v["name"].as_str().unwrap_or("").to_owned());chain.extend(deltas);
    }
    let temp=Temp::new(&dir)?;let mut paths=Vec::new();let mut cursor=full["appProperties"]["cursor"].as_str().ok_or("drive_chain")?.to_owned();
    for (i,file) in chain.iter().enumerate(){
        if i>0 && file["appProperties"]["from"]!=cursor {return Err("drive_chain_gap");}
        cursor=file["appProperties"]["cursor"].as_str().ok_or("drive_chain")?.into();
        let source=temp.path.join(format!("in-{i}"));let target=temp.path.join(format!("out-{i}"));
        drive.download(&token,file["id"].as_str().ok_or("drive_id")?,&source).await?;
        let pw=password.clone();let out=target.clone();let encrypted=file["appProperties"]["encrypted"]=="true";
        tokio::task::spawn_blocking(move||unpack(&source,&out,&pw,encrypted)).await.map_err(|_|"drive_worker")??;paths.push(target);
    }
    let media=if let Some(manifest)=selected["appProperties"]["manifest"].as_str(){
        let path=temp.path.join("media-manifest");drive.download(&token,manifest,&path).await?;
        let password=password.clone();let encrypted=selected["appProperties"]["encrypted"]=="true";
        Some(tokio::task::spawn_blocking(move||{
            if fs::metadata(&path).map_err(|_|"drive_io")?.len()>64*1024*1024{return Err("drive_manifest_size");}
            let bytes=fs::read(path).map_err(|_|"drive_io")?;let mut plain=Vec::new();
            if encrypted{unseal(bytes.as_slice(),&mut plain,&password)?;}else{plain=bytes;}
            serde_json::from_slice::<std::collections::BTreeMap<String,MediaEntry>>(&plain).map_err(|_|"drive_manifest")
        }).await.map_err(|_|"drive_worker")??)
    }else{None};
    // Persist the verified media mapping before replacing messages. A config write failure
    // must leave the live database untouched; a database failure rolls the mapping back.
    let previous=cfg.clone();
    if let Some(media)=media{shared::merge_media(cfg,media);cfg.password=password;}
    cfg.base.clear();cfg.cursor=0;cfg.save(&dir)?;
    let result=tokio::task::spawn_blocking(move||store.drive_restore(&paths[0],&paths[1..]).map_err(|_|"drive_restore")).await.map_err(|_|"drive_worker").and_then(|r|r);
    if result.is_err(){*cfg=previous;cfg.base.clear();cfg.cursor=0;cfg.save(&dir)?;}
    result
}

#[derive(Default,Serialize,Deserialize,Clone)]
pub struct MediaEntry {pub id:String,pub encrypted:bool,pub fingerprint:String,#[serde(default)] pub remote_size:u64}
async fn sync_media(store:&crate::store::Store,cfg:&mut Config,drive:&Drive,token:&str,temp:&Temp)->Result<()> {
    let namespace=format!("m7-downloads-{}",crate::auth::digest(store.uid()));
    let root=store.dir().join(namespace);
    let Ok(meta)=fs::symlink_metadata(&root) else{return Ok(());};
    if !meta.is_dir() || meta.file_type().is_symlink(){return Err("drive_media_path");}
    let mut blobs=drive.list(token,&cfg.folder).await?;
    for entry in fs::read_dir(&root).map_err(|_|"drive_io")? {
        let entry=entry.map_err(|_|"drive_io")?;let name=entry.file_name().to_string_lossy().into_owned();
        if !valid_cache_key(&name){continue;}
        let meta=fs::symlink_metadata(entry.path()).map_err(|_|"drive_io")?;
        if !meta.is_file() || meta.file_type().is_symlink(){continue;}
        let fingerprint=format!("{}:{:?}",meta.len(),meta.modified().map_err(|_|"drive_io")?);
        if cfg.media.get(&name).is_none_or(|v|v.fingerprint!=fingerprint || v.remote_size==0) {
            use sha2::Digest;
            let mut input=fs::File::open(entry.path()).map_err(|_|"drive_io")?;
            let mut hash=Sha256::new();let mut buffer=[0u8;BLOCK];
            loop{let n=input.read(&mut buffer).map_err(|_|"drive_io")?;if n==0{break;}hash.update(&buffer[..n]);}
            let hash=format!("{:x}",hash.finalize());
            let existing=blobs.iter().find(|f|f["appProperties"]["hash"]==hash).cloned();
            let source=entry.path();let target=temp.path.join("media");let out=target.clone();let password=cfg.password.clone();
            tokio::task::spawn_blocking(move|| {
                let mut input=fs::File::open(source).map_err(|_|"drive_io")?;let mut output=fs::File::create(out).map_err(|_|"drive_io")?;
                if password.is_empty(){io::copy(&mut input,&mut output).map_err(|_|"drive_io")?;}else{seal(input,output,&password)?;}Ok::<_,&'static str>(())
            }).await.map_err(|_|"drive_worker")??;
            let id=if let Some(file)=&existing{file["id"].as_str().ok_or("drive_id")?.to_owned()}else{drive.upload(token,json!({"name":format!("blob-{hash}"),"parents":[cfg.folder],"appProperties":{"kind":"media","hash":hash,"encrypted":(!cfg.password.is_empty()).to_string()}}),&target).await?};
            let remote_size=if let Some(file)=existing{file["size"].as_str().and_then(|s|s.parse().ok()).ok_or("drive_size")?}else{fs::metadata(&target).map_err(|_|"drive_io")?.len()};
            blobs.push(json!({"id":id,"size":remote_size.to_string(),"appProperties":{"hash":hash}}));
            cfg.media.insert(name.clone(),MediaEntry{id,encrypted:!cfg.password.is_empty(),fingerprint:fingerprint.clone(),remote_size});cfg.save(store.dir())?;
        }
        // Remove each staging media immediately; it must not accumulate locally.
        let _=fs::remove_file(temp.path.join("media"));
        if cfg.delete_local {
            let remote=cfg.media.get(&name).ok_or("drive_media_missing")?;
            if remote.remote_size==0{return Err("drive_media_unverified");}
            drive.verify(token,&remote.id,remote.remote_size).await?;
            let current=fs::symlink_metadata(entry.path()).map_err(|_|"drive_io")?;
            if current.is_file() && format!("{}:{:?}",current.len(),current.modified().map_err(|_|"drive_io")?)==fingerprint {
                fs::remove_file(entry.path()).map_err(|_|"drive_io")?;
            }
        }
    }Ok(())
}
fn valid_cache_key(name:&str)->bool { !name.is_empty() && name.len()<=128 && name.bytes().all(|b|b.is_ascii_hexdigit()) }
/// Rehydrate an evicted media file into the existing private cache on demand.
pub async fn hydrate(dir:&Path,uid:&str,keys:&[String])->Result<()> {
    if tokio::fs::metadata(dir.join("drive.json")).await.is_err() {
        return Ok(());
    }
    let _guard=LOCK.lock().await;
    hydrate_with(dir,uid,keys,&Drive::google()).await
}
async fn hydrate_with(dir:&Path,uid:&str,keys:&[String],d:&Drive)->Result<()> {
    let dir_owned = dir.to_owned();
    let mut cfg = tokio::task::spawn_blocking(move || Config::load(&dir_owned))
        .await
        .map_err(|_| "drive_worker")?;
    let Some((key,entry))=keys.iter().find_map(|key|cfg.media.get(key).map(|v|(key,v))) else{return Ok(());};
    if !valid_cache_key(key){return Err("drive_media_path");}
    let root=dir.join(format!("m7-downloads-{}",crate::auth::digest(uid)));
    if fs::symlink_metadata(&root).is_ok_and(|m|m.file_type().is_symlink()){return Err("drive_media_path");}
    crate::storage::private_dir(&root).map_err(|_|"drive_io")?;
    if let Ok(meta)=fs::symlink_metadata(root.join(key)) {
        if meta.file_type().is_symlink() || !meta.is_file(){return Err("drive_media_path");}
        shared::touch(&root.join(key))?;
        return Ok(());
    }
    let temp=Temp::new(dir)?;let source=temp.path.join("remote");let token=d.access(&cfg).await?;
    d.download(&token,&entry.id,&source).await?;
    if entry.remote_size>0 && fs::metadata(&source).map_err(|_|"drive_io")?.len()!=entry.remote_size{return Err("drive_size_mismatch");}
    let target=temp.path.join("plain");let out=target.clone();let password=cfg.password.clone();let encrypted=entry.encrypted;
    tokio::task::spawn_blocking(move||{
        if encrypted {unseal(fs::File::open(source).map_err(|_|"drive_io")?,fs::File::create(out).map_err(|_|"drive_io")?,&password)}else{fs::rename(source,out).map_err(|_|"drive_io")}
    }).await.map_err(|_|"drive_worker")??;
    shared::evict(&root,fs::metadata(&target).map_err(|_|"drive_io")?.len(),if cfg.cache_bytes==0{256*1024*1024}else{cfg.cache_bytes},key,&cfg.media)?;
    fs::rename(target,root.join(key)).map_err(|_|"drive_io")?;
    cfg.media.get_mut(key).ok_or("drive_media_missing")?.fingerprint=shared::fingerprint(&root.join(key))?;cfg.save(dir)?;Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encryption_roundtrip_tamper_truncate_wrong_password() {
        let data=vec![42;BLOCK*2+19];let mut sealed=Vec::new();seal(data.as_slice(),&mut sealed,"mật khẩu").unwrap();
        let mut plain=Vec::new();unseal(sealed.as_slice(),&mut plain,"mật khẩu").unwrap();assert_eq!(plain,data);
        assert!(unseal(sealed.as_slice(),io::sink(),"wrong").is_err());
        assert!(unseal(&sealed[..sealed.len()-20],io::sink(),"mật khẩu").is_err());
        sealed[40]^=1;assert!(unseal(sealed.as_slice(),io::sink(),"mật khẩu").is_err());
    }
    #[test]
    fn rotation_keeps_dependencies_and_media() {
        let files=vec![json!({"id":"a","name":"001","appProperties":{"kind":"full"}}),json!({"id":"b","name":"002","appProperties":{"kind":"delta","base":"a"}}),json!({"id":"c","name":"003","appProperties":{"kind":"full"}}),json!({"id":"d","name":"004","appProperties":{"kind":"delta","base":"c"}}),json!({"id":"media","appProperties":{"kind":"media"}})];
        assert_eq!(rotation(&files,1),vec!["a","b"]);assert!(rotation(&files,2).is_empty());
    }
    #[test]
    fn delta_cursor_snapshot_restore_late_timestamp() {
        let root=crate::test_support::Fixture::new();let store=crate::store::Store::open(&root.0,"test").unwrap();
        store.record("user","peer",&json!({"id":"1","content":"one","timestamp":1000})).unwrap();
        let temp=Temp::new(&root.0).unwrap();let base=temp.path.join("base");store.backup_into(&base).unwrap();
        let delta=temp.path.join("delta");let c=store.drive_delta(0,&delta).unwrap();assert!(c>0);
        store.record("user","peer",&json!({"id":"2","content":"late","timestamp":1})).unwrap();
        let next=store.drive_delta(c,&delta).unwrap();assert!(next>c);
        let text=fs::read_to_string(&delta).unwrap();assert!(text.contains("late"));assert!(!text.contains("one"));
        let empty=temp.path.join("empty");assert_eq!(store.drive_delta(next,&empty).unwrap(),next);assert_eq!(fs::metadata(empty).unwrap().len(),0);
        store.drive_restore(&base,&[delta]).unwrap();assert_eq!(store.thread_message_count("user","peer").unwrap(),2);
    }
    #[tokio::test]
    async fn mock_upload_download_oauth_errors_and_origin() {
        use axum::{Router,routing::{post,get,put},http::HeaderMap};
        let bytes=Arc::new(Mutex::new(Vec::<u8>::new()));let saved=bytes.clone();
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let origin=format!("http://{}",listener.local_addr().unwrap());let location=format!("{origin}/session");
        let router=Router::new().route("/token",post(||async{axum::Json(json!({"access_token":"mock"}))}))
            .route("/upload/files",post(move|headers:HeaderMap|{let location=location.clone();async move{assert_eq!(headers["authorization"],"Bearer mock");([("location",location)],"{}")} }))
            .route("/session",put(move|body:axum::body::Bytes|{let saved=saved.clone();async move{*saved.lock().await=body.to_vec();axum::Json(json!({"id":"file1"}))}}))
            .route("/api/files/file1",get(move|q:axum::extract::Query<std::collections::HashMap<String,String>>|{let bytes=bytes.clone();async move{
                use axum::response::IntoResponse;
                if q.get("alt").is_some(){bytes.lock().await.clone().into_response()}
                else{axum::Json(json!({"id":"file1","size":bytes.lock().await.len().to_string()})).into_response()}
            }}));
        let task=tokio::spawn(async move{axum::serve(listener,router).await.unwrap();});
        let drive=Drive{api:format!("{origin}/api"),upload:format!("{origin}/upload"),token:format!("{origin}/token"),..Drive::google()};
        let token=drive.access(&Config::default()).await.unwrap();let root=crate::test_support::Fixture::new();let input=root.0.join("input");fs::write(&input,b"compressed stream fixture").unwrap();
        assert_eq!(drive.upload(&token,json!({"name":"test"}),&input).await.unwrap(),"file1");
        let out=root.0.join("output");drive.download(&token,"file1",&out).await.unwrap();assert_eq!(fs::read(input).unwrap(),fs::read(out).unwrap());
        assert!(drive.download(&token,"../bad",&root.0.join("bad")).await.is_err());task.abort();
    }
    #[test]
    fn private_config_no_secrets_and_validation() {
        let root=crate::test_support::Fixture::new();let mut c=Config::load(&root.0);c.password="secret".into();c.refresh_token="token".into();c.client_secret="clientsecret".into();c.client_id="fixture-client.apps.googleusercontent.com".into();c.save(&root.0).unwrap();
        let public=c.public().to_string();assert!(!public.contains(&c.client_id));assert!(c.public().get("key_hint").is_some());for key in ["refresh_token","client_secret","password","client_id"]{assert!(c.public().get(key).is_none());}for secret in ["secret","token","clientsecret"]{assert!(!public.contains(secret));}
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;assert_eq!(fs::metadata(root.0.join("drive.json")).unwrap().permissions().mode()&0o777,0o600);}
        assert!(c.patch(&json!({"interval_minutes":0})).is_err());assert!(c.patch(&json!({"keep":31})).is_err());
    }
    #[tokio::test]
    async fn hydrate_skips_when_drive_json_absent_and_reuses_client() {
        let root = crate::test_support::Fixture::new();
        let _guard = LOCK.lock().await;
        let res = tokio::time::timeout(
            Duration::from_secs(2),
            hydrate(&root.0, "u1", &["abc".into()]),
        )
        .await;
        assert_eq!(res.expect("hydrate should return without waiting on LOCK"), Ok(()));
        let _first = Drive::google();
        let _second = Drive::google();
    }
}

#[cfg(test)]
mod mock_tests;

mod shared;
