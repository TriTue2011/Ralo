use std::{sync::Arc,time::{Duration,Instant}};
use reqwest::{Url,StatusCode};
use serde_json::{Value,json};
use super::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session,cursor::text};
use crate::store::first;
mod profiles;
pub mod profile_names;
pub use profile_names::{FILENAME as PROFILE_NAMES_FILE, ProfileNames, find_name as find_profile_name};

pub const PLACEHOLDER_STRANGER: &str = "Người lạ";
pub const PLACEHOLDER_USER: &str = "Người dùng Ralo";
pub const PLACEHOLDER_GROUP: &str = "Nhóm Ralo";
pub const PLACEHOLDER_GROUP_MEMBER: &str = "Thành viên nhóm";
/// Tên giữ chỗ CŨ (trước khi đổi tên Ralo 27/11) còn trong DB — vẫn coi là «chưa biết tên» để được làm mới.
const LEGACY_PLACEHOLDERS: [&str; 2] = ["Người dùng Zalo", "Nhóm Zalo"];

pub fn is_placeholder_name(name: &str) -> bool {
    matches!(name.trim(), "" | "Tôi" | PLACEHOLDER_STRANGER | PLACEHOLDER_USER | PLACEHOLDER_GROUP | PLACEHOLDER_GROUP_MEMBER) || LEGACY_PLACEHOLDERS.contains(&name.trim())
}

pub fn is_valid_display_name(name: &str, id: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed != id && !is_placeholder_name(trimmed)
}

pub fn placeholder_for(kind: &str, status: &str) -> &'static str {
    if kind == "group" || status == "group" {
        PLACEHOLDER_GROUP
    } else if status == "stranger" {
        PLACEHOLDER_STRANGER
    } else {
        PLACEHOLDER_USER
    }
}

struct Cache { data:Option<Value>,at:Option<Instant>,fetched:u64,init:bool,retry:Option<Instant>,backoff:u64 }

#[derive(Default)]
struct BookInner {
    ready: bool,
    synced_at: f64,
    friends: std::collections::HashMap<String, String>,
    groups: std::collections::HashMap<String, String>,
    profiles: std::collections::HashMap<String, String>,
    ensurer: Option<Arc<dyn Fn(&[String]) + Send + Sync>>,
}

/// Bảng tra tên bạn/nhóm/hồ sơ và trạng thái kết bạn dùng chung trong phiên.
#[derive(Default)]
pub struct ContactBook(std::sync::RwLock<BookInner>);

impl ContactBook {
    pub fn ready(&self) -> bool { self.0.read().unwrap().ready }

    pub fn set_ensurer(&self, ensurer: Arc<dyn Fn(&[String]) + Send + Sync>) {
        self.0.write().unwrap().ensurer = Some(ensurer);
    }

    pub fn ensure_profiles(&self, ids: &[String]) {
        if ids.is_empty() { return; }
        let ensurer = self.0.read().unwrap().ensurer.clone();
        if let Some(ensurer) = ensurer {
            ensurer(ids);
        }
    }

    pub fn remember_profile(&self, id: &str, name: &str) {
        let name = name.trim();
        if !profiles::valid_id(id) || !is_valid_display_name(name, id) { return; }
        let mut inner = self.0.write().unwrap();
        if inner.profiles.len() >= 10000 && !inner.profiles.contains_key(id) {
            if let Some(oldest) = inner.profiles.keys().next().cloned() { inner.profiles.remove(&oldest); }
        }
        inner.profiles.insert(id.to_owned(), name.to_owned());
    }

    pub fn update_contacts(&self, data: &Value) {
        let mut friends = std::collections::HashMap::new();
        for row in data["friends"]["rows"].as_array().into_iter().flatten() {
            let id = text(&row["id"]);
            if !id.is_empty() { friends.insert(id, text(&row["name"])); }
        }
        let mut groups = std::collections::HashMap::new();
        let mut top_member_names = Vec::new();
        for row in data["groups"]["rows"].as_array().into_iter().flatten() {
            let id = text(&row["id"]);
            if !id.is_empty() { groups.insert(id, text(&row["name"])); }
            for m in row["top_members"].as_array().into_iter().flatten() {
                let mid = text(&m["id"]);
                let mname = text(&m["name"]);
                if profiles::valid_id(&mid) && is_valid_display_name(&mname, &mid) {
                    top_member_names.push((mid, mname));
                }
            }
        }
        let mut inner = self.0.write().unwrap();
        inner.ready = true;
        inner.synced_at = crate::auth::now();
        inner.friends = friends;
        inner.groups = groups;
        for (mid, mname) in top_member_names {
            if inner.profiles.len() >= 10000 && !inner.profiles.contains_key(&mid) { continue; }
            inner.profiles.entry(mid).or_insert(mname);
        }
    }

