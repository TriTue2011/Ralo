use std::sync::Arc;
use axum::{Json,extract::{State,Path,Request},http::StatusCode,response::{IntoResponse,Response}};
use serde_json::{Value,json};
use super::{App,error,send::{self,bad,text}};
use crate::{receive::Receive,zalo::chat::{CHAT,GROUP,FILES,new_client_id}};
#[path = "svc_wire.rs"]
mod wire;
#[path = "svc_builders.rs"]
mod builders;
#[path = "svc_zca.rs"]
mod zca;
#[path = "svc_native.rs"]
mod native;
#[path = "svc_multistep.rs"]
mod multistep;
#[path = "svc_upload.rs"]
mod upload;
#[path = "svc_mobile.rs"]
mod mobile;
#[path = "svc_mobile_id.rs"]
pub(super) mod mobile_id;
#[path = "svc_mobile_extra.rs"]
mod mobile_extra;
#[path = "svc_mobile_common.rs"]
pub(super) mod mobile_common;
#[path = "svc_mobile_groups.rs"]
mod mobile_groups;
#[path = "svc_mobile_conv.rs"]
mod mobile_conv;
#[path = "svc_mobile_board.rs"]
pub(super) mod mobile_board;
#[path = "svc_mobile_msg.rs"]
mod mobile_msg;
#[path = "svc_mobile_sticker.rs"]
pub(super) mod mobile_sticker;
#[path = "svc_mobile_call.rs"]
mod mobile_call;

pub(super) const IMPLEMENTED:&[&str]=&["add_reaction","undo_message","delete_message","forward_message","mark_seen","send_typing_event","quote_message","parse_link","get_auto_delete_chat"];

#[allow(dead_code)]
pub(super) fn has_mobile_handler(action: &str) -> bool {
    mobile::ACTIONS.contains(&action)
        || mobile_call::ACTIONS.contains(&action)
        || mobile_extra::ACTIONS.contains(&action)
        || mobile_groups::ACTIONS.contains(&action)
        || mobile_conv::ACTIONS.contains(&action)
        || mobile_board::ACTIONS.contains(&action)
        || mobile_msg::ACTIONS.contains(&action)
        || mobile_sticker::ACTIONS.contains(&action)
        || matches!(
            action,
            "mark_seen"
                | "send_seen_event"
                | "send_typing_event"
                | "undo_message"
                | "undo"
                | "delete_message"
                | "add_reaction"
                | "send_sticker"
                | "send_location"
                | "get_group_info"
                | "get_own_id"
                | "get_user_info"
                | "get_my_profile"
        )
}
/// B8: phan loai handler theo dung thu tu nhanh trong `dispatch`
/// (manual -> upload -> wire -> zca -> multistep -> legacy -> native ->
/// mobile_only -> chua_trien_khai). Moi action chi thuoc mot loai; unverified = zca hoac
/// multistep (dispatch danh dau `unverified: true` cho hai loai nay).
pub(super) fn handler_summary() -> Value {
    let mut counts = serde_json::Map::new();
    for kind in ["manual", "upload", "wire", "zca", "multistep", "legacy", "native", "mobile_only", "chua_trien_khai"] {
        counts.insert(kind.to_owned(), json!(0));
    }
    let mut unverified: Vec<String> = Vec::new();
    for (action, entry) in wire::ENTRIES.iter() {
        let kind = if entry.manual.is_some() {
            "manual"
        } else if entry.upload == Some(true) {
            "upload"
        } else if entry.wire.is_some() {
            "wire"
        } else if entry.zca.is_some() {
            "zca"
        } else if entry.multistep {
            "multistep"
        } else if entry.legacy == Some(true) {
            "legacy"
        } else if entry.native {
            "native"
        } else if entry.mobile_only {
            "mobile_only"
        } else {
            "chua_trien_khai"
        };
        counts[kind] = json!(counts[kind].as_u64().unwrap_or(0) + 1);
        if entry.zca.is_some() || entry.multistep {
            unverified.push(action.clone());
        }
    }
    json!({"total": wire::ENTRIES.len(), "handler": counts, "unverified": unverified, "unverified_count": unverified.len()})
}

