use std::{sync::Arc,time::{Duration,Instant}};
use reqwest::{Url,StatusCode};
use serde_json::{Value,json};
use super::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session,cursor::text};
use crate::store::first;
mod profiles;

struct Cache { data:Option<Value>,at:Option<Instant>,fetched:u64,init:bool,retry:Option<Instant>,backoff:u64 }
pub struct Contacts {
    http:Arc<ZaloHttp>, endpoints:ZaloEndpoints, session:Session, identity:(i64,i64),cache:tokio::sync::Mutex<Cache>,
    profiles:tokio::sync::Mutex<profiles::ProfileCache>,
}
#[derive(Debug)]
pub enum Error { RateLimited(u64),Upstream }

impl Contacts {
    pub fn new(http:Arc<ZaloHttp>,endpoints:ZaloEndpoints,session:Session,identity:(i64,i64))->Self {
        Self {http,endpoints,session,identity,cache:tokio::sync::Mutex::new(Cache {data:None,at:None,fetched:0,init:true,retry:None,backoff:60}),profiles:Default::default()}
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
            Ok(data)=>{cache.data=Some(data.clone());cache.at=Some(Instant::now());cache.fetched=crate::auth::now() as u64;cache.init=false;cache.retry=None;cache.backoff=60;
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