    pub fn update_profiles(&self, rows: &[Value]) {
        let mut inner = self.0.write().unwrap();
        for row in rows {
            let id = text(&row["id"]);
            let name = text(&row["name"]);
            if profiles::valid_id(&id) && is_valid_display_name(&name, &id) {
                if inner.profiles.len() >= 10000 && !inner.profiles.contains_key(&id) {
                    if let Some(oldest) = inner.profiles.keys().next().cloned() { inner.profiles.remove(&oldest); }
                }
                inner.profiles.insert(id, name);
            }
        }
    }

    pub fn contact_status(&self, kind: &str, id: &str, own: &str) -> &'static str {
        if kind == "group" { return "group"; }
        if id.is_empty() { return "unknown"; }
        let inner = self.0.read().unwrap();
        if !inner.ready { return "unknown"; }
        if id == own || inner.friends.contains_key(id) { "friend" } else { "stranger" }
    }

    pub fn friend_ids(&self) -> Option<std::collections::HashSet<String>> {
        let inner = self.0.read().unwrap();
        if !inner.ready { return None; }
        Some(inner.friends.keys().cloned().collect())
    }

    pub fn synced_at(&self) -> f64 { self.0.read().unwrap().synced_at }

    pub fn has_group(&self, id: &str) -> bool { self.0.read().unwrap().groups.contains_key(id) }

    pub fn remove_group(&self, id: &str) {
        self.0.write().unwrap().groups.remove(id);
    }

    pub fn add_group(&self, id: &str, name: &str) {
        if id.is_empty() { return; }
        let mut inner = self.0.write().unwrap();
        if !inner.ready { return; }
        let entry = inner.groups.entry(id.to_owned()).or_default();
        if is_valid_display_name(name, id) {
            *entry = name.trim().to_owned();
        }
    }

    pub fn group_ids(&self) -> Option<std::collections::HashSet<String>> {
        let inner = self.0.read().unwrap();
        if !inner.ready { return None; }
        Some(inner.groups.keys().cloned().collect())
    }

    pub fn has_known_name(&self, kind: &str, id: &str) -> bool {
        self.name(kind, id).is_some()
    }

    pub fn name(&self, kind: &str, id: &str) -> Option<String> {
        if id.is_empty() { return None; }
        let inner = self.0.read().unwrap();
        if kind == "group" {
            return inner.groups.get(id).filter(|s| is_valid_display_name(s, id)).cloned();
        }
        inner.friends.get(id).filter(|s| is_valid_display_name(s, id))
            .or_else(|| inner.profiles.get(id).filter(|s| is_valid_display_name(s, id)))
            .cloned()
    }

    pub fn display_name(&self, kind: &str, id: &str, own: &str, candidate: &str) -> String {
        if is_valid_display_name(candidate, id) {
            return candidate.trim().to_owned();
        }
        if let Some(name) = self.name(kind, id) {
            return name;
        }
        let status = self.contact_status(kind, id, own);
        if kind != "group" && !id.is_empty() && id != own && id != "0" {
            self.ensure_profiles(&[id.to_owned()]);
        }
        placeholder_for(kind, status).to_owned()
    }

    /// Trả về tên hiển thị cho người gửi trong nhóm: ưu tiên tên hợp lệ có sẵn, sau đó tra danh bạ/hồ sơ thành viên (`friends` + `profiles` gồm `top_members`), không thấy thì dùng nhãn trung tính `"Thành viên nhóm"` thay vì `"Người lạ"`.
    pub fn group_sender_display_name(&self, id: &str, own: &str, candidate: &str) -> String {
        if is_valid_display_name(candidate, id) {
            return candidate.trim().to_owned();
        }
        if let Some(name) = self.name("user", id) {
            return name;
        }
        if !id.is_empty() && id != own && id != "0" {
            self.ensure_profiles(&[id.to_owned()]);
        }
        PLACEHOLDER_GROUP_MEMBER.to_owned()
    }
}