fn id(body:&Value,key:&str)->Result<String,Response>{
    if !matches!(body.get(key), Some(Value::String(_)|Value::Number(_))) { return Err(bad(&format!("{key} phai la chuoi hoac so"))); }
    let value=crate::zalo::cursor::text(&body[key]);if value.trim().is_empty(){return Err(bad(&format!("thieu {key}")));}Ok(value.trim().into())
}
fn number(body:&Value,key:&str,default:u64)->Result<u64,Response>{
    body.get(key).filter(|v|!v.is_null()&&*v!="").map_or(Ok(default),|v|crate::zalo::chat::integer(v).ok_or_else(||bad(&format!("{key} phai la so nguyen khong am"))))
}
fn ids(value:&Value)->Result<Vec<String>,Response>{
    if value.is_null(){return Ok(Vec::new());}
    let out=if let Some(s)=value.as_str(){s.split(',').map(str::trim).filter(|s|!s.is_empty()).map(str::to_owned).collect::<Vec<_>>()}
    else if let Some(items)=value.as_array(){let mut out=Vec::new();for item in items{let id=crate::zalo::cursor::text(item);if id.is_empty(){return Err(bad("danh sach ID khong hop le"));}out.push(id);}out}
    else{return Err(bad("danh sach ID khong hop le"));};
    if out.len()>200{return Err(bad("qua_nhieu_id"));}Ok(out)
}
fn reaction(body:&Value)->Result<(i64,String),Response>{
    let icon=text(body,"icon")?.trim();
    let mapped=if icon=="none"{
        (-1_i64,"")
    }else if let Some(&(_,r_type,r_icon))=crate::zalo::rich_text::REACTION_ICONS.iter().find(|&&(k,_,_)|k==icon){
        (r_type,r_icon)
    }else{
        let value=body["r_type"].as_i64().or_else(||body["r_type"].as_str()?.trim().parse::<i64>().ok()).ok_or_else(||bad("r_type phai la so"))?;
        let icon=if value==-1{text(body,"r_icon")?.trim().to_owned()}else{id(body,"r_icon")?};
        return Ok((value,icon));
    };Ok((mapped.0,mapped.1.into()))
}
pub(super) async fn dispatch(State(app):State<Arc<App>>,Path(action):Path<String>,request:Request)->Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        let request = match mobile_id::translate_request(&app, &action, request).await {
            Ok(req) => req,
            Err(resp) => return resp,
        };
        // Mục Cá nhân (svc_mobile.rs), Gọi (svc_mobile_call.rs), nhóm mở rộng (svc_mobile_extra.rs) và 5 miền Đợt 4 xử lý danh sách riêng; còn lại là nhắn tin/hội thoại cơ bản.
        if mobile::ACTIONS.contains(&action.as_str()) {
            return mobile::dispatch(&app, &action, request).await;
        }
        if mobile_call::ACTIONS.contains(&action.as_str()) {
            return mobile_call::dispatch(&app, &action, request).await;
        }
        if mobile_extra::ACTIONS.contains(&action.as_str())
            || super::account_mode::mobile_not_applicable_reason(&action).is_some()
            || super::account_mode::mobile_sync_flow_reason(&action).is_some()
        {
            return mobile_extra::dispatch(&app, &action, request).await;
        }
        if mobile_groups::ACTIONS.contains(&action.as_str()) {
            return mobile_groups::dispatch(&app, &action, request).await;
        }
        if mobile_conv::ACTIONS.contains(&action.as_str()) {
            if matches!(
                action.as_str(),
                "get_hidden_conversations"
                    | "set_hidden_conversations"
                    | "update_hidden_convers_pin"
                    | "reset_hidden_convers_pin"
            ) {
                return dispatch_mobile_hidden_conv(&app, &action, request).await;
            }
            return mobile_conv::dispatch(&app, &action, request).await;
        }
        if mobile_board::ACTIONS.contains(&action.as_str()) {
            return mobile_board::dispatch(&app, &action, request).await;
        }
        if mobile_msg::ACTIONS.contains(&action.as_str()) {
            return mobile_msg::dispatch(&app, &action, request).await;
        }
        if mobile_sticker::ACTIONS.contains(&action.as_str()) {
            return mobile_sticker::dispatch(&app, &action, request).await;
        }
        return mobile_dispatch(&app, &action, request).await;
    }
    if !super::authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if action.is_empty() || !action.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !include_str!("svc_actions.txt").split_whitespace().any(|a|a==action) {
        return error(StatusCode::NOT_FOUND,"action_khong_hop_le");
    }
    if let Err(e) = super::account_mode::require(app.zalo.mode(), &action) {
        return e;
    }
    let receive=match send::receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let Some(entry) = wire::ENTRIES.get(&action) else {
        return error(StatusCode::NOT_IMPLEMENTED,"chua_trien_khai");
    };
    if let Some(reason) = &entry.manual {
        return unavailable(entry.python_name.as_deref().unwrap_or(&action), "manual", reason);
    }
    if entry.upload == Some(true) {
        return match upload::run(&receive, &action, request).await {
            Ok(data) => {
                let mut response = json!({"ok": true, "action": action, "data": data});
                if entry.python_name.is_some() {
                    response["source"] = json!("zca");
                    response["unverified"] = json!(true);
                }
                Json(response).into_response()
            }
            Err(e) => e,
        };
    }
    let mut body=match send::body(request).await{Ok(v)=>v,Err(e)=>return e};
    let mut auto_delete_ttl_ms: Option<u64> = None;
    if action=="update_auto_delete_chat" {
        let has_ttl=body.get("ttl").is_some_and(|v|!v.is_null()&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
        let has_ngay=body.get("ngay").is_some_and(|v|!v.is_null()&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
        if has_ttl && has_ngay {
            return bad("Chỉ chọn ttl hoặc ngay");
        }
        if has_ngay {
            let days=match number(&body,"ngay",0){Ok(d)=>d,Err(e)=>return e};
            let Some(ms)=days.checked_mul(86_400_000)else{return bad("Tự xoá hội thoại chỉ hỗ trợ 0/1/7/14/30 ngày");};
            body["ttl"]=json!(ms);
        }
        let n=match number(&body,"ttl",0){Ok(n)=>n,Err(e)=>return e};
        if ![0,86_400_000,604_800_000,1_209_600_000,2_592_000_000].contains(&n){return bad("Tự xoá hội thoại chỉ hỗ trợ 0/1/7/14/30 ngày");}
        auto_delete_ttl_ms = Some(n);
    }
    let (ralo_seconds, ralo_mode) = if matches!(action.as_str(), "send_sticker" | "quote_message") {
        match send::parse_ralo_auto_delete(&body) {
            Ok(v) => v,
            Err(e) => return e,
        }
    } else {
        (0_u64, "auto".to_owned())
    };
    let mut had_explicit_ttl=false;
    let mut pc_effective_ttl: Option<(send::EffectiveTtl, bool)> = None;
    if action=="send_sticker" {
        let (explicit,explicit_given)=match send::explicit_ttl_given(&body){Ok(v)=>v,Err(e)=>return e};
        had_explicit_ttl=explicit>0;
        let wire_ttl = if let Some(spec)=&entry.wire
            && let Ok((thread, group_flag))=service_thread(&action,&entry.thread,&body,spec.uses_thread())
        {
            let (wire_ttl, eff) = send::resolve_pc_send_ttl(&receive, group_flag, &thread, (explicit, explicit_given)).await;
            pc_effective_ttl = Some((eff, group_flag));
            wire_ttl
        } else {
            let eff = send::effective_server_ttl(false, false, (explicit, explicit_given), 0_u64);
            pc_effective_ttl = Some((eff, false));
            if explicit_given || explicit > 0_u64 { explicit } else { 0_u64 }
        };
        body["ttl"]=json!(wire_ttl);
    }
    let mut sent_cid: Option<u64> = None;
    let mut sent_target: Option<(&'static str, String)> = None;
    let result = if let Some(spec) = &entry.wire {
        let (thread, group) = match service_thread(&action, &entry.thread, &body, spec.uses_thread()) {
            Ok(context) => context,
            Err(response) => return response,
        };
        sent_target = Some((if group { "group" } else { "user" }, thread.clone()));
        match wire::run_with_client_id(&receive.chat, &action, spec, &body, &thread, group).await {
            Ok((data, cid)) => {
                sent_cid = cid;
                Ok(data)
            }
            Err(e) => Err(e),
        }
    } else if let Some(spec) = &entry.zca {
        zca::run(&receive.chat, entry.python_name.as_deref().unwrap_or(&action), spec, &body).await
    } else if entry.multistep {
        multistep::run(&receive, &action, &body).await
    } else if entry.legacy == Some(true) {
        if action == "quote_message"
            && let Ok(kind_str) = send::kind(&body)
            && let Ok(thread_str) = id(&body, "thread_id")
        {
            sent_target = Some((if kind_str == "group" { "group" } else { "user" }, thread_str));
        }
        match execute(&receive, &action, &body).await {
            Ok((data, cid, eff)) => {
                sent_cid = cid;
                if pc_effective_ttl.is_none() {
                    pc_effective_ttl = eff;
                }
                Ok(data)
            }
            Err(e) => Err(e),
        }
    } else if entry.native {
        native::dispatch(&receive, &action, &body).await
    } else {
        return error(StatusCode::NOT_IMPLEMENTED,"chua_trien_khai");
    };
    let result = match result {
        Err(resp) if had_explicit_ttl && resp.status() == StatusCode::BAD_GATEWAY => {
            let bytes = axum::body::to_bytes(resp.into_body(), 65_536).await.unwrap_or_default();
            let msg = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_owned))
                .unwrap_or_default();
            Err(if msg.is_empty() {
                error(StatusCode::BAD_GATEWAY, "Máy chủ từ chối thời lượng tự xoá hoặc yêu cầu gửi tin")
            } else {
                error(StatusCode::BAD_GATEWAY, &format!("Máy chủ từ chối thời lượng tự xoá hoặc yêu cầu gửi tin: {msg}"))
            })
        }
        other => other,
    };
    if action=="update_auto_delete_chat" && result.is_ok(){
        receive.chat.invalidate_ttl().await;
        if let Some(ttl_ms) = auto_delete_ttl_ms
            && let Ok((thread, group)) = service_thread(&action, &entry.thread, &body, true)
        {
            let kind = if group { "group" } else { "user" };
            let store = receive.ingress.store.clone();
            let t = thread.clone();
            let now = crate::auth::now();
            if let Ok(Ok(true)) = tokio::task::spawn_blocking(move || {
                store.set_conversation_ttl(kind, &t, ttl_ms as i64, now)
            })
            .await
            {
                receive.ingress.events.publish_for(
                    &receive.chat.own(),
                    json!({
                        "type": "auto_delete_ttl",
                        "thread_type": kind,
                        "thread_id": thread,
                        "ttl": ttl_ms,
                        "at": crate::auth::now(),
                    }),
                );
            }
            crate::auto_delete::record_auto_delete_notice(&receive.ingress, &receive.chat.own(), kind, &thread, ttl_ms, if ttl_ms == 0 { "off" } else { "on" }, "zalo", None).await;
        }
    }
    match result {Ok(mut data)=>{
        if matches!(action.as_str(), "leave_group" | "disperse_group")
            && let Ok(tid) = id(&body, "thread_id")
        {
            let store = receive.ingress.store.clone();
            let g = tid.clone();
            let _ = tokio::task::spawn_blocking(move || store.mark_group_left(&g)).await;
            receive.contacts.book().remove_group(&tid);
            receive.ingress.events.publish_for(&receive.chat.own(), json!({"type":"thread_removed","thread_type":"group","thread_id":tid,"reason":action,"at":crate::auth::now()}));
        }
        if action == "change_group_name"
            && let Ok(tid) = id(&body, "thread_id")
            && let Ok(name) = send::text(&body, "name")
            && !name.trim().is_empty()
        {
            receive.contacts.book().add_group(&tid, name.trim());
        }
        if action == "get_my_profile" {
            remember_account_profile(&app, &receive, &data);
        }
        if matches!(
            action.as_str(),
            "get_hidden_conversations"
                | "set_hidden_conversations"
                | "update_hidden_convers_pin"
                | "reset_hidden_convers_pin"
        ) {
            super::pin_hidden_api::sync_from_svc_action(&app, &action, &body, &mut data);
        }
        let mut response=json!({"ok":true,"action":action,"data":data});
        if entry.zca.is_some() || entry.multistep {
            response["source"]=json!("zca");
            response["unverified"]=json!(true);
        }
        let (quote_text, quote_mentions) = if action == "quote_message" {
            let qt = crate::zalo::cursor::text(&body["text"]).trim().to_owned();
            let qm = crate::zalo::chat::mentions(&qt, &body["mentions"]).unwrap_or_default();
            (qt, qm)
        } else {
            (String::new(), Vec::new())
        };
        if (ralo_seconds > 0 || (action == "quote_message" && !quote_mentions.is_empty()))
            && matches!(action.as_str(), "send_sticker" | "quote_message")
        {
            let (kind_str, thread_id) = match sent_target {
                Some((k, t)) => (k, t),
                None => {
                    let k = match send::kind(&body) {
                        Ok("group") => "group",
                        _ => "user",
                    };
                    let t = id(&body, "thread_id").unwrap_or_default();
                    (k, t)
                }
            };
            let mid = crate::store::first(&response["data"], &["msgId", "msgID", "messageId", "globalMsgId"]);
            let cid_from_data = crate::store::first(&response["data"], &["cliMsgId", "cliMsgID", "clientId"]);
            let cid_str = if !cid_from_data.is_empty() {
                cid_from_data
            } else {
                sent_cid.map(|c| c.to_string()).unwrap_or_default()
            };
            let own = receive.chat.own();
            let ts_val = sent_cid.unwrap_or_else(|| (crate::auth::now() * 1000.0) as u64);
            let mut local_msg = json!({
                "id": mid,
                "client_id": cid_str,
                "sender_id": own,
                "sender_name": "Tôi",
                "text": quote_text,
                "time": crate::auth::now() as u64,
                "kind": if action == "send_sticker" { "sticker" } else { "text" },
                "direction": "out",
                "is_self": true,
                "raw": {
                    "msgId": mid,
                    "cliMsgId": cid_str,
                    "uidFrom": own,
                    "ts": ts_val,
                    "msgType": if action == "send_sticker" { "chat.sticker" } else { "webchat" },
                }
            });
            if kind_str == "group" && !quote_mentions.is_empty() {
                local_msg["mentions"] = json!(quote_mentions);
                local_msg["raw"]["mentions"] = json!(quote_mentions);
            }
            if ralo_seconds > 0 {
                let _ = send::attach_ralo_auto_delete_msg(
                    &app.zalo.deletion,
                    kind_str,
                    &thread_id,
                    local_msg,
                    &mut response,
                    ralo_seconds,
                    &ralo_mode,
                )
                .await;
                if let Some((eff, is_group)) = pc_effective_ttl {
                    send::attach_effective_ttl_fields(&mut response, eff, is_group);
                }
                return send::send_json_response(response);
            } else if kind_str == "group" && !thread_id.is_empty() && !mid.is_empty() {
                let store = receive.ingress.store.clone();
                let k = kind_str.to_owned();
                let t = thread_id.clone();
                let m = local_msg.clone();
                let _ = tokio::task::spawn_blocking(move || store.record(&k, &t, &m)).await;
            }
        }
        if let Some((eff, is_group)) = pc_effective_ttl {
            send::attach_effective_ttl_fields(&mut response, eff, is_group);
        }
        Json(response).into_response()
    },Err(e)=>e}
}

