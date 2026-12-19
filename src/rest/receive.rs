use std::{collections::HashMap,convert::Infallible,sync::Arc,time::Duration};
use axum::{Json,extract::{State,Path,Request},http::{HeaderMap,StatusCode,Uri},response::{IntoResponse,Response,sse::{Sse,Event,KeepAlive}}};
use serde_json::{Value,json};
use super::{App,authenticated,error,MAX_JSON};
use crate::{
    mobile::id_map::{IdKind, IdMapStore, is_mobile_id, is_pc_id, merge_conversation_rows},
    receive::Receive,
    store::Store,
    zalo::contacts::Error as ContactError,
};

pub(super) fn require_local_auth(app:&App,headers:&HeaderMap)->Result<(),Response> {
    if !authenticated(app,headers){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
    if !app.zalo.is_logged_in(){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"));}
    Ok(())
}
pub(super) fn local_ingress(app:&App,headers:&HeaderMap)->Result<Arc<crate::ingress::Ingress>,Response> {
    require_local_auth(app,headers)?;
    app.zalo.local_ingress().ok_or_else(||error(StatusCode::SERVICE_UNAVAILABLE,"kho_nhan_tin_chua_san_sang"))
}
pub(super) fn local_store_and_inbox(app:&App,headers:&HeaderMap)->Result<(Arc<crate::ingress::Ingress>,Arc<crate::zalo::file_inbox::FileInbox>),Response> {
    let ingress=local_ingress(app,headers)?;
    let inbox=app.zalo.local_file_inbox().ok_or_else(||error(StatusCode::SERVICE_UNAVAILABLE,"kho_nhan_tin_chua_san_sang"))?;
    Ok((ingress,inbox))
}
fn require(app:&App,headers:&HeaderMap)->Result<(),Response> {
    if !authenticated(app,headers){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return if app.zalo.mobile.session_snapshot().is_some_and(|s|!s.is_expired()){Ok(())}else{Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"))};
    }
    super::account_mode::require(app.zalo.mode(), "receive")?;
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
pub(super) fn include_expired_param(params: &HashMap<String, String>) -> bool {
    params.get("include_expired").is_some_and(|s| matches!(s.trim(), "1" | "true"))
}
fn parse_after_param(params: &HashMap<String, String>) -> Result<Option<f64>, Response> {
    match params
        .get("after")
        .or_else(|| params.get("since"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() && v >= 0.0_f64 => {
                Ok(Some(if v > 1e12_f64 { v / 1000.0_f64 } else { v }))
            }
            _ => Err(error(StatusCode::BAD_REQUEST, "after_khong_hop_le")),
        },
        None => Ok(None),
    }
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
    let force=query(&uri).get("force").is_some_and(|s|s=="1");
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
        let book=app.zalo.local_contact_book();
        let send2me_id=app.zalo.send2me_id_any();
        return match app.zalo.mobile.get_contacts(force).await {
            Ok(value)=>{
                let id_map = app.zalo.mobile.id_map();
                if value["cached"].as_bool() == Some(true) && id_map.last_reconciled_at() == 0.0 {
                    let _ = app.zalo.mobile.try_reconcile_id_map_local(&ingress.store, Some(&value)).await;
                }
                finalize_contacts_response(value,&ingress,&book,send2me_id,Some(&id_map)).await
            }
            Err(crate::mobile::login::MobileError::SessionExpired { .. })=>error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"),
            Err(crate::mobile::login::MobileError::Server { code: 429, .. })=>(StatusCode::TOO_MANY_REQUESTS,Json(json!({"error":"danh_ba_bi_gioi_han","retry_after_seconds":60}))).into_response(),
            Err(_)=>error(StatusCode::BAD_GATEWAY,"khong_tai_duoc_danh_ba"),
        };
    }
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    match receive.contacts.get(force).await {
        Ok(value)=>finalize_contacts_response(value,&receive.ingress,&receive.contacts.book(),receive.send2me_id(),None).await,
        Err(ContactError::RateLimited(seconds))=>(StatusCode::TOO_MANY_REQUESTS,Json(json!({"error":"danh_ba_bi_gioi_han","retry_after_seconds":seconds}))).into_response(),
        Err(ContactError::Upstream)=>error(StatusCode::BAD_GATEWAY,"khong_tai_duoc_danh_ba"),
    }
}
async fn finalize_contacts_response(
    mut value:Value,
    ingress:&crate::ingress::Ingress,
    book:&crate::zalo::contacts::ContactBook,
    send2me_id:String,
    id_map: Option<&Arc<IdMapStore>>,
)->Response {
    if let Some(map) = id_map {
        value = crate::mobile::id_map::canonicalize_contacts_value(value, map);
    }
    if id_map.is_some()
        && let Some(group_rows) = value
            .get_mut("groups")
            .and_then(|g| g.get_mut("rows"))
            .and_then(Value::as_array_mut)
    {
        for row in group_rows.iter_mut() {
            let gid = crate::zalo::cursor::text(&row["id"]).trim().to_owned();
            let cur_name = row["name"].as_str().unwrap_or("");
            if !gid.is_empty()
                && !crate::zalo::contacts::is_valid_display_name(cur_name, &gid)
            {
                row["name"] = book
                    .name("group", &gid)
                    .map_or_else(|| json!(crate::zalo::contacts::UNNAMED_GROUP_NAME), |n| json!(n));
            }
        }
    }
    let send2me_id = match id_map {
        Some(map) if !send2me_id.is_empty() => map.canonical_id(IdKind::User, &send2me_id),
        _ => send2me_id,
    };
    let ids=value["friends"]["rows"].as_array().into_iter().flatten().filter_map(|v|v["id"].as_str().map(str::to_owned)).collect();
    *ingress.friends.lock().unwrap()=Some(ids);
    if !value["cached"].as_bool().unwrap_or(false)
        && let Some(active_groups) = book.group_ids()
    {
        let store = ingress.store.clone();
        let _ = tokio::task::spawn_blocking(move || store.sync_active_groups(&active_groups, 60.0)).await;
    }
    let special = book.special_contacts();
    let store_for_threads = ingress.store.clone();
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
            let raw_tid = t["thread_id"].as_str().unwrap_or("").to_owned();
            if raw_tid.is_empty() {
                continue;
            }
            let tid = match id_map {
                Some(map) => map.canonical_id(IdKind::User, &raw_tid),
                None => raw_tid.clone(),
            };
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
                        .filter(|n| {
                            crate::zalo::contacts::is_valid_display_name(n, &raw_tid)
                                && crate::zalo::contacts::is_valid_display_name(n, &tid)
                        })
                        .map(str::to_owned)
                        .or_else(|| book.name("user", &tid))
                        .or_else(|| book.name("user", &raw_tid))
                        .unwrap_or_else(|| {
                            if meta.is_bot {
                                "Bot".to_owned()
                            } else {
                                crate::zalo::contacts::PLACEHOLDER_OA.to_owned()
                            }
                        })
                };
                let avatar = book
                    .avatar(&tid)
                    .or_else(|| book.avatar(&raw_tid))
                    .unwrap_or_default();
                let mut entry = json!({"id": tid, "name": name, "avatar": avatar});
                meta.attach_to_value(&mut entry);
                rows.push(entry);
            }
        }
        for (raw_id, meta) in special {
            let id = match id_map {
                Some(map) => map.canonical_id(IdKind::User, &raw_id),
                None => raw_id.clone(),
            };
            if (meta.is_oa || meta.is_bot) && !id.is_empty() && seen_ids.insert(id.clone()) {
                let name = book
                    .name("user", &id)
                    .or_else(|| book.name("user", &raw_id))
                    .unwrap_or_else(|| {
                        if meta.is_bot {
                            "Bot".to_owned()
                        } else {
                            crate::zalo::contacts::PLACEHOLDER_OA.to_owned()
                        }
                    });
                let avatar = book
                    .avatar(&id)
                    .or_else(|| book.avatar(&raw_id))
                    .unwrap_or_default();
                let mut entry = json!({"id": id, "name": name, "avatar": avatar});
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
pub(super) async fn profiles(State(app):State<Arc<App>>,request:Request)->Response {
    let is_mobile=app.zalo.mode()==crate::accounts::SessionMode::Mobile;
    if is_mobile {
        if let Err(e)=require_local_auth(&app,request.headers()){return e;}
        let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
        let Some(items)=value["ids"].as_array().filter(|items|items.len()<=50) else{return error(StatusCode::BAD_REQUEST,"ids_phai_la_mang_toi_da_50");};
        let Some(ids)=items.iter().map(|v|v.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>() else{return error(StatusCode::BAD_REQUEST,"id_phai_la_chuoi");};
        if !crate::zalo::contacts::Contacts::valid_profile_ids(&ids){return error(StatusCode::BAD_REQUEST,"id_khong_hop_le");}
        let id_map = app.zalo.mobile.id_map();
        let mut mobile_ids: Vec<String> = Vec::new();
        let mut seen_mobile: std::collections::HashSet<String> = std::collections::HashSet::new();
        for id in &ids {
            let wire = id_map.wire_mobile_id(IdKind::User, id);
            if is_mobile_id(&wire) && seen_mobile.insert(wire.clone()) {
                mobile_ids.push(wire);
            }
        }
        mobile_ids.truncate(50);
        let mut out = app.zalo.mobile.get_profiles(&mobile_ids).await;
        if let Some(rows) = out.get_mut("rows").and_then(Value::as_array_mut) {
            let taken = std::mem::take(rows);
            let mut seen_canon: std::collections::HashSet<String> = std::collections::HashSet::new();
            for mut row in taken {
                let rid = crate::zalo::cursor::text(&row["id"]).trim().to_owned();
                if rid.is_empty() {
                    rows.push(row);
                    continue;
                }
                let canonical = id_map.canonical_id(IdKind::User, &rid);
                if canonical != rid {
                    row["id"] = json!(canonical);
                }
                if seen_canon.insert(canonical) {
                    rows.push(row);
                }
            }
        }
        return Json(out).into_response();
    }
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
fn snapshot_known_profiles(
    batch: &[String],
    book: &crate::zalo::contacts::ContactBook,
    id_map: Option<&IdMapStore>,
) -> HashMap<String, (String, String)> {
    batch
        .iter()
        .map(|fid| {
            let canon = match id_map {
                Some(map) => map.canonical_id(IdKind::User, fid),
                None => fid.clone(),
            };
            let prev_name = book
                .name("user", &canon)
                .or_else(|| (canon != *fid).then(|| book.name("user", fid)).flatten())
                .unwrap_or_default();
            let prev_av = book
                .avatar(&canon)
                .or_else(|| (canon != *fid).then(|| book.avatar(fid)).flatten())
                .unwrap_or_default();
            (canon, (prev_name, prev_av))
        })
        .collect()
}
fn learned_profile_update(res: &Value, before_known: &HashMap<String, (String, String)>) -> bool {
    res["rows"].as_array().is_some_and(|rows| {
        rows.iter().any(|r| {
            let rid = crate::zalo::cursor::text(&r["id"]);
            if rid.is_empty() {
                return false;
            }
            let new_name = crate::zalo::cursor::text(&r["name"]);
            let new_av = crate::zalo::cursor::text(&r["avatar"]);
            (!new_name.is_empty()
                && before_known.get(&rid).is_none_or(|(pn, _)| pn != &new_name))
                || (!new_av.is_empty()
                    && before_known.get(&rid).is_none_or(|(_, pa)| pa != &new_av))
        })
    })
}
fn enrich_messages(
    book:&crate::zalo::contacts::ContactBook,
    own:&str,
    kind:&str,
    messages:&mut [Value],
    mobile:Option<&Arc<crate::mobile::MobileRuntime>>,
    id_map: Option<&Arc<IdMapStore>>,
    events: Option<Arc<crate::events::EventHub>>,
) {
    let mut missing=Vec::new();
    let mut queue_missing = |canon_sid: &str| {
        if !canon_sid.is_empty() && canon_sid != own && canon_sid != "0" {
            let fetch_id = match id_map {
                Some(map) => {
                    let wire = map.wire_mobile_id(IdKind::User, canon_sid);
                    is_mobile_id(&wire).then_some(wire)
                }
                None => Some(canon_sid.to_owned()),
            };
            if let Some(fid) = fetch_id
                && !missing.contains(&fid)
            {
                missing.push(fid);
            }
        }
    };
    let sess_uid = mobile
        .and_then(|m| m.session_snapshot())
        .map_or(0_i64, |s| s.uid);
    let sess_uid_str = (sess_uid > 0_i64).then(|| sess_uid.to_string());
    for msg in messages {
        if let Some(map) = id_map {
            if let Some(mentions) = msg.get_mut("mentions").and_then(Value::as_array_mut) {
                for item in mentions {
                    if let Some(obj) = item.as_object_mut()
                        && let Some(uid_val) = obj.get("uid")
                    {
                        let raw_uid = crate::zalo::cursor::text(uid_val);
                        let trimmed = raw_uid.trim();
                        if !trimmed.is_empty() && trimmed != "-1" {
                            let canon = map.canonical_id(IdKind::User, trimmed);
                            if canon != trimmed {
                                obj.insert("uid".to_owned(), json!(canon));
                            }
                        }
                    }
                }
            }
            if let Some(reply) = msg.get_mut("reply_to").and_then(Value::as_object_mut)
                && let Some(owner_val) = reply.get("owner")
            {
                let raw_owner = crate::zalo::cursor::text(owner_val);
                let trimmed = raw_owner.trim();
                if !trimmed.is_empty() {
                    let canon = map.canonical_id(IdKind::User, trimmed);
                    if canon != trimmed {
                        reply.insert("owner".to_owned(), json!(canon));
                    }
                }
            }
        }
        let sid=msg["sender_id"].as_str().unwrap_or("").to_owned();
        let canon_sid = match id_map {
            Some(map) => {
                let c = if sess_uid_str.as_deref() == Some(sid.as_str()) && !own.is_empty() {
                    own.to_owned()
                } else {
                    map.canonical_id(IdKind::User, &sid)
                };
                if !c.is_empty() && c != sid {
                    msg["sender_id"] = json!(c);
                }
                c
            }
            None => sid.clone(),
        };
        if msg["kind"].as_str() == Some("system") {
            if let Some(map) = id_map
                && let Some(raw) = msg.get_mut("raw")
            {
                crate::mobile::id_map::canonicalize_system_event_raw(
                    raw,
                    map.as_ref(),
                    sess_uid,
                    own,
                );
            }
            let missing_uids =
                crate::system_events::resolve_system_event_names(msg, own, Some(book));
            for uid in missing_uids {
                let canon_uid = match id_map {
                    Some(map) => map.canonical_id(IdKind::User, &uid),
                    None => uid,
                };
                queue_missing(&canon_uid);
            }
            let cur_sname = msg["sender_name"].as_str().unwrap_or("");
            if crate::zalo::contacts::is_placeholder_name(cur_sname) {
                msg["sender_name"] = json!("");
            }
            continue;
        }
        if msg["is_self"]==true { continue; }
        if !canon_sid.is_empty() {
            let msg_meta = crate::zalo::contacts::classify_contact_meta(msg, false, false);
            if !msg_meta.is_empty() {
                book.remember_meta(&canon_sid, msg_meta);
            }
            if msg["sender_avatar"].as_str().is_none_or(str::is_empty) {
                if let Some(av) = book.avatar(&canon_sid).or_else(|| book.avatar(&sid)) {
                    msg["sender_avatar"] = json!(av);
                }
            }
        }
        let needs_oa_avatar = !canon_sid.is_empty()
            && book.is_oa_or_bot(&canon_sid)
            && book.avatar(&canon_sid).is_none()
            && msg["sender_avatar"].as_str().is_none_or(str::is_empty);
        let name=msg["sender_name"].as_str().unwrap_or("");
        if crate::zalo::contacts::is_valid_display_name(name,&sid)
            && crate::zalo::contacts::is_valid_display_name(name,&canon_sid)
        {
            book.remember_profile(&canon_sid,name);
            if needs_oa_avatar {
                queue_missing(&canon_sid);
            }
            continue;
        }
        if let Some(resolved)=book.name("user",&canon_sid).or_else(|| book.name("user", &sid)) {
            msg["sender_name"]=json!(resolved);
            if needs_oa_avatar {
                queue_missing(&canon_sid);
            }
        } else {
            queue_missing(&canon_sid);
            if kind=="group" {
                msg["sender_name"]=json!(crate::zalo::contacts::PLACEHOLDER_GROUP_MEMBER);
            } else {
                let status=book.contact_status("user",&canon_sid,own);
                msg["sender_name"]=json!(crate::zalo::contacts::placeholder_for("user",status));
            }
        }
    }
    if !missing.is_empty() {
        if let Some(m) = mobile {
            let mobile_bg = m.clone();
            let events_bg = events.clone();
            let own_bg = own.to_owned();
            let batch: Vec<String> = missing.into_iter().take(50).collect();
            let before_known = snapshot_known_profiles(&batch, book, id_map.map(Arc::as_ref));
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let res = mobile_bg.get_profiles(&batch).await;
                    if let Some(ev) = events_bg
                        && learned_profile_update(&res, &before_known)
                    {
                        ev.publish_for(&own_bg, json!({"type": "names", "at": crate::auth::now()}));
                    }
                });
            }
        } else {
            book.ensure_profiles(&missing);
        }
    }
}
fn mark_read_and_publish(store:&Store,events:&crate::events::EventHub,own:&str,kind:&str,id:&str)->Result<(),crate::store::Error>{
    if store.mark_read(kind,id)? {
        events.publish_for(own,json!({"type":"mark_seen","thread_type":kind,"thread_id":id,"unread":0,"at":crate::auth::now()}));
    }
    Ok(())
}
fn mark_read_many_and_publish(
    store: &Store,
    events: &crate::events::EventHub,
    own: &str,
    kind: &str,
    canonical: &str,
    aliases: &[String],
) -> Result<(), crate::store::Error> {
    if store.mark_read_many(kind, aliases)? {
        events.publish_for(
            own,
            json!({"type":"mark_seen","thread_type":kind,"thread_id":canonical,"unread":0,"at":crate::auth::now()}),
        );
    }
    Ok(())
}
fn should_check_local_count_for_sync(sync: bool, offset: usize, after_absent: bool) -> bool {
    !sync && offset == 0_usize && after_absent
}

pub(super) async fn history(State(app):State<Arc<App>>,headers:HeaderMap,Path(id):Path<String>,uri:Uri)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {return mobile_history(&app,&headers,id,&uri,false).await;}
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let params=query(&uri);
    let kind=match thread_type(&params){Ok(k)=>k,Err(e)=>return e};
    let count=match params.get("count").filter(|s|!s.is_empty()).map_or(Ok(50),|v|v.parse::<usize>()) {
        Ok(n) if (1..=1000).contains(&n)=>n,_=>return error(StatusCode::BAD_REQUEST,"count phai la so nguyen tu 1 den 1000"),
    };
    let offset=match params.get("offset").map_or(Ok(0),|v|v.parse::<usize>()) {Ok(n) if n<=1000000=>n,_=>return error(StatusCode::BAD_REQUEST,"offset_khong_hop_le")};
    let mark_read = params.get("mark_read").map_or(offset == 0, |s| s.as_str() != "0" && s.as_str() != "false");
    let sync = params.get("sync").is_some_and(|s| s == "1" || s == "true");
    let include_expired = include_expired_param(&params);
    let after = match parse_after_param(&params) { Ok(v) => v, Err(e) => return e };
    let before = params
        .get("before_global_msg_id")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let book=receive.contacts.book();
    let mut is_cloud_or_oa = kind == "user" && (book.is_send2me(&id) || book.is_oa_or_bot(&id));
    let mut cloud_summary = None;
    if kind == "user" {
        let need_oldest = sync && offset > 0_usize;
        let need_local_check = should_check_local_count_for_sync(sync, offset, after.is_none());
        let (local_count, oldest_gmid, db_is_oa) = if need_oldest || need_local_check || !is_cloud_or_oa {
            let store_q = receive.ingress.store.clone();
            let id_q = id.clone();
            tokio::task::spawn_blocking(move || {
                let oldest = if need_oldest {
                    store_q.oldest_global_msg_id("user", &id_q).ok().flatten()
                } else {
                    None
                };
                let db_oa = if !is_cloud_or_oa {
                    store_q.thread_is_oa_or_bot("user", &id_q).unwrap_or(false)
                } else {
                    false
                };
                let count = if need_local_check && (is_cloud_or_oa || db_oa) {
                    store_q.thread_message_count("user", &id_q).unwrap_or(0_u64)
                } else {
                    0_u64
                };
                (count, oldest, db_oa)
            })
            .await
            .unwrap_or((0_u64, None, false))
        } else {
            (0_u64, None, false)
        };
        if db_is_oa {
            is_cloud_or_oa = true;
            book.remember_meta(&id, crate::zalo::contacts::ContactMeta::oa());
        }
        if is_cloud_or_oa && (sync || (need_local_check && local_count == 0_u64)) {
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
        let policy = store.zalo_ttl_expired_policy();
        if policy == crate::store::ZaloTtlExpiredPolicy::Delete {
            let _ = store.purge_expired_zalo_ttl_in_threads_if_enabled(&kind, std::slice::from_ref(&id), crate::auth::now());
        }
        let vis = crate::store::ExpiredVisibility {
            include_server_ttl: include_expired && policy == crate::store::ZaloTtlExpiredPolicy::Keep,
            include_ralo_deleted: include_expired,
        };
        let (mut messages,more)=store.history_with_visibility(&kind,&id,count,offset,after,vis)?;
        if !is_cloud_thread && mark_read {
            mark_read_and_publish(store,&events,&own,&kind,&id)?;
        }
        enrich_messages(&book,&own,&kind,&mut messages,None,None,Some(events.clone()));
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
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {return mobile_history(&app,&headers,id,&uri,true).await;}
    let receive=match receiving(&app,&headers){Ok(r)=>r,Err(e)=>return e};let params=query(&uri);let kind=match thread_type(&params){Ok(k)=>k,Err(e)=>return e};
    let after=params.get("after").and_then(|v|v.parse::<f64>().ok()).filter(|n|n.is_finite()).unwrap_or(0.0);
    let mark_read = params.get("mark_read").map_or(true, |s| s.as_str() != "0" && s.as_str() != "false");
    let include_expired = include_expired_param(&params);
    let book=receive.contacts.book();
    let own=receive.chat.own();
    let events=receive.ingress.events.clone();
    database(receive.ingress.store.clone(),move |store|{
        let policy = store.zalo_ttl_expired_policy();
        if policy == crate::store::ZaloTtlExpiredPolicy::Delete {
            let _ = store.purge_expired_zalo_ttl_in_threads_if_enabled(&kind, std::slice::from_ref(&id), crate::auth::now());
        }
        let vis = crate::store::ExpiredVisibility {
            include_server_ttl: include_expired && policy == crate::store::ZaloTtlExpiredPolicy::Keep,
            include_ralo_deleted: include_expired,
        };
        let (mut messages,_)=store.history_with_visibility(&kind,&id,1000,0,Some(after),vis)?;if !messages.is_empty() && mark_read {mark_read_and_publish(store,&events,&own,&kind,&id)?;}
        enrich_messages(&book,&own,&kind,&mut messages,None,None,Some(events.clone()));
        Ok(json!({"has_new":!messages.is_empty(),"messages":messages,"thread_id":id,"type":kind,"server_time":crate::auth::now()}))
    }).await
}
async fn thread_list(app:Arc<App>,headers:HeaderMap,uri:Uri,mode:&'static str)->Response {
    let include_expired = include_expired_param(&query(&uri));
    let is_mobile = app.zalo.mode() == crate::accounts::SessionMode::Mobile;
    let (ingress, book, send2me_id, own) = if is_mobile {
        let ingress = match local_ingress(&app, &headers) { Ok(v) => v, Err(e) => return e };
        let book = app.zalo.local_contact_book();
        let send2me_id = app.zalo.send2me_id_any();
        let own = ingress.own_uid().to_owned();
        (ingress, book, send2me_id, own)
    } else {
        let receive = match receiving(&app, &headers) { Ok(r) => r, Err(e) => return e };
        (receive.ingress.clone(), receive.contacts.book(), receive.send2me_id(), receive.chat.own())
    };
    let id_map_opt = is_mobile.then(|| app.zalo.mobile.id_map());
    let send2me_id = if let Some(ref map) = id_map_opt
        && !send2me_id.is_empty()
    {
        map.canonical_id(IdKind::User, &send2me_id)
    } else {
        send2me_id
    };
    let store = ingress.store.clone();
    let rows=tokio::task::spawn_blocking(move ||{
        let policy = store.zalo_ttl_expired_policy();
        let vis = crate::store::ExpiredVisibility {
            include_server_ttl: include_expired && policy == crate::store::ZaloTtlExpiredPolicy::Keep,
            include_ralo_deleted: include_expired,
        };
        store.threads_with_visibility(vis)
    }).await;
    let Ok(Ok(mut rows))=rows else{return error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin");};
    if let Some(ref id_map) = id_map_opt {
        if id_map.last_reconciled_at() == 0.0 {
            let _ = app.zalo.mobile.try_reconcile_id_map_local(&ingress.store, None).await;
        }
        rows = merge_conversation_rows(rows, id_map);
    }
    let ready=ingress.contacts_ready();
    if book.ready() {
        let synced_at = book.synced_at();
        rows.retain(|row| {
            if row["thread_type"].as_str() != Some("group") {
                return true;
            }
            let tid = row["thread_id"].as_str().unwrap_or("");
            if is_mobile && is_pc_id(tid) {
                return true;
            }
            if book.has_group(tid) {
                return true;
            }
            let last_ts = row["last_ts"].as_f64().unwrap_or(0.0);
            synced_at > 0.0 && last_ts >= synced_at
        });
    }
    let canonical_groups = is_mobile.then(|| app.zalo.mobile.canonical_group_rows());
    let mut missing=Vec::new();
    let mut unmapped_pc_group_tids: Vec<String> = Vec::new();
    let mut unnamed_mobile_group_tids: Vec<(String, i64)> = Vec::new();
    for row in &mut rows {
        let kind=row["thread_type"].as_str().unwrap_or("").to_owned();
        let kind=kind.as_str();
        let tid=row["thread_id"].as_str().unwrap_or("").to_owned();
        let status=ingress.contact_status(kind,&tid);
        let mut user_meta = None;
        let (effective_status, placeholder_status) = if kind == "user" {
            let mut meta = crate::zalo::contacts::classify_contact_meta(
                row,
                !send2me_id.is_empty() && tid == send2me_id,
                false,
            );
            if let Some(bm) = book.meta(&tid) {
                meta.merge(&bm);
            }
            if !meta.is_empty() && !tid.is_empty() {
                book.remember_meta(&tid, meta.clone());
            }
            let is_special = meta.is_cloud || meta.is_oa || meta.is_bot;
            let eff = if is_special { "friend" } else { status };
            let ph = if meta.is_oa && !meta.is_bot && !meta.is_cloud {
                "oa"
            } else {
                eff
            };
            user_meta = Some(meta);
            (eff, ph)
        } else {
            (status, status)
        };
        row["stranger"]=json!(effective_status=="stranger");
        if kind == "user" && row["avatar"].as_str().is_none_or(str::is_empty) {
            if let Some(av) = book.avatar(&tid) {
                row["avatar"] = json!(av);
            }
        }
        let needs_oa_avatar = kind == "user"
            && user_meta
                .as_ref()
                .is_some_and(|m| m.is_oa && !m.is_bot && !m.is_cloud)
            && book.avatar(&tid).is_none();
        let cur=row["name"].as_str().unwrap_or("").to_owned();
        if is_mobile {
            if let Some(resolved)=book.name(kind,&tid) {
                row["name"]=json!(resolved);
            } else if !crate::zalo::contacts::is_valid_display_name(&cur,&tid) {
                if user_meta.as_ref().is_some_and(|m| m.is_cloud) {
                    row["name"]=json!(crate::zalo::contacts::MY_DOCUMENTS_NAME);
                } else {
                    if kind=="user" && !tid.is_empty() && tid!=own && tid!="0" {
                        let wire = id_map_opt
                            .as_ref()
                            .map(|m| m.wire_mobile_id(IdKind::User, &tid))
                            .unwrap_or_else(|| tid.clone());
                        if is_mobile_id(&wire) && !missing.contains(&wire) {
                            missing.push(wire);
                        }
                    }
                    row["name"]=json!(crate::zalo::contacts::placeholder_for(kind,placeholder_status));
                }
            }
            if needs_oa_avatar && !tid.is_empty() && tid != own && tid != "0" {
                let wire = id_map_opt
                    .as_ref()
                    .map(|m| m.wire_mobile_id(IdKind::User, &tid))
                    .unwrap_or_else(|| tid.clone());
                if is_mobile_id(&wire) && !missing.contains(&wire) {
                    missing.push(wire);
                }
            }
            if kind == "group" {
                let is_mapped = is_pc_id(&tid)
                    && id_map_opt
                        .as_ref()
                        .is_some_and(|m| m.to_mobile(IdKind::Group, &tid).is_some());
                if let Some(grp) = canonical_groups.as_ref().and_then(|m| m.get(&tid))
                    && let Some(obj) = row.as_object_mut()
                {
                    if let Some(avt) = grp
                        .get("avatar")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        && obj
                            .get("avatar")
                            .and_then(Value::as_str)
                            .is_none_or(|s| s.trim().is_empty())
                    {
                        obj.insert("avatar".to_owned(), json!(avt));
                    }
                    for key in ["members", "member_ids", "top_members"] {
                        if let Some(arr) = grp.get(key).and_then(Value::as_array)
                            && !arr.is_empty()
                        {
                            obj.insert(key.to_owned(), Value::Array(arr.clone()));
                        }
                    }
                    if let Some(count) = grp
                        .get("member_count")
                        .and_then(Value::as_u64)
                        .filter(|&c| c > 0)
                    {
                        obj.insert("member_count".to_owned(), json!(count));
                    }
                    let cur_name = obj.get("name").and_then(Value::as_str).unwrap_or("");
                    if !crate::zalo::contacts::is_valid_display_name(cur_name, &tid)
                        && let Some(gname) = grp
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|n| crate::zalo::contacts::is_valid_display_name(n, &tid))
                    {
                        obj.insert("name".to_owned(), json!(gname));
                    }
                }
                if is_mapped {
                    if let Some(obj) = row.as_object_mut() {
                        obj.remove("unmapped_pc_group");
                        obj.remove("unmapped_reason");
                        obj.remove("candidate_mobile_ids");
                    }
                } else if is_pc_id(&tid) {
                    row["unmapped_pc_group"] = json!(true);
                    if let Some(rec) = id_map_opt
                        .as_ref()
                        .and_then(|m| m.unmapped_record(IdKind::Group, &tid))
                    {
                        row["unmapped_reason"] = json!(rec.reason);
                        if !rec.candidate_mobile_ids.is_empty() {
                            row["candidate_mobile_ids"] = json!(rec.candidate_mobile_ids);
                        }
                        if !crate::zalo::contacts::is_valid_display_name(
                            row["name"].as_str().unwrap_or(""),
                            &tid,
                        ) {
                            if let Some(pc_name) = rec
                                .pc_name
                                .as_deref()
                                .filter(|n| crate::zalo::contacts::is_valid_display_name(n, &tid))
                            {
                                row["name"] = json!(pc_name);
                            }
                        }
                    } else {
                        row["unmapped_reason"] = json!("unmapped");
                    }
                    if !unmapped_pc_group_tids.contains(&tid) {
                        unmapped_pc_group_tids.push(tid.clone());
                    }
                }
                if !crate::zalo::contacts::is_valid_display_name(
                    row["name"].as_str().unwrap_or(""),
                    &tid,
                ) {
                    let confirmed_mobile_gid = if is_mobile_id(&tid) {
                        Some(tid.clone())
                    } else {
                        id_map_opt
                            .as_ref()
                            .and_then(|m| m.to_mobile(IdKind::Group, &tid))
                            .filter(|w| is_mobile_id(w))
                    };
                    if let Some(ref mob_gid) = confirmed_mobile_gid
                        && let Some(mob_name) = book
                            .name("group", mob_gid)
                            .or_else(|| {
                                canonical_groups
                                    .as_ref()
                                    .and_then(|m| m.get(mob_gid))
                                    .and_then(|g| g.get("name"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                            })
                            .filter(|n| crate::zalo::contacts::is_valid_display_name(n, mob_gid))
                    {
                        row["name"] = json!(mob_name);
                    } else if unnamed_mobile_group_tids.len() < 20 {
                        if let Some(gid) = confirmed_mobile_gid
                            .as_deref()
                            .and_then(|s| s.trim().parse::<i64>().ok())
                            .filter(|&n| n > 0)
                            && !unnamed_mobile_group_tids.iter().any(|(_, g)| *g == gid)
                        {
                            unnamed_mobile_group_tids.push((tid.clone(), gid));
                        }
                    }
                }
            }
        } else if !crate::zalo::contacts::is_valid_display_name(&cur,&tid) {
            if let Some(resolved)=book.name(kind,&tid) {
                row["name"]=json!(resolved);
            } else if user_meta.as_ref().is_some_and(|m| m.is_cloud) {
                row["name"]=json!(crate::zalo::contacts::MY_DOCUMENTS_NAME);
            } else {
                if kind=="user" && !tid.is_empty() && tid!=own && tid!="0" && !missing.contains(&tid) {
                    missing.push(tid.clone());
                }
                row["name"]=json!(crate::zalo::contacts::placeholder_for(kind,placeholder_status));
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
    // 19/12 chủ máy (ảnh «Lỗi nhóm»): chế độ điện thoại hiện «Nhóm (chưa có tên)» và «Người lạ» dấu «?» — hội thoại
    // mã PC cũ (22–28/11) không ghép được sang mã điện thoại. Theo luật «chế độ ĐT chỉ dùng mã điện thoại»: mã PC
    // CHƯA ghép mà đã im hơn 7 ngày thì không liệt kê (tin vẫn nằm nguyên trong kho, ghép được là hiện lại).
    if is_mobile {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        rows.retain(|row| {
            let tid = row["thread_id"].as_str().unwrap_or("");
            if !is_pc_id(tid) {
                return true;
            }
            let kind = if row["thread_type"].as_str() == Some("group") { IdKind::Group } else { IdKind::User };
            let mapped = id_map_opt.as_ref().is_some_and(|m| m.to_mobile(kind, tid).is_some());
            let last = row["last_ts"].as_f64().unwrap_or(0.0);
            let last = if last > 1e11 { last / 1000.0 } else { last };
            // chỉ ẩn khi CŨNG không có tên thật (đang mang tên giữ chỗ) — liên hệ cũ có tên vẫn giữ
            let name = row["name"].as_str().unwrap_or("");
            let placeholder = !crate::zalo::contacts::is_valid_display_name(name, tid)
                || [
                    crate::zalo::contacts::PLACEHOLDER_GROUP,
                    crate::zalo::contacts::PLACEHOLDER_STRANGER,
                    crate::zalo::contacts::PLACEHOLDER_OA,
                    crate::zalo::contacts::PLACEHOLDER_USER,
                    crate::zalo::contacts::UNNAMED_GROUP_NAME,
                ]
                .contains(&name);
            mapped || !placeholder || now - last < 7.0 * 86400.0
        });
        unmapped_pc_group_tids.retain(|t| rows.iter().any(|r| r["thread_id"].as_str() == Some(t.as_str())));
    }
    if is_mobile {
        let sender_lookup_tids = unmapped_pc_group_tids;
        let sender_map: HashMap<String, Vec<String>> = if !sender_lookup_tids.is_empty() {
            let store_senders = ingress.store.clone();
            let book_senders = book.clone();
            let id_map_senders = id_map_opt.clone();
            tokio::task::spawn_blocking(move || {
                let mut map: HashMap<String, Vec<String>> = HashMap::new();
                for tid in sender_lookup_tids {
                    let senders = store_senders.recent_group_senders(
                        &tid,
                        Some(book_senders.as_ref()),
                        id_map_senders.as_deref(),
                        3_usize,
                    );
                    if !senders.is_empty() {
                        map.insert(tid, senders);
                    }
                }
                map
            })
            .await
            .unwrap_or_default()
        } else {
            HashMap::new()
        };
        for row in &mut rows {
            if row["thread_type"].as_str() != Some("group") {
                continue;
            }
            let tid = row["thread_id"].as_str().unwrap_or("").to_owned();
            if row["unmapped_pc_group"] == true
                && let Some(senders) = sender_map.get(&tid)
            {
                row["recent_senders"] = json!(senders);
            }
            if !crate::zalo::contacts::is_valid_display_name(
                row["name"].as_str().unwrap_or(""),
                &tid,
            ) {
                row["name"] = json!(crate::zalo::contacts::UNNAMED_GROUP_NAME);
            }
        }
    }
    if !missing.is_empty() {
        if is_mobile {
            let mobile = app.zalo.mobile.clone();
            let events_bg = ingress.events.clone();
            let own_bg = own.clone();
            let batch: Vec<String> = missing.into_iter().take(50).collect();
            let before_known = snapshot_known_profiles(&batch, &book, id_map_opt.as_deref());
            tokio::spawn(async move {
                let res = mobile.get_profiles(&batch).await;
                if learned_profile_update(&res, &before_known) {
                    events_bg.publish_for(
                        &own_bg,
                        json!({"type": "names", "at": crate::auth::now()}),
                    );
                }
            });
        } else {
            book.ensure_profiles(&missing);
        }
    }
    if is_mobile && !unnamed_mobile_group_tids.is_empty() {
        let mobile = app.zalo.mobile.clone();
        let events_bg = ingress.events.clone();
        let own_bg = own.clone();
        let book_bg = book.clone();
        let before_known: Vec<(String, i64, Option<String>, Option<String>)> =
            unnamed_mobile_group_tids
                .into_iter()
                .map(|(tid, gid)| {
                    let gid_str = gid.to_string();
                    let before_tid = book_bg.name("group", &tid);
                    let before_gid = (gid_str != tid)
                        .then(|| book_bg.name("group", &gid_str))
                        .flatten();
                    (tid, gid, before_tid, before_gid)
                })
                .collect();
        tokio::spawn(async move {
            let mut learned_any = false;
            for (tid, gid, before_tid, before_gid) in before_known {
                let gid_str = gid.to_string();
                match mobile.get_group_info(gid).await {
                    Ok(_) => {
                        let mob_book = mobile.contact_book();
                        if !Arc::ptr_eq(&book_bg, &mob_book) {
                            if let Some(n) = mob_book.name("group", &tid) {
                                book_bg.add_group(&tid, &n);
                            } else if gid_str != tid
                                && let Some(n) = mob_book.name("group", &gid_str)
                            {
                                book_bg.add_group(&gid_str, &n);
                            }
                        }
                        let after_tid = book_bg.name("group", &tid);
                        let after_gid = (gid_str != tid)
                            .then(|| book_bg.name("group", &gid_str))
                            .flatten();
                        if (after_tid.is_some() && after_tid != before_tid)
                            || (after_gid.is_some() && after_gid != before_gid)
                        {
                            learned_any = true;
                        }
                    }
                    Err(crate::mobile::login::MobileError::SessionExpired { .. }) => break,
                    Err(_) => {}
                }
            }
            if learned_any {
                events_bg.publish_for(
                    &own_bg,
                    json!({"type": "names", "at": crate::auth::now()}),
                );
            }
        });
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
pub(super) async fn conversations(State(app):State<Arc<App>>,headers:HeaderMap,uri:Uri)->Response {thread_list(app,headers,uri,"conversations").await}
pub(super) async fn watch(State(app):State<Arc<App>>,headers:HeaderMap,uri:Uri)->Response {thread_list(app,headers,uri,"watch").await}
pub(super) async fn inbox(State(app):State<Arc<App>>,headers:HeaderMap,uri:Uri)->Response {thread_list(app,headers,uri,"inbox").await}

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
    if let Err(e)=require_local_auth(&app,request.headers()){return e;}let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=value["kind"].as_str().unwrap_or("");if !crate::webhooks::KINDS.contains(&kind){return error(StatusCode::BAD_REQUEST,"kind_khong_hop_le");}
    let uid=app.zalo.active_uid().unwrap_or_default();let payload=crate::webhooks::Webhooks::test_payload(kind,&uid);
    Json(app.zalo.hooks.send(kind,&payload,1).await).into_response()
}
pub(super) async fn retention(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let (ingress,inbox)=match local_store_and_inbox(&app,&headers){Ok(r)=>r,Err(e)=>return e};database(ingress.store.clone(),move|store|{let mut usage=store.usage()?;usage["files_bytes"]=json!(inbox.cache_bytes());Ok(json!({"settings":store.retention(),"usage":usage,"last_report":null}))}).await
}
pub(super) async fn save_retention(State(app):State<Arc<App>>,request:Request)->Response {
    let (ingress,inbox)=match local_store_and_inbox(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let store=ingress.store.clone();
    match tokio::task::spawn_blocking(move ||{let settings=store.update_retention(&value)?;inbox.apply_policy(&settings);let mut usage=store.usage().map_err(|_|"loi_kho_tin")?;usage["files_bytes"]=json!(inbox.cache_bytes());Ok::<_,&'static str>(json!({"ok":true,"settings":settings,"usage":usage,"report":null}))}).await {
        Ok(Ok(value))=>Json(value).into_response(),Ok(Err(code))=>error(StatusCode::BAD_REQUEST,code),_=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_luu_retention"),
    }
}
pub(super) async fn appearance(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(json!({"settings":ingress.store.appearance()}))).into_response()
}
pub(super) async fn save_appearance(State(app):State<Arc<App>>,request:Request)->Response {
    let is_admin = app.ingress_prefix.is_some()
        || app.auth.lock().unwrap().validate(super::token(request.headers()), &app.config.username, crate::auth::now());
    let ingress=match local_ingress(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};
    let mut value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    if let Some(obj) = value.as_object_mut() {
        obj.remove("account");
        if obj.contains_key("ten_mien_cong_khai") && !is_admin {
            return error(StatusCode::FORBIDDEN, "chi_quan_tri");
        }
    }
    match ingress.store.update_appearance(&value){
        Ok(settings)=>Json(json!({"ok":true,"settings":settings})).into_response(),
        Err(code)=>error(StatusCode::BAD_REQUEST,code),
    }
}
fn canonicalize_wallpaper_key(key: &str, id_map: &IdMapStore) -> String {
    if let Some(id) = key.strip_prefix("user|") {
        format!("user|{}", id_map.canonical_id(IdKind::User, id))
    } else if let Some(id) = key.strip_prefix("group|") {
        format!("group|{}", id_map.canonical_id(IdKind::Group, id))
    } else {
        key.to_owned()
    }
}
fn canonicalize_wallpaper_settings(settings: &mut Value, id_map: &IdMapStore) {
    if let Some(chats) = settings.get_mut("chats").and_then(Value::as_object_mut) {
        let old = std::mem::take(chats);
        for (k, v) in old {
            let ck = canonicalize_wallpaper_key(&k, id_map);
            if ck == k || !chats.contains_key(&ck) {
                chats.insert(ck, v);
            }
        }
    }
}
/// Hình nền khung chat theo từng hội thoại + mặc định (màu, chuyển màu, mẫu, ảnh tự gán) — xem `crate::wallpaper`.
pub(super) async fn wallpapers(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    let mut settings = crate::wallpaper::load(ingress.store.dir());
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let id_map = app.zalo.mobile.id_map();
        canonicalize_wallpaper_settings(&mut settings, &id_map);
    }
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(json!({"settings":settings,"presets":&crate::wallpaper::PRESETS[..],"max_image_bytes":crate::wallpaper::MAX_IMAGE}))).into_response()
}
fn mobile_theme_error_response(err: crate::mobile::login::MobileError) -> Response {
    match err {
        crate::mobile::login::MobileError::SessionExpired { .. } => {
            error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")
        }
        crate::mobile::login::MobileError::Server { code, message } => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "khong_gui_duoc_chu_de",
                "code": code,
                "detail": message
            })),
        )
            .into_response(),
        crate::mobile::login::MobileError::SafetyGate(msg)
        | crate::mobile::login::MobileError::Transport(msg)
        | crate::mobile::login::MobileError::Timeout(msg) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "chua_ket_noi_socket_dien_thoai",
                "detail": msg
            })),
        )
            .into_response(),
        other => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "khong_gui_duoc_chu_de",
                "detail": other.to_string()
            })),
        )
            .into_response(),
    }
}
pub(super) async fn save_wallpaper(State(app):State<Arc<App>>,request:Request)->Response {
    let ingress=match local_ingress(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let Some(raw_key)=value["chat"].as_str().map(str::to_owned) else {return error(StatusCode::BAD_REQUEST,"thieu_chat");};
    let both = value["both"].as_bool().unwrap_or(false);
    let sync_file = value["sync_file"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let id_map_opt = (app.zalo.mode() == crate::accounts::SessionMode::Mobile).then(|| app.zalo.mobile.id_map());
    let key = match id_map_opt.as_ref() {
        Some(map) => canonicalize_wallpaper_key(&raw_key, map),
        None => raw_key,
    };
    let raw_entry = if value.get("wallpaper").is_none_or(Value::is_null) { None } else { Some(value["wallpaper"].clone()) };
    let checked_entry = match raw_entry.as_ref() {
        Some(e) => match crate::wallpaper::entry_checked(e) {
            Ok(valid) => Some(valid),
            Err(code) => return error(StatusCode::BAD_REQUEST, code),
        },
        None => None,
    };
    let dir = ingress.store.dir().to_path_buf();
    let root = app.config.data_dir.clone();

    let mut synced_meta: Option<(i64, String)> = None;
    if both && key != "default" {
        if app.zalo.mode() != crate::accounts::SessionMode::Mobile {
            // Giao thức PC/Web không có API gửi chủ đề (đã soát 329 endpoint svc_catalog.json, src/zalo/chat.rs, src/theme_sync.rs:3-6).
            return error(StatusCode::BAD_REQUEST, "doi_hinh_nen_hai_ben_chi_ho_tro_dien_thoai");
        }
        let Some(session) = app.zalo.mobile.session_snapshot().filter(|s| !s.is_expired()) else {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
        };
        let (is_group, raw_thread_id) = if let Some(id) = key.strip_prefix("group|") {
            (true, id)
        } else if let Some(id) = key.strip_prefix("user|") {
            (false, id)
        } else {
            return error(StatusCode::BAD_REQUEST, "khoa_hoi_thoai_khong_hop_le");
        };
        let id_kind = if is_group { IdKind::Group } else { IdKind::User };
        let wire = match id_map_opt.as_ref() {
            Some(map) => map.wire_mobile_id(id_kind, raw_thread_id),
            None => raw_thread_id.to_owned(),
        };
        let resolved = if is_pc_id(&wire) {
            if !is_group && ingress.own_uid().trim() == raw_thread_id && session.uid > 0 {
                session.uid.to_string()
            } else {
                return error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai");
            }
        } else {
            wire
        };
        let Some(tid32) = resolved.trim().parse::<u32>().ok().filter(|&n| n > 0) else {
            return error(StatusCode::BAD_REQUEST, "thread_id_khong_hop_le");
        };
        let tid = i64::from(tid32);

        let theme_res = if let Some(ce) = checked_entry.as_ref().filter(|ce| ce["kind"] == "zalo") {
            let theme_id = ce["id"].as_str().unwrap_or("");
            let title = ce["title"].as_str().unwrap_or("");
            let url = ce["background_url"].as_str().unwrap_or("");
            let action_bar_color = ce
                .get("action_bar_color")
                .and_then(Value::as_i64)
                .and_then(|n| i32::try_from(n).ok());
            app.zalo
                .mobile
                .send_chat_theme_preset(is_group, tid, theme_id, title, url, action_bar_color)
                .await
        } else {
            let sync_image: Option<(String, Vec<u8>)> = if let Some(ref ce) = checked_entry {
                let kind = ce["kind"].as_str().unwrap_or("");
                let resolve_sync_file = |sf: &str| {
                    crate::wallpaper::image_path(&dir, sf)
                        .filter(|p| p.is_file())
                        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "hinh_nen_can_anh_de_dong_bo"))
                };
                let img_path = match kind {
                    "image" => {
                        if let Some(sf) = sync_file.as_deref() {
                            match resolve_sync_file(sf) {
                                Ok(p) => p,
                                Err(resp) => return resp,
                            }
                        } else {
                            let f = ce["file"].as_str().unwrap_or("");
                            match crate::wallpaper::image_path(&dir, f).filter(|p| p.is_file()) {
                                Some(p) => p,
                                None => return error(StatusCode::BAD_REQUEST, "anh_nen_chua_duoc_tai_len"),
                            }
                        }
                    }
                    "tile" => {
                        if let Some(sf) = sync_file.as_deref() {
                            match resolve_sync_file(sf) {
                                Ok(p) => p,
                                Err(resp) => return resp,
                            }
                        } else {
                            let f = ce["file"].as_str().unwrap_or("");
                            match crate::wallpaper::pack_path(&dir, &root, f)
                                .filter(|p| p.is_file())
                                .or_else(|| crate::wallpaper::tele_path(&dir, &root, f).filter(|p| p.is_file()))
                            {
                                Some(p) => p,
                                None => return error(StatusCode::BAD_REQUEST, "anh_goi_chua_duoc_nhap"),
                            }
                        }
                    }
                    "tele" => {
                        let f = ce["file"].as_str().unwrap_or("");
                        match crate::wallpaper::tele_path(&dir, &root, f).filter(|p| p.is_file()) {
                            Some(p) => p,
                            None => return error(StatusCode::BAD_REQUEST, "anh_tele_chua_duoc_xuat"),
                        }
                    }
                    "color" | "gradient" | "preset" | "emoji" => {
                        let Some(sf) = sync_file.as_deref() else {
                            return error(StatusCode::BAD_REQUEST, "hinh_nen_can_anh_de_dong_bo");
                        };
                        match resolve_sync_file(sf) {
                            Ok(p) => p,
                            Err(resp) => return resp,
                        }
                    }
                    _ => return error(StatusCode::BAD_REQUEST, "hinh_nen_kind_la"),
                };
                let bytes = match tokio::fs::read(&img_path).await {
                    Ok(b) => b,
                    Err(_) => return error(StatusCode::BAD_REQUEST, "khong_doc_duoc_anh_nen"),
                };
                let file_name = img_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("wallpaper.jpg")
                    .to_owned();
                Some((file_name, bytes))
            } else {
                None
            };

            app.zalo
                .mobile
                .send_chat_theme(
                    is_group,
                    tid,
                    sync_image.as_ref().map(|(n, b)| (n.as_str(), b.as_slice())),
                    None,
                    "",
                    None,
                )
                .await
        };

        match theme_res {
            Ok((cid, _ack, bg_url)) => {
                synced_meta = Some((cid, bg_url));
            }
            Err(err) => return mobile_theme_error_response(err),
        }
    }

    let save_dir = dir.clone();
    let save_key = key.clone();
    let save_entry = checked_entry.clone();
    match tokio::task::spawn_blocking(move || crate::wallpaper::set(&save_dir, &root, &save_key, save_entry.as_ref())).await {
        Ok(Ok(mut settings)) => {
            if let Some(ref sf) = sync_file {
                let is_used_in = |entry: &Value| {
                    entry["kind"] == "image" && entry["file"].as_str() == Some(sf.as_str())
                };
                let used = is_used_in(&settings["default"])
                    || settings["chats"]
                        .as_object()
                        .is_some_and(|chats| chats.values().any(is_used_in));
                if !used {
                    if let Some(tmp_path) = crate::wallpaper::image_path(&dir, sf) {
                        let _ = tokio::fs::remove_file(tmp_path).await;
                    }
                }
            }
            if let Some(ref map) = id_map_opt {
                canonicalize_wallpaper_settings(&mut settings, map);
            }
            // Báo mọi trình duyệt đang mở app tải lại hình nền ngay (không phải chờ tải lại trang).
            ingress.events.publish_for(ingress.account(), json!({"type":"wallpaper"}));
            let mut resp = json!({"ok": true, "settings": settings});
            if let Some((cid, bg_url)) = synced_meta {
                resp["synced"] = json!(true);
                resp["client_id"] = json!(cid);
                resp["background_url"] = json!(bg_url);
            }
            Json(resp).into_response()
        }
        Ok(Err(code)) => error(StatusCode::BAD_REQUEST, code),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_luu_hinh_nen"),
    }
}
fn theme_sync_dir(app: &App, headers: &HeaderMap) -> Result<std::path::PathBuf, Response> {
    require_local_auth(app, headers)?;
    Ok(app
        .zalo
        .local_ingress()
        .map(|ing| ing.store.dir().to_path_buf())
        .unwrap_or_else(|| app.zalo.dir.clone()))
}
/// Bật/tắt «tự áp chủ đề khi bạn bè đổi trên điện thoại» (chiều NHẬN của đồng bộ chủ đề, xem `crate::theme_sync`).
pub(super) async fn theme_sync(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let dir = match theme_sync_dir(&app, &headers) { Ok(d) => d, Err(e) => return e };
    Json(json!({"ok":true,"enabled":crate::theme_sync::enabled(&dir)})).into_response()
}
pub(super) async fn save_theme_sync(State(app):State<Arc<App>>,request:Request)->Response {
    let dir = match theme_sync_dir(&app, request.headers()) { Ok(d) => d, Err(e) => return e };
    let value=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let Some(on)=value["enabled"].as_bool() else {return error(StatusCode::BAD_REQUEST,"enabled_phai_la_bool");};
    match crate::theme_sync::set_enabled(&dir,on) {
        Ok(())=>Json(json!({"ok":true,"enabled":on})).into_response(),
        Err(code)=>error(StatusCode::INTERNAL_SERVER_ERROR,code),
    }
}
pub(super) async fn zalo_ttl_expired(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let ingress = match local_ingress(&app, &headers) { Ok(r) => r, Err(e) => return e };
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "ok": true,
            "policy": ingress.store.zalo_ttl_expired_policy().as_str(),
        })),
    ).into_response()
}
pub(super) async fn zalo_ttl_expired_preview(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let ingress = match local_ingress(&app, &headers) { Ok(r) => r, Err(e) => return e };
    let store = ingress.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        let policy = store.zalo_ttl_expired_policy();
        let report = store.preview_expired_zalo_ttl(crate::auth::now())?;
        Ok::<_, crate::store::Error>((policy, report))
    })
    .await;
    match result {
        Ok(Ok((policy, report))) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "ok": true,
                "policy": policy.as_str(),
                "expired_messages": report.messages_deleted,
                "expired_files": report.files_deleted,
                "freed_bytes": report.freed_bytes,
            })),
        ).into_response(),
        Ok(Err(_)) | Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    }
}
pub(super) async fn save_zalo_ttl_expired(State(app): State<Arc<App>>, request: Request) -> Response {
    let ingress = match local_ingress(&app, request.headers()) { Ok(r) => r, Err(e) => return e };
    let value = match body(request).await { Ok(v) => v, Err(e) => return e };
    let Some(want) = value["policy"].as_str().and_then(crate::store::ZaloTtlExpiredPolicy::parse) else {
        return error(StatusCode::BAD_REQUEST, "chinh_sach_tin_het_han_khong_hop_le");
    };
    let store = ingress.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _policy_guard = store.lock_ttl_policy();
        let prev = store.zalo_ttl_expired_policy();
        let saved = store.set_zalo_ttl_expired_policy(want).map_err(|code| (StatusCode::INTERNAL_SERVER_ERROR, code))?;
        if saved == crate::store::ZaloTtlExpiredPolicy::Delete {
            let report = match store.purge_expired_zalo_ttl(crate::auth::now()) {
                Ok(r) => r,
                Err(_) => {
                    let _ = store.set_zalo_ttl_expired_policy(prev);
                    return Err((StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"));
                }
            };
            Ok(json!({
                "ok": true,
                "policy": saved.as_str(),
                "previous_policy": prev.as_str(),
                "purged": {
                    "messages_deleted": report.messages_deleted,
                    "files_deleted": report.files_deleted,
                    "freed_bytes": report.freed_bytes,
                    "batches": report.batches,
                },
            }))
        } else {
            Ok(json!({
                "ok": true,
                "policy": saved.as_str(),
                "previous_policy": prev.as_str(),
                "purged": null,
            }))
        }
    })
    .await;
    match result {
        Ok(Ok(resp)) => {
            ingress.events.publish_for(ingress.account(), json!({
                "type": "zalo_ttl_expired_policy",
                "policy": want.as_str(),
            }));
            ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(resp)).into_response()
        }
        Ok(Err((status, code))) => error(status, code),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"),
    }
}
pub(super) async fn upload_wallpaper(State(app):State<Arc<App>>,request:Request)->Response {
    let ingress=match local_ingress(&app,request.headers()){Ok(r)=>r,Err(e)=>return e};
    let attachment=match super::attachment::read(request).await{Ok(a)=>a,Err(e)=>return e};
    let Some(file)=attachment.files.get("file") else {return error(StatusCode::BAD_REQUEST,"thieu_file");};
    let (dir,data)=(ingress.store.dir().to_path_buf(),file.data.clone());
    match tokio::task::spawn_blocking(move||crate::wallpaper::save_image(&dir,&data)).await {
        Ok(Ok(name))=>Json(json!({"ok":true,"file":name})).into_response(),
        Ok(Err(code))=>error(if code=="anh_qua_lon_toi_da_3mb"{StatusCode::PAYLOAD_TOO_LARGE}else{StatusCode::BAD_REQUEST},code),
        Err(_)=>error(StatusCode::SERVICE_UNAVAILABLE,"loi_luu_anh"),
    }
}
pub(super) async fn wallpaper_image(State(app):State<Arc<App>>,Path(name):Path<String>,headers:HeaderMap)->Response {
    let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    let Some(path)=crate::wallpaper::image_path(ingress.store.dir(),&name) else {return error(StatusCode::NOT_FOUND,"khong_co_anh");};
    match tokio::fs::read(&path).await {
        Ok(bytes)=>([(axum::http::header::CONTENT_TYPE,crate::wallpaper::mime(&name)),(axum::http::header::CACHE_CONTROL,"private, max-age=31536000, immutable"),
            (axum::http::HeaderName::from_static("x-content-type-options"),"nosniff")],bytes).into_response(),
        Err(_)=>error(StatusCode::NOT_FOUND,"khong_co_anh"),
    }
}
/// Gói ảnh ngoài (nhập từ APK Zalo bằng scripts/nhap_hinh_nen_apk.py): danh sách + phục vụ từng ảnh. Rỗng nếu chưa nhập.
pub(super) async fn wallpaper_pack(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    Json(json!({"ok":true,"files":crate::wallpaper::pack_list(ingress.store.dir(),&app.config.data_dir)})).into_response()
}
pub(super) async fn wallpaper_pack_image(State(app):State<Arc<App>>,Path(name):Path<String>,headers:HeaderMap)->Response {
    let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    let Some(path)=crate::wallpaper::pack_path(ingress.store.dir(),&app.config.data_dir,&name) else {return error(StatusCode::NOT_FOUND,"khong_co_anh");};
    match tokio::fs::read(&path).await {
        Ok(bytes)=>([(axum::http::header::CONTENT_TYPE,crate::wallpaper::mime(&name)),(axum::http::header::CACHE_CONTROL,"private, max-age=86400"),
            (axum::http::HeaderName::from_static("x-content-type-options"),"nosniff")],bytes).into_response(),
        Err(_)=>error(StatusCode::NOT_FOUND,"khong_co_anh"),
    }
}
/// Bộ sưu tập hình nền Telegram (xuất từ Telegram gateway bằng tools/xuat_hinh_nen_tele.py): danh sách + phục vụ từng ảnh.
pub(super) async fn wallpaper_tele(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    Json(json!({"ok":true,"items":crate::wallpaper::tele_list(ingress.store.dir(),&app.config.data_dir)})).into_response()
}
pub(super) async fn wallpaper_tele_image(State(app):State<Arc<App>>,Path(name):Path<String>,headers:HeaderMap)->Response {
    let ingress=match local_ingress(&app,&headers){Ok(r)=>r,Err(e)=>return e};
    let Some(path)=crate::wallpaper::tele_path(ingress.store.dir(),&app.config.data_dir,&name) else {return error(StatusCode::NOT_FOUND,"khong_co_anh");};
    match tokio::fs::read(&path).await {
        Ok(bytes)=>([(axum::http::header::CONTENT_TYPE,crate::wallpaper::mime(&name)),(axum::http::header::CACHE_CONTROL,"private, max-age=86400"),
            (axum::http::HeaderName::from_static("x-content-type-options"),"nosniff")],bytes).into_response(),
        Err(_)=>error(StatusCode::NOT_FOUND,"khong_co_anh"),
    }
}
/// Danh mục chủ đề/hình nền có sẵn của Zalo (chỉ phiên Điện thoại qua socket `cmd=1565`).
pub(super) async fn wallpaper_zalo(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(e) = local_ingress(&app, &headers) {
        return e;
    }
    if app.zalo.mode() != crate::accounts::SessionMode::Mobile {
        return (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "ok": true,
                "supported": false,
                "items": [],
                "cached": false,
                "reason": "chi_ho_tro_dien_thoai"
            })),
        )
            .into_response();
    }
    let params = query(&uri);
    let refresh = params
        .get("refresh")
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    match app.zalo.mobile.fetch_chat_themes_catalog(refresh).await {
        Ok(res) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "ok": true,
                "supported": true,
                "items": res.items,
                "cached": res.cached,
                "expired_secs": res.expired_secs
            })),
        )
            .into_response(),
        Err(crate::mobile::login::MobileError::SessionExpired { .. }) => {
            error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")
        }
        Err(
            crate::mobile::login::MobileError::SafetyGate(msg)
            | crate::mobile::login::MobileError::Transport(msg)
            | crate::mobile::login::MobileError::Timeout(msg),
        ) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "chua_ket_noi_socket_dien_thoai",
                "detail": msg
            })),
        )
            .into_response(),
        Err(crate::mobile::login::MobileError::Server { code, message }) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "khong_tai_duoc_hinh_nen_zalo",
                "code": code,
                "detail": message
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "khong_tai_duoc_hinh_nen_zalo",
                "detail": err.to_string()
            })),
        )
            .into_response(),
    }
}
/// Proxy tải ảnh chủ đề Zalo (chỉ cho phép tên miền ảnh Zalo HTTPS, tối đa 3 MB, chỉ JPEG/PNG/WebP).
pub(super) async fn wallpaper_zalo_image(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let _ingress = match local_ingress(&app, &headers) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let raw_url = query(&uri).get("url").cloned().unwrap_or_default();
    let url = raw_url.trim();
    if url.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_url");
    }
    if !crate::theme_sync::url_ok(url) {
        return error(StatusCode::FORBIDDEN, "dia_chi_anh_chu_de_khong_duoc_phep");
    }
    let bytes = match crate::theme_sync::fetch_image(url).await {
        Ok(b) => b,
        Err(code) => return error(StatusCode::BAD_GATEWAY, code),
    };
    let ctype = match crate::zalo::image_size::format(&bytes) {
        Some("jpg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        _ => return error(StatusCode::BAD_REQUEST, "khong_phai_anh_jpeg_png_webp"),
    };
    (
        [
            (axum::http::header::CONTENT_TYPE, ctype),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
            (
                axum::http::HeaderName::from_static("x-content-type-options"),
                "nosniff",
            ),
        ],
        bytes,
    )
        .into_response()
}
pub(super) async fn prune(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let (ingress,inbox)=match local_store_and_inbox(&app,&headers){Ok(r)=>r,Err(e)=>return e};database(ingress.store.clone(),move|store|{
        let deleted=store.prune(crate::auth::now())?;let settings=store.retention();let (files,freed)=inbox.apply_policy(&settings);let mut usage=store.usage()?;usage["files_bytes"]=json!(inbox.cache_bytes());Ok(json!({"ok":true,"settings":settings,"usage":usage,"report":{"at":crate::auth::now() as u64,"messages_deleted":deleted,"files_deleted":files,"sync_dirs_deleted":0,"freed_bytes":freed}}))
    }).await
}
pub(super) async fn prune_preview(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    let (ingress,inbox)=match local_store_and_inbox(&app,&headers){Ok(r)=>r,Err(e)=>return e};database(ingress.store.clone(),move|store|{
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
    let ingress = match local_ingress(&app, &headers) { Ok(r) => r, Err(e) => return e };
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
    let include_expired = include_expired_param(&params);
    let sync = app.zalo.receive().map(|r| r.phone_sync.status()).unwrap_or_else(|| {
        json!({"stage": "idle", "detail": "Chế độ Điện thoại dùng kho tin cục bộ", "progress": 0, "synced_threads": 0, "added_messages": 0, "updated_at": 0, "busy": false})
    });
    let book = app.zalo.local_contact_book();
    let own = ingress.own_uid().to_owned();
    let is_mobile = app.zalo.mode() == crate::accounts::SessionMode::Mobile;
    let mobile_opt = is_mobile.then(|| app.zalo.mobile.clone());
    let id_map_opt = is_mobile.then(|| app.zalo.mobile.id_map());
    let store = ingress.store.clone();
    database(store, move |store| {
        let policy = store.zalo_ttl_expired_policy();
        let vis = crate::store::ExpiredVisibility {
            include_server_ttl: include_expired && policy == crate::store::ZaloTtlExpiredPolicy::Keep,
            include_ralo_deleted: include_expired,
        };
        let (canonical_thread_id, (mut messages, total, scanned)) = if let Some(map) = id_map_opt.as_ref() {
            if let Some(tid) = thread_id.as_deref() {
                let id_kind = if kind.as_deref() == Some("group") {
                    IdKind::Group
                } else {
                    IdKind::User
                };
                let canonical = map.canonical_id(id_kind, tid);
                let aliases = map.alias_ids(id_kind, tid);
                let res = store.search_history_threads_with_visibility(&q, kind.as_deref(), Some(&aliases), count, offset, vis)?;
                (Some(canonical), res)
            } else {
                let res = store.search_history_with_visibility(&q, kind.as_deref(), None, count, offset, vis)?;
                (None, res)
            }
        } else {
            let res = store.search_history_with_visibility(&q, kind.as_deref(), thread_id.as_deref(), count, offset, vis)?;
            (thread_id.clone(), res)
        };
        if let Some(map) = id_map_opt.as_ref() {
            for m in &mut messages {
                let m_kind = if m["thread_type"].as_str() == Some("group") {
                    IdKind::Group
                } else {
                    IdKind::User
                };
                let m_tid = m["thread_id"].as_str().unwrap_or("").to_owned();
                if !m_tid.is_empty() {
                    let canon = map.canonical_id(m_kind, &m_tid);
                    if canon != m_tid {
                        m["thread_id"] = json!(canon);
                    }
                }
            }
        }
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
            enrich_messages(&book, &own, kind, &mut part, mobile_opt.as_ref(), id_map_opt.as_ref(), None);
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
            "thread_id": canonical_thread_id,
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

fn mobile_cloud_sync_error_response(err: crate::mobile::login::MobileError) -> Response {
    match err {
        crate::mobile::login::MobileError::SessionExpired { code, message } => (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "chua_dang_nhap",
                "code": code,
                "message": "Phiên Điện thoại đã hết hạn, vui lòng đăng nhập lại",
                "detail": &message,
            })),
        )
            .into_response(),
        crate::mobile::login::MobileError::SafetyGate(msg) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "phien_dien_thoai_chua_san_sang",
                "message": &msg,
                "detail": &msg,
            })),
        )
            .into_response(),
        crate::mobile::login::MobileError::Timeout(msg) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({
                "error": "qua_han_tai_cloud",
                "message": "Hết thời gian chờ tải lịch sử Cloud từ máy chủ",
                "detail": &msg,
            })),
        )
            .into_response(),
        crate::mobile::login::MobileError::Server { code, message } => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "loi_may_chu_cloud",
                "code": code,
                "message": format!("Máy chủ Cloud trả lỗi ({code}): {message}"),
                "detail": &message,
            })),
        )
            .into_response(),
        crate::mobile::login::MobileError::Crypto(msg) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "loi_giai_ma_cloud",
                "message": "Không giải mã được dữ liệu lịch sử Cloud từ máy chủ",
                "detail": &msg,
            })),
        )
            .into_response(),
        crate::mobile::login::MobileError::Transport(msg)
        | crate::mobile::login::MobileError::InvalidArgument(msg)
        | crate::mobile::login::MobileError::Storage(msg) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "loi_tai_lich_su_cloud",
                "message": format!("Không tải được lịch sử Cloud từ máy chủ: {msg}"),
                "detail": &msg,
            })),
        )
            .into_response(),
    }
}