pub struct Contacts {
    http:Arc<ZaloHttp>, endpoints:ZaloEndpoints, session:Session, identity:(i64,i64),cache:tokio::sync::Mutex<Cache>,
    profiles:tokio::sync::Mutex<profiles::ProfileCache>,
    book:Arc<ContactBook>,
}
#[derive(Debug)]
pub enum Error { RateLimited(u64),Upstream }

impl Contacts {
    pub fn new(http:Arc<ZaloHttp>,endpoints:ZaloEndpoints,session:Session,identity:(i64,i64))->Self {
        Self {http,endpoints,session,identity,cache:tokio::sync::Mutex::new(Cache {data:None,at:None,fetched:0,init:true,retry:None,backoff:60}),profiles:Default::default(),book:Arc::default()}
    }
    pub fn book(&self)->Arc<ContactBook> { self.book.clone() }
    pub async fn fetch_profile_v2(&self, uid: &str) -> Result<String, String> {
        let uid = uid.trim();
        if !profiles::valid_id(uid) { return Ok(String::new()); }
        let ver = if uid.contains('_') { uid.to_owned() } else { format!("{uid}_0") };
        let url = self.url("https://profile-wpa.zalo.me", "/api/social/friend/getprofiles/v2")
            .map_err(|_| "url_loi".to_owned())?;
        let body = json!({
            "phonebook_version": 0,
            "friend_pversion_map": [ver],
            "avatar_size": 160,
            "language": "vi",
            "show_online_status": 1,
            "imei": self.session.device_id
        });
        let raw = tokio::time::timeout(Duration::from_secs(10), self.request(url, Some(body)))
            .await
            .map_err(|_| "timeout".to_owned())?
            .map_err(|_| "upstream".to_owned())?;
        Ok(profile_names::find_name(&raw, uid))
    }
    pub fn profile_lookup_v2(self: &Arc<Self>) -> profile_names::LookupFn {
        let weak = Arc::downgrade(self);
        Arc::new(move |uid: String| {
            let weak = weak.clone();
            Box::pin(async move {
                let Some(contacts) = weak.upgrade() else { return Err("dropped".into()); };
                contacts.fetch_profile_v2(&uid).await
            })
        })
    }
    fn url(&self,host:&str,path:&str)->Result<Url,Error> {
        let mut url=self.endpoints.service_url(host,path).map_err(|_|Error::Upstream)?;
        url.query_pairs_mut().append_pair("zpw_ver",&self.identity.1.to_string()).append_pair("zpw_type",&self.identity.0.to_string());Ok(url)
    }
    async fn request(&self,url:Url,body:Option<Value>)->Result<Value,Error> {
        let result=if let Some(body)=body {
            let encrypted=crypto::session_encrypt(self.session.encryption_key(),&body).map_err(|_|Error::Upstream)?;
            let form=format!("params={}",percent_encoding::utf8_percent_encode(&encrypted,percent_encoding::NON_ALPHANUMERIC));
            self.http.post_form(url,form,Duration::from_secs(30)).await
        }else{self.http.get_json(url,Duration::from_secs(30)).await};
        let (status,payload)=result.map_err(|_|Error::Upstream)?;
        if status==StatusCode::TOO_MANY_REQUESTS || payload["error_code"]==429 {return Err(Error::RateLimited(60));}
        if status!=StatusCode::OK{return Err(Error::Upstream);}
        crypto::postlogin(&payload,self.session.encryption_key()).map_err(|_|Error::Upstream)
    }
    async fn fetch(&self,init:bool)->Result<Value,Error> {
        let mut url=self.url("https://profile-wpa.zalo.me","/api/social/friend/getfriends")?;
        let body=json!({"incInvalid":1,"page":1,"count":20000,"avatar_size":160,"actiontime":0,"imei":self.session.device_id});
        let encrypted=crypto::session_encrypt(self.session.encryption_key(),&body).map_err(|_|Error::Upstream)?;
        url.query_pairs_mut().append_pair("params",&encrypted);
        if init {url.query_pairs_mut().append_pair("init","1");}
        let friends=self.request(url,None).await?;
        let friend_rows=friend_rows(&friends);
        let groups=self.request(self.url("https://group-wpa.zalo.me","/api/group/getlg/v4")?,None).await?;
        let mut rows=Vec::new();let mut raw=groups.clone();
        if let Some(map)=groups["gridVerMap"].as_object().filter(|m|!m.is_empty()) {
            let versions:serde_json::Map<String,Value>=map.keys().map(|key|(key.clone(),json!(0))).collect();
            raw=self.request(self.url("https://group-wpa.zalo.me","/api/group/getmg-v2")?,Some(json!({"gridVerMap":serde_json::to_string(&versions).unwrap()}))).await?;
            for id in map.keys() {rows.push(group_row(id,&raw["gridInfoMap"][id]));}
        }
        Ok(json!({"friends":{"rows":friend_rows,"raw":friends},"groups":{"rows":rows,"raw":raw}}))
    }
    pub async fn get(&self,force:bool)->Result<Value,Error> {
        let mut cache=self.cache.lock().await;
        let retry=cache.retry.map(|t|t.saturating_duration_since(Instant::now()).as_secs()).unwrap_or(0);
        if retry>0 || (!force && cache.at.is_some_and(|t|t.elapsed()<Duration::from_secs(120))) {
            if let Some(data)=&cache.data{return Ok(metadata(data.clone(),true,cache.fetched,cache.at,retry,retry>0));}
            return Err(Error::RateLimited(retry));
        }
        match self.fetch(cache.init).await {
            Ok(data)=>{self.book.update_contacts(&data);cache.data=Some(data.clone());cache.at=Some(Instant::now());cache.fetched=crate::auth::now() as u64;cache.init=false;cache.retry=None;cache.backoff=60;
                Ok(metadata(data,false,cache.fetched,cache.at,0,false))}
            Err(error)=>{
                let limited=matches!(error,Error::RateLimited(_));let wait=if limited{cache.backoff}else{0};
                if limited{cache.retry=Some(Instant::now()+Duration::from_secs(wait));cache.backoff=(cache.backoff*2).min(300);}
                if let Some(data)=&cache.data{Ok(metadata(data.clone(),true,cache.fetched,cache.at,wait,true))}
                else if limited{Err(Error::RateLimited(wait))}else{Err(error)}
            }
        }
    }
}
fn metadata(mut data:Value,cached:bool,fetched:u64,at:Option<Instant>,retry:u64,stale:bool)->Value {
    data["cached"]=json!(cached);data["source"]=json!(if stale{"stale"}else if cached{"cache"}else{"fresh"});
    data["rate_limited"]=json!(retry>0);data["stale"]=json!(stale);data["fetched_at"]=json!(fetched);
    data["age_seconds"]=json!(at.map(|t|t.elapsed().as_secs()).unwrap_or(0));data["retry_after_seconds"]=json!(retry);data
}
fn friend_rows(raw:&Value)->Vec<Value> {
    let items=raw.as_array().or_else(||["friends","items","list","data","rows"].iter().find_map(|key|raw[key].as_array()));
    items.into_iter().flatten().filter_map(|item|{
        let item=if item["profile"].is_object(){&item["profile"]}else{item};
        let id=first(item,&["userId","id","uid"]);let name=first(item,&["displayName","dName","zaloName","name","display_name","zalo_name"]);
        if id.is_empty()&&name.is_empty(){None}else{Some(json!({"id":id,"name":name,"avatar":first(item,&["avatar","avt","fullAvt"])}))}
    }).collect()
}
fn group_row(id:&str,info:&Value)->Value {
    let member_id=|v:&Value|if v.is_object(){first(v,&["id","userId","uid"])}else{text(v)};
    let members:Vec<String>=info["topMember"].as_array().into_iter().flatten().map(member_id).filter(|s|!s.is_empty()).collect();
    let top_members:Vec<Value>=info["topMember"].as_array().into_iter().flatten().filter_map(|v|profiles::profile(v,"")).take(20).collect();
    let mut ids=members.clone();
    for key in ["memberIds","currentMems","memVerList"] {
        for v in info[key].as_array().into_iter().flatten() {
            let mid=member_id(v);let mid=if key=="memVerList"{mid.split('_').next().unwrap_or("").to_owned()}else{mid};
            if !mid.is_empty()&&!ids.contains(&mid)&&ids.len()<5000{ids.push(mid);}
        }
    }
    let count=info["totalMember"].as_u64().or_else(||info["totalMember"].as_str()?.parse().ok()).filter(|n|*n>0)
        .unwrap_or_else(||info["memberIds"].as_array().filter(|v|!v.is_empty()).or_else(||info["currentMems"].as_array()).map_or(members.len(),Vec::len) as u64);
    json!({"id":id,"name":first(info,&["name","groupName","title","displayName"]),"avatar":first(info,&["avt","avatar","fullAvt"]),"members":members,"member_ids":ids,"member_count":count,"top_members":top_members})
}

#[cfg(test)]
mod tests;