async fn dispatch_mobile_hidden_conv(app: &App, action: &str, request: Request) -> Response {
    let (parts, body_stream) = request.into_parts();
    let raw = match super::read_body(body_stream, super::MAX_JSON).await {
        Ok(b) => b,
        Err(e) => return e.response("json_qua_lon"),
    };
    let req_body = serde_json::from_slice::<Value>(&raw).unwrap_or(Value::Null);
    let rebuilt = Request::from_parts(parts, axum::body::Body::from(raw));
    let resp = mobile_conv::dispatch(app, action, rebuilt).await;
    if resp.status().is_success() {
        let (mut resp_parts, resp_body) = resp.into_parts();
        let resp_bytes = axum::body::to_bytes(resp_body, 1024 * 1024)
            .await
            .unwrap_or_default();
        if let Ok(mut json_resp) = serde_json::from_slice::<Value>(&resp_bytes) {
            if let Some(data) = json_resp.get_mut("data") {
                super::pin_hidden_api::sync_from_svc_action(app, action, &req_body, data);
            }
            if let Ok(new_bytes) = serde_json::to_vec(&json_resp) {
                resp_parts.headers.remove(axum::http::header::CONTENT_LENGTH);
                return Response::from_parts(resp_parts, axum::body::Body::from(new_bytes));
            }
        }
        return Response::from_parts(resp_parts, axum::body::Body::from(resp_bytes));
    }
    resp
}

// Dùng chung cho tải danh sách tài khoản và thao tác xem hồ sơ.
pub(super) async fn load_account_profile(app: &App, receive: &Receive) {
    let Some(spec) = wire::ENTRIES.get("get_my_profile").and_then(|e| e.wire.as_ref()) else { return; };
    if let Ok(Ok(data)) = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        wire::run(&receive.chat, "get_my_profile", spec, &json!({}), "", false),
    ).await {
        remember_account_profile(app, receive, &data);
    }
}