async fn mobile_history(app:&App,headers:&HeaderMap,id:String,uri:&Uri,updates:bool)->Response {
    let ingress=match local_ingress(app,headers){Ok(v)=>v,Err(e)=>return e};
    let params=query(uri);
    let sync = params.get("sync").is_some_and(|s| s == "1" || s == "true");
    let kind=match thread_type(&params){Ok(k)=>k,Err(e)=>return e};
    let count=match params.get("count").filter(|s|!s.is_empty()).map_or(Ok(50),|s|s.parse::<usize>()){Ok(n) if (1..=1000).contains(&n)=>n,_=>return error(StatusCode::BAD_REQUEST,"count_khong_hop_le")};
    let offset=match params.get("offset").map_or(Ok(0),|s|s.parse::<usize>()){Ok(n) if n<=1000000=>n,_=>return error(StatusCode::BAD_REQUEST,"offset_khong_hop_le")};
    let after = if updates {
        Some(
            params
                .get("after")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(0.0_f64),
        )
    } else {
        match parse_after_param(&params) {
            Ok(v) => v,
            Err(e) => return e,
        }
    };
    let mark_read=params.get("mark_read").map_or(if updates{true}else{offset==0},|s|s.as_str()!="0"&&s.as_str()!="false");
    let include_expired = include_expired_param(&params);
    let before_gmid_str = params
        .get("before_global_msg_id")
        .or_else(|| params.get("before"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let before_gmid_num = match before_gmid_str.as_deref() {
        Some(raw) => match raw.parse::<i64>() {
            Ok(v) if v > 0_i64 => Some(v),
            _ => return error(StatusCode::BAD_REQUEST, "before_global_msg_id_khong_hop_le"),
        },
        None => None,
    };
    let before_cmi_num = params
        .get("before_client_msg_id")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&v| v >= 0_i64);
    let max_pages = params
        .get("max_pages")
        .or_else(|| params.get("pages"))
        .and_then(|s| s.trim().parse::<usize>().ok())
        .map_or(1_usize, |n| n.clamp(1_usize, 5_usize));

    let book=app.zalo.local_contact_book();
    let own=ingress.own_uid().to_owned();
    let events=ingress.events.clone();
    // Chỉ tài khoản chế độ Điện thoại mới tra tên qua phiên Điện thoại; PC/Web giữ danh bạ PC.
    let mobile=(app.zalo.mode()==crate::accounts::SessionMode::Mobile).then(||app.zalo.mobile.clone());
    let id_map = app.zalo.mobile.id_map();
    let id_kind = if kind == "group" { IdKind::Group } else { IdKind::User };
    let canonical = id_map.canonical_id(id_kind, &id);
    let aliases = id_map.alias_ids(id_kind, &id);
    let mobile_s2m = mobile
        .as_ref()
        .and_then(|m| m.session_snapshot())
        .map(|s| s.send_to_me_id)
        .filter(|&v| v > 0_i64)
        .map(|v| v.to_string());
    let any_s2m = app.zalo.send2me_id_any();
    let any_s2m_canon = (!any_s2m.is_empty()).then(|| id_map.canonical_id(IdKind::User, &any_s2m));
    let default_s2m = crate::mobile::constants::DEFAULT_SEND_TO_ME_ID.to_string();
    let is_cloud_id = |cand: &str| -> bool {
        !cand.is_empty()
            && (book.is_send2me(cand)
                || (!any_s2m.is_empty() && cand == any_s2m)
                || any_s2m_canon.as_deref() == Some(cand)
                || mobile_s2m.as_deref() == Some(cand)
                || cand == default_s2m)
    };
    let is_cloud_thread = kind == "user"
        && (is_cloud_id(&id) || is_cloud_id(&canonical) || aliases.iter().any(|a| is_cloud_id(a)));

    if sync && (updates || !is_cloud_thread) {
        return error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro_dien_thoai");
    }

    let mut cloud_summary: Option<crate::mobile::MobileCloudSyncSummary> = None;
    if !updates && is_cloud_thread {
        let session_active = mobile
            .as_ref()
            .is_some_and(|m| m.session_snapshot().is_some_and(|s| !s.is_expired()));
        let need_resolved_cmi = before_gmid_str.is_some() && before_cmi_num.is_none();
        let need_oldest_cursor = sync && offset > 0_usize && before_gmid_num.is_none();
        let need_local_check = should_check_local_count_for_sync(sync, offset, after.is_none())
            && before_gmid_num.is_none()
            && session_active;
        let (local_count, resolved_cmi, oldest_cursor) =
            if need_local_check || need_resolved_cmi || need_oldest_cursor {
                let store_q = ingress.store.clone();
                let aliases_q = aliases.clone();
                let before_q = before_gmid_str.clone();
                tokio::task::spawn_blocking(move || {
                    let count_db = if need_local_check {
                        store_q.thread_message_count_many("user", &aliases_q).unwrap_or(0_u64)
                    } else {
                        0_u64
                    };
                    let cmi = if need_resolved_cmi {
                        before_q
                            .as_deref()
                            .and_then(|g| store_q.client_msg_id_for_global_many("user", &aliases_q, g).ok().flatten())
                    } else {
                        None
                    };
                    let oldest = if need_oldest_cursor {
                        store_q.oldest_cloud_cursor_many("user", &aliases_q).ok().flatten()
                    } else {
                        None
                    };
                    (count_db, cmi, oldest)
                })
                .await
                .unwrap_or((0_u64, None, None))
            } else {
                (0_u64, None, None)
            };

        let should_sync = sync || (need_local_check && local_count == 0_u64);
        if should_sync {
            let Some(mobile_rt) = mobile.as_ref() else {
                if sync {
                    return error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro_dien_thoai");
                }
                return error(StatusCode::SERVICE_UNAVAILABLE, "phien_dien_thoai_chua_san_sang");
            };
            let (cursor_gmid, cursor_cmi) = if before_gmid_num.is_some() {
                (before_gmid_num, before_cmi_num.or(resolved_cmi))
            } else if sync && offset > 0_usize {
                match oldest_cursor {
                    Some((c, g)) => (Some(g), (c > 0_i64).then_some(c)),
                    None => (None, None),
                }
            } else {
                (None, None)
            };
            let tracking_source = if sync {
                crate::mobile::msg_ops::MY_CLOUD_TRACKING_MANUAL
            } else {
                crate::mobile::msg_ops::MY_CLOUD_TRACKING_AUTO
            };
            match tokio::time::timeout(
                Duration::from_secs(15),
                mobile_rt.sync_my_cloud_history(
                    &ingress,
                    &canonical,
                    cursor_gmid,
                    cursor_cmi,
                    max_pages,
                    tracking_source,
                ),
            )
            .await
            {
                Ok(Ok(summary)) => {
                    cloud_summary = Some(summary);
                }
                Ok(Err(err)) => {
                    if sync {
                        return mobile_cloud_sync_error_response(err);
                    }
                    cloud_summary = Some(crate::mobile::MobileCloudSyncSummary {
                        has_more: true,
                        error: Some(err.to_string()),
                        ..Default::default()
                    });
                }
                Err(_) => {
                    if sync {
                        return mobile_cloud_sync_error_response(
                            crate::mobile::login::MobileError::Timeout("timeout".into()),
                        );
                    }
                    cloud_summary = Some(crate::mobile::MobileCloudSyncSummary {
                        has_more: true,
                        error: Some("Hết thời gian chờ tải lịch sử Cloud từ máy chủ".into()),
                        ..Default::default()
                    });
                }
            }
        }
    }

    let before_anchor = before_gmid_str.clone();
    database(ingress.store.clone(),move |store|{
        let policy = store.zalo_ttl_expired_policy();
        if policy == crate::store::ZaloTtlExpiredPolicy::Delete {
            let _ = store.purge_expired_zalo_ttl_in_threads_if_enabled(&kind, &aliases, crate::auth::now());
        }
        let vis = crate::store::ExpiredVisibility {
            include_server_ttl: include_expired && policy == crate::store::ZaloTtlExpiredPolicy::Keep,
            include_ralo_deleted: include_expired,
        };
        let allow_expired = vis.include_server_ttl;
        let effective_offset = if !updates && offset == 0_usize {
            if let Some(ref anchor) = before_anchor {
                store
                    .history_offset_after_global_many(&kind, &aliases, anchor, allow_expired)?
                    .unwrap_or(0_usize)
            } else {
                offset
            }
        } else {
            offset
        };
        let (mut messages,more)=store.history_many_with_visibility(&kind,&aliases,if updates{1000}else{count},effective_offset,after,vis)?;
        if (!updates || !messages.is_empty()) && !is_cloud_thread && mark_read {
            mark_read_many_and_publish(store,&events,&own,&kind,&canonical,&aliases)?;
        }
        for m in &mut messages {
            m["thread_id"] = json!(canonical);
        }
        enrich_messages(&book,&own,&kind,&mut messages,mobile.as_ref(),Some(&id_map),Some(events.clone()));
        let mut out = json!({
            "returned":messages.len(),
            "has_new":!messages.is_empty(),
            "messages":messages,
            "has_more":more,
            "thread_id":canonical,
            "type":kind,
            "source":"db",
            "requested":count,
            "next_offset":if !updates && more { Some(effective_offset + count) } else { None },
            "server_time":crate::auth::now(),
        });
        if let Some(summary) = cloud_summary {
            out["cloud_synced"] = json!(summary.added);
            out["synced_count"] = json!(summary.added);
            out["cloud_has_more"] = json!(summary.has_more);
            if let Some(last_id) = summary.last_msg_id {
                out["cloud_last_msg_id"] = json!(last_id);
            }
            if let Some(last_cid) = summary.last_cli_msg_id {
                out["cloud_last_client_msg_id"] = json!(last_cid);
            }
            if let Some(err) = summary.error {
                out["cloud_error"] = json!(err);
            }
        }
        Ok(out)
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finalize_contacts_response_uses_placeholder_oa_for_synthetic_rows() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        let ingress = crate::ingress::Ingress::new(store.clone(), hub, hooks, "own-1".into());
        let book = crate::zalo::contacts::ContactBook::default();

        store
            .record(
                "user",
                "376669503",
                &json!({
                    "id": "oa-msg-1",
                    "sender_id": "376669503",
                    "kind": "link_list",
                    "text": "Bản tin sáng",
                    "time": 100.0,
                    "is_self": false,
                    "raw": { "msgType": "chat.list.action" },
                }),
            )
            .unwrap();
        let threads = store.threads().unwrap();
        let oa_thread = threads
            .iter()
            .find(|t| t["thread_id"] == "376669503")
            .unwrap();
        assert_eq!(oa_thread["is_oa"], true);

        book.remember_meta("376669504", crate::zalo::contacts::ContactMeta::oa());

        let resp = finalize_contacts_response(
            json!({"friends": {"rows": []}, "groups": {"rows": []}}),
            &ingress,
            &book,
            String::new(),
            None,
        )
        .await;
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        let rows = parsed["friends"]["rows"].as_array().unwrap();

        for id in ["376669503", "376669504"] {
            let row = rows.iter().find(|r| r["id"] == id).unwrap();
            assert_eq!(row["name"], crate::zalo::contacts::PLACEHOLDER_OA);
            assert_ne!(row["name"], "Official Account");
            assert_eq!(row["is_oa"], true);
        }
    }

    #[tokio::test]
    async fn enrich_messages_resolves_mobile_group_add_admin_actor_without_inferring_from_ecard() {
        let root = crate::test_support::Fixture::new();
        let id_map = Arc::new(IdMapStore::open(&root.0));
        id_map
            .upsert_manual(IdKind::User, "7000000000000000699", "699000111", None, 1.0)
            .unwrap();
        id_map
            .upsert_manual(IdKind::User, "7000000000000000999", "699000999", None, 1.0)
            .unwrap();

        let book = crate::zalo::contacts::ContactBook::default();
        book.set_id_map(Arc::clone(&id_map));
        book.set_own_mobile_uid("699000999");
        book.update_contacts(&json!({
            "friends": {
                "rows": [{ "id": "7000000000000000699", "name": "Trần Minh" }]
            },
            "groups": { "rows": [] }
        }));

        let ecard_raw = json!({
            "msgId": "88002",
            "uidFrom": "0",
            "idTo": "3133000000000001234",
            "ts": 1_734_194_000_100_i64,
            "msgType": "chat.ecard",
            "content": {
                "actions": [{ "actionId": "action.group.open.admintool", "name": "Quản lý nhóm" }],
                "desc": "Là phó nhóm, bạn có quyền quản lý thành viên trong mục Quản lý nhóm"
            }
        });
        let mut messages = vec![
            json!({
                "id": "88001",
                "kind": "system",
                "thread_type": "group",
                "thread_id": "3133000000000001234",
                "sender_id": "699000111",
                "sender_name": "",
                "text": "Đã bổ nhiệm phó nhóm",
                "time": 1_734_194_000.0,
                "is_self": false,
                "system_event": {
                    "icon": "key",
                    "actor_id": "699000111",
                    "target_ids": [],
                    "highlights": []
                },
                "raw": {
                    "msgId": "88001",
                    "uidFrom": "699000111",
                    "idTo": "3133000000000001234",
                    "ts": 1_734_194_000_000_i64,
                    "msgType": "group.add.admin",
                    "content": {},
                    "dName": ""
                }
            }),
            json!({
                "id": "88002",
                "kind": "ecard",
                "thread_type": "group",
                "thread_id": "3133000000000001234",
                "sender_id": "0",
                "sender_name": "",
                "text": "",
                "time": 1_734_194_000.0,
                "is_self": false,
                "raw": ecard_raw.clone()
            }),
            json!({
                "id": "88003",
                "kind": "system",
                "thread_type": "group",
                "thread_id": "3133000000000001234",
                "sender_id": "699000111",
                "sender_name": "",
                "text": "Đã bổ nhiệm phó nhóm",
                "time": 1_734_194_001.0,
                "is_self": false,
                "system_event": {
                    "icon": "key",
                    "actor_id": "699000111",
                    "target_ids": [],
                    "highlights": []
                },
                "raw": {
                    "msgId": "88003",
                    "uidFrom": "699000111",
                    "idTo": "3133000000000001234",
                    "ts": 1_734_194_001_000_i64,
                    "msgType": "group.add.admin",
                    "content": { "updateMems": [{ "id": "699000999" }] },
                    "dName": ""
                }
            }),
        ];

        enrich_messages(
            &book,
            "7000000000000000999",
            "group",
            &mut messages,
            None,
            Some(&id_map),
            None,
        );

        let m1 = &messages[0];
        assert_eq!(m1["text"], "Trần Minh đã bổ nhiệm phó nhóm");
        assert_eq!(m1["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(m1["system_event"]["target_ids"], json!([]));
        assert_eq!(
            m1["system_event"]["highlights"],
            json!([{ "text": "Trần Minh", "uid": "7000000000000000699", "bold": true }])
        );
        assert_eq!(m1["sender_id"], "7000000000000000699");
        assert_eq!(m1["sender_name"], "");
        assert_eq!(m1["raw"]["uidFrom"], "7000000000000000699");

        let m2 = &messages[1];
        assert_eq!(m2["kind"], "ecard");
        assert_eq!(m2["text"], "");
        assert!(m2["system_event"].is_null());
        assert_eq!(m2["raw"], ecard_raw);

        let m3 = &messages[2];
        assert_eq!(m3["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(
            m3["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );
    }

    #[tokio::test]
    async fn finalize_contacts_response_uses_unnamed_group_name_instead_of_member_names() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        let ingress = crate::ingress::Ingress::new(store, hub, hooks, "own-1".into());
        let book = crate::zalo::contacts::ContactBook::default();
        let id_map = Arc::new(IdMapStore::open(&root.0));

        let resp = finalize_contacts_response(
            json!({
                "friends": { "rows": [] },
                "groups": {
                    "rows": [{
                        "id": "90001",
                        "name": "",
                        "top_members": [{ "id": "2001", "name": "Nguyễn Thử" }]
                    }]
                }
            }),
            &ingress,
            &book,
            String::new(),
            Some(&id_map),
        )
        .await;
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        let rows = parsed["groups"]["rows"].as_array().unwrap();
        assert_eq!(rows[0]["name"], crate::zalo::contacts::UNNAMED_GROUP_NAME);
        assert_ne!(rows[0]["name"], "Nguyễn Thử");
    }

    #[test]
    fn should_check_local_count_only_when_after_absent_and_sync_depends_on_it() {
        assert!(should_check_local_count_for_sync(false, 0_usize, true));
        assert!(!should_check_local_count_for_sync(false, 0_usize, false));
        assert!(!should_check_local_count_for_sync(false, 50_usize, true));
        assert!(!should_check_local_count_for_sync(true, 0_usize, true));
        assert!(!should_check_local_count_for_sync(true, 50_usize, false));
    }
}
