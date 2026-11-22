use std::{collections::HashMap,convert::Infallible,sync::Arc,time::Duration};
use axum::{Json,body::to_bytes,extract::{State,Path,Request},http::{HeaderMap,StatusCode,Uri},response::{IntoResponse,Response,sse::{Sse,Event,KeepAlive}}};
use serde_json::{Value,json};
use super::{App,authenticated,error,MAX_JSON};
use crate::{receive::Receive,store::Store,zalo::contacts::Error as ContactError};

fn require(app:&App,headers:&HeaderMap)->Result<(),Response> {
    if !authenticated(app,headers){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
    if !app.zalo.has_session(){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"));}Ok(())
}
fn receiving(app:&App,headers:&HeaderMap)->Result<Arc<Receive>,Response> {
    require(app,headers)?;app.zalo.receive().ok_or_else(||error(StatusCode::SERVICE_UNAVAILABLE,"kho_nhan_tin_chua_san_sang"))
}
fn query(uri:&Uri)->HashMap<String,String>{
    reqwest::Url::parse(&format!("http://local.invalid{uri}")).unwrap().query_pairs().into_owned().collect()
}
async fn body(request:Request)->Result<Value,Response>{
    let raw=to_bytes(request.into_body(),MAX_JSON).await.map_err(|_|error(StatusCode::PAYLOAD_TOO_LARGE,"json_qua_lon"))?;
    let value:Value=serde_json::from_slice(&raw).map_err(|_|error(StatusCode::BAD_REQUEST,"json_khong_hop_le"))?;
    if !value.is_object(){return Err(error(StatusCode::BAD_REQUEST,"json_phai_la_object"));}Ok(value)
}
async fn database<F>(store:Arc<Store>,operation:F)->Response where F:FnOnce(&Store)->Result<Value,crate::store::Error>+Send+'static {
    match tokio::task::spawn_blocking(move ||operation(&store)).await {
        Ok(Ok(value))=>Json(value).into_response(),_=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin"),
    }
}

pub(super) async fn contacts(State(app):State<Arc<App>>,headers:HeaderMap,uri:Uri)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    match receive.contacts.get(query(&uri).get("force").is_some_and(|s|s=="1")).await {
        Ok(value)=>{
            let ids=value["friends"]["rows"].as_array().into_iter().flatten().filter_map(|v|v["id"].as_str().map(str::to_owned)).collect();
            *receive.ingress.friends.lock().unwrap()=Some(ids);Json(value).into_response()
        }
        Err(ContactError::RateLimited(seconds))=>(StatusCode::TOO_MANY_REQUESTS,Json(json!({"error":"danh_ba_bi_gioi_han","retry_after_seconds":seconds}))).into_response(),
        Err(ContactError::Upstream)=>error(StatusCode::BAD_GATEWAY,"khong_tai_duoc_danh_ba"),
    }
}
pub(super) async fn profiles(State(app):State<Arc<App>>,request:Request)->Response {
    let receive=match receiving(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};
    let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let Some(items)=value["ids"].as_array().filter(|items|items.len()<=50) else{return error(StatusCode::BAD_REQUEST,"ids_phai_la_mang_toi_da_50");};
    let Some(ids)=items.iter().map(|v|v.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>() else{return error(StatusCode::BAD_REQUEST,"id_phai_la_chuoi");};
    if !crate::zalo::contacts::Contacts::valid_profile_ids(&ids){return error(StatusCode::BAD_REQUEST,"id_khong_hop_le");}
    Json(receive.contacts.profiles(&ids).await).into_response()
}
fn thread_type(params:&HashMap<String,String>)->Result<String,Response>{
    let kind=params.get("type").filter(|s|!s.is_empty()).map(String::as_str).unwrap_or("user");
    if !matches!(kind,"user"|"group"){return Err(error(StatusCode::BAD_REQUEST,"type phai la user|group"));}Ok(kind.into())
}
pub(super) async fn history(State(app):State<Arc<App>>,headers:HeaderMap,Path(id):Path<String>,uri:Uri)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let params=query(&uri);
    let kind=match thread_type(&params){Ok(k)=>k,Err(e)=>return e};
    let count=match params.get("count").filter(|s|!s.is_empty()).map_or(Ok(50),|v|v.parse::<usize>()) {
        Ok(n) if (1..=1000).contains(&n)=>n,_=>return error(StatusCode::BAD_REQUEST,"count phai la so nguyen tu 1 den 1000"),
    };
    let offset=match params.get("offset").map_or(Ok(0),|v|v.parse::<usize>()) {Ok(n) if n<=1000000=>n,_=>return error(StatusCode::BAD_REQUEST,"offset_khong_hop_le")};
    database(receive.ingress.store.clone(),move |store|{
        let (messages,more)=store.history(&kind,&id,count,offset,None)?;store.mark_read(&kind,&id)?;
        Ok(json!({"returned":messages.len(),"messages":messages,"has_more":more,"unavailable":false,"notice":"Lịch sử cục bộ từ khi app bắt đầu lưu; chưa phải toàn bộ lịch sử điện thoại.",
            "thread_id":id,"type":kind,"source":"db","requested":count,"fromCache":0,"next_offset":if more{Some(offset+count)}else{None}}))
    }).await
}
pub(super) async fn updates(State(app):State<Arc<App>>,headers:HeaderMap,Path(id):Path<String>,uri:Uri)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let params=query(&uri);let kind=match thread_type(&params){Ok(k)=>k,Err(e)=>return e};
    let after=params.get("after").and_then(|v|v.parse::<f64>().ok()).filter(|n|n.is_finite()).unwrap_or(0.0);
    database(receive.ingress.store.clone(),move |store|{
        let (messages,_)=store.history(&kind,&id,1000,0,Some(after))?;if !messages.is_empty(){store.mark_read(&kind,&id)?;}
        Ok(json!({"has_new":!messages.is_empty(),"messages":messages,"thread_id":id,"type":kind,"server_time":crate::auth::now()}))
    }).await
}
async fn thread_list(app:Arc<App>,headers:HeaderMap,mode:&'static str)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let store=receive.ingress.store.clone();
    let rows=tokio::task::spawn_blocking(move ||store.threads()).await;
    let Ok(Ok(mut rows))=rows else{return error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin");};
    let ready=receive.ingress.friends.lock().unwrap().is_some();
    for row in &mut rows {row["stranger"]=json!(receive.ingress.stranger(row["thread_type"].as_str().unwrap_or(""),row["thread_id"].as_str().unwrap_or("")));}
    let unread:u64=rows.iter().filter_map(|r|r["unread"].as_u64()).sum();
    if mode=="watch" {Json(json!({"ready":ready,"strangers":rows.into_iter().filter(|r|r["stranger"]==true&&r["incoming_count"].as_u64().unwrap_or(0)>0).collect::<Vec<_>>()})).into_response()}
    else if mode=="inbox" {Json(json!({"threads":rows})).into_response()}
    else {Json(json!({"threads":rows,"contacts_ready":ready,"unread_total":unread})).into_response()}
}
pub(super) async fn conversations(State(app):State<Arc<App>>,headers:HeaderMap)->Response {thread_list(app,headers,"conversations").await}
pub(super) async fn watch(State(app):State<Arc<App>>,headers:HeaderMap)->Response {thread_list(app,headers,"watch").await}
pub(super) async fn inbox(State(app):State<Arc<App>>,headers:HeaderMap)->Response {thread_list(app,headers,"inbox").await}

pub(super) async fn events(State(app):State<Arc<App>>,headers:HeaderMap,uri:Uri)->Response {
    if !authenticated(&app,&headers){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let account=super::account_registry::query_account(&uri);
    let Some(subscription)=app.zalo.events.subscribe(account)else{return error(StatusCode::TOO_MANY_REQUESTS,"qua_nhieu_ket_noi");};
    let period=Duration::from_secs(15);
    let heartbeat=tokio::time::interval_at(tokio::time::Instant::now()+period,period);
    let stream=futures_util::stream::unfold((subscription,true,heartbeat),|(subscription,initial,mut heartbeat)|async move{
        let event = if initial {
            Event::default().retry(Duration::from_secs(2))
        } else {
            tokio::select! {
                value=subscription.next()=>{
                    let kind=value["type"].as_str().unwrap_or("message");
                    Event::default().event(kind).json_data(value).unwrap()
                }
                _=heartbeat.tick()=>Event::default().event("ping").data("15"),
            }
        };
        Some((Ok::<_,Infallible>(event),(subscription,false,heartbeat)))
    });
    ([("X-Accel-Buffering","no"),("Cache-Control","no-cache")],Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping"))).into_response()
}
pub(super) async fn webhooks(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    if let Err(e)=require(&app,&headers){return e;}Json(app.zalo.hooks.config()).into_response()
}
pub(super) async fn save_webhooks(State(app):State<Arc<App>>,request:Request)->Response {
    if let Err(e)=require(&app,request.headers()){return e;}let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let hooks=app.zalo.hooks.clone();match tokio::task::spawn_blocking(move ||hooks.save(&value)).await {
        Ok(Ok(config))=>Json(json!({"ok":true,"config":config})).into_response(),Ok(Err(code))=>error(StatusCode::BAD_REQUEST,code),_=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_luu_webhook"),
    }
}
pub(super) async fn test_webhook(State(app):State<Arc<App>>,request:Request)->Response {
    if let Err(e)=require(&app,request.headers()){return e;}let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=value["kind"].as_str().unwrap_or("");if !crate::webhooks::KINDS.contains(&kind){return error(StatusCode::BAD_REQUEST,"kind_khong_hop_le");}
    let (_,uid,_,_)=app.zalo.summary();Json(app.zalo.hooks.send(kind,&json!({"event":kind,"type":format!("{kind}.test"),"account_id":uid,"account":uid,"sent_at":crate::auth::now() as u64,"test":true,"message":"Gui thu webhook tu Zalo PC"}),1).await).into_response()
}
pub(super) async fn retention(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};database(receive.ingress.store.clone(),|store|Ok(json!({"settings":store.retention(),"usage":store.usage()?,"last_report":null}))).await
}
pub(super) async fn save_retention(State(app):State<Arc<App>>,request:Request)->Response {
    let receive=match receiving(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let store=receive.ingress.store.clone();
    match tokio::task::spawn_blocking(move ||{let settings=store.update_retention(&value)?;let usage=store.usage().map_err(|_|"loi_kho_tin")?;Ok::<_,&'static str>(json!({"ok":true,"settings":settings,"usage":usage,"report":null}))}).await {
        Ok(Ok(value))=>Json(value).into_response(),Ok(Err(code))=>error(StatusCode::BAD_REQUEST,code),_=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_luu_retention"),
    }
}
pub(super) async fn prune(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};database(receive.ingress.store.clone(),|store|{
        let deleted=store.prune(crate::auth::now())?;Ok(json!({"ok":true,"settings":store.retention(),"usage":store.usage()?,"report":{"at":crate::auth::now() as u64,"messages_deleted":deleted,"files_deleted":0,"sync_dirs_deleted":0,"freed_bytes":0}}))
    }).await
}
pub(super) async fn history_sync_status(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    if let Err(e)=require(&app,&headers){return e;}
    Json(json!({"stage":"idle","detail":"Đồng bộ và nhập RSA/ZDB hoãn sang M2b.","updated_at":0,"started_at":0,"files":[],"events":[],"schema":{},"busy":false,"can_retry":false})).into_response()
}