pub(super) fn remember_account_profile_for_uid(app: &App, uid: &str, data: &Value) {
    let profile_obj = if data.get("profile").is_some_and(Value::is_object) {
        &data["profile"]
    } else {
        data
    };
    let name = ["displayName", "dName", "zaloName", "name"]
        .iter()
        .filter_map(|k| profile_obj.get(*k).or_else(|| data.get(*k)).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let avatar = ["avatar", "avt", "fullAvt"]
        .iter()
        .filter_map(|k| profile_obj.get(*k).or_else(|| data.get(*k)).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("");
    if !uid.is_empty() && (!name.is_empty() || !avatar.is_empty()) {
        let _ = app.accounts.lock().unwrap().metadata.set_profile(uid, name, avatar);
    }
}

fn remember_account_profile(app: &App, receive: &Receive, data: &Value) {
    let uid = receive.chat.own();
    remember_account_profile_for_uid(app, &uid, data);
}

fn unavailable(action: &str, status: &str, reason: &str) -> Response {
    (StatusCode::CONFLICT, Json(json!({"error":reason,"service":action,"status":status}))).into_response()
}

fn service_thread(action: &str, restriction: &str, input: &Value, needs_thread: bool) -> Result<(String, bool), Response> {
    if restriction == "none" { return Ok((String::new(), false)); }
    if !needs_thread {
        let has_type = input.get("type").is_some_and(|v| !v.is_null() && *v != "");
        if has_type {
            let kind = send::kind(input)?;
            if restriction != "both" && restriction != kind {
                let reason = if restriction == "group" { "Thao tác này chỉ áp dụng cho nhóm." }
                    else { "Thao tác này chỉ áp dụng cho hội thoại 1-1." };
                return Err(unavailable(action, "unsupported", reason));
            }
        }
        return Ok((String::new(), restriction == "group"));
    }
    let thread = id(input, "thread_id")?;
    let kind = send::kind(input)?;
    if restriction != "both" && restriction != kind {
        let reason = if restriction == "group" { "Thao tác này chỉ áp dụng cho nhóm." }
            else { "Thao tác này chỉ áp dụng cho hội thoại 1-1." };
        return Err(unavailable(action, "unsupported", reason));
    }
    Ok((thread, kind == "group"))
}

fn client_msg_type(msg_type: &str) -> u64 {
    match msg_type {
        "webchat" => 1,
        "chat.voice" => 31,
        "chat.photo" => 32,
        "chat.sticker" => 36,
        "chat.doodle" => 37,
        "chat.recommended" | "chat.link" => 38,
        "chat.location.new" => 43,
        "chat.video.msg" => 44,
        "share.file" => 46,
        "chat.gif" => 49,
        _ => 1,
    }
}

fn prepare_qmsg(msg_type: &str, content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    if msg_type == "chat.todo" {
        return content
            .get("params")
            .and_then(Value::as_str)
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|parsed| parsed.pointer("/item/content").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
    }
    String::new()
}

fn prepare_qmsg_attach(msg_type: &str, content: &Value, property_ext: Option<&Value>) -> Option<Value> {
    if content.is_string() {
        return property_ext.filter(|v| v.is_object()).cloned();
    }
    if msg_type == "chat.todo" {
        return Some(json!({
            "properties": {
                "color": 0,
                "size": 0,
                "type": 0,
                "subType": 0,
                "ext": r#"{"shouldParseLinkOrContact":0}"#
            }
        }));
    }
    let obj = content.as_object()?;
    let mut out = obj.clone();
    if let Some(thumb) = obj.get("thumb").filter(|v| !v.is_null()) {
        out.insert("thumbUrl".into(), thumb.clone());
    }
    if let Some(href) = obj.get("href").filter(|v| !v.is_null()) {
        out.insert("oriUrl".into(), href.clone());
        out.insert("normalUrl".into(), href.clone());
    }
    Some(Value::Object(out))
}

async fn execute(receive:&Arc<Receive>,action:&str,input:&Value)->Result<(Value, Option<u64>, Option<(send::EffectiveTtl, bool)>),Response>{
    let chat=&receive.chat;let kind=send::kind(input)?;
    if action=="forward_message"{
        let dests=ids(&input["dest_thread_ids"])?;if dests.is_empty(){return Err(bad("thieu dest_thread_ids"));}
        let message=id(input,"message")?;let (ttl,had_explicit_ttl)=send::explicit_ttl(input)?;let client_id=new_client_id().to_string();
        let is_group = kind == "group";
        let mut first_ignored: Option<send::EffectiveTtl> = None;
        let mut last_eff: Option<send::EffectiveTtl> = None;
        for d in &dests {
            let conv_ttl = chat.conversation_ttl(d).await;
            let eff = send::effective_server_ttl(false, is_group, (ttl, had_explicit_ttl), conv_ttl);
            if first_ignored.is_none() && eff.ignored_request_ms.is_some() {
                first_ignored = Some(eff);
            }
            last_eff = Some(eff);
        }
        let summary_eff = first_ignored.or(last_eff).map(|eff| (eff, is_group));
        let mut info=json!({"message":message});let mut decor=Value::Null;
        if let Some(reference)=input.get("reference").filter(|v|!v.is_null()){
            if !reference.is_object(){return Err(bad("reference phai la object"));}
            info["reference"]=json!(json!({"type":3,"data":reference.to_string()}).to_string());
            let leg=json!({"st":1,"ts":reference["ts"],"id":reference["id"]});decor=json!({"fw":{"pmsg":leg,"rmsg":leg,"fwLvl":reference["fwLvl"]}});
        }
        let mut body=json!({"ttl":ttl,"msgType":"1","totalIds":dests.len(),"msgInfo":info.to_string(),"decorLog":decor.to_string()});
        if kind=="group"{body["grids"]=json!(dests.iter().map(|d|json!({"clientId":client_id,"grid":d,"ttl":ttl})).collect::<Vec<_>>());}
        else{body["toIds"]=json!(dests.iter().map(|d|json!({"clientId":client_id,"toUid":d,"ttl":ttl})).collect::<Vec<_>>());body["imei"]=json!(chat.device());}
        let data=chat.request(true,FILES,if kind=="group"{"/api/group/mforward"}else{"/api/message/mforward"},body).await.map_err(|e|send::upstream_for_ttl(e,had_explicit_ttl))?;
        return Ok((json!({"results":[data]}), None, summary_eff));
    }
    let thread=id(input,"thread_id")?;
    if action=="mark_seen"{return seen(receive,kind,&thread,ids(&input["msg_ids"])?).await.map(|v| (v, None, None));}
    let (host,path)=match (action,kind=="group"){
        ("undo_message",false)=>(CHAT,"/api/message/undo"),("undo_message",true)=>(GROUP,"/api/group/undomsg"),
        ("delete_message",false)=>(CHAT,"/api/message/delete"),("delete_message",true)=>(GROUP,"/api/group/deletemsg"),
        ("send_typing_event",false)=>(CHAT,"/api/message/typing"),("send_typing_event",true)=>(GROUP,"/api/group/typing"),
        ("quote_message",false)=>(CHAT,"/api/message/quote"),("quote_message",true)=>(GROUP,"/api/group/quote"),
        ("add_reaction",false)=>("","/api/message/reaction"),("add_reaction",true)=>("","/api/group/reaction"),_=>return Err(error(StatusCode::NOT_IMPLEMENTED,"chua_trien_khai")),
    };
    let mut body=json!({});body[if kind=="group"{"grid"}else{"toid"}]=json!(thread);
    let mut reaction_info: Option<(String, String, String)> = None;
    let mut had_explicit_ttl = false;
    let mut sent_cid: Option<u64> = None;
    let mut pc_effective_ttl: Option<(send::EffectiveTtl, bool)> = None;
    match action {
        "undo_message"=>{
            id(input,"msg_id")?;body["msgId"]=input["msg_id"].clone();body["clientId"]=json!(new_client_id());
            if input.get("cli_msg_id").is_some_and(|v|!v.is_null()&&v!=""){body["cliMsgIdUndo"]=json!(number(input,"cli_msg_id",0)?);}
            if kind=="group"{body["visibility"]=json!(0);body["imei"]=json!(chat.device());}
        },
        "delete_message"=>{
            let msg=id(input,"msg_id")?;let cli=id(input,"cli_msg_id")?;let owner=if input.get("owner_id").is_none_or(|v|v.is_null()||v.as_str().is_some_and(|s|s.trim().is_empty())){chat.own()}else{id(input,"owner_id")?};
            let only_me=match input.get("only_me"){None|Some(Value::Null)=>true,Some(Value::Bool(v))=>*v,Some(Value::String(v))=>match v.to_lowercase().as_str(){"true"|"1"|"yes"|"on"=>true,"false"|"0"|"no"|"off"=>false,_=>return Err(bad("only_me phai la bool"))},_=>return Err(bad("only_me phai la bool"))};
            body["cliMsgId"]=json!(new_client_id().to_string());body["msgs"]=json!([{"cliMsgId":cli,"globalMsgId":msg,"ownerId":owner,"destId":thread}]);body["onlyMe"]=json!(if only_me{1}else{0});body["imei"]=json!(chat.device());      // Python gửi imei ở cả 1-1 lẫn nhóm (vector thật xác nhận; bản sửa «bỏ imei ở nhóm» trước đó là đọc nhầm)
        },
        "send_typing_event"=>{body["imei"]=json!(chat.device());if kind!="group"{body["destType"]=json!("USER");}},
        "quote_message"=>{
            let cid = new_client_id();
            body["message"]=json!(id(input,"text")?);body["clientId"]=json!(cid);sent_cid=Some(cid);body["qmsgOwner"]=json!(id(input,"qmsg_owner")?);body["qmsgId"]=input["msg_id"].clone();id(input,"msg_id")?;
            for (from,to,default) in [("qmsg_cli_id","qmsgCliId",0),("qmsg_ts","qmsgTs",0)]{body[to]=json!(number(input,from,default)?);}
            let msg_type=text(input,"qmsg_msg_type")?.trim();
            if msg_type=="group.poll"{return Err(bad("khong_ho_tro_trich_dan_binh_chon"));}
            let qmsg_type:u64=if !msg_type.is_empty(){client_msg_type(msg_type)}else{number(input,"qmsg_type",1)?};
            body["qmsgType"]=json!(qmsg_type);
            let content=input.get("qmsg_content").filter(|v|!v.is_null());
            if msg_type=="webchat"&&content.is_some_and(|v|!v.is_string()){return Err(bad("khong_ho_tro_trich_dan_webchat"));}
            let qmsg=match content{Some(c)=>prepare_qmsg(msg_type,c),None=>text(input,"qmsg")?.to_owned()};
            body["qmsg"]=json!(qmsg);
            if kind=="group"{
                body["language"]=json!("vi");body["visibility"]=json!(0);
                if let Some(c)=content{
                    let prop_ext=input.get("qmsg_property_ext").filter(|v|!v.is_null());
                    if let Some(attach)=prepare_qmsg_attach(msg_type,c,prop_ext){body["qmsgAttach"]=json!(attach.to_string());}
                }
                // trả lời trong nhóm kèm nhắc tên: cùng dạng mentionInfo như gửi chữ (chat.rs::send_text), thiếu thì điện thoại không báo người được nhắc
                let ments=crate::zalo::chat::mentions(body["message"].as_str().unwrap_or(""),&input["mentions"]).map_err(send::bad)?;
                if !ments.is_empty(){body["mentionInfo"]=json!(serde_json::to_string(&ments).unwrap());}
            }else{
                body["imei"]=json!(chat.device());
                if let Some(v)=input.get("ttl").filter(|v|!v.is_null()&&v.as_str().is_none_or(|s|!s.trim().is_empty())){
                    let qttl=crate::zalo::chat::integer(v).ok_or_else(||bad("ttl phai la so nguyen khong am"))?;
                    body["qmsgTTL"]=json!(qttl);
                }
            }
            // 27/11: hội thoại bật «tin tự xoá» mà trả lời không kèm ttl ⇒ Zalo báo «phiên bản chưa hỗ trợ Tin nhắn tự xóa» (đo trên app thật).
            let (explicit,explicit_flag)=if kind=="group" {
                send::explicit_ttl(input)?
            } else {
                send::explicit_ttl(&json!({"tu_xoa_sau":input.get("tu_xoa_sau").cloned().unwrap_or(Value::Null)}))?
            };
            had_explicit_ttl=explicit_flag;
            let conv_ttl = chat.conversation_ttl(&thread).await;
            let wire_ttl = if explicit > 0 { explicit } else { conv_ttl };
            if wire_ttl > 0 { body["ttl"] = json!(wire_ttl); }
            let eff = send::effective_server_ttl(false, kind == "group", (explicit, explicit_flag), conv_ttl);
            pc_effective_ttl = Some((eff, kind == "group"));
        },
        "add_reaction"=>{
            let msg_id=id(input,"msg_id")?;id(input,"cli_msg_id")?;let cli=number(input,"cli_msg_id",0)?;let (rtype,icon)=reaction(input)?;
            let stored_icon=if rtype==-1{String::new()}else{icon.clone()};
            let item=json!({"rMsg":[{"gMsgID":input["msg_id"],"cMsgID":cli,"msgType":number(input,"msg_type",1)?}],"rIcon":icon,"rType":rtype,"source":6});
            body["react_list"]=json!([{"message":item.to_string(),"clientId":cli}]);if kind=="group"{body["imei"]=json!(chat.device());}
            reaction_info=Some((msg_id,cli.to_string(),stored_icon));
        },_=>unreachable!(),
    }
    let reaction_host=if action=="add_reaction"{Some(chat.reaction_host().map_err(send::upstream)?)}else{None};
    let data=chat.request(true,reaction_host.as_deref().unwrap_or(host),path,body).await.map_err(|e|send::upstream_for_ttl(e,had_explicit_ttl))?;
    if let Some((msg_id,cli_id,stored_icon))=reaction_info {
        let own=receive.chat.own();
        let reactions_store=receive.ingress.reactions.clone();
        let (k,t,mid,sender,ic)=(kind.to_owned(),thread.clone(),msg_id.clone(),own.clone(),stored_icon.clone());
        let _=tokio::task::spawn_blocking(move || reactions_store.update(vec![[k,t,mid,sender,ic]])).await;
        receive.ingress.events.publish_for(&own,json!({
            "type":"reaction",
            "data":{
                "thread_id":thread,
                "message_id":msg_id,
                "cli_msg_id":cli_id,
                "sender_id":own,
                "icon":stored_icon,
                "thread_type":if kind=="group"{1}else{0},
            }
        }));
    }
    if matches!(action,"undo_message"|"delete_message"){
        let store=receive.ingress.store.clone();let k=kind.to_owned();let t=thread.clone();let ids=json!({"msgId":input["msg_id"],"cliMsgId":input["cli_msg_id"]});let delete=action=="delete_message";
        let changed=tokio::task::spawn_blocking(move ||store.change_message(&k,&t,&ids,delete)).await.map_err(|_|error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin"))?.map_err(|_|error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin"))?;
        receive.ingress.events.publish_for(&receive.chat.own(),json!({"type":if delete{"delete"}else{"recall"},"thread_type":kind,"thread_id":thread,"msg_ids":changed,"at":crate::auth::now()}));
    }
    Ok((data, sent_cid, pc_effective_ttl))
}

async fn seen(receive:&Arc<Receive>,kind:&str,thread:&str,ids:Vec<String>)->Result<Value,Response>{
    let store=receive.ingress.store.clone();let k=kind.to_owned();let t=thread.to_owned();
    let history=tokio::task::spawn_blocking(move ||store.history(&k,&t,200,0,None)).await.map_err(|_|error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin"))?.map_err(|_|error(StatusCode::SERVICE_UNAVAILABLE,"loi_kho_tin"))?.0;
    let mut raws:Vec<_>=history.iter().rev().filter(|m|m["is_self"]!=true&&m["direction"]!="out"&&m["raw"].is_object()&&(ids.is_empty()||ids.iter().any(|id|[&m["id"],&m["raw"]["msgId"],&m["raw"]["cliMsgId"]].iter().any(|v|crate::zalo::cursor::text(v)==*id)))).take(50).map(|m|m["raw"].clone()).collect();raws.reverse();
    let group=kind=="group";let host=if group{GROUP}else{CHAT};
    let (path,body)=if raws.is_empty(){
        let ids:Vec<Value>=ids.iter().map(|id|id.parse::<u64>().map_or_else(|_|json!(id),|n|json!(n))).collect();
        let mut body=json!({"msg_ids":ids});body[if group{"grid"}else{"senderId"}]=json!(thread);
        (if group{"/api/group/seen"}else{"/api/message/seen"},body)
    }else{
        let own=receive.chat.own();let missing=|v:&Value|if v.is_null()||v==""{json!(-1)}else{v.clone()};
        let entries:Vec<_>=raws.iter().map(|raw|{
            let sender=crate::store::first(raw,&["uidFrom","fromUid"]);let dest=crate::store::first(raw,&["idTo","toUid"]);let dest=if group{dest.strip_prefix('g').unwrap_or(&dest).to_owned()}else{dest};
            json!({"cmi":raw["cliMsgId"],"gmi":raw["msgId"],"si":sender,"di":if group||(!dest.is_empty()&&dest!=own&&dest!=sender){dest}else{"0".into()},
                "mt":raw.get("originMsgType").unwrap_or(&raw["msgType"]),"st":missing(&raw["st"]),"at":missing(&raw["at"]),"cmd":missing(&raw["cmd"]),"ts":raw.get("ts").or_else(||raw.get("sendDttm")).cloned().unwrap_or(json!(-1))})
        }).collect();
        let mut infos=json!({"data":entries});infos[if group{"grid"}else{"senderId"}]=json!(thread);
        (if group{"/api/group/seenv2"}else{"/api/message/seenv2"},json!({"msgInfos":infos.to_string(),"imei":receive.chat.device()}))
    };
    let data = receive.chat.request(true,host,path,body).await.map_err(send::upstream)?;
    let store=receive.ingress.store.clone();let k=kind.to_owned();let t=thread.to_owned();
    if let Ok(Ok(true))=tokio::task::spawn_blocking(move ||store.mark_read(&k,&t)).await {
        receive.ingress.events.publish_for(&receive.chat.own(),json!({"type":"mark_seen","thread_type":kind,"thread_id":thread,"unread":0,"at":crate::auth::now()}));
    }
    Ok(data)
}

pub(super) async fn seen_route(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
        if let Err(e) = super::account_mode::require(crate::accounts::SessionMode::Mobile, "mark_seen") { return e; }
        let body = match send::body(request).await { Ok(v) => v, Err(e) => return e };
        let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
        let msg_ids = match ids(&body["msg_ids"]) { Ok(v) => v, Err(e) => return e };
        return match mobile_seen(&app, kind, &id, msg_ids).await {
            Ok(data) => Json(json!({"ok": true, "data": data})).into_response(),
            Err(e) => e,
        };
    }
    let receive = match send::receiving(&app, &request) { Ok(r) => r, Err(e) => return e };
    let body = match send::body(request).await { Ok(v) => v, Err(e) => return e };
    let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
    let msg_ids = match ids(&body["msg_ids"]) { Ok(v) => v, Err(e) => return e };
    match seen(&receive, kind, &id, msg_ids).await {
        Ok(data) => Json(json!({"ok": true, "data": data})).into_response(),
        Err(e) => e,
    }
}

fn mobile_err_resp(err: crate::mobile::login::MobileError) -> Response {
    match err {
        crate::mobile::login::MobileError::SessionExpired { .. } => error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
        crate::mobile::login::MobileError::SafetyGate(ref m) if m.contains("Chưa đăng nhập") => {
            error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")
        }
        crate::mobile::login::MobileError::Transport(ref m) if m.starts_with("chua_ro_da_gui client_id=") => {
            let cid = m.trim_start_matches("chua_ro_da_gui client_id=");
            (StatusCode::BAD_GATEWAY, Json(json!({
                "error": "chua_ro_da_gui",
                "delivery": "unknown",
                "client_id": cid,
                "message": "Chưa rõ đã gửi; hãy đối chiếu tin nhắn trước khi gửi lại"
            }))).into_response()
        }
        crate::mobile::login::MobileError::InvalidArgument(m) => bad(&m),
        crate::mobile::login::MobileError::Server { code: 429, message } => {
            (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": message, "retry_after_seconds": 60}))).into_response()
        }
        other => error(StatusCode::BAD_GATEWAY, &other.to_string()),
    }
}

fn parse_i64_field(v: &Value, keys: &[&str]) -> i64 {
    keys.iter()
        .find_map(|k| v[*k].as_i64().or_else(|| v[*k].as_str().and_then(|s| s.trim().parse::<i64>().ok())))
        .unwrap_or(0)
}

fn resolve_mobile_thread(app: &App, kind: &str, raw_id: &str) -> (String, Vec<String>) {
    let id_kind = if kind == "group" {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let id_map = app.zalo.mobile.id_map();
    let trimmed = raw_id.trim();
    let canonical = id_map.canonical_id(id_kind, trimmed);
    let canonical = if canonical.is_empty() {
        trimmed.to_owned()
    } else {
        canonical
    };
    let mut aliases = id_map.alias_ids(id_kind, trimmed);
    if aliases.is_empty() && !trimmed.is_empty() {
        aliases.push(trimmed.to_owned());
    }
    (canonical, aliases)
}

fn resolve_mobile_wire_id(wire_id: &str, field_err: &str) -> Result<i64, Response> {
    let trimmed = wire_id.trim();
    if crate::mobile::id_map::is_pc_id(trimmed) {
        return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
    }
    match trimmed.parse::<i64>() {
        Ok(v) if v > 0 && v <= i64::from(u32::MAX) => Ok(v),
        _ => Err(bad(field_err)),
    }
}

fn resolve_mobile_wire_thread(
    app: &App,
    kind: &str,
    raw_id: &str,
    field_err: &str,
) -> Result<i64, Response> {
    let id_kind = if kind == "group" {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let wire = app.zalo.mobile.id_map().wire_mobile_id(id_kind, raw_id.trim());
    resolve_mobile_wire_id(&wire, field_err)
}

fn resolve_mobile_actor_i64(app: &App, own: &str, raw: &str) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if trimmed == own {
        return app.zalo.mobile.session_snapshot().map(|s| s.uid).unwrap_or(0);
    }
    let wire = app
        .zalo
        .mobile
        .id_map()
        .wire_mobile_id(crate::mobile::id_map::IdKind::User, trimmed);
    wire
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0 && v <= i64::from(u32::MAX))
        .unwrap_or(0)
}

async fn mobile_seen(app: &App, kind: &str, thread: &str, msg_ids: Vec<String>) -> Result<Value, Response> {
    if !app.zalo.is_logged_in() { return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")); }
    let id_kind = if kind == "group" {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let (canonical, aliases) = resolve_mobile_thread(app, kind, thread);
    let ingress = app.zalo.local_ingress().ok_or_else(|| error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"))?;
    let own = ingress.own_uid().to_owned();
    let wire = app.zalo.mobile.id_map().wire_mobile_id(id_kind, thread);
    if crate::mobile::id_map::is_pc_id(&wire) {
        let store = ingress.store.clone();
        let k = kind.to_owned();
        let aliases_for_store = aliases;
        if let Ok(Ok(true)) = tokio::task::spawn_blocking(move || store.mark_read_many(&k, &aliases_for_store)).await {
            ingress.events.publish_for(&own, json!({"type":"mark_seen","thread_type":kind,"thread_id":canonical,"unread":0,"at":crate::auth::now()}));
        }
        return Ok(json!({"ok": true, "seen": true, "local_only": true}));
    }
    let tid = resolve_mobile_wire_id(&wire, "thread_id phai la so")?;
    let store = ingress.store.clone();
    let k = kind.to_owned();
    let aliases_for_history = aliases.clone();
    let history = tokio::task::spawn_blocking(move || store.history_many(&k, &aliases_for_history, 200, 0, None))
        .await
        .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
        .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
        .0;
    let is_group = kind == "group";
    let own_num = resolve_mobile_actor_i64(app, &own, &own);
    let mut raws: Vec<Value> = history
        .iter()
        .rev()
        .filter(|m| {
            m["is_self"] != true
                && m["direction"] != "out"
                && m["raw"].is_object()
                && (msg_ids.is_empty()
                    || msg_ids.iter().any(|mid| {
                        [&m["id"], &m["raw"]["msgId"], &m["raw"]["cliMsgId"]]
                            .iter()
                            .any(|v| crate::zalo::cursor::text(v) == *mid)
                    }))
        })
        .take(50)
        .map(|m| m["raw"].clone())
        .collect();
    raws.reverse();
    let mut items: Vec<Value> = raws
        .iter()
        .filter_map(|raw| {
            let gmi = parse_i64_field(raw, &["msgId", "globalMsgId", "gmi", "id"]);
            if gmi <= 0 { return None; }
            let cmi = parse_i64_field(raw, &["cliMsgId", "cmi"]);
            let si_raw = crate::store::first(raw, &["uidFrom", "fromUid", "si"]);
            let si = if si_raw.is_empty() { 0 } else { resolve_mobile_actor_i64(app, &own, &si_raw) };
            let di = if is_group {
                tid
            } else {
                let d_raw = crate::store::first(raw, &["idTo", "toUid", "di"]);
                let d = if d_raw.is_empty() { 0 } else { resolve_mobile_actor_i64(app, &own, &d_raw) };
                if d > 0 { d } else { own_num }
            };
            let ts = parse_i64_field(raw, &["ts", "sendDttm"]);
            let mt_str = raw["msgType"].as_str().unwrap_or("webchat");
            let mt = crate::mobile::chat::wire_server_msg_type(mt_str);
            let mut item = json!({
                "gmi": gmi,
                "cmi": cmi,
                "fromDI": 0,
                "ts": ts,
                "si": if si > 0 { si } else { tid },
                "cmd": if is_group { 201 } else { 101 },
                "mt": mt,
                "at": if is_group { 3 } else { 5 },
                "di": di,
            });
            if !is_group {
                item["st"] = json!(5);
            }
            Some(item)
        })
        .collect();
    if items.is_empty() {
        for raw_id in &msg_ids {
            if let Ok(gmi) = raw_id.trim().parse::<i64>()
                && gmi > 0
            {
                let mut item = json!({
                    "gmi": gmi,
                    "cmi": 0,
                    "fromDI": 0,
                    "ts": 0,
                    "si": tid,
                    "cmd": if is_group { 201 } else { 101 },
                    "mt": 1,
                    "at": if is_group { 3 } else { 5 },
                    "di": if is_group { tid } else { own_num },
                });
                if !is_group { item["st"] = json!(5); }
                items.push(item);
            }
        }
    }
    if !items.is_empty() {
        app.zalo.mobile.send_seen(is_group, items).await.map_err(mobile_err_resp)?;
    }
    let store = ingress.store.clone();
    let k = kind.to_owned();
    let aliases_for_read = aliases;
    if let Ok(Ok(true)) = tokio::task::spawn_blocking(move || store.mark_read_many(&k, &aliases_for_read)).await {
        ingress.events.publish_for(&own, json!({"type":"mark_seen","thread_type":kind,"thread_id":canonical,"unread":0,"at":crate::auth::now()}));
    }
    Ok(json!({"ok": true, "seen": true}))
}

async fn mobile_dispatch(app: &App, action: &str, request: Request) -> Response {
    if !super::authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if action.is_empty()
        || !action.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !include_str!("svc_actions.txt").split_whitespace().any(|a| a == action)
    {
        return error(StatusCode::NOT_FOUND, "action_khong_hop_le");
    }
    if let Err(e) = super::account_mode::require(crate::accounts::SessionMode::Mobile, action) {
        return e;
    }
    if !app.zalo.is_logged_in() {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    }
    let body = match send::body(request).await { Ok(v) => v, Err(e) => return e };
    let data_res: Result<Value, Response> = match action {
        "mark_seen" | "send_seen_event" => {
            let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
            let thread = match id(&body, "thread_id") { Ok(v) => v, Err(e) => return e };
            let msg_ids = match ids(&body["msg_ids"]) { Ok(v) => v, Err(e) => return e };
            mobile_seen(app, kind, &thread, msg_ids).await
        }
        "send_typing_event" => {
            let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
            let thread = match id(&body, "thread_id") { Ok(v) => v, Err(e) => return e };
            let tid = match resolve_mobile_wire_thread(app, kind, &thread, "thread_id phai la so") {
                Ok(v) => v,
                Err(e) => return e,
            };
            app.zalo.mobile.send_typing(kind == "group", tid).await
                .map(|()| json!({"ok": true}))
                .map_err(mobile_err_resp)
        }
        "undo_message" | "undo" => 'undo: {
            let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
            let thread = match id(&body, "thread_id") { Ok(v) => v, Err(e) => return e };
            let (canonical, aliases) = resolve_mobile_thread(app, kind, &thread);
            let tid = match resolve_mobile_wire_thread(app, kind, &thread, "thread_id phai la so") {
                Ok(v) => v,
                Err(e) => return e,
            };
            let msg_id_str = match id(&body, "msg_id") { Ok(v) => v, Err(e) => return e };
            let gmi = match msg_id_str.parse::<i64>() { Ok(v) if v > 0 => v, _ => return bad("msg_id phai la so") };
            let mut cmi = match number(&body, "cli_msg_id", 0) { Ok(v) => v as i64, Err(e) => return e };
            let ingress = match app.zalo.local_ingress() {
                Some(i) => i,
                None => break 'undo Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")),
            };
            let own = ingress.own_uid().to_owned();
            let mut sender_id = resolve_mobile_actor_i64(app, &own, &own);
            let mut wire_mt = match text(&body, "msg_type") {
                Ok(s) if !s.trim().is_empty() => crate::mobile::chat::wire_server_msg_type(s.trim()),
                _ => 1,
            };
            let store = ingress.store.clone();
            let k = kind.to_owned();
            let aliases_for_history = aliases.clone();
            let mid_q = msg_id_str.clone();
            if let Ok(Ok((history, _))) = tokio::task::spawn_blocking(move || store.history_many(&k, &aliases_for_history, 200, 0, None)).await {
                if let Some(found) = history.iter().find(|m| {
                    crate::zalo::cursor::text(&m["id"]) == mid_q || crate::zalo::cursor::text(&m["raw"]["msgId"]) == mid_q
                }) {
                    if cmi <= 0 {
                        cmi = parse_i64_field(&found["raw"], &["cliMsgId", "cmi"]);
                        if cmi <= 0 {
                            cmi = found["client_id"].as_str().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                        }
                    }
                    if let Some(mt) = found["raw"]["msgType"].as_str() {
                        wire_mt = crate::mobile::chat::wire_server_msg_type(mt);
                    }
                    let raw_sender = crate::store::first(&found["raw"], &["uidFrom", "fromUid", "si"]);
                    if !raw_sender.is_empty() {
                        let sid = resolve_mobile_actor_i64(app, &own, &raw_sender);
                        if sid > 0 {
                            sender_id = sid;
                        }
                    }
                }
            }
            let res = app.zalo.mobile.recall_message(kind == "group", tid, cmi, gmi, wire_mt, sender_id).await
                .map_err(mobile_err_resp);
            match res {
                Ok(data) => {
                    let store = ingress.store.clone();
                    let k = kind.to_owned();
                    let aliases_for_store = aliases;
                    let change_ids = json!({"msgId": msg_id_str, "cliMsgId": cmi.to_string()});
                    if let Ok(Ok(changed)) = tokio::task::spawn_blocking(move || store.change_message_many(&k, &aliases_for_store, &change_ids, false)).await {
                        ingress.events.publish_for(&own, json!({"type":"recall","thread_type":kind,"thread_id":canonical,"msg_ids":changed,"at":crate::auth::now()}));
                    }
                    Ok(data)
                }
                Err(e) => Err(e),
            }
        }
        "delete_message" => 'del: {
            let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
            let thread = match id(&body, "thread_id") { Ok(v) => v, Err(e) => return e };
            let (canonical, aliases) = resolve_mobile_thread(app, kind, &thread);
            let tid = match resolve_mobile_wire_thread(app, kind, &thread, "thread_id phai la so") {
                Ok(v) => v,
                Err(e) => return e,
            };
            let msg = match id(&body, "msg_id") { Ok(v) => v, Err(e) => return e };
            let cli = match id(&body, "cli_msg_id") { Ok(v) => v, Err(e) => return e };
            let ingress = match app.zalo.local_ingress() {
                Some(i) => i,
                None => break 'del Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")),
            };
            let own = ingress.own_uid().to_owned();
            let owner = if body.get("owner_id").is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())) {
                own.clone()
            } else {
                match id(&body, "owner_id") { Ok(v) => v, Err(e) => return e }
            };
            let owner_id = resolve_mobile_actor_i64(app, &own, &owner);
            if owner_id <= 0 {
                if owner.trim() != own {
                    let wire_owner = app
                        .zalo
                        .mobile
                        .id_map()
                        .wire_mobile_id(crate::mobile::id_map::IdKind::User, &owner);
                    if crate::mobile::id_map::is_pc_id(&wire_owner) {
                        break 'del Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
                    }
                }
                break 'del Err(bad("owner_id phai la so"));
            }
            let only_me = match body.get("only_me") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(v)) => *v,
                Some(Value::String(v)) => match v.to_lowercase().as_str() {
                    "true" | "1" | "yes" | "on" => true,
                    "false" | "0" | "no" | "off" => false,
                    _ => return bad("only_me phai la bool"),
                },
                _ => return bad("only_me phai la bool"),
            };
            let wire_mt = match text(&body, "msg_type") {
                Ok(s) if !s.trim().is_empty() => crate::mobile::chat::wire_server_msg_type(s.trim()),
                _ => {
                    let mut detected = 1;
                    let store = ingress.store.clone();
                    let k = kind.to_owned();
                    let aliases_for_history = aliases.clone();
                    let msg_q = msg.clone();
                    let cli_q = cli.clone();
                    if let Ok(Ok((history, _))) = tokio::task::spawn_blocking(move || {
                        store.history_many(&k, &aliases_for_history, 100, 0, None)
                    })
                    .await
                    {
                        if let Some(found) = history.iter().rev().find(|m| {
                            (!msg_q.is_empty()
                                && msg_q != "0"
                                && (crate::zalo::cursor::text(&m["id"]) == msg_q
                                    || crate::zalo::cursor::text(&m["raw"]["msgId"]) == msg_q))
                                || (!cli_q.is_empty()
                                    && cli_q != "0"
                                    && (crate::zalo::cursor::text(&m["client_id"]) == cli_q
                                        || crate::zalo::cursor::text(&m["raw"]["cliMsgId"]) == cli_q))
                        }) {
                            if let Some(mt) = found["raw"]["msgType"].as_str() {
                                detected = crate::mobile::chat::wire_server_msg_type(mt);
                            } else if let Some(mt) = found["raw"]["msgType"]
                                .as_i64()
                                .and_then(|v| i32::try_from(v).ok())
                                && mt > 0
                            {
                                detected = mt;
                            }
                        }
                    }
                    detected
                }
            };
            let res = app.zalo.mobile.delete_message(kind == "group", tid, owner_id, &cli, &msg, wire_mt, only_me).await
                .map_err(mobile_err_resp);
            match res {
                Ok(data) => {
                    let store = ingress.store.clone();
                    let k = kind.to_owned();
                    let aliases_for_store = aliases;
                    let change_ids = json!({"msgId": msg, "cliMsgId": cli});
                    if let Ok(Ok(changed)) = tokio::task::spawn_blocking(move || store.change_message_many(&k, &aliases_for_store, &change_ids, true)).await {
                        ingress.events.publish_for(&own, json!({"type":"delete","thread_type":kind,"thread_id":canonical,"msg_ids":changed,"at":crate::auth::now()}));
                    }
                    Ok(data)
                }
                Err(e) => Err(e),
            }
        }
        "add_reaction" => 'react: {
            let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
            let thread = match id(&body, "thread_id") { Ok(v) => v, Err(e) => return e };
            let (canonical, _) = resolve_mobile_thread(app, kind, &thread);
            let tid = match resolve_mobile_wire_thread(app, kind, &thread, "thread_id phai la so") {
                Ok(v) => v,
                Err(e) => return e,
            };
            let msg_id = match id(&body, "msg_id") { Ok(v) => v, Err(e) => return e };
            let gmi = match msg_id.parse::<i64>() { Ok(v) if v > 0 => v, _ => return bad("msg_id phai la so") };
            if let Err(e) = id(&body, "cli_msg_id") { return e; }
            let cli = match number(&body, "cli_msg_id", 0) { Ok(v) => v as i64, Err(e) => return e };
            let (rtype, icon) = match reaction(&body) { Ok(v) => v, Err(e) => return e };
            let stored_icon = if rtype == -1 { String::new() } else { icon.clone() };
            let wire_mt = match number(&body, "msg_type", 1) { Ok(v) => v as i32, Err(e) => return e };
            let ingress = match app.zalo.local_ingress() {
                Some(i) => i,
                None => break 'react Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")),
            };
            let own = ingress.own_uid().to_owned();
            let raw_msg_sender = body
                .get("msg_sender")
                .or_else(|| body.get("owner_id"))
                .filter(|v| matches!(v, Value::String(_) | Value::Number(_)))
                .map(crate::zalo::cursor::text)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| own.clone());
            let actor_i64 = resolve_mobile_actor_i64(app, &own, &raw_msg_sender);
            let msg_sender = if actor_i64 > 0 {
                actor_i64.to_string()
            } else {
                let wire_sender = app
                    .zalo
                    .mobile
                    .id_map()
                    .wire_mobile_id(crate::mobile::id_map::IdKind::User, &raw_msg_sender);
                if crate::mobile::id_map::is_pc_id(&wire_sender) {
                    break 'react Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
                }
                if wire_sender.trim().parse::<u128>().is_ok_and(|n| n > 0) {
                    wire_sender.trim().to_owned()
                } else if raw_msg_sender.trim() == own {
                    app.zalo
                        .mobile
                        .session_snapshot()
                        .map(|s| s.uid)
                        .filter(|&u| u > 0)
                        .map(|u| u.to_string())
                        .unwrap_or(raw_msg_sender)
                } else {
                    raw_msg_sender
                }
            };
            match app.zalo.mobile.add_reaction(kind == "group", tid, &msg_sender, gmi, cli, wire_mt, rtype, &icon).await {
                Ok(cid) => {
                    let reactions_store = ingress.reactions.clone();
                    let (k, t, mid, sender, ic) = (kind.to_owned(), canonical.clone(), msg_id.clone(), own.clone(), stored_icon.clone());
                    let _ = tokio::task::spawn_blocking(move || reactions_store.update(vec![[k, t, mid, sender, ic]])).await;
                    ingress.events.publish_for(&own, json!({
                        "type": "reaction",
                        "data": {
                            "thread_id": canonical,
                            "message_id": msg_id,
                            "cli_msg_id": cli.to_string(),
                            "sender_id": own,
                            "icon": stored_icon,
                            "thread_type": if kind == "group" { 1 } else { 0 },
                        }
                    }));
                    Ok(json!({"clientId": cid}))
                }
                Err(e) => Err(mobile_err_resp(e)),
            }
        }
        "send_sticker" => 'stk: {
            let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
            let thread = match id(&body, "thread_id") { Ok(v) => v, Err(e) => return e };
            let (canonical, _) = resolve_mobile_thread(app, kind, &thread);
            let tid = match resolve_mobile_wire_thread(app, kind, &thread, "thread_id phai la so") {
                Ok(v) => v,
                Err(e) => return e,
            };
            let sid = match number(&body, "sticker_id", 0) { Ok(v) => v, Err(e) => return e };
            let sid = if sid > 0 { sid } else { match number(&body, "id", 0) { Ok(v) => v, Err(e) => return e } };
            let sticker_id = match i32::try_from(sid) { Ok(v) if v > 0 => v, _ => return bad("sticker_id khong hop le") };
            let cid_num = match number(&body, "cate_id", 0) { Ok(v) => v, Err(e) => return e };
            let cid_num = if cid_num > 0 { cid_num } else { match number(&body, "cat_id", 0) { Ok(v) => v, Err(e) => return e } };
            let cate_id = match i32::try_from(cid_num) { Ok(v) => v, Err(_) => return bad("cate_id khong hop le") };
            let stype = match number(&body, "sticker_type", 7) { Ok(v) => v.min(127) as i8, Err(e) => return e };
            let ttl_arg = match send::explicit_ttl_given(&body) { Ok(v) => v, Err(e) => return e };
            let (ralo_seconds, ralo_mode) = match send::parse_ralo_auto_delete(&body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let ingress = match app
                .zalo
                .local_ingress()
                .or_else(|| app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()).ok())
            {
                Some(i) => i,
                None => break 'stk Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")),
            };
            let is_group = kind == "group";
            let (wire_ttl, effective_ttl) = send::resolve_mobile_send_ttl(app, &ingress, is_group, &canonical, &thread, ttl_arg);
            match app.zalo.mobile.send_sticker(is_group, tid, sticker_id, cate_id, stype, wire_ttl).await {
                Ok((cid, ack)) => {
                    let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid { ack.global_msg_id.to_string() } else { String::new() };
                    let mut raw = json!({
                        "msgId": mid, "cliMsgId": cid.to_string(), "uidFrom": ingress.own_uid(),
                        "idTo": canonical, "ts": cid, "msgType": "chat.sticker",
                        "content": {"id": sticker_id, "catId": cate_id, "type": stype},
                    });
                    if effective_ttl.applied_ms > 0_u64 { raw["ttl"] = json!(effective_ttl.applied_ms); }
                    let key = if is_group { "groupMsgs" } else { "msgs" };
                    let payload = json!({ key: [raw] });
                    let normalized = crate::ingress::messages(&payload, ingress.own_uid())
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| json!({
                            "id": mid,
                            "client_id": cid.to_string(),
                            "sender_id": ingress.own_uid(),
                            "sender_name": "Tôi",
                            "text": "",
                            "time": crate::auth::now() as u64,
                            "kind": "sticker",
                            "direction": "out",
                            "is_self": true,
                            "raw": payload[key][0].clone(),
                        }));
                    let store_err = ingress
                        .handle_from(payload, "mobile")
                        .await
                        .err()
                        .map(|e| e.to_string());
                    let mut resp = json!({
                        "ok": true,
                        "sent": true,
                        "action": action,
                        "data": {"msgId": mid, "cliMsgId": cid.to_string()},
                        "message": normalized,
                        "storage_status": if store_err.is_some() { "failed" } else { "saved" },
                    });
                    if let Some(ref err) = store_err {
                        resp["storage_error"] = json!(err);
                    }
                    let schedule_err = if ralo_seconds > 0 {
                        match send::attach_ralo_auto_delete(
                            &app.zalo.deletion,
                            kind,
                            &canonical,
                            &mut resp,
                            ralo_seconds,
                            &ralo_mode,
                        )
                        .await
                        {
                            Ok(()) => {
                                resp["ralo_auto_delete_status"] = json!("scheduled");
                                app.zalo.start_mobile_local_workers();
                                None
                            }
                            Err(err) => Some(err),
                        }
                    } else {
                        None
                    };
                    if let Some(ref err) = store_err {
                        resp["ok"] = json!(false);
                        resp["sent"] = json!(true);
                        if let Some(ref sched_err) = schedule_err {
                            resp["warning"] = json!(format!(
                                "Đã gửi nhãn dán, nhưng chưa lưu được vào kho ({err}) và chưa đặt được lịch tự xoá Ralo: {sched_err}"
                            ));
                        } else {
                            resp["status"] = json!("da_gui_nhung_khong_luu_duoc_tin");
                            resp["error"] = json!("da_gui_nhung_khong_luu_duoc_tin");
                            resp["warning"] = if ralo_seconds > 0 {
                                json!(format!(
                                    "Đã gửi nhãn dán và đã đặt lịch tự xoá Ralo, nhưng chưa lưu được vào kho: {err}"
                                ))
                            } else {
                                json!(format!(
                                    "Đã gửi nhãn dán, nhưng chưa lưu được vào kho: {err}"
                                ))
                            };
                        }
                        send::attach_effective_ttl_fields(&mut resp, effective_ttl, is_group);
                        return (StatusCode::SERVICE_UNAVAILABLE, Json(resp)).into_response();
                    }
                    send::attach_effective_ttl_fields(&mut resp, effective_ttl, is_group);
                    return send::send_json_response(resp);
                }
                Err(e) => Err(mobile_err_resp(e)),
            }
        }
        "send_location" => {
            let thread = match id(&body, "thread_id") { Ok(v) => v, Err(e) => return e };
            match send::mobile_sendlocation_body(app, thread, body).await {
                Ok(mut resp) => {
                    if let Some(obj) = resp.as_object_mut() {
                        obj.insert("action".to_owned(), json!(action));
                    }
                    return send::send_json_response(resp);
                }
                Err(e) => return e,
            }
        }
        "get_user_info" => 'prof: {
            let list = if let Some(raw_ids) = body.get("ids") {
                let Some(arr) = raw_ids.as_array().filter(|a| !a.is_empty() && a.len() <= 50) else {
                    return bad("ids phai la mang toi da 50 phan tu");
                };
                let mut parsed = Vec::with_capacity(arr.len());
                for v in arr {
                    let Some(s) = v.as_str().map(|x| x.trim().to_owned()).filter(|x| !x.is_empty())
                        .or_else(|| v.as_i64().filter(|&n| n > 0).map(|n| n.to_string())) else {
                        return bad("ids khong hop le");
                    };
                    parsed.push(s);
                }
                if !crate::zalo::contacts::Contacts::valid_profile_ids(&parsed) {
                    return bad("ids khong hop le");
                }
                parsed
            } else {
                let raw = body.get("user_id").or_else(|| body.get("uid")).or_else(|| body.get("thread_id"));
                let s = raw.and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_i64().filter(|&n| n > 0).map(|n| n.to_string()))).unwrap_or_default();
                if s.trim().is_empty() { return bad("thieu user_id"); }
                s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_owned).collect()
            };
            let id_map = app.zalo.mobile.id_map();
            if list.len() == 1 {
                let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, &list[0]);
                if crate::mobile::id_map::is_pc_id(&wire) {
                    break 'prof Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
                }
                if let Ok(uid) = wire.parse::<i64>() && uid > 0 {
                    let mut prof = match app.zalo.mobile.get_user_info(uid).await {
                        Ok(p) => p,
                        Err(e) => break 'prof Err(mobile_err_resp(e)),
                    };
                    if let Some(obj) = prof.as_object_mut() {
                        for key in ["id", "userId", "uid"] {
                            if let Some(v) = obj.get(key) {
                                let raw = crate::zalo::cursor::text(v);
                                if !raw.trim().is_empty() {
                                    let canon = id_map.canonical_id(crate::mobile::id_map::IdKind::User, &raw);
                                    if canon != raw.trim() {
                                        obj.insert(key.to_owned(), json!(canon));
                                    }
                                }
                            }
                        }
                    }
                    break 'prof Ok(prof);
                }
            }
            let mut wire_list: Vec<String> = Vec::with_capacity(list.len());
            for raw in &list {
                let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, raw);
                if crate::mobile::id_map::is_pc_id(&wire) {
                    break 'prof Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
                }
                if crate::mobile::id_map::is_mobile_id(&wire) {
                    wire_list.push(wire);
                }
            }
            let mut res = app.zalo.mobile.get_profiles(&wire_list).await;
            if let Some(rows) = res.get_mut("rows").and_then(Value::as_array_mut) {
                for row in rows.iter_mut() {
                    if let Some(obj) = row.as_object_mut()
                        && let Some(id_val) = obj.get("id")
                    {
                        let raw = crate::zalo::cursor::text(id_val);
                        if !raw.trim().is_empty() {
                            let canon = id_map.canonical_id(crate::mobile::id_map::IdKind::User, &raw);
                            if canon != raw.trim() {
                                obj.insert("id".to_owned(), json!(canon));
                            }
                        }
                    }
                }
            }
            Ok(res)
        }
        "get_group_info" => {
            let gid_key = ["group_id", "groupId", "grid", "thread_id"]
                .into_iter()
                .find(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""))
                .unwrap_or("thread_id");
            let gid_str = match id(&body, gid_key) { Ok(v) => v, Err(e) => return e };
            let id_map = app.zalo.mobile.id_map();
            let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::Group, &gid_str);
            let gid = match resolve_mobile_wire_id(&wire, "group_id phai la so") {
                Ok(v) => v,
                Err(e) => return e,
            };
            match app.zalo.mobile.get_group_info(gid).await {
                Ok(grp) => {
                    let mut detail = crate::mobile::group_ops::normalize_group_detail(gid, &grp);
                    crate::mobile::group_ops::canonicalize_group_detail_ids(&mut detail, &id_map);
                    let canon_gid = id_map.canonical_id(
                        crate::mobile::id_map::IdKind::Group,
                        &gid.to_string(),
                    );
                    if let Some(name) = detail
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        app.zalo.mobile.contact_book().add_group(&canon_gid, name);
                    }
                    let mut grid_info_map = serde_json::Map::new();
                    grid_info_map.insert(canon_gid, detail.clone());
                    if let Some(obj) = detail.as_object_mut() {
                        obj.insert("gridInfoMap".to_owned(), Value::Object(grid_info_map));
                    }
                    Ok(detail)
                }
                Err(e) => Err(mobile_err_resp(e)),
            }
        }
        "get_my_profile" => {
            let Some(sess) = app.zalo.mobile.session_snapshot().filter(|s| !s.is_expired()) else {
                return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
            };
            let mut res = match app.zalo.mobile.get_user_info(sess.uid).await {
                Ok(v) => v,
                Err(_) if !sess.display_name.is_empty() || !sess.avatar_url.is_empty() => json!({
                    "id": sess.uid.to_string(),
                    "displayName": sess.display_name,
                    "avatar": sess.avatar_url,
                }),
                Err(e) => return mobile_err_resp(e),
            };
            let own = app.zalo.active_uid().unwrap_or_else(|| sess.uid.to_string());
            if let Some(obj) = res.as_object_mut() {
                for key in ["id", "userId", "uid"] {
                    if obj.contains_key(key) {
                        obj.insert(key.to_owned(), json!(own));
                    }
                }
            }
            let name = ["displayName", "dName", "zaloName", "name"]
                .iter()
                .filter_map(|k| res.get(*k).and_then(Value::as_str))
                .map(str::trim)
                .find(|s| !s.is_empty())
                .unwrap_or("");
            let avatar = ["avatar", "avt", "fullAvt"]
                .iter()
                .filter_map(|k| res.get(*k).and_then(Value::as_str))
                .map(str::trim)
                .find(|s| !s.is_empty())
                .unwrap_or("");
            if !own.is_empty() && (!name.is_empty() || !avatar.is_empty()) {
                let _ = app.accounts.lock().unwrap().metadata.set_profile(&own, name, avatar);
            }
            Ok(res)
        }
        "get_own_id" => {
            let Some(uid) = app.zalo.active_uid() else {
                return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
            };
            Ok(json!({"uid": uid}))
        }
        _ => Err(error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro_dien_thoai")),
    };
    match data_res {
        Ok(data) => Json(json!({"ok": true, "action": action, "data": data})).into_response(),
        Err(e) => e,
    }
}

/// Xoá viewer-key đệm (zcloud/zfamily, cả hai đường native + multistep) của một uid.
/// Gọi khi đăng xuất / xoá / đổi tài khoản để không giữ khoá của phiên đã bỏ.
pub(super) fn clear_viewer_caches_for_uid(uid: &str) {
    native::clear_viewer_cache_for_uid(uid);
    multistep::clear_viewer_cache_for_uid(uid);
    mobile_extra::clear_viewer_cache_for_uid(uid);
}
