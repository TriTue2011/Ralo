use std::sync::Arc;
use axum::{Json,body::to_bytes,extract::{State,Path,Request},http::StatusCode,response::{IntoResponse,Response}};
use serde_json::{Value,json};
use super::{App,authenticated,error,MAX_JSON};
use crate::{receive::Receive,zalo::chat::{self,Sent}};

pub(super) fn receiving(app:&App,request:&Request)->Result<Arc<Receive>,Response> {
    if !authenticated(app,request.headers()){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
    if !app.zalo.has_session(){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"));}
    app.zalo.receive().ok_or_else(||error(StatusCode::SERVICE_UNAVAILABLE,"kho_nhan_tin_chua_san_sang"))
}
pub(super) async fn body(request:Request)->Result<Value,Response> {
    let raw=to_bytes(request.into_body(),MAX_JSON).await.map_err(|_|error(StatusCode::PAYLOAD_TOO_LARGE,"json_qua_lon"))?;
    let value:Value=serde_json::from_slice(&raw).map_err(|_|error(StatusCode::BAD_REQUEST,"json_khong_hop_le"))?;
    if !value.is_object(){return Err(bad("json_phai_la_object"));}Ok(value)
}
pub(super) fn bad(code:&str)->Response {error(StatusCode::BAD_REQUEST,code)}
pub(super) fn upstream(e:chat::Error)->Response {error(if matches!(e,chat::Error::LoggedOut){StatusCode::UNAUTHORIZED}else{StatusCode::BAD_GATEWAY},&e.to_string())}
pub(super) fn kind(body:&Value)->Result<&str,Response> {
    match body.get("type").and_then(Value::as_str).unwrap_or(if body.get("type").is_none(){"user"}else{""}) {
        "user"=>Ok("user"),"group"=>Ok("group"),_=>Err(bad("type phai la user|group")),
    }
}
pub(super) fn ttl(body:&Value)->Result<u64,Response> {
    body.get("ttl").filter(|v|!v.is_null()).map_or(Ok(0),|v|chat::integer(v).ok_or_else(||bad("ttl phai la so nguyen khong am")))
}
pub(super) fn text<'a>(body:&'a Value,key:&str)->Result<&'a str,Response> {
    body.get(key).filter(|v|!v.is_null()).map_or(Ok(""),|v|v.as_str().ok_or_else(||bad(&format!("{key} phai la chuoi"))))
}
fn options(body:&Value)->Result<(),Response> {
    if let Some(value)=body.get("recall_after").filter(|v|!v.is_null()&&*v!=""&&*v!=false){
        let seconds=value.as_f64().or_else(||value.as_str()?.trim().parse::<f64>().ok()).filter(|v|v.is_finite()).ok_or_else(||bad("recall_after phai la so giay (0 = khong hen)"))?;
        if !(0.0..=86400.0).contains(&seconds){return Err(bad("recall_after phai trong 0..86400 giay"));}
        if seconds.trunc()>0.0{return Err(error(StatusCode::NOT_IMPLEMENTED,"chua_trien_khai"));}
    }
    if text(body,"format")?.trim().to_lowercase().as_str()!="plain" && !text(body,"format")?.is_empty(){return Err(bad("format chua ho tro (plain)"));}
    let disabled=|v:&Value|v.is_null()||v==false||v==0||v.as_str().is_some_and(|s|matches!(s.trim().to_lowercase().as_str(),""|"0"|"false"|"off"|"no"|"none"));
    if ["auto_emphasis","emoji","zalo_emoji","ai_markup","auto_emoji","style"].iter().any(|k|body.get(k).is_some_and(|v|!disabled(v))) {
        return Err(error(StatusCode::NOT_IMPLEMENTED,"chua_trien_khai"));
    }Ok(())
}
fn styles(body:&Value,message:&str)->Result<Option<Value>,Response> {
    let Some(styles)=body.get("styles").filter(|v|!v.is_null())else{return Ok(None)};
    let list=styles.as_array().ok_or_else(||bad("styles phai la danh sach"))?;
    if list.len()>200{return Err(bad("styles phai la danh sach (toi da 200 muc)"));}
    let mut out=Vec::new();
    for style in list {
        let start=chat::integer(&style["start"]);let len=chat::integer(&style["len"]);
        if !style.is_object()||start.zip(len).is_none_or(|(s,l)|l==0||s.checked_add(l).is_none_or(|end|end>message.encode_utf16().count() as u64))||!style["st"].is_string(){return Err(bad("styles khong hop le"));}
        let tokens:Vec<_>=style["st"].as_str().unwrap().split(',').map(str::trim).filter(|s|!s.is_empty()).collect();
        if tokens.is_empty()||tokens.iter().any(|s|!matches!(*s,"b"|"i"|"u"|"s"|"f_13"|"f_18"|"c_db342e"|"c_f27806"|"c_f7b503"|"c_15a85f"|"lst_1"|"lst_2"|"ind_10"|"ind_20"|"ind_30"|"ind_40")){return Err(bad("ma style khong hop le"));}
        out.push(json!({"start":start.unwrap(),"len":len.unwrap(),"st":tokens.join(",")}));
    }Ok(if out.is_empty(){None}else{Some(json!(out))})
}

