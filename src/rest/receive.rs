use std::{collections::HashMap,convert::Infallible,sync::Arc,time::Duration};
use axum::{Json,extract::{State,Path,Request},http::{HeaderMap,StatusCode,Uri},response::{IntoResponse,Response,sse::{Sse,Event,KeepAlive}}};
use serde_json::{Value,json};
use super::{App,authenticated,error,MAX_JSON};
use crate::{receive::Receive,store::Store,zalo::contacts::Error as ContactError};

fn require(app:&App,headers:&HeaderMap)->Result<(),Response> {
    if !authenticated(app,headers){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
    if !app.zalo.has_session(){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"));}Ok(())
}
pub(super) fn receiving(app:&App,headers:&HeaderMap)->Result<Arc<Receive>,Response> {
    require(app,headers)?;app.zalo.receive().ok_or_else(||error(StatusCode::SERVICE_UNAVAILABLE,"kho_nhan_tin_chua_san_sang"))
}
pub(super) fn query(uri:&Uri)->HashMap<String,String>{
    let mut url=reqwest::Url::parse("http://local.invalid/").unwrap();
    url.set_query(uri.query());
    url.query_pairs().into_owned().collect()
}
async fn body(request:Request)->Result<Value,Response>{
    let raw=super::read_body(request.into_body(),MAX_JSON).await.map_err(|e|e.response("json_qua_lon"))?;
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
        Ok(mut value)=>{
            let ids=value["friends"]["rows"].as_array().into_iter().flatten().filter_map(|v|v["id"].as_str().map(str::to_owned)).collect();
            *receive.ingress.friends.lock().unwrap()=Some(ids);
            let book = receive.contacts.book();
            if !value["cached"].as_bool().unwrap_or(false)
                && let Some(active_groups) = book.group_ids()
            {
                let store = receive.ingress.store.clone();
                let _ = tokio::task::spawn_blocking(move || store.sync_active_groups(&active_groups, 60.0)).await;
            }
            let send2me_id = receive.send2me_id();
            let special = book.special_contacts();
            let store_for_threads = receive.ingress.store.clone();
            let db_threads = tokio::task::spawn_blocking(move || store_for_threads.threads())
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let mut seen_ids = std::collections::HashSet::new();
            if let Some(rows) = value
                .get_mut("friends")
                .and_then(|f| f.get_mut("rows"))
                .and_then(Value::as_array_mut)
            {
                for row in rows.iter_mut() {
                    let id = row["id"].as_str().unwrap_or("").to_owned();
                    if id.is_empty() {
                        continue;
                    }
                    seen_ids.insert(id.clone());
                    let mut meta = crate::zalo::contacts::classify_contact_meta(
                        row,
                        !send2me_id.is_empty() && id == send2me_id,
                        false,
                    );
                    if let Some(bm) = book.meta(&id) {
                        meta.merge(&bm);
                    }
                    if meta.is_cloud
                        && !crate::zalo::contacts::is_valid_display_name(
                            row["name"].as_str().unwrap_or(""),
                            &id,
                        )
                    {
                        row["name"] = json!(crate::zalo::contacts::MY_DOCUMENTS_NAME);
                    }
                    meta.attach_to_value(row);
                }
                if !send2me_id.is_empty() && seen_ids.insert(send2me_id.clone()) {
                    rows.insert(
                        0,
                        json!({
                            "id": send2me_id,
                            "name": crate::zalo::contacts::MY_DOCUMENTS_NAME,
                            "avatar": "",
                            "account_kind": "cloud",
                            "is_cloud": true,
                            "verified": true,
                        }),
                    );
                }
                for t in db_threads {
                    if t["thread_type"].as_str() != Some("user") {
                        continue;
                    }
                    let tid = t["thread_id"].as_str().unwrap_or("").to_owned();
                    if tid.is_empty() {
                        continue;
                    }
                    let mut meta = crate::zalo::contacts::classify_contact_meta(
                        &t,
                        !send2me_id.is_empty() && tid == send2me_id,
                        false,
                    );
                    if let Some(bm) = book.meta(&tid) {
                        meta.merge(&bm);
                    }
                    if (meta.is_oa || meta.is_bot || meta.is_cloud) && seen_ids.insert(tid.clone()) {
                        let name = if meta.is_cloud {
                            crate::zalo::contacts::MY_DOCUMENTS_NAME.to_owned()
                        } else {
                            t["name"]
                                .as_str()
                                .filter(|n| crate::zalo::contacts::is_valid_display_name(n, &tid))
                                .map(str::to_owned)
                                .or_else(|| book.name("user", &tid))
                                .unwrap_or_else(|| {
                                    if meta.is_bot {
                                        "Zalo Bot".to_owned()
                                    } else {
                                        "Official Account".to_owned()
                                    }
                                })
                        };
                        let mut entry = json!({"id": tid, "name": name, "avatar": ""});
                        meta.attach_to_value(&mut entry);
                        rows.push(entry);
                    }
                }
                for (id, meta) in special {
                    if (meta.is_oa || meta.is_bot) && !id.is_empty() && seen_ids.insert(id.clone()) {
                        let name = book.name("user", &id).unwrap_or_else(|| {
                            if meta.is_bot {
                                "Zalo Bot".to_owned()
                            } else {
                                "Official Account".to_owned()
                            }
                        });
                        let mut entry = json!({"id": id, "name": name, "avatar": ""});
                        meta.attach_to_value(&mut entry);
                        rows.push(entry);
                    }
                }
            }
            if !send2me_id.is_empty() {
                value["send2me_id"] = json!(send2me_id);
            }
            Json(value).into_response()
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
pub(super) fn thread_type(params:&HashMap<String,String>)->Result<String,Response>{
    let kind=params.get("type").filter(|s|!s.is_empty()).map(String::as_str).unwrap_or("user");
    if !matches!(kind,"user"|"group"){return Err(error(StatusCode::BAD_REQUEST,"type phai la user|group"));}Ok(kind.into())
}
fn enrich_messages(book:&crate::zalo::contacts::ContactBook,own:&str,kind:&str,messages:&mut [Value]) {
    let mut missing=Vec::new();
    for msg in messages {
        if msg["is_self"]==true { continue; }
        let sid=msg["sender_id"].as_str().unwrap_or("").to_owned();
        let name=msg["sender_name"].as_str().unwrap_or("");
        if crate::zalo::contacts::is_valid_display_name(name,&sid) {
            book.remember_profile(&sid,name);
            continue;
        }
        if let Some(resolved)=book.name("user",&sid) {
            msg["sender_name"]=json!(resolved);
        } else {
            if !sid.is_empty() && sid!=own && sid!="0" && !missing.contains(&sid) {
                missing.push(sid.clone());
            }
            if kind=="group" {
                msg["sender_name"]=json!(crate::zalo::contacts::PLACEHOLDER_GROUP_MEMBER);
            } else {
                let status=book.contact_status("user",&sid,own);
                msg["sender_name"]=json!(crate::zalo::contacts::placeholder_for("user",status));
            }
        }
    }
    if !missing.is_empty() {
        book.ensure_profiles(&missing);
    }
}
fn mark_read_and_publish(store:&Store,events:&crate::events::EventHub,own:&str,kind:&str,id:&str)->Result<(),crate::store::Error>{
    if store.mark_read(kind,id)? {
        events.publish_for(own,json!({"type":"mark_seen","thread_type":kind,"thread_id":id,"unread":0,"at":crate::auth::now()}));
    }
    Ok(())
}
pub(super) async fn history(State(app):State<Arc<App>>,headers:HeaderMap,Path(id):Path<String>,uri:Uri)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let params=query(&uri);
    let kind=match thread_type(&params){Ok(k)=>k,Err(e)=>return e};
    let count=match params.get("count").filter(|s|!s.is_empty()).map_or(Ok(50),|v|v.parse::<usize>()) {
        Ok(n) if (1..=1000).contains(&n)=>n,_=>return error(StatusCode::BAD_REQUEST,"count phai la so nguyen tu 1 den 1000"),
    };
    let offset=match params.get("offset").map_or(Ok(0),|v|v.parse::<usize>()) {Ok(n) if n<=1000000=>n,_=>return error(StatusCode::BAD_REQUEST,"offset_khong_hop_le")};
    let mark_read = params.get("mark_read").map_or(offset == 0, |s| s.as_str() != "0" && s.as_str() != "false");
    let sync = params.get("sync").is_some_and(|s| s == "1" || s == "true");
    let before = params
        .get("before_global_msg_id")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let book=receive.contacts.book();
    let mut is_cloud_or_oa = kind == "user" && (book.is_send2me(&id) || book.is_oa_or_bot(&id));
    let mut cloud_summary = None;
    if kind == "user" {
        let store_q = receive.ingress.store.clone();
        let id_q = id.clone();
        let (local_count, oldest_gmid, db_is_oa) = tokio::task::spawn_blocking(move || {
            let count = store_q.thread_message_count("user", &id_q).unwrap_or(0);
            let oldest = if sync && offset > 0 {
                store_q.oldest_global_msg_id("user", &id_q).ok().flatten()
            } else {
                None
            };
            let db_oa = if !is_cloud_or_oa {
                store_q.thread_is_oa_or_bot("user", &id_q).unwrap_or(false)
            } else {
                false
            };
            (count, oldest, db_oa)
        })
        .await
        .unwrap_or((0, None, false));
        if db_is_oa {
            is_cloud_or_oa = true;
            book.remember_meta(&id, crate::zalo::contacts::ContactMeta::oa());
        }
        if is_cloud_or_oa && (sync || (offset == 0 && local_count == 0)) {
            let cursor = before.or_else(|| if sync && offset > 0 { oldest_gmid } else { None });
            let summary = tokio::time::timeout(
                Duration::from_secs(15),
                receive.phone_sync.sync_cloud_thread(
                    &id,
                    false,
                    true,
                    cursor.as_deref(),
                    if sync { 3 } else { 2 },
                ),
            )
            .await
            .unwrap_or_else(|_| crate::zalo::phone_sync::CloudSyncSummary {
                has_more: true,
                error: Some("timeout".into()),
                ..Default::default()
            });
            cloud_summary = Some(summary);
        }
    }
    let own=receive.chat.own();
    let events=receive.ingress.events.clone();
    let is_cloud_thread = kind == "user" && book.is_send2me(&id);
    database(receive.ingress.store.clone(),move |store|{
        let (mut messages,more)=store.history(&kind,&id,count,offset,None)?;
        if !is_cloud_thread && mark_read {
            mark_read_and_publish(store,&events,&own,&kind,&id)?;
        }
        enrich_messages(&book,&own,&kind,&mut messages);
        let mut out = json!({"returned":messages.len(),"messages":messages,"has_more":more,"unavailable":false,"notice":"Lịch sử cục bộ từ khi app bắt đầu lưu; chưa phải toàn bộ lịch sử điện thoại.",
            "thread_id":id,"type":kind,"source":"db","requested":count,"fromCache":0,"next_offset":if more{Some(offset+count)}else{None}});
        if let Some(summary) = cloud_summary {
            out["cloud_synced"] = json!(summary.added);
            out["cloud_has_more"] = json!(summary.has_more);
            if let Some(err) = summary.error {
                out["cloud_error"] = json!(err);
            }
        }
        Ok(out)
    }).await
}
pub(super) async fn updates(State(app):State<Arc<App>>,headers:HeaderMap,Path(id):Path<String>,uri:Uri)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let params=query(&uri);let kind=match thread_type(&params){Ok(k)=>k,Err(e)=>return e};
    let after=params.get("after").and_then(|v|v.parse::<f64>().ok()).filter(|n|n.is_finite()).unwrap_or(0.0);
    let mark_read = params.get("mark_read").map_or(true, |s| s.as_str() != "0" && s.as_str() != "false");
    let book=receive.contacts.book();
    let own=receive.chat.own();
    let events=receive.ingress.events.clone();
    database(receive.ingress.store.clone(),move |store|{
        let (mut messages,_)=store.history(&kind,&id,1000,0,Some(after))?;if !messages.is_empty() && mark_read {mark_read_and_publish(store,&events,&own,&kind,&id)?;}
        enrich_messages(&book,&own,&kind,&mut messages);
        Ok(json!({"has_new":!messages.is_empty(),"messages":messages,"thread_id":id,"type":kind,"server_time":crate::auth::now()}))
    }).await
}
async fn thread_list(app:Arc<App>,headers:HeaderMap,mode:&'static str)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let store=receive.ingress.store.clone();
    let rows=tokio::task::spawn_blocking(move ||store.threads()).await;
    let Ok(Ok(mut rows))=rows else{return error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin");};
    let ready=receive.ingress.contacts_ready();
    let book=receive.contacts.book();
    if book.ready() {
        let synced_at = book.synced_at();
        rows.retain(|row| {
            if row["thread_type"].as_str() != Some("group") {
                return true;
            }
            let tid = row["thread_id"].as_str().unwrap_or("");
            if book.has_group(tid) {
                return true;
            }
            let last_ts = row["last_ts"].as_f64().unwrap_or(0.0);
            synced_at > 0.0 && last_ts >= synced_at
        });
    }
    let send2me_id = receive.send2me_id();
    let own=receive.chat.own();
    let mut missing=Vec::new();
    for row in &mut rows {
        let kind=row["thread_type"].as_str().unwrap_or("").to_owned();
        let kind=kind.as_str();
        let tid=row["thread_id"].as_str().unwrap_or("").to_owned();
        let status=receive.ingress.contact_status(kind,&tid);
        let mut user_meta = None;
        let effective_status = if kind == "user" {
            let mut meta = crate::zalo::contacts::classify_contact_meta(
                row,
                !send2me_id.is_empty() && tid == send2me_id,
                false,
            );
            if let Some(bm) = book.meta(&tid) {
                meta.merge(&bm);
            }
            let is_special = meta.is_cloud || meta.is_oa || meta.is_bot;
            user_meta = Some(meta);
            if is_special { "friend" } else { status }
        } else {
            status
        };
        row["stranger"]=json!(effective_status=="stranger");
        let cur=row["name"].as_str().unwrap_or("").to_owned();
        if !crate::zalo::contacts::is_valid_display_name(&cur,&tid) {
            if let Some(resolved)=book.name(kind,&tid) {
                row["name"]=json!(resolved);
            } else if user_meta.as_ref().is_some_and(|m| m.is_cloud) {
                row["name"]=json!(crate::zalo::contacts::MY_DOCUMENTS_NAME);
            } else {
                if kind=="user" && !tid.is_empty() && tid!=own && tid!="0" && !missing.contains(&tid) {
                    missing.push(tid.clone());
                }
                row["name"]=json!(crate::zalo::contacts::placeholder_for(kind,effective_status));
            }
        }
        if let Some(meta) = user_meta {
            if !meta.is_empty() && !tid.is_empty() {
                book.remember_meta(&tid, meta.clone());
            }
            meta.attach_to_value(row);
            if meta.is_cloud || meta.is_oa || meta.is_bot {
                row["stranger"] = json!(false);
            }
            if meta.is_cloud {
                row["pinned_default"] = json!(true);
                row["unread"] = json!(0);
                row["incoming_count"] = json!(0);
                let name_now = row["name"].as_str().unwrap_or("");
                if !crate::zalo::contacts::is_valid_display_name(name_now, &tid) {
                    row["name"] = json!(crate::zalo::contacts::MY_DOCUMENTS_NAME);
                }
            }
        }
    }
    if !missing.is_empty() {
        book.ensure_profiles(&missing);
    }
    if !send2me_id.is_empty()
        && mode != "watch"
        && !rows.iter().any(|r| {
            r["thread_type"].as_str() == Some("user")
                && r["thread_id"].as_str() == Some(send2me_id.as_str())
        })
    {
        rows.push(json!({
            "thread_type": "user",
            "thread_id": send2me_id,
            "count": 0,
            "incoming_count": 0,
            "unread": 0,
            "first_ts": 0.0,
            "last_ts": 0.0,
            "last_text": "",
            "last_out": false,
            "last_sender_name": "",
            "name": crate::zalo::contacts::MY_DOCUMENTS_NAME,
            "stranger": false,
            "account_kind": "cloud",
            "is_cloud": true,
            "verified": true,
            "pinned_default": true
        }));
    }
    let unread:u64=rows.iter().filter_map(|r|r["unread"].as_u64()).sum();
    if mode=="watch" {
        let strangers:Vec<_>=rows.into_iter().filter(|r|r["stranger"]==true&&r["incoming_count"].as_u64().unwrap_or(0)>0&&r["is_cloud"]!=true&&r["is_oa"]!=true&&r["is_bot"]!=true).collect();
        Json(json!({"ready":ready,"strangers":strangers})).into_response()
    }
    else if mode=="inbox" {Json(json!({"threads":rows})).into_response()}
    else {
        let mut out=json!({"threads":rows,"contacts_ready":ready,"unread_total":unread});
        if !send2me_id.is_empty() {
            out["send2me_id"] = json!(send2me_id);
        }
        Json(out).into_response()
    }
}
pub(super) async fn conversations(State(app):State<Arc<App>>,headers:HeaderMap)->Response {thread_list(app,headers,"conversations").await}
pub(super) async fn watch(State(app):State<Arc<App>>,headers:HeaderMap)->Response {thread_list(app,headers,"watch").await}
pub(super) async fn inbox(State(app):State<Arc<App>>,headers:HeaderMap)->Response {thread_list(app,headers,"inbox").await}

pub(super) async fn events(State(app):State<Arc<App>>,headers:HeaderMap,uri:Uri)->Response {
    if !authenticated(&app,&headers){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let account=super::account_registry::query_account(&uri);
    let Some(subscription)=app.zalo.events.subscribe(account)else{return error(StatusCode::TOO_MANY_REQUESTS,"qua_nhieu_ket_noi");};
    let period=Duration::from_secs(15);
    let mut heartbeat=tokio::time::interval_at(tokio::time::Instant::now()+period,period);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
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
    let (_,uid,_,_)=app.zalo.summary();let payload=crate::webhooks::Webhooks::test_payload(kind,&uid);
    Json(app.zalo.hooks.send(kind,&payload,1).await).into_response()
}
pub(super) async fn retention(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let inbox=receive.file_inbox.clone();database(receive.ingress.store.clone(),move|store|{let mut usage=store.usage()?;usage["files_bytes"]=json!(inbox.cache_bytes());Ok(json!({"settings":store.retention(),"usage":usage,"last_report":null}))}).await
}
pub(super) async fn save_retention(State(app):State<Arc<App>>,request:Request)->Response {
    let receive=match receiving(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let store=receive.ingress.store.clone();let inbox=receive.file_inbox.clone();
    match tokio::task::spawn_blocking(move ||{let settings=store.update_retention(&value)?;inbox.apply_policy(&settings);let mut usage=store.usage().map_err(|_|"loi_kho_tin")?;usage["files_bytes"]=json!(inbox.cache_bytes());Ok::<_,&'static str>(json!({"ok":true,"settings":settings,"usage":usage,"report":null}))}).await {
        Ok(Ok(value))=>Json(value).into_response(),Ok(Err(code))=>error(StatusCode::BAD_REQUEST,code),_=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_luu_retention"),
    }
}
pub(super) async fn appearance(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(json!({"settings":receive.ingress.store.appearance()}))).into_response()
}
pub(super) async fn save_appearance(State(app):State<Arc<App>>,request:Request)->Response {
    let is_admin = app.ingress_prefix.is_some()
        || app.auth.lock().unwrap().validate(super::token(request.headers()), &app.config.username, crate::auth::now());
    let receive=match receiving(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};
    let mut value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    if let Some(obj) = value.as_object_mut() {
        obj.remove("account");
        if obj.contains_key("ten_mien_cong_khai") && !is_admin {
            return error(StatusCode::FORBIDDEN, "chi_quan_tri");
        }
    }
    match receive.ingress.store.update_appearance(&value){
        Ok(settings)=>Json(json!({"ok":true,"settings":settings})).into_response(),
        Err(code)=>error(StatusCode::BAD_REQUEST,code),
    }
}
/// Hình nền khung chat theo từng hội thoại + mặc định (màu, chuyển màu, mẫu, ảnh tự gán) — xem `crate::wallpaper`.
pub(super) async fn wallpapers(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(json!({"settings":crate::wallpaper::load(receive.ingress.store.dir()),"presets":&crate::wallpaper::PRESETS[..],"max_image_bytes":crate::wallpaper::MAX_IMAGE}))).into_response()
}
pub(super) async fn save_wallpaper(State(app):State<Arc<App>>,request:Request)->Response {
    let receive=match receiving(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let Some(key)=value["chat"].as_str().map(str::to_owned) else {return error(StatusCode::BAD_REQUEST,"thieu_chat");};
    let entry=if value.get("wallpaper").is_none_or(Value::is_null){None}else{Some(value["wallpaper"].clone())};
    let dir=receive.ingress.store.dir().to_path_buf();let root=app.config.data_dir.clone();
    match tokio::task::spawn_blocking(move||crate::wallpaper::set(&dir,&root,&key,entry.as_ref())).await {
        Ok(Ok(settings))=>{
            // Báo mọi trình duyệt đang mở app tải lại hình nền ngay (không phải chờ tải lại trang).
            receive.ingress.events.publish_for(receive.ingress.account(),json!({"type":"wallpaper"}));
            Json(json!({"ok":true,"settings":settings})).into_response()
        },
        Ok(Err(code))=>error(StatusCode::BAD_REQUEST,code),
        Err(_)=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_luu_hinh_nen"),
    }
}
/// Bật/tắt «tự áp chủ đề khi bạn bè đổi trên điện thoại» (chiều NHẬN của đồng bộ chủ đề, xem `crate::theme_sync`).
pub(super) async fn theme_sync(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    Json(json!({"ok":true,"enabled":crate::theme_sync::enabled(receive.ingress.store.dir())})).into_response()
}
pub(super) async fn save_theme_sync(State(app):State<Arc<App>>,request:Request)->Response {
    let receive=match receiving(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let Some(on)=value["enabled"].as_bool() else {return error(StatusCode::BAD_REQUEST,"enabled_phai_la_bool");};
    match crate::theme_sync::set_enabled(receive.ingress.store.dir(),on) {
        Ok(())=>Json(json!({"ok":true,"enabled":on})).into_response(),
        Err(code)=>error(StatusCode::INTERNAL_SERVER_ERROR,code),
    }
}
pub(super) async fn upload_wallpaper(State(app):State<Arc<App>>,request:Request)->Response {
    let receive=match receiving(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};
    let attachment=match super::attachment::read(request).await{Ok(a)=>a,Err(e)=>return e};
    let Some(file)=attachment.files.get("file") else {return error(StatusCode::BAD_REQUEST,"thieu_file");};
    let (dir,data)=(receive.ingress.store.dir().to_path_buf(),file.data.clone());
    match tokio::task::spawn_blocking(move||crate::wallpaper::save_image(&dir,&data)).await {
        Ok(Ok(name))=>Json(json!({"ok":true,"file":name})).into_response(),
        Ok(Err(code))=>error(if code=="anh_qua_lon_toi_da_3mb"{StatusCode::PAYLOAD_TOO_LARGE}else{StatusCode::BAD_REQUEST},code),
        Err(_)=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_luu_anh"),
    }
}
pub(super) async fn wallpaper_image(State(app):State<Arc<App>>,Path(name):Path<String>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    let Some(path)=crate::wallpaper::image_path(receive.ingress.store.dir(),&name) else {return error(StatusCode::NOT_FOUND,"khong_co_anh");};
    match tokio::fs::read(&path).await {
        Ok(bytes)=>([(axum::http::header::CONTENT_TYPE,crate::wallpaper::mime(&name)),(axum::http::header::CACHE_CONTROL,"private, max-age=31536000, immutable"),
            (axum::http::HeaderName::from_static("x-content-type-options"),"nosniff")],bytes).into_response(),
        Err(_)=>error(StatusCode::NOT_FOUND,"khong_co_anh"),
    }
}
/// Gói ảnh ngoài (nhập từ APK Zalo bằng scripts/nhap_hinh_nen_apk.py): danh sách + phục vụ từng ảnh. Rỗng nếu chưa nhập.
pub(super) async fn wallpaper_pack(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    Json(json!({"ok":true,"files":crate::wallpaper::pack_list(receive.ingress.store.dir(),&app.config.data_dir)})).into_response()
}
pub(super) async fn wallpaper_pack_image(State(app):State<Arc<App>>,Path(name):Path<String>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    let Some(path)=crate::wallpaper::pack_path(receive.ingress.store.dir(),&app.config.data_dir,&name) else {return error(StatusCode::NOT_FOUND,"khong_co_anh");};
    match tokio::fs::read(&path).await {
        Ok(bytes)=>([(axum::http::header::CONTENT_TYPE,crate::wallpaper::mime(&name)),(axum::http::header::CACHE_CONTROL,"private, max-age=86400"),
            (axum::http::HeaderName::from_static("x-content-type-options"),"nosniff")],bytes).into_response(),
        Err(_)=>error(StatusCode::NOT_FOUND,"khong_co_anh"),
    }
}
/// Bộ sưu tập hình nền Telegram (xuất từ Telegram gateway bằng tools/xuat_hinh_nen_tele.py): danh sách + phục vụ từng ảnh.
pub(super) async fn wallpaper_tele(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    Json(json!({"ok":true,"items":crate::wallpaper::tele_list(receive.ingress.store.dir(),&app.config.data_dir)})).into_response()
}
pub(super) async fn wallpaper_tele_image(State(app):State<Arc<App>>,Path(name):Path<String>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    let Some(path)=crate::wallpaper::tele_path(receive.ingress.store.dir(),&app.config.data_dir,&name) else {return error(StatusCode::NOT_FOUND,"khong_co_anh");};
    match tokio::fs::read(&path).await {
        Ok(bytes)=>([(axum::http::header::CONTENT_TYPE,crate::wallpaper::mime(&name)),(axum::http::header::CACHE_CONTROL,"private, max-age=86400"),
            (axum::http::HeaderName::from_static("x-content-type-options"),"nosniff")],bytes).into_response(),
        Err(_)=>error(StatusCode::NOT_FOUND,"khong_co_anh"),
    }
}
pub(super) async fn prune(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let inbox=receive.file_inbox.clone();database(receive.ingress.store.clone(),move|store|{
        let deleted=store.prune(crate::auth::now())?;let settings=store.retention();let (files,freed)=inbox.apply_policy(&settings);let mut usage=store.usage()?;usage["files_bytes"]=json!(inbox.cache_bytes());Ok(json!({"ok":true,"settings":settings,"usage":usage,"report":{"at":crate::auth::now() as u64,"messages_deleted":deleted,"files_deleted":files,"sync_dirs_deleted":0,"freed_bytes":freed}}))
    }).await
}
pub(super) async fn prune_preview(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let inbox=receive.file_inbox.clone();database(receive.ingress.store.clone(),move|store|{
        let deleted=store.prune_preview(crate::auth::now())?;let settings=store.retention();let (files,freed)=inbox.apply_policy_preview(&settings);let mut usage=store.usage()?;usage["files_bytes"]=json!(inbox.cache_bytes());Ok(json!({"ok":true,"settings":settings,"usage":usage,"report":{"at":crate::auth::now() as u64,"messages_deleted":deleted,"files_deleted":files,"sync_dirs_deleted":0,"freed_bytes":freed}}))
    }).await
}
pub(super) async fn history_sync_status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let receive = match receiving(&app, &headers) { Ok(r) => r, Err(e) => return e };
    Json(receive.phone_sync.status()).into_response()
}
fn is_truthy_flag(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().is_some_and(|i| i != 0) || n.as_u64().is_some_and(|u| u != 0),
        Value::String(s) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}
pub(super) async fn history_sync_start(State(app): State<Arc<App>>, request: Request) -> Response {
    let receive = match receiving(&app, request.headers()) { Ok(r) => r, Err(e) => return e };
    let q = query(request.uri());
    let mut full = ["full", "force_full", "resync", "enrich"].iter().any(|k| {
        q.get(*k)
            .is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"))
    });
    let raw = match super::read_body(request.into_body(), MAX_JSON).await {
        Ok(b) => b,
        Err(e) => return e.response("json_qua_lon"),
    };
    if !raw.iter().all(|b| b.is_ascii_whitespace()) {
        let value: Value = match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(_) => return error(StatusCode::BAD_REQUEST, "json_khong_hop_le"),
        };
        if !value.is_object() {
            return error(StatusCode::BAD_REQUEST, "json_phai_la_object");
        }
        if ["full", "force_full", "resync", "enrich"]
            .iter()
            .any(|k| value.get(*k).is_some_and(is_truthy_flag))
        {
            full = true;
        }
    }
    let res = if full {
        receive.phone_sync.start_full()
    } else {
        receive.phone_sync.start()
    };
    match res {
        Ok(st) => Json(json!({"ok":true,"status":st})).into_response(),
        Err(code) => error(StatusCode::CONFLICT, code),
    }
}
pub(super) async fn history_sync_cancel(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let receive = match receiving(&app, &headers) { Ok(r) => r, Err(e) => return e };
    Json(json!({"ok":true,"status":receive.phone_sync.cancel()})).into_response()
}
pub(super) async fn history_sync_retry(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let receive = match receiving(&app, &headers) { Ok(r) => r, Err(e) => return e };
    match receive.phone_sync.retry() {
        Ok(st) => Json(json!({"ok":true,"status":st})).into_response(),
        Err(code) => error(StatusCode::CONFLICT, code),
    }
}
pub(super) async fn history_sync_import(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let receive = match receiving(&app, &headers) { Ok(r) => r, Err(e) => return e };
    match receive.phone_sync.import_local().await {
        Ok(st) => Json(json!({"ok":true,"status":st})).into_response(),
        Err(code) => error(StatusCode::CONFLICT, code),
    }
}
/// Tìm trong lịch sử đã lưu trên máy này (B7, tách P2-7). Chỉ dữ liệu local của
/// tài khoản đang xem — KHÔNG bao giờ gọi kết quả là toàn bộ lịch sử trên server:
/// `scope` luôn là "local" và `notice` ghi rõ phạm vi + trạng thái đồng bộ.
pub(super) async fn search_history(State(app): State<Arc<App>>, headers: HeaderMap, uri: Uri) -> Response {
    let receive = match receiving(&app, &headers) { Ok(r) => r, Err(e) => return e };
    let params = query(&uri);
    let q = params.get("q").map(|s| s.trim().to_owned()).unwrap_or_default();
    if q.is_empty() {
        return error(StatusCode::BAD_REQUEST, "q_khong_duoc_trong");
    }
    if q.chars().count() > 200 {
        return error(StatusCode::BAD_REQUEST, "q_toi_da_200_ky_tu");
    }
    let kind = match params.get("type").filter(|s| !s.is_empty()) {
        None => None,
        Some(k) if k == "user" || k == "group" => Some(k.clone()),
        Some(_) => return error(StatusCode::BAD_REQUEST, "type phai la user|group"),
    };
    let thread_id = params.get("thread_id").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    // Có thread_id mà không ghi type thì mặc định "user", giống /api/thread/{id}/history.
    let kind = match (&kind, &thread_id) {
        (None, Some(_)) => Some("user".to_owned()),
        (k, _) => k.clone(),
    };
    let count = match params.get("count").filter(|s| !s.is_empty()).map_or(Ok(20), |v| v.parse::<usize>()) {
        Ok(n) if (1..=50).contains(&n) => n,
        _ => return error(StatusCode::BAD_REQUEST, "count phai la so nguyen tu 1 den 50"),
    };
    let offset = match params.get("offset").map_or(Ok(0), |v| v.parse::<usize>()) {
        Ok(n) if n <= 1_000_000 => n,
        _ => return error(StatusCode::BAD_REQUEST, "offset_khong_hop_le"),
    };
    let sync = receive.phone_sync.status();
    let book = receive.contacts.book();
    let own = receive.chat.own();
    let store = receive.ingress.store.clone();
    database(store, move |store| {
        let (mut messages, total, scanned) = store.search_history(&q, kind.as_deref(), thread_id.as_deref(), count, offset)?;
        // enrich_messages nhận một kind cho cả loạt — tách theo thread_type để
        // tên người gửi/placeholder nhóm đúng với từng tin.
        let mut by_kind: Vec<(usize, Value)> = Vec::new();
        let mut user_idx: Vec<usize> = Vec::new();
        let mut group_idx: Vec<usize> = Vec::new();
        for (i, m) in messages.iter().enumerate() {
            if m["thread_type"].as_str() == Some("group") {
                group_idx.push(i);
            } else {
                user_idx.push(i);
            }
        }
        for (idxs, kind) in [(user_idx, "user"), (group_idx, "group")] {
            let mut part: Vec<Value> = idxs.iter().map(|&i| messages[i].take()).collect();
            enrich_messages(&book, &own, kind, &mut part);
            for (j, &i) in idxs.iter().enumerate() {
                by_kind.push((i, part[j].take()));
            }
        }
        by_kind.sort_by_key(|(i, _)| *i);
        messages = by_kind.into_iter().map(|(_, m)| m).collect();
        let returned = messages.len();
        let has_more = offset + returned < total;
        let notice = format!(
            "Chỉ tìm trong lịch sử đã lưu trên máy này — đã quét {scanned} tin, tìm thấy {total} kết quả. Đây KHÔNG phải toàn bộ lịch sử trên server/điện thoại; tin chưa đồng bộ hoặc đã bị xóa theo hạn lưu sẽ không xuất hiện."
        );
        Ok(json!({
            "ok": true,
            "source": "db",
            "scope": "local",
            "account_uid": own,
            "query": q,
            "thread_type": kind,
            "thread_id": thread_id,
            "returned": returned,
            "total": total,
            "scanned": scanned,
            "has_more": has_more,
            "next_offset": if has_more { Some(offset + returned) } else { None::<usize> },
            "messages": messages,
            "sync": {
                "stage": sync["stage"],
                "detail": sync["detail"],
                "progress": sync["progress"],
                "synced_threads": sync["synced_threads"],
                "added_messages": sync["added_messages"],
                "updated_at": sync["updated_at"],
                "busy": sync["busy"],
            },
            "notice": notice,
        }))
    })
    .await
}
