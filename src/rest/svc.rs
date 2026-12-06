use std::sync::Arc;
use axum::{Json,extract::{State,Path,Request},http::StatusCode,response::{IntoResponse,Response}};
use serde_json::{Value,json};
use super::{App,error,send::{self,bad,text,ttl}};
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

pub(super) const IMPLEMENTED:&[&str]=&["add_reaction","undo_message","delete_message","forward_message","mark_seen","send_typing_event","quote_message","parse_link","get_auto_delete_chat"];
/// B8: phan loai handler theo dung thu tu nhanh trong `dispatch`
/// (manual -> upload -> wire -> zca -> multistep -> legacy -> native ->
/// chua_trien_khai). Moi action chi thuoc mot loai; unverified = zca hoac
/// multistep (dispatch danh dau `unverified: true` cho hai loai nay).
pub(super) fn handler_summary() -> Value {
    let mut counts = serde_json::Map::new();
    for kind in ["manual", "upload", "wire", "zca", "multistep", "legacy", "native", "chua_trien_khai"] {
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
    let mapped=match icon {
        "haha"=>(0,":>"),"like"=>(3,"/-strong"),"heart"=>(5,"/-heart"),"wow"=>(32,":o"),"cry"=>(2,":-(("),"angry"=>(20,":-h"),
        "kiss"=>(8,":-*"),"tears_of_joy"=>(7,":')"),"shit"=>(66,"/-shit"),"rose"=>(120,"/-rose"),"broken_heart"=>(65,"/-break"),"dislike"=>(4,"/-weak"),
        "love"=>(29,";xx"),"confused"=>(51,";-/"),"wink"=>(45,";-)"),"fade"=>(121,"/-fade"),"sun"=>(67,"/-li"),"birthday"=>(126,"/-bd"),
        "bomb"=>(127,"/-bome"),"ok"=>(68,"/-ok"),"peace"=>(69,"/-v"),"thanks"=>(70,"/-thanks"),"punch"=>(71,"/-punch"),"share"=>(72,"/-share"),"pray"=>(73,"_()_"),
        "no"=>(131,"/-no"),"bad"=>(132,"/-bad"),"love_you"=>(133,"/-loveu"),"sad"=>(1,"--b"),"very_sad"=>(16,":(("),"cool"=>(21,"x-)"),
        "nerd"=>(22,"8-)"),"big_smile"=>(23,";-d"),"sunglasses"=>(26,"b-)"),"neutral"=>(30,":--|"),"sad_face"=>(35,"p-("),"bye"=>(36,":-bye"),
        "sleepy"=>(38,"|-)"),"wipe"=>(39,":wipe"),"dig"=>(42,":-dig"),"anguish"=>(44,"&-("),"handclap"=>(46,":handclap"),"angry_face"=>(47,">-("),
        "f_chair"=>(48,":-f"),"l_chair"=>(49,":-l"),"r_chair"=>(50,":-r"),"silent"=>(52,";-x"),"surprise"=>(53,":-o"),"embarrassed"=>(54,";-s"),
        "afraid"=>(60,";-a"),"sad2"=>(61,":-<"),"big_laugh"=>(62,":))"),"rich"=>(63,"$-)"),"beer"=>(99,"/-beer"),
        "none"=>(-1,""),
        _=>{
            let value=body["r_type"].as_i64().or_else(||body["r_type"].as_str()?.trim().parse::<i64>().ok()).ok_or_else(||bad("r_type phai la so"))?;
            let icon=if value==-1{text(body,"r_icon")?.trim().to_owned()}else{id(body,"r_icon")?};
            return Ok((value,icon));
        },
    };Ok((mapped.0,mapped.1.into()))
}
pub(super) async fn dispatch(State(app):State<Arc<App>>,Path(action):Path<String>,request:Request)->Response {
    let receive=match send::receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    if action.is_empty() || !action.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !include_str!("svc_actions.txt").split_whitespace().any(|a|a==action) {
        return error(StatusCode::NOT_FOUND,"action_khong_hop_le");
    }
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
    let body=match send::body(request).await{Ok(v)=>v,Err(e)=>return e};
    let result = if let Some(spec) = &entry.wire {
        let (thread, group) = match service_thread(&action, &entry.thread, &body, spec.uses_thread()) {
            Ok(context) => context,
            Err(response) => return response,
        };
        wire::run(&receive.chat, &action, spec, &body, &thread, group).await
    } else if let Some(spec) = &entry.zca {
        zca::run(&receive.chat, entry.python_name.as_deref().unwrap_or(&action), spec, &body).await
    } else if entry.multistep {
        multistep::run(&receive, &action, &body).await
    } else if entry.legacy == Some(true) {
        execute(&receive,&action,&body).await
    } else if entry.native {
        native::dispatch(&receive, &action, &body).await
    } else {
        return error(StatusCode::NOT_IMPLEMENTED,"chua_trien_khai");
    };
    match result {Ok(data)=>{
        if matches!(action.as_str(), "leave_group" | "disperse_group")
            && let Ok(tid) = id(&body, "thread_id")
        {
            let store = receive.ingress.store.clone();
            let g = tid.clone();
            let _ = tokio::task::spawn_blocking(move || store.mark_group_left(&g)).await;
            receive.contacts.book().remove_group(&tid);
            receive.ingress.events.publish_for(&receive.chat.own(), json!({"type":"thread_removed","thread_type":"group","thread_id":tid,"reason":action,"at":crate::auth::now()}));
        }
        if action == "get_my_profile" {
            remember_account_profile(&app, &receive, &data);
        }
        let mut response=json!({"ok":true,"action":action,"data":data});
        if entry.zca.is_some() || entry.multistep {
            response["source"]=json!("zca");
            response["unverified"]=json!(true);
        }
        Json(response).into_response()
    },Err(e)=>e}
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

fn remember_account_profile(app: &App, receive: &Receive, data: &Value) {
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
    let uid = receive.chat.own();
    if !uid.is_empty() && (!name.is_empty() || !avatar.is_empty()) {
        let _ = app.accounts.lock().unwrap().metadata.set_profile(&uid, name, avatar);
    }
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

async fn execute(receive:&Arc<Receive>,action:&str,input:&Value)->Result<Value,Response>{
    let chat=&receive.chat;let kind=send::kind(input)?;
    if action=="forward_message"{
        let dests=ids(&input["dest_thread_ids"])?;if dests.is_empty(){return Err(bad("thieu dest_thread_ids"));}
        let message=id(input,"message")?;let ttl=ttl(input)?;let client_id=new_client_id().to_string();
        let mut info=json!({"message":message});let mut decor=Value::Null;
        if let Some(reference)=input.get("reference").filter(|v|!v.is_null()){
            if !reference.is_object(){return Err(bad("reference phai la object"));}
            info["reference"]=json!(json!({"type":3,"data":reference.to_string()}).to_string());
            let leg=json!({"st":1,"ts":reference["ts"],"id":reference["id"]});decor=json!({"fw":{"pmsg":leg,"rmsg":leg,"fwLvl":reference["fwLvl"]}});
        }
        let mut body=json!({"ttl":ttl,"msgType":"1","totalIds":dests.len(),"msgInfo":info.to_string(),"decorLog":decor.to_string()});
        if kind=="group"{body["grids"]=json!(dests.iter().map(|d|json!({"clientId":client_id,"grid":d,"ttl":ttl})).collect::<Vec<_>>());}
        else{body["toIds"]=json!(dests.iter().map(|d|json!({"clientId":client_id,"toUid":d,"ttl":ttl})).collect::<Vec<_>>());body["imei"]=json!(chat.device());}
        let data=chat.request(true,FILES,if kind=="group"{"/api/group/mforward"}else{"/api/message/mforward"},body).await.map_err(send::upstream)?;
        return Ok(json!({"results":[data]}));
    }
    let thread=id(input,"thread_id")?;
    if action=="mark_seen"{return seen(receive,kind,&thread,ids(&input["msg_ids"])?).await;}
    let (host,path)=match (action,kind=="group"){
        ("undo_message",false)=>(CHAT,"/api/message/undo"),("undo_message",true)=>(GROUP,"/api/group/undomsg"),
        ("delete_message",false)=>(CHAT,"/api/message/delete"),("delete_message",true)=>(GROUP,"/api/group/deletemsg"),
        ("send_typing_event",false)=>(CHAT,"/api/message/typing"),("send_typing_event",true)=>(GROUP,"/api/group/typing"),
        ("quote_message",false)=>(CHAT,"/api/message/quote"),("quote_message",true)=>(GROUP,"/api/group/quote"),
        ("add_reaction",false)=>("","/api/message/reaction"),("add_reaction",true)=>("","/api/group/reaction"),_=>return Err(error(StatusCode::NOT_IMPLEMENTED,"chua_trien_khai")),
    };
    let mut body=json!({});body[if kind=="group"{"grid"}else{"toid"}]=json!(thread);
    let mut reaction_info: Option<(String, String, String)> = None;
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
            body["message"]=json!(id(input,"text")?);body["clientId"]=json!(new_client_id());body["qmsgOwner"]=json!(id(input,"qmsg_owner")?);body["qmsgId"]=input["msg_id"].clone();id(input,"msg_id")?;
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
            }else{body["imei"]=json!(chat.device());if input.get("ttl").is_some(){body["qmsgTTL"]=json!(ttl(input)?);}}
            // 27/11: hội thoại bật «tin tự xoá» mà trả lời không kèm ttl ⇒ Zalo báo «phiên bản chưa hỗ trợ Tin nhắn tự xóa» (đo trên app thật).
            let conv_ttl=chat.conversation_ttl(&thread).await;if conv_ttl>0{body["ttl"]=json!(conv_ttl);}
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
    let data=chat.request(true,reaction_host.as_deref().unwrap_or(host),path,body).await.map_err(send::upstream)?;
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
    Ok(data)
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
    let receive = match send::receiving(&app, &request) { Ok(r) => r, Err(e) => return e };
    let body = match send::body(request).await { Ok(v) => v, Err(e) => return e };
    let kind = match send::kind(&body) { Ok(v) => v, Err(e) => return e };
    let msg_ids = match ids(&body["msg_ids"]) { Ok(v) => v, Err(e) => return e };
    match seen(&receive, kind, &id, msg_ids).await {
        Ok(data) => Json(json!({"ok": true, "data": data})).into_response(),
        Err(e) => e,
    }
}

/// Xoá viewer-key đệm (zcloud/zfamily, cả hai đường native + multistep) của một uid.
/// Gọi khi đăng xuất / xoá / đổi tài khoản để không giữ khoá của phiên đã bỏ.
pub(super) fn clear_viewer_caches_for_uid(uid: &str) {
    native::clear_viewer_cache_for_uid(uid);
    multistep::clear_viewer_cache_for_uid(uid);
}