pub(super) async fn record(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str)->Result<Value,Response> {
    let mid=crate::store::first(&sent.data,&["msgId","msgID","messageId"]);
    let local=json!({"id":mid,"client_id":sent.client_id.to_string(),"sender_id":receive.chat.own(),"sender_name":"Tôi","text":text,
        "time":crate::auth::now() as u64,"kind":message_kind,"direction":"out","is_self":true,"file_name":filename,
        "raw":{"msgId":mid,"cliMsgId":sent.client_id.to_string(),"uidFrom":receive.chat.own(),"ts":sent.client_id}});
    let store=receive.ingress.store.clone();let k=kind.to_owned();let t=id.to_owned();let m=local.clone();
    if !matches!(tokio::task::spawn_blocking(move ||store.record(&k,&t,&m)).await,Ok(Ok(_))){return Err(error(StatusCode::SERVICE_UNAVAILABLE,"da_gui_nhung_khong_luu_duoc_tin"));}
    receive.ingress.events.publish_for(&receive.chat.own(),json!({"type":"message","thread_type":kind,"thread_id":id,"msg":local,"stranger":false,"received_at":crate::auth::now()}));
    Ok(json!({"ok":true,"data":sent.data,"message":local,"recall_at":null}))
}
pub(super) async fn send(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let message=match text(&body,"message"){Ok(v)=>v.trim(),Err(e)=>return e};
    if message.is_empty(){return bad("message rong");}
    if let Err(e)=options(&body){return e;}
    let ttl=match ttl(&body){Ok(v)=>v,Err(e)=>return e};
    let mentions=if kind=="group"{match chat::mentions(message,&body["mentions"]){Ok(v)=>v,Err(e)=>return bad(e)}}else{Vec::new()};
    let styles=match styles(&body,message){Ok(v)=>v,Err(e)=>return e};
    match receive.chat.send_text(kind,&id,message,ttl,mentions,styles).await {
        Ok(sent)=>{
            match record(&receive,kind,&id,sent,"text",message,"").await {
                Ok(mut value)=>{value["ai_style"]=json!(false);Json(value).into_response()},Err(e)=>e,
            }
        },Err(e)=>upstream(e),
    }
}
pub(super) async fn sendlink(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let link=match text(&body,"link"){Ok(v)=>v.trim(),Err(e)=>return e};
    if link.is_empty(){return bad("link rong");}
    for key in ["message","title","desc","thumbnail","thumb"]{if let Err(e)=text(&body,key){return e;}}
    if let Err(e)=options(&body){return e;}
    let ttl=match ttl(&body){Ok(v)=>v,Err(e)=>return e};
    match receive.chat.send_link(kind,&id,&body,ttl).await {
        Ok(sent)=>{let message=text(&body,"message").unwrap();
            match record(&receive,kind,&id,sent,"text",if message.is_empty(){link}else{message},"").await {Ok(value)=>Json(value).into_response(),Err(e)=>e}},
        Err(e)=>upstream(e),
    }
}
fn photo_bundle(fields:&std::collections::HashMap<String,String>)->Result<Value,Response>{
    let keys=["groupLayoutId","totalItemInGroup","isGroupLayout","idInGroup"];
    if !keys.iter().any(|k|fields.contains_key(*k)){return Ok(json!({}));}
    if !keys.iter().all(|k|fields.contains_key(*k)){return Err(bad("photo_bundle thieu truong"));}
    let number=|key:&str|fields[key].parse::<u64>().map_err(|_|bad("photo_bundle phai la so"));
    let total=number("totalItemInGroup")?;let layout=number("isGroupLayout")?;let index=number("idInGroup")?;
    if fields["groupLayoutId"].is_empty()||total<2||layout!=1||index>=total{return Err(bad("photo_bundle khong hop le"));}
    Ok(json!({"groupLayoutId":fields["groupLayoutId"],"totalItemInGroup":total,"isGroupLayout":layout,"idInGroup":index}))
}
pub(super) async fn sendfile(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    if let Err(e)=options(&input){return e;}
    let Some(file)=attachment.files.get("file")else{return bad("thieu file (field 'file')")};
    if file.filename.trim().is_empty(){return bad("dinh kem: thieu ten file");}
    if file.data.is_empty(){return bad("file rong (0 byte)");}
    let requested=text(&input,"kind").unwrap_or("");if !matches!(requested,""|"file"|"photo"|"video"){return bad("kind phai la file|photo|video");}
    let extension=file.filename.rsplit_once('.').map(|(_,s)|s.to_lowercase()).unwrap_or_default();
    let photo=requested=="photo"&&(matches!(extension.as_str(),"jpg"|"jpeg"|"png"|"webp")||(extension.is_empty()&&matches!(file.mime.as_str(),"image/jpeg"|"image/png"|"image/webp")));
    let video=!photo&&matches!(extension.as_str(),"mp4"|"mov"|"m4v"|"webm"|"mkv"|"3gp");
    if photo {
        if file.data.len()>super::attachment::MAX_PHOTO{return bad("anh qua lon (>25MB)");}
        if !matches!(crate::zalo::image_size::format(&file.data),Some("jpg"|"png"|"webp")){return bad("file khong phai anh that (JPEG/PNG/WebP)");}
    }
    let mut params=match photo_bundle(&attachment.fields){Ok(v)=>v,Err(e)=>return e};
    let number=|key:&str|attachment.fields.get(key).and_then(|v|v.parse::<u64>().ok()).unwrap_or(0);
    let (mut width,mut height)=(number("width"),number("height"));
    if photo&&(width==0||height==0){let size=crate::zalo::image_size::image_size(&file.data);width=size.0 as u64;height=size.1 as u64;}
    let thumb=attachment.files.get("thumb").filter(|p|crate::zalo::image_size::format(&p.data)==Some("jpg"));
    if thumb.is_some_and(|p|p.data.len()>super::attachment::MAX_PHOTO){return bad("anh qua lon (>25MB)");}
    let ttl=match ttl(&input){Ok(0)=>receive.chat.conversation_ttl(&id).await,Ok(n)=>n,Err(e)=>return e};
    let caption=text(&input,"desc").unwrap_or("").trim().chars().take(4000).collect::<String>();
    let result=if photo {
        params["width"]=json!(width);params["height"]=json!(height);params["desc"]=json!(caption);if ttl>0{params["ttl"]=json!(ttl);}
        receive.chat.send_photo(kind,&id,&file.filename,&file.mime,&file.data,params).await
    }else if video {
        receive.chat.send_video_file(kind,&id,&file.filename,&file.data,ttl,&caption,width,height,number("duration"),thumb.map(|p|p.data.as_slice())).await
    }else{receive.chat.send_file(kind,&id,&file.filename,&file.data,ttl).await};
    match result {
        Ok(sent)=>match record(&receive,kind,&id,sent,if photo{"photo"}else if video{"video"}else{"file"},if (photo||video)&&!caption.is_empty(){&caption}else{&file.filename},&file.filename).await{Ok(v)=>Json(v).into_response(),Err(e)=>e},
        Err(e)=>upstream(e),
    }
}
pub(super) async fn sendvoice(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let mut attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    if let Err(e)=options(&input){return e;}
    let Some(file)=attachment.files.remove("file")else{return bad("thieu file (field 'file')")};
    if file.filename.trim().is_empty(){return bad("dinh kem: thieu ten file");}
    if file.data.is_empty(){return bad("file rong (0 byte)");}
    let (aac,converted)=match crate::zalo::voice::ensure_aac(file.data,receive.valid.clone()).await {
        Ok(result)=>result,Err(e)=>return error(StatusCode::BAD_GATEWAY,&format!("khong_chuyen_duoc_sang_aac: {e}")),
    };
    let ttl=receive.chat.conversation_ttl(&id).await;
    match receive.chat.send_voice(kind,&id,&aac,ttl).await {
        Ok((sent,url))=>match record(&receive,kind,&id,sent,"voice","voice.aac","voice.aac").await {
            Ok(mut value)=>{value["voice_url"]=json!(url);value["converted_to_aac"]=json!(converted);value["note"]=json!("AAC-LC mono 16 kHz ADTS; asyncfile/upload, file_done, forward msgType=3.");Json(value).into_response()},Err(e)=>e,
        },Err(e)=>upstream(e),
    }
}
