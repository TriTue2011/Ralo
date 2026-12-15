use std::sync::Arc;
use axum::{Json,extract::{State,Path,Request},http::StatusCode,response::{IntoResponse,Response}};
use serde_json::{Value,json};
use super::{App,authenticated,error,MAX_JSON};
use crate::{receive::Receive,zalo::{chat::{self,Sent},recall,rich_text}};

pub(super) fn receiving(app:&App,request:&Request)->Result<Arc<Receive>,Response> {
    if !authenticated(app,request.headers()){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
    super::account_mode::require(app.zalo.mode(), "send")?;
    if !app.zalo.has_session(){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"));}
    app.zalo.receive().ok_or_else(||error(StatusCode::SERVICE_UNAVAILABLE,"kho_nhan_tin_chua_san_sang"))
}
pub(super) async fn body(request:Request)->Result<Value,Response> {
    let raw=super::read_body(request.into_body(),MAX_JSON).await.map_err(|e|e.response("json_qua_lon"))?;
    let value:Value=serde_json::from_slice(&raw).map_err(|_|error(StatusCode::BAD_REQUEST,"json_khong_hop_le"))?;
    if !value.is_object(){return Err(bad("json_phai_la_object"));}Ok(value)
}
pub(super) fn bad(code:&str)->Response {error(StatusCode::BAD_REQUEST,code)}
pub(super) fn upstream(e:chat::Error)->Response {
    // Giới hạn tra cứu theo số điện thoại của Zalo (lỗi 312/313 — xem RALO-TRIEN-KHAI-1-12):
    // trả 429 để webui/client lùi lại thay vì nhận 502 chung chung. 60 giây theo quy ước
    // RateLimited(60) ở contacts.rs; expireTs trong thân lỗi đã bị crypto::postlogin bỏ
    // nên chưa truyền được (chưa kiểm hình dạng thật của thân lỗi 312/313 trên tài khoản thật).
    if let chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(code)) | crate::zalo::crypto::Error::Inner(Some(code))) = &e {
        if *code == 312 || *code == 313 {
            return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":"tim_kiem_sdt_bi_gioi_han","retry_after_seconds":60}))).into_response();
        }
    }
    error(if matches!(e,chat::Error::LoggedOut){StatusCode::UNAUTHORIZED}else{StatusCode::BAD_GATEWAY},&e.to_string())
}
pub(super) fn upstream_for_ttl(e:chat::Error,explicit_ttl:bool)->Response {
    if !explicit_ttl || matches!(e,chat::Error::LoggedOut) { return upstream(e); }
    if let chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(code)) | crate::zalo::crypto::Error::Inner(Some(code))) = &e {
        if *code == 312 || *code == 313 {
            return upstream(e);
        }
    }
    error(StatusCode::BAD_GATEWAY,&format!("Zalo từ chối thời lượng tự xoá hoặc yêu cầu gửi tin: {e}"))
}
pub(super) fn kind(body:&Value)->Result<&str,Response> {
    match body.get("type").and_then(Value::as_str).unwrap_or(if body.get("type").is_none(){"user"}else{""}) {
        "user"=>Ok("user"),"group"=>Ok("group"),_=>Err(bad("type phai la user|group")),
    }
}
pub(super) fn explicit_ttl(body:&Value)->Result<(u64,bool),Response> {
    if let Some(v)=body.get("tu_xoa_sau").filter(|v|!v.is_null() && v.as_str().is_none_or(|s|!s.trim().is_empty())) {
        let ms=crate::auto_delete::duration(v).and_then(|n|n.checked_mul(1000).ok_or("Thời lượng quá lớn")).map_err(bad)?;
        return Ok((ms, ms>0));
    }
    if let Some(v)=body.get("ttl").filter(|v|!v.is_null() && v.as_str().is_none_or(|s|!s.trim().is_empty())) {
        let ms=chat::integer(v).ok_or_else(||bad("ttl phai la so nguyen khong am"))?;
        return Ok((ms, ms>0));
    }
    Ok((0,false))
}
/// Như `explicit_ttl`, nhưng cờ trả về = người gọi CÓ nêu `ttl`/`tu_xoa_sau`, kể cả 0 («không tự xoá»).
/// Dùng để quyết định có kế thừa tự xoá của hội thoại không; `explicit_ttl` giữ nghĩa «ttl > 0» cho việc quy lỗi máy chủ.
pub(super) fn explicit_ttl_given(body:&Value)->Result<(u64,bool),Response> {
    let (ms,_)=explicit_ttl(body)?;
    let given=["tu_xoa_sau","ttl"].iter().any(|k|body.get(*k).is_some_and(|v|!v.is_null() && v.as_str().is_none_or(|s|!s.trim().is_empty())));
    Ok((ms,given))
}
fn parse_ralo_auto_delete(body: &Value) -> Result<(u64, String), Response> {
    let seconds = match body.get("ralo_tu_xoa_sau") {
        Some(v) if !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()) => {
            crate::auto_delete::duration(v).map_err(bad)?
        }
        _ => 0,
    };
    let mode = match body.get("ralo_che_do") {
        None | Some(Value::Null) => "auto".to_owned(),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                "auto".to_owned()
            } else if matches!(t, "auto" | "hai_phia" | "phia_toi" | "thu_hoi") {
                t.to_owned()
            } else {
                return Err(bad("ralo_che_do phải là auto, hai_phia, phia_toi hoặc thu_hoi"));
            }
        }
        Some(_) => return Err(bad("ralo_che_do phải là auto, hai_phia, phia_toi hoặc thu_hoi")),
    };
    Ok((seconds, mode))
}
async fn attach_ralo_auto_delete(
    deletion: &Arc<crate::auto_delete::Scheduler>,
    kind: &str,
    thread_id: &str,
    resp: &mut Value,
    ralo_seconds: u64,
    ralo_mode: &str,
) {
    if ralo_seconds == 0 {
        return;
    }
    let Some(local_msg) = resp.get("message").filter(|v| v.is_object()).cloned() else {
        return;
    };
    let deletion = Arc::clone(deletion);
    let k = kind.to_owned();
    let t = thread_id.to_owned();
    let mode = ralo_mode.to_owned();
    let at = crate::auth::now() + ralo_seconds as f64;
    if let Ok(Ok(job)) = tokio::task::spawn_blocking(move || {
        deletion.add_for_own(&k, &t, local_msg, at, &mode, true)
    })
    .await
    {
        resp["ralo_auto_delete"] = job;
    }
}
pub(super) fn text<'a>(body:&'a Value,key:&str)->Result<&'a str,Response> {
    body.get(key).filter(|v|!v.is_null()).map_or(Ok(""),|v|v.as_str().ok_or_else(||bad(&format!("{key} phai la chuoi"))))
}
#[allow(dead_code)]
pub(super) async fn record(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str)->Result<Value,Response> {
    record_with_ttl(receive,kind,id,sent,message_kind,text,filename,0).await
}
pub(super) async fn record_with_ttl(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str,ttl:u64)->Result<Value,Response> {
    record_full(receive,kind,id,sent,message_kind,text,filename,0,ttl,None,&[]).await
}
async fn record_with_recall(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str,recall_after:u64,ttl:u64)->Result<Value,Response> {
    record_full(receive,kind,id,sent,message_kind,text,filename,recall_after,ttl,None,&[]).await
}
/// Như Zalo gửi cho bên NHẬN (raw.content.params): ảnh gửi theo album phải giữ vị trí album trong bản ghi tự gửi, không thì
/// giao diện bên GỬI hiện từng ảnh rời (đo 27/11: 3 ảnh go2rtc HA gửi — bên nhận có group_layout_id, bên gửi raw chỉ 4 khoá).
fn album_params(bundle:&Value)->Option<Value>{
    bundle.get("groupLayoutId").filter(|v|v.as_str().is_some_and(|s|!s.is_empty())).map(|gid|json!({"params":{
        "group_layout_id":gid,"id_in_group":bundle["idInGroup"],"total_item_in_group":bundle["totalItemInGroup"],"is_group_layout":bundle["isGroupLayout"]}}))
}
/// `mentions`: đúng danh sách đã gửi lên Zalo (mentionInfo) — bản ghi tự gửi phải mang như tin nhận (ingress `mentions`), không thì giao diện
/// không tô màu/không bấm được @Tên trong tin của mình (chủ máy 29/11: «tôi đánh mới cũng bị»).
async fn record_full(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str,recall_after:u64,ttl:u64,content:Option<Value>,mentions:&[Value])->Result<Value,Response> {
    let mid=crate::store::first(&sent.data,&["msgId","msgID","messageId","globalMsgId"]);
    let mut local=json!({"id":mid,"client_id":sent.client_id.to_string(),"sender_id":receive.chat.own(),"sender_name":"Tôi","text":text,
        "time":crate::auth::now() as u64,"kind":message_kind,"direction":"out","is_self":true,"file_name":filename,"file_url":sent.file_url.clone().map_or(Value::Null,|u|json!(u)),
        "raw":{"msgId":mid,"cliMsgId":sent.client_id.to_string(),"uidFrom":receive.chat.own(),"ts":sent.client_id}});
    if ttl>0 { local["ttl"]=json!(ttl); }
    if let Some(thumb)=&sent.thumb_url { local["thumb_url"]=json!(thumb); }
    if let Some(content)=content { local["raw"]["content"]=content; }
    if !mentions.is_empty() { local["mentions"]=json!(mentions); local["raw"]["mentions"]=json!(mentions); }
    let store=receive.ingress.store.clone();let k=kind.to_owned();let t=id.to_owned();let m=local.clone();
    if !matches!(tokio::task::spawn_blocking(move ||store.record(&k,&t,&m)).await,Ok(Ok(_))){return Err(error(StatusCode::SERVICE_UNAVAILABLE,"da_gui_nhung_khong_luu_duoc_tin"));}
    receive.ingress.events.publish_for(&receive.chat.own(),json!({"type":"message","thread_type":kind,"thread_id":id,"msg":local,"stranger":false,"received_at":crate::auth::now()}));
    let recall_at=if recall_after>0 {
        receive.recall.add(kind,id,&mid,&sent.client_id.to_string(),recall_after)
    } else { None };
    Ok(json!({"ok":true,"data":sent.data,"message":local,"recall_at":recall_at}))
}
fn render_rich_text(raw_msg_in:&str,body:&Value)->Result<(String,Option<Vec<Value>>,bool),Response> {
    let fmt_in=match text(body,"format"){Ok(v)=>v.trim().to_lowercase(),Err(e)=>return Err(e)};
    let mut fmt=if fmt_in.is_empty(){"plain".to_owned()}else{fmt_in};
    if !matches!(fmt.as_str(),"plain"|"markdown"){return Err(bad("format phải là plain hoặc markdown"));}
    let mut auto_emoji=rich_text::parse_auto_emoji_flag(body.get("auto_emoji"));
    let has_styles=body.get("styles").is_some_and(rich_text::has_non_empty_styles);
    let ai_markup_val=body.get("ai_markup");
    let ai_markup_present=ai_markup_val.is_some_and(|v|!v.is_null()&&*v!=false&&*v!=0&&v.as_str()!=Some(""));
    let mut raw_msg=raw_msg_in.to_owned();
    let mut ai_used=false;
    let style_parsed=if ai_markup_present&&!has_styles {
        match rich_text::use_ai_markup(&raw_msg,ai_markup_val.unwrap(),body.get("style"),auto_emoji,fmt=="markdown") {
            Ok(outcome)=>{
                ai_used=outcome.accepted;raw_msg=outcome.text;fmt=outcome.format.to_owned();auto_emoji=outcome.auto_emoji;outcome.style
            }
            Err(e)=>return Err(bad(&e)),
        }
    } else {
        match rich_text::normalize_style(body.get("style")) {Ok(s)=>s,Err(e)=>return Err(bad(&e))}
    };
    let emphasis=match rich_text::normalize_emphasis(body.get("auto_emphasis")){Ok(v)=>v,Err(e)=>return Err(bad(&e))};
    let emoji_present=body.get("emoji").is_some_and(|v|!v.is_null()&&*v!=false&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
    let zalo_emoji_present=body.get("zalo_emoji").is_some_and(|v|!v.is_null()&&*v!=false&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
    let need_render=fmt!="plain"||emphasis.is_some()||has_styles||emoji_present||zalo_emoji_present||rich_text::style_is_active(&style_parsed)||auto_emoji;
    let (message,styles)=if need_render {
        match rich_text::render(&raw_msg,&fmt,emphasis,body.get("styles"),body.get("emoji"),auto_emoji,body.get("zalo_emoji"),&style_parsed) {
            Ok((rendered,list))=>(rendered,if list.is_empty(){None}else{Some(list)}),
            Err(e)=>return Err(bad(&e)),
        }
    } else {
        (raw_msg.trim().to_owned(),None)
    };
    if message.trim().is_empty(){return Err(bad("message rong"));}
    Ok((message,styles,ai_used))
}
pub(super) async fn send(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_send(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let raw_msg_in=match text(&body,"message"){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let (ralo_seconds,ralo_mode)=match parse_ralo_auto_delete(&body){Ok(v)=>v,Err(e)=>return e};
    let (message,styles_vec,ai_used)=match render_rich_text(raw_msg_in,&body){Ok(v)=>v,Err(e)=>return e};
    let styles=styles_vec.map(Value::Array);
    let (explicit,had_explicit_ttl)=match explicit_ttl(&body){Ok(v)=>v,Err(e)=>return e};
    let ttl=if explicit>0{explicit}else{receive.chat.conversation_ttl(&id).await};   // hội thoại bật «tin tự xoá»: MỌI loại tin mang ttl của nó (chủ máy 27/11)
    let mentions=if kind=="group"{match chat::mentions(&message,&body["mentions"]){Ok(v)=>v,Err(e)=>return bad(e)}}else{Vec::new()};
    if message.encode_utf16().count()>chat::SEND_TEXT_MAX_CHARS{return bad("tin_vuot_150000_ky_tu");}
    let outcome=receive.chat.send_text(kind,&id,&message,ttl,mentions,styles).await;
    let total=outcome.total;
    let sent_count=outcome.sent.len();
    // Tin dài chia nhiều đoạn: lưu từng đoạn vào kho (mỗi đoạn một mã tin riêng);
    // đoạn đã tới Zalo được lưu ngay cả khi đoạn sau lỗi (RALO-TRIEN-KHAI-2-4).
    let mut saved:Vec<Value>=Vec::new();
    let mut last:Option<Value>=None;
    for part in outcome.sent {
        match record_full(&receive,kind,&id,part.sent,"text",&part.text,"",recall_after,ttl,None,&part.mentions).await {
            Ok(mut value)=>{
                attach_ralo_auto_delete(&app.zalo.deletion,kind,&id,&mut value,ralo_seconds,&ralo_mode).await;
                saved.push(value["message"].clone());
                last=Some(value);
            },
            Err(e)=>return e,
        }
    }
    match outcome.error {
        None=>match last {
            Some(mut value)=>{value["ai_style"]=json!(ai_used);if total>1{value["parts"]=json!(total);}Json(value).into_response()},
            None=>bad("message rong"),
        },
        Some(e)=>if saved.is_empty() {upstream_for_ttl(e,had_explicit_ttl)} else {
            // Đã gửi được một phần: trả lỗi kèm bản ghi các đoạn đã lưu + phần chưa gửi,
            // để phía gọi retry chỉ gửi phần còn lại, không gửi trùng đoạn đã tới Zalo.
            let status=if matches!(e,chat::Error::LoggedOut){StatusCode::UNAUTHORIZED}else{StatusCode::BAD_GATEWAY};
            (status,Json(json!({"error":e.to_string(),"partial":true,"sent":saved,"sent_parts":sent_count,"parts":total,"remaining":chat::unsent_text(&message,sent_count),"ai_style":ai_used}))).into_response()
        },
    }
}
pub(super) async fn sendlink(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendlink(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let link=match text(&body,"link"){Ok(v)=>v.trim(),Err(e)=>return e};
    if link.is_empty(){return bad("link rong");}
    for key in ["message","title","desc","thumbnail","thumb"]{if let Err(e)=text(&body,key){return e;}}
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let (ralo_seconds,ralo_mode)=match parse_ralo_auto_delete(&body){Ok(v)=>v,Err(e)=>return e};
    let (explicit,had_explicit_ttl)=match explicit_ttl(&body){Ok(v)=>v,Err(e)=>return e};
    let ttl=if explicit>0{explicit}else{receive.chat.conversation_ttl(&id).await};   // hội thoại bật «tin tự xoá»: MỌI loại tin mang ttl của nó (chủ máy 27/11)
    match receive.chat.send_link(kind,&id,&body,ttl).await {
        Ok(sent)=>{let message=text(&body,"message").unwrap();
            match record_with_recall(&receive,kind,&id,sent,"text",if message.is_empty(){link}else{message},"",recall_after,ttl).await {
                Ok(mut value)=>{
                    attach_ralo_auto_delete(&app.zalo.deletion,kind,&id,&mut value,ralo_seconds,&ralo_mode).await;
                    Json(value).into_response()
                },
                Err(e)=>e
            }},
        Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}
pub(super) async fn sendcontact(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendcontact(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let contact_id=match text(&body,"contact_id"){Ok(v)=>v.trim(),Err(e)=>return e};
    if contact_id.is_empty(){return bad("contact_id rong");}
    for key in ["name","avatar","qr_code_url","oa_short_link","g_contact_id"]{if let Err(e)=text(&body,key){return e;}}
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let (ralo_seconds,ralo_mode)=match parse_ralo_auto_delete(&body){Ok(v)=>v,Err(e)=>return e};
    let (explicit,had_explicit_ttl)=match explicit_ttl(&body){Ok(v)=>v,Err(e)=>return e};
    let ttl=if explicit>0{explicit}else{receive.chat.conversation_ttl(&id).await};   // hội thoại bật «tin tự xoá»: MỌI loại tin mang ttl của nó (chủ máy 27/11)
    let name=text(&body,"name").unwrap().trim();
    let avatar=text(&body,"avatar").unwrap().trim();
    let qr=text(&body,"qr_code_url").unwrap().trim();
    let oa=text(&body,"oa_short_link").unwrap().trim();
    let g_contact=text(&body,"g_contact_id").unwrap().trim();
    match receive.chat.send_contact(kind,&id,contact_id,qr,oa,if g_contact.is_empty(){None}else{Some(g_contact)},ttl).await {
        Ok(sent)=>{
            // Bản ghi tự gửi mang đúng dạng PC `_sendContact`: content {action: "recommened.user"
            // (đúng lỗi chính tả PC), description: JSON {qrCodeUrl}, params: userId, thumb, title}.
            let title=if name.is_empty(){contact_id}else{name};
            let content=json!({"action":"recommened.user","description":json!({"qrCodeUrl":qr}).to_string(),"params":contact_id,"thumb":avatar,"title":title});
            match record_full(&receive,kind,&id,sent,"contact",title,"",recall_after,ttl,Some(content),&[]).await {
                Ok(mut value)=>{
                    attach_ralo_auto_delete(&app.zalo.deletion,kind,&id,&mut value,ralo_seconds,&ralo_mode).await;
                    Json(value).into_response()
                },
                Err(e)=>e
            }
        },
        Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}
#[cfg(test)]
pub(super) fn album_params_for_test(bundle:&Value)->Option<Value>{album_params(bundle)}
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
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendfile(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(input.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let (ralo_seconds,ralo_mode)=match parse_ralo_auto_delete(&input){Ok(v)=>v,Err(e)=>return e};
    let Some(file)=attachment.files.get("file")else{return bad("thieu file (field 'file')")};
    if file.filename.trim().is_empty(){return bad("dinh kem: thieu ten file");}
    if file.data.is_empty(){return bad("file rong (0 byte)");}
    // Thống nhất với đường service upload_attachment: chặn đuôi thực thi và
    // MIME chứa ký tự điều khiển ở cả hai đường (B5; trước đây sendfile
    // không chặn gì ở bước này).
    if let Err(code)=super::upload_policy::validate_file_part(&file.filename,&file.mime){return bad(code);}
    let requested=text(&input,"kind").unwrap_or("");if !matches!(requested,""|"file"|"photo"|"video"){return bad("kind phai la file|photo|video");}
    let extension=super::upload_policy::extension_of(&file.filename);
    let photo=requested=="photo"&&(matches!(extension.as_str(),"jpg"|"jpeg"|"png"|"webp")||(extension.is_empty()&&matches!(file.mime.as_str(),"image/jpeg"|"image/png"|"image/webp")));
    let video=!photo&&matches!(extension.as_str(),"mp4"|"mov"|"m4v"|"webm"|"mkv"|"3gp");
    if photo {
        if file.data.len()>super::attachment::MAX_PHOTO{return bad("anh qua lon (>25MB)");}
        if !matches!(crate::zalo::image_size::format(&file.data),Some("jpg"|"png"|"webp")){return bad("file khong phai anh that (JPEG/PNG/WebP)");}
        // MIME khai báo của ảnh kiểm như đường service; ảnh thật đã qua
        // magic bytes ở trên.
        if let Err(code)=super::upload_policy::validate_image_mime(&file.mime){return bad(code);}
    }
    let mut params=match photo_bundle(&attachment.fields){Ok(v)=>v,Err(e)=>return e};
    let album=if photo{album_params(&params)}else{None};
    let number=|key:&str|attachment.fields.get(key).and_then(|v|v.parse::<u64>().ok()).unwrap_or(0);
    let (mut width,mut height)=(number("width"),number("height"));
    if photo&&(width==0||height==0){let size=crate::zalo::image_size::image_size(&file.data);width=size.0 as u64;height=size.1 as u64;}
    let thumb=attachment.files.get("thumb").filter(|p|crate::zalo::image_size::format(&p.data)==Some("jpg"));
    if thumb.is_some_and(|p|p.data.len()>super::attachment::MAX_PHOTO){return bad("anh qua lon (>25MB)");}
    let (explicit,had_explicit_ttl)=match explicit_ttl(&input){Ok(v)=>v,Err(e)=>return e};
    let mut duration=number("duration");
    let mut probed_thumb=None;
    if video&&(width==0||height==0||duration==0||thumb.is_none()){
        // Người gọi (vd. automation HA) không biết kích thước/thời lượng video thật, chỉ gửi tệp —
        // tự đo bằng ffprobe/ffmpeg như đường chuyển tiếp tệp nhận được (file_inbox.rs) đã làm.
        // Thiếu duration khiến Zalo từ chối gửi (error_code=114 "Tham số không hợp lệ").
        let (probed,thumb_bytes)=receive.file_inbox.probe_video(file.data.clone()).await;
        let size=|key:&str|crate::zalo::chat::integer(&probed[key]).unwrap_or(0);
        if width==0{width=size("width");} if height==0{height=size("height");} if duration==0{duration=size("duration");}
        if thumb.is_none(){probed_thumb=thumb_bytes;}
    }
    let ttl=if explicit>0{explicit}else{receive.chat.conversation_ttl(&id).await};
    let caption=text(&input,"desc").unwrap_or("").trim().chars().take(4000).collect::<String>();
    // zca-js/apis/sendMessage.js:282 gửi mentionInfo là chuỗi JSON cùng desc của ảnh nhóm.
    // Áp dụng cấu trúc này vào đường sendpt sẵn có của Ralo; cần chủ máy kiểm tra trên điện thoại.
    // pos/len tính theo UTF-16 của desc đã trim (cùng cách JS đếm).
    let mut sent_mentions:Vec<Value>=Vec::new();
    if photo&&kind=="group"{
        if let Some(raw)=attachment.fields.get("mentions").filter(|v|!v.trim().is_empty()){
            let list=match serde_json::from_str::<Value>(raw){Ok(v)=>v,Err(_)=>return bad("mentions phai la JSON danh sach")};
            sent_mentions=match chat::mentions(&caption,&list){Ok(v)=>v,Err(e)=>return bad(e)};
        }
    }
    let result=if photo {
        params["width"]=json!(width);params["height"]=json!(height);params["desc"]=json!(caption);if ttl>0{params["ttl"]=json!(ttl);}
        if !sent_mentions.is_empty(){params["mentionInfo"]=json!(Value::Array(sent_mentions.clone()).to_string());}
        receive.chat.send_photo(kind,&id,&file.filename,&file.mime,&file.data,params).await
    }else if video {
        let thumb_bytes=thumb.map(|p|p.data.as_slice()).or(probed_thumb.as_deref());
        receive.chat.send_video_file(kind,&id,&file.filename,&file.data,ttl,&caption,width,height,duration,thumb_bytes).await
    }else{receive.chat.send_file(kind,&id,&file.filename,&file.data,ttl).await};
    match result {
        Ok(sent)=>{
            let mid=crate::store::first(&sent.data,&["msgId","msgID","messageId","globalMsgId"]);
            let canonical_id=if mid.is_empty(){sent.client_id.to_string()}else{mid.clone()};
            let url=sent.file_url.as_deref().unwrap_or("");
            let _ = receive.file_inbox.save(kind, &id, &canonical_id, url, &file.data);
            match record_full(&receive,kind,&id,sent,if photo{"photo"}else if video{"video"}else{"file"},if (photo||video)&&!caption.is_empty(){&caption}else{&file.filename},&file.filename,recall_after,ttl,album,&sent_mentions).await{
                Ok(mut v)=>{
                    attach_ralo_auto_delete(&app.zalo.deletion,kind,&id,&mut v,ralo_seconds,&ralo_mode).await;
                    Json(v).into_response()
                },
                Err(e)=>e
            }
        },
        Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}
pub(super) async fn sendvoice(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendvoice(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let mut attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(input.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let (ralo_seconds,ralo_mode)=match parse_ralo_auto_delete(&input){Ok(v)=>v,Err(e)=>return e};
    let Some(file)=attachment.files.remove("file")else{return bad("thieu file (field 'file')")};
    if file.filename.trim().is_empty(){return bad("dinh kem: thieu ten file");}
    if file.data.is_empty(){return bad("file rong (0 byte)");}
    let (explicit,had_explicit_ttl)=match explicit_ttl(&input){Ok(v)=>v,Err(e)=>return e};
    let (aac,converted)=match crate::zalo::voice::ensure_aac(file.data,receive.valid.clone()).await {
        Ok(result)=>result,Err(e)=>return error(StatusCode::BAD_GATEWAY,&format!("khong_chuyen_duoc_sang_aac: {e}")),
    };
    let ttl=if explicit>0{explicit}else{receive.chat.conversation_ttl(&id).await};
    match receive.chat.send_voice(kind,&id,&aac,ttl).await {
        Ok((sent,url))=>match record_with_recall(&receive,kind,&id,sent,"voice","voice.aac","voice.aac",recall_after,ttl).await {
            Ok(mut value)=>{
                attach_ralo_auto_delete(&app.zalo.deletion,kind,&id,&mut value,ralo_seconds,&ralo_mode).await;
                value["voice_url"]=json!(url);value["converted_to_aac"]=json!(converted);value["note"]=json!("AAC-LC mono 16 kHz ADTS; asyncfile/upload, file_done, forward msgType=3.");Json(value).into_response()
            },Err(e)=>e,
        },Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}

fn mobile_upstream_error(err: crate::mobile::login::MobileError) -> Response {
    match err {
        crate::mobile::login::MobileError::Transport(message) if message.starts_with("chua_ro_da_gui client_id=") => {
            let cid = message.trim_start_matches("chua_ro_da_gui client_id=");
            (StatusCode::BAD_GATEWAY, Json(json!({
                "error": "chua_ro_da_gui",
                "delivery": "unknown",
                "client_id": cid,
                "message": "Chưa rõ đã gửi; hãy đối chiếu tin nhắn trước khi gửi lại"
            }))).into_response()
        }
        crate::mobile::login::MobileError::InvalidArgument(message) if message == "chua_ho_tro_dien_thoai" => {
            error(StatusCode::NOT_IMPLEMENTED, &message)
        }
        crate::mobile::login::MobileError::SessionExpired { .. } => error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
        other => error(StatusCode::BAD_GATEWAY, &other.to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn mobile_record_with_recall(
    app: &App,
    ingress: &crate::ingress::Ingress,
    kind: &str,
    canonical: &str,
    mut raw: Value,
    cid: i64,
    mid: &str,
    global_msg_id: i64,
    recall_after: u64,
    ralo_seconds: u64,
    ralo_mode: &str,
) -> Result<Value, Response> {
    let id_map = app.zalo.mobile.id_map();
    let session_uid = app.zalo.mobile.session_snapshot().map(|s| s.uid).unwrap_or(0);
    crate::mobile::id_map::canonicalize_mentions_and_quote(
        &mut raw,
        &id_map,
        session_uid,
        ingress.own_uid(),
    );
    let is_group = kind == "group";
    let key = if is_group { "groupMsgs" } else { "msgs" };
    let data = json!({ key: [raw] });
    let normalized = crate::ingress::messages(&data, ingress.own_uid()).into_iter().next();
    if ingress.handle_from(data, "mobile").await.is_err() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "da_gui_nhung_khong_luu_duoc_tin"));
    }
    let recall_at = if recall_after > 0 {
        let recall_mid = if !mid.is_empty() {
            mid.to_owned()
        } else if global_msg_id > 0 {
            global_msg_id.to_string()
        } else if cid > 0 {
            cid.to_string()
        } else {
            String::new()
        };
        let at = app
            .zalo
            .mobile
            .recall_queue()
            .add(kind, canonical, &recall_mid, &cid.to_string(), recall_after);
        if at.is_some() {
            app.zalo.start_mobile_local_workers();
        }
        at
    } else {
        None
    };
    let mut out = json!({
        "ok": true,
        "data": { "msgId": mid, "cliMsgId": cid.to_string() },
        "message": normalized,
        "delivery": "accepted",
        "client_id": cid.to_string(),
        "recall_at": recall_at
    });
    if ralo_seconds > 0 {
        attach_ralo_auto_delete(
            &app.zalo.deletion,
            kind,
            canonical,
            &mut out,
            ralo_seconds,
            ralo_mode,
        )
        .await;
        app.zalo.start_mobile_local_workers();
    }
    Ok(out)
}

struct ParsedMobileQuote {
    owner_id: i32,
    cli_msg_id: i64,
    global_msg_id: i64,
    ts_ms: i64,
    qmsg_type: String,
    wire_mt: i16,
    qmsg: String,
    attach_json: String,
    qmsg_ttl: i64,
}

impl ParsedMobileQuote {
    fn as_quote_data(&self) -> crate::mobile::msg_ops::QuoteData<'_> {
        crate::mobile::msg_ops::QuoteData {
            owner_id: self.owner_id,
            cli_msg_id: self.cli_msg_id,
            global_msg_id: self.global_msg_id,
            ts_ms: self.ts_ms,
            qmsg_type: &self.qmsg_type,
            qmsg: &self.qmsg,
            attach_json: &self.attach_json,
            qmsg_ttl: self.qmsg_ttl,
        }
    }

    fn raw_json(&self) -> Value {
        json!({
            "ownerId": (self.owner_id as u32).to_string(),
            "cliMsgId": self.cli_msg_id.to_string(),
            "globalMsgId": self.global_msg_id.to_string(),
            "cliMsgType": self.wire_mt,
            "ts": self.ts_ms,
            "msg": self.qmsg,
            "attach": self.attach_json,
        })
    }
}

fn parse_mobile_quote(
    app: &App,
    quote_val: &Value,
) -> Result<ParsedMobileQuote, Response> {
    let Some(obj) = quote_val.as_object() else {
        return Err(bad("quote phai la object"));
    };
    let global_msg_id = crate::mobile::msg_ops::json_i64_field(
        quote_val,
        &["msg_id", "msgId", "globalMsgId", "global_msg_id", "qmsg_id", "qmsgId"],
    );
    if global_msg_id <= 0 {
        return Err(bad("thieu msg_id trong quote"));
    }
    let raw_owner = ["owner_id", "ownerId", "uidFrom", "qmsg_owner", "qmsgOwner"]
        .iter()
        .filter_map(|k| obj.get(*k))
        .map(crate::zalo::cursor::text)
        .map(|s| s.trim().to_owned())
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if raw_owner.is_empty() {
        return Err(bad("thieu owner_id trong quote"));
    }
    let wire_owner = app
        .zalo
        .mobile
        .id_map()
        .wire_mobile_id(crate::mobile::id_map::IdKind::User, &raw_owner);
    let resolved_owner = if crate::mobile::id_map::is_pc_id(&wire_owner) {
        let own_uid = app
            .zalo
            .local_ingress()
            .map(|ing| ing.own_uid().to_owned())
            .or_else(|| app.zalo.active_uid());
        let sess_uid = app
            .zalo
            .mobile
            .session_snapshot()
            .map(|s| s.uid)
            .filter(|&u| u > 0);
        if own_uid.as_deref().map(str::trim) == Some(raw_owner.as_str())
            && let Some(uid) = sess_uid
        {
            uid.to_string()
        } else {
            return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
        }
    } else {
        wire_owner
    };
    let owner_id = resolved_owner
        .parse::<u32>()
        .ok()
        .filter(|&v| v > 0)
        .map(|v| v as i32)
        .ok_or_else(|| bad("thieu owner_id trong quote"))?;
    let cli_msg_id = crate::mobile::msg_ops::json_i64_field(
        quote_val,
        &["cli_msg_id", "cliMsgId", "qmsg_cli_id", "qmsgCliId"],
    );
    let ts_ms = crate::mobile::msg_ops::json_i64_field(
        quote_val,
        &["ts", "qmsg_ts", "qmsgTs"],
    );
    let qmsg_type = ["msg_type", "msgType", "qmsg_msg_type", "qmsgMsgType"]
        .iter()
        .filter_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(|s| s.trim().to_owned())
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let numeric_fallback = ["cliMsgType", "qmsg_type", "qmsgType"]
        .iter()
        .find_map(|k| {
            obj.get(*k).and_then(|v| {
                v.as_i64()
                    .and_then(|n| i16::try_from(n).ok())
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i16>().ok()))
            })
        });
    let wire_mt = crate::mobile::msg_ops::resolve_qmsg_wire_type(&qmsg_type, numeric_fallback);
    let qmsg = ["msg", "qmsg", "text", "content"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    let mut attach_json = ["attach", "qmsg_attach", "qmsgAttach"]
        .iter()
        .find_map(|k| obj.get(*k).filter(|v| !v.is_null()))
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Object(_) => v.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    if attach_json.is_empty()
        && let Some(content_obj) = obj.get("content").filter(|v| v.is_object())
    {
        attach_json = content_obj.to_string();
    }
    let qmsg_ttl = match ["qmsg_ttl", "qmsgTTL", "ttl"].iter().find_map(|k| {
        obj.get(*k)
            .filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()))
    }) {
        None => 0_i64,
        Some(v) => {
            let parsed = match v {
                Value::Number(num) => num
                    .as_i64()
                    .ok_or_else(|| bad("qmsg_ttl khong hop le"))?,
                Value::String(s) => s
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| bad("qmsg_ttl khong hop le"))?,
                _ => return Err(bad("qmsg_ttl khong hop le")),
            };
            if parsed < 0 {
                return Err(bad("qmsg_ttl khong hop le"));
            }
            parsed
        }
    };
    Ok(ParsedMobileQuote {
        owner_id,
        cli_msg_id,
        global_msg_id,
        ts_ms,
        qmsg_type,
        wire_mt,
        qmsg,
        attach_json,
        qmsg_ttl,
    })
}

fn resolve_mobile_target(app: &App, is_group: bool, raw_id: &str) -> Result<(String, i64), Response> {
    let id_kind = if is_group {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let id_map = app.zalo.mobile.id_map();
    let wire = id_map.wire_mobile_id(id_kind, raw_id);
    if crate::mobile::id_map::is_pc_id(&wire) {
        return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
    }
    let canonical = id_map.canonical_id(id_kind, raw_id);
    match wire.parse::<i64>() {
        Ok(v) if v > 0 && v <= i64::from(u32::MAX) => Ok((canonical, v)),
        _ => Err(bad("id_khong_hop_le")),
    }
}

fn map_mobile_mentions(app: &App, input: &Value) -> Result<Value, Response> {
    let Some(items) = input.as_array() else {
        return Ok(input.clone());
    };
    let id_map = app.zalo.mobile.id_map();
    let mut mapped = Vec::with_capacity(items.len());
    for item in items {
        let Some(obj) = item.as_object() else {
            mapped.push(item.clone());
            continue;
        };
        let mut out = obj.clone();
        if let Some(uid_val) = obj.get("uid") {
            let raw_uid = crate::zalo::cursor::text(uid_val);
            let trimmed = raw_uid.trim();
            if crate::mobile::id_map::is_pc_id(trimmed) {
                let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, trimmed);
                if crate::mobile::id_map::is_pc_id(&wire) {
                    return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
                }
                if wire != trimmed {
                    out.insert("uid".to_owned(), json!(wire));
                }
            }
        }
        mapped.push(Value::Object(out));
    }
    Ok(Value::Array(mapped))
}

pub(in crate::rest) fn resolve_mobile_conv_ttl(
    app: &App,
    ingress: &crate::ingress::Ingress,
    is_group: bool,
    canonical: &str,
    raw_id: &str,
    explicit: (u64, bool),
) -> u64 {
    let (ttl, ttl_explicit) = explicit;
    if ttl_explicit || ttl > 0_u64 {
        return ttl;
    }
    let kind_str = if is_group { "group" } else { "user" };
    if let Ok(Some(conv_ttl)) = ingress.store.get_conversation_ttl(kind_str, canonical)
        && conv_ttl > 0_i64
    {
        return conv_ttl as u64;
    }
    let id_kind = if is_group {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let wire = app.zalo.mobile.id_map().wire_mobile_id(id_kind, raw_id);
    if !wire.is_empty()
        && wire != canonical
        && let Ok(Some(conv_ttl)) = ingress.store.get_conversation_ttl(kind_str, &wire)
        && conv_ttl > 0_i64
    {
        return conv_ttl as u64;
    }
    ttl
}

async fn mobile_send(app:&App,id:String,request:Request)->Response {
    if !authenticated(app,request.headers()){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let is_group = kind == "group";
    if !is_group && body.get("mentions").is_some_and(|v|!v.is_null() && *v!=false && v.as_array().is_none_or(|a|!a.is_empty())) {
        return super::account_mode::mobile_not_applicable_response(
            "mentions_1to1",
            super::account_mode::mobile_not_applicable_reason("mentions_1to1").unwrap(),
        );
    }
    let raw_msg_in=match text(&body,"message"){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let (ralo_seconds, ralo_mode) = match parse_ralo_auto_delete(&body) { Ok(v) => v, Err(e) => return e };
    let (message,styles,ai_used)=match render_rich_text(raw_msg_in,&body){Ok(v)=>v,Err(e)=>return e};
    if message.encode_utf16().count()>chat::SEND_TEXT_MAX_CHARS{return bad("tin_vuot_150000_ky_tu");}
    let ttl_arg = match explicit_ttl_given(&body) { Ok(v) => v, Err(e) => return e };
    let parsed_quote = if let Some(q_val) = body.get("quote").filter(|v| !v.is_null() && *v != false) {
        Some(match parse_mobile_quote(app, q_val) {
            Ok(q) => q,
            Err(e) => return e,
        })
    } else {
        None
    };
    let (canonical, to) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mentions = if is_group {
        let mapped_mentions = match map_mobile_mentions(app, &body["mentions"]) {
            Ok(v) => v,
            Err(e) => return e,
        };
        match chat::mentions(&message, &mapped_mentions) { Ok(v) => v, Err(e) => return bad(e) }
    } else {
        Vec::new()
    };
    let ingress=match app.zalo.mobile.configure_chat(&app.zalo.dir,app.zalo.hooks.clone()){Ok(v)=>v,Err(_)=>return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap")};
    let ttl = resolve_mobile_conv_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let chunks = chat::split_text(&message);
    let total = chunks.len();
    let mut saved: Vec<Value> = Vec::new();
    let mut last: Option<Value> = None;
    let mut send_error: Option<crate::mobile::login::MobileError> = None;

    for (idx, chunk) in chunks.into_iter().enumerate() {
        let start = chunk.start;
        let end = start + chunk.text.encode_utf16().count();
        let chunk_mentions = chat::mentions_for_range(&mentions, start, end);
        let chunk_styles = styles
            .as_ref()
            .map(|a| chat::styles_for_range(a, start, end))
            .filter(|a| !a.is_empty());
        let text_props_json = chunk_styles.as_ref().map(|s| rich_text::text_properties(s));
        let chunk_quote_owned = if idx == 0 {
            parsed_quote.as_ref().map(|q| (q.as_quote_data(), q.wire_mt))
        } else {
            None
        };
        let chunk_quote = chunk_quote_owned.as_ref().map(|(q, mt)| (q, *mt));
        let result = if is_group {
            app.zalo
                .mobile
                .send_text_group_ext(
                    to,
                    &chunk.text,
                    &chunk_mentions,
                    ttl,
                    chunk_quote,
                    text_props_json.as_deref(),
                )
                .await
        } else {
            app.zalo
                .mobile
                .send_text_1to1_ext(
                    to,
                    &chunk.text,
                    chunk_quote,
                    ttl,
                    text_props_json.as_deref(),
                )
                .await
        };
        match result {
            Ok((cid, ack)) => {
                let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                    ack.global_msg_id.to_string()
                } else {
                    String::new()
                };
                let mut raw = json!({
                    "msgId": &mid,
                    "cliMsgId": cid.to_string(),
                    "uidFrom": ingress.own_uid(),
                    "idTo": &canonical,
                    "ts": cid,
                    "msgType": "webchat",
                    "content": chunk.text,
                });
                if ttl > 0 {
                    raw["ttl"] = json!(ttl);
                }
                if !chunk_mentions.is_empty() {
                    raw["mentions"] = json!(chunk_mentions);
                }
                if idx == 0
                    && let Some(q) = parsed_quote.as_ref()
                {
                    raw["quote"] = q.raw_json();
                }
                if let Some(tp) = text_props_json.as_ref() {
                    raw["propertyExt"] = json!(tp);
                }
                match mobile_record_with_recall(
                    app,
                    &ingress,
                    kind,
                    &canonical,
                    raw,
                    cid,
                    &mid,
                    ack.global_msg_id,
                    recall_after,
                    ralo_seconds,
                    &ralo_mode,
                )
                .await
                {
                    Ok(value) => {
                        saved.push(value["message"].clone());
                        last = Some(value);
                    }
                    Err(resp) => return resp,
                }
            }
            Err(e) => {
                send_error = Some(e);
                break;
            }
        }
    }

    match send_error {
        None => match last {
            Some(mut value) => {
                value["ai_style"] = json!(ai_used);
                if total > 1 {
                    value["parts"] = json!(total);
                }
                Json(value).into_response()
            }
            None => bad("message rong"),
        },
        Some(e) => {
            if saved.is_empty() {
                mobile_upstream_error(e)
            } else {
                let status = if matches!(e, crate::mobile::login::MobileError::SessionExpired { .. }) {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::BAD_GATEWAY
                };
                (
                    status,
                    Json(json!({
                        "error": e.to_string(),
                        "partial": true,
                        "sent": saved,
                        "sent_parts": saved.len(),
                        "parts": total,
                        "remaining": chat::unsent_text(&message, saved.len()),
                        "ai_style": ai_used
                    })),
                )
                    .into_response()
            }
        }
    }
}

async fn mobile_sendfile(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let attachment = match super::attachment::read(request).await { Ok(v) => v, Err(e) => return e };
    let input = json!(attachment.fields);
    let kind = match kind(&input) { Ok(v) => v, Err(e) => return e };
    let is_group = kind == "group";
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let recall_after = match recall::parse_after(input.get("recall_after")) { Ok(v) => v, Err(e) => return bad(e) };
    let (ralo_seconds, ralo_mode) = match parse_ralo_auto_delete(&input) { Ok(v) => v, Err(e) => return e };
    let Some(file) = attachment.files.get("file") else { return bad("thieu file (field 'file')"); };
    if file.filename.trim().is_empty() { return bad("dinh kem: thieu ten file"); }
    if file.data.is_empty() { return bad("file rong (0 byte)"); }
    if let Err(code) = super::upload_policy::validate_file_part(&file.filename, &file.mime) { return bad(code); }
    let requested = text(&input, "kind").unwrap_or("");
    if !matches!(requested, "" | "file" | "photo" | "video") { return bad("kind phai la file|photo|video"); }
    let extension = super::upload_policy::extension_of(&file.filename);
    let photo = requested == "photo" && (matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "webp") || (extension.is_empty() && matches!(file.mime.as_str(), "image/jpeg" | "image/png" | "image/webp")));
    let video = !photo && matches!(extension.as_str(), "mp4" | "mov" | "m4v" | "webm" | "mkv" | "3gp");
    if photo {
        if file.data.len() > super::attachment::MAX_PHOTO { return bad("anh qua lon (>25MB)"); }
        if !matches!(crate::zalo::image_size::format(&file.data), Some("jpg" | "png" | "webp")) { return bad("file khong phai anh that (JPEG/PNG/WebP)"); }
        if let Err(code) = super::upload_policy::validate_image_mime(&file.mime) { return bad(code); }
    }
    let bundle = match photo_bundle(&attachment.fields) { Ok(v) => v, Err(e) => return e };
    let number = |key: &str| attachment.fields.get(key).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let (mut width, mut height) = (number("width"), number("height"));
    if photo && (width == 0 || height == 0) {
        let size = crate::zalo::image_size::image_size(&file.data);
        width = size.0 as u64;
        height = size.1 as u64;
    }
    let thumb = attachment
        .files
        .get("thumb")
        .filter(|p| crate::zalo::image_size::format(&p.data) == Some("jpg"));
    if thumb.is_some_and(|p| p.data.len() > super::attachment::MAX_PHOTO) {
        return bad("anh qua lon (>25MB)");
    }
    let mut duration = number("duration");
    let mut probed_thumb = None;
    if video && (width == 0 || height == 0 || duration == 0 || thumb.is_none()) {
        if let Some(inbox) = app.zalo.local_file_inbox() {
            let (probed, thumb_bytes) = inbox.probe_video(file.data.clone()).await;
            let size = |key: &str| crate::zalo::chat::integer(&probed[key]).unwrap_or(0);
            if width == 0 {
                width = size("width");
            }
            if height == 0 {
                height = size("height");
            }
            if duration == 0 {
                duration = size("duration");
            }
            if thumb.is_none() {
                probed_thumb = thumb_bytes;
            }
        }
    }
    let ttl_arg = match explicit_ttl_given(&input) { Ok(v) => v, Err(e) => return e };
    let ttl = resolve_mobile_conv_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let caption = text(&input, "desc").unwrap_or("").trim().chars().take(4000).collect::<String>();
    let mut sent_mentions: Vec<Value> = Vec::new();
    if photo && is_group {
        if let Some(raw) = attachment.fields.get("mentions").filter(|v| !v.trim().is_empty()) {
            let list = match serde_json::from_str::<Value>(raw) { Ok(v) => v, Err(_) => return bad("mentions phai la JSON danh sach") };
            let mapped_list = match map_mobile_mentions(app, &list) {
                Ok(v) => v,
                Err(e) => return e,
            };
            sent_mentions = match chat::mentions(&caption, &mapped_list) { Ok(v) => v, Err(e) => return bad(e) };
        }
    }
    let gl_arg = if bundle.as_object().is_some_and(|m| !m.is_empty()) { Some(&bundle) } else { None };
    #[cfg(test)]
    let upload_cfg = app
        .zalo
        .mobile
        .session_snapshot()
        .and_then(|s| s.service_hosts.get("upload_config").cloned())
        .filter(|s| !s.trim().is_empty());
    let result = if photo {
        #[cfg(test)]
        let res = if let Some(cfg) = upload_cfg.as_deref() {
            app.zalo
                .mobile
                .send_photo_with_upload_override(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    &sent_mentions,
                    ttl,
                    gl_arg,
                    Some(cfg),
                )
                .await
        } else {
            app.zalo
                .mobile
                .send_photo(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    &sent_mentions,
                    ttl,
                    gl_arg,
                )
                .await
        };
        #[cfg(not(test))]
        let res = app
            .zalo
            .mobile
            .send_photo(
                is_group,
                tid,
                &file.filename,
                &file.data,
                &caption,
                width as u32,
                height as u32,
                &sent_mentions,
                ttl,
                gl_arg,
            )
            .await;
        res
    } else if video {
        let thumb_bytes = thumb.map(|p| p.data.as_slice()).or(probed_thumb.as_deref());
        #[cfg(test)]
        let res = if let Some(cfg) = upload_cfg.as_deref() {
            app.zalo
                .mobile
                .send_video_with_upload_override(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    duration,
                    thumb_bytes,
                    &sent_mentions,
                    ttl,
                    Some(cfg),
                )
                .await
        } else {
            app.zalo
                .mobile
                .send_video(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    duration,
                    thumb_bytes,
                    &sent_mentions,
                    ttl,
                )
                .await
        };
        #[cfg(not(test))]
        let res = app
            .zalo
            .mobile
            .send_video(
                is_group,
                tid,
                &file.filename,
                &file.data,
                &caption,
                width as u32,
                height as u32,
                duration,
                thumb_bytes,
                &sent_mentions,
                ttl,
            )
            .await;
        res
    } else {
        #[cfg(test)]
        let res = if let Some(cfg) = upload_cfg.as_deref() {
            app.zalo
                .mobile
                .send_file_with_upload_override(is_group, tid, &file.filename, &file.data, ttl, Some(cfg))
                .await
        } else {
            app.zalo
                .mobile
                .send_file(is_group, tid, &file.filename, &file.data, ttl)
                .await
        };
        #[cfg(not(test))]
        let res = app
            .zalo
            .mobile
            .send_file(is_group, tid, &file.filename, &file.data, ttl)
            .await;
        res
    };
    match result {
        Ok((cid, ack, uploaded)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid { ack.global_msg_id.to_string() } else { String::new() };
            let canonical_id = if mid.is_empty() { cid.to_string() } else { mid.clone() };
            if let Some(inbox) = app.zalo.local_file_inbox() {
                let _ = inbox.save(kind, &canonical, &canonical_id, &uploaded.url, &file.data);
            }
            let content = if photo {
                let mut params_obj = json!({"width": width, "height": height});
                if let Some(al) = album_params(&bundle) {
                    if let Some(p) = al["params"].as_object() {
                        for (k, v) in p { params_obj[k] = v.clone(); }
                    }
                }
                json!({"title": "", "description": caption, "href": uploaded.url, "thumb": if uploaded.thumb_url.is_empty() { uploaded.url.clone() } else { uploaded.thumb_url.clone() }, "params": params_obj})
            } else if video {
                json!({
                    "title": file.filename,
                    "description": caption,
                    "href": uploaded.url,
                    "thumb": uploaded.thumb_url,
                    "params": {
                        "duration": duration,
                        "fileSize": file.data.len(),
                        "video_width": width,
                        "video_height": height,
                    }
                })
            } else {
                json!({"title": file.filename, "href": uploaded.url, "params": {"fileName": file.filename, "fileSize": file.data.len()}})
            };
            let msg_type = if photo {
                "chat.photo"
            } else if video {
                "chat.video.msg"
            } else {
                "share.file"
            };
            let mut raw = json!({
                "msgId": &mid, "cliMsgId": cid.to_string(), "uidFrom": ingress.own_uid(),
                "idTo": &canonical, "ts": cid,
                "msgType": msg_type,
                "content": content,
            });
            if ttl > 0 { raw["ttl"] = json!(ttl); }
            if !sent_mentions.is_empty() { raw["mentions"] = json!(sent_mentions); }
            match mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_seconds,
                &ralo_mode,
            )
            .await
            {
                Ok(value) => Json(value).into_response(),
                Err(resp) => resp,
            }
        }
        Err(e) => mobile_upstream_error(e),
    }
}

async fn mobile_sendvoice(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let mut attachment = match super::attachment::read(request).await { Ok(v) => v, Err(e) => return e };
    let input = json!(attachment.fields);
    let kind = match kind(&input) { Ok(v) => v, Err(e) => return e };
    let is_group = kind == "group";
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let recall_after = match recall::parse_after(input.get("recall_after")) { Ok(v) => v, Err(e) => return bad(e) };
    let (ralo_seconds, ralo_mode) = match parse_ralo_auto_delete(&input) { Ok(v) => v, Err(e) => return e };
    let Some(file) = attachment.files.remove("file") else { return bad("thieu file (field 'file')"); };
    if file.filename.trim().is_empty() { return bad("dinh kem: thieu ten file"); }
    if file.data.is_empty() { return bad("file rong (0 byte)"); }
    let ttl_arg = match explicit_ttl_given(&input) { Ok(v) => v, Err(e) => return e };
    let ttl = resolve_mobile_conv_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let (aac, converted) = match crate::zalo::voice::ensure_aac(file.data, Arc::new(std::sync::atomic::AtomicBool::new(true))).await {
        Ok(result) => result,
        Err(e) => return error(StatusCode::BAD_GATEWAY, &format!("khong_chuyen_duoc_sang_aac: {e}")),
    };
    #[cfg(test)]
    let upload_cfg = app
        .zalo
        .mobile
        .session_snapshot()
        .and_then(|s| s.service_hosts.get("upload_config").cloned())
        .filter(|s| !s.trim().is_empty());
    #[cfg(test)]
    let voice_result = if let Some(cfg) = upload_cfg.as_deref() {
        app.zalo
            .mobile
            .send_voice_with_upload_override(is_group, tid, &aac, ttl, Some(cfg))
            .await
    } else {
        app.zalo.mobile.send_voice(is_group, tid, &aac, ttl).await
    };
    #[cfg(not(test))]
    let voice_result = app.zalo.mobile.send_voice(is_group, tid, &aac, ttl).await;
    match voice_result {
        Ok((cid, ack, uploaded)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid { ack.global_msg_id.to_string() } else { String::new() };
            let canonical_id = if mid.is_empty() { cid.to_string() } else { mid.clone() };
            if let Some(inbox) = app.zalo.local_file_inbox() {
                let _ = inbox.save(kind, &canonical, &canonical_id, &uploaded.url, &aac);
            }
            let m4a = if uploaded.m4a_url.is_empty() { uploaded.url.clone() } else { uploaded.m4a_url.clone() };
            let mut raw = json!({
                "msgId": &mid, "cliMsgId": cid.to_string(), "uidFrom": ingress.own_uid(),
                "idTo": &canonical, "ts": cid, "msgType": "chat.voice",
                "content": {"title": "voice.aac", "href": &uploaded.url, "params": {"m4a": m4a, "fileSize": aac.len()}},
            });
            if ttl > 0 { raw["ttl"] = json!(ttl); }
            match mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_seconds,
                &ralo_mode,
            )
            .await
            {
                Ok(mut value) => {
                    value["voice_url"] = json!(uploaded.url);
                    value["converted_to_aac"] = json!(converted);
                    Json(value).into_response()
                }
                Err(resp) => resp,
            }
        }
        Err(e) => mobile_upstream_error(e),
    }
}

async fn mobile_sendlink(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match kind(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let is_group = kind == "group";
    let link = match text(&body, "link") {
        Ok(v) => v.trim(),
        Err(e) => return e,
    };
    if link.is_empty() {
        return bad("link rong");
    }
    let normalized_link = match crate::mobile::msg_ops::normalize_link_url(link) {
        Ok(u) => u,
        Err(e) => return bad(&e.to_string()),
    };
    for key in ["message", "title", "desc", "thumbnail", "thumb"] {
        if let Err(e) = text(&body, key) {
            return e;
        }
    }
    let recall_after = match recall::parse_after(body.get("recall_after")) {
        Ok(v) => v,
        Err(e) => return bad(e),
    };
    let (ralo_seconds, ralo_mode) = match parse_ralo_auto_delete(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ttl_arg = match explicit_ttl_given(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let ttl = resolve_mobile_conv_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let message = text(&body, "message").unwrap_or("").trim();
    let title = text(&body, "title").unwrap_or("").trim();
    let desc = text(&body, "desc").unwrap_or("").trim();
    let t1 = text(&body, "thumbnail").unwrap_or("").trim();
    let thumb = if !t1.is_empty() {
        t1
    } else {
        text(&body, "thumb").unwrap_or("").trim()
    };
    match app
        .zalo
        .mobile
        .send_link(is_group, tid, &normalized_link, title, desc, thumb, message, ttl)
        .await
    {
        Ok((cid, ack)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                ack.global_msg_id.to_string()
            } else {
                String::new()
            };
            let domain = reqwest::Url::parse(&normalized_link)
                .ok()
                .and_then(|u| {
                    u.host_str()
                        .map(|h| h.strip_prefix("www.").unwrap_or(h).to_owned())
                })
                .unwrap_or_else(|| normalized_link.clone());
            let eff_title = if !title.is_empty() && title != "sendBubbleMessage" {
                title
            } else {
                domain.as_str()
            };
            let eff_desc = if !desc.is_empty() && desc != "sendBubbleMessage" {
                desc
            } else if !message.is_empty() && message != "sendBubbleMessage" {
                message
            } else {
                domain.as_str()
            };
            let mut raw = json!({
                "msgId": &mid,
                "cliMsgId": cid.to_string(),
                "uidFrom": ingress.own_uid(),
                "idTo": &canonical,
                "ts": cid,
                "msgType": "chat.recommended",
                "content": {
                    "title": eff_title,
                    "description": eff_desc,
                    "href": normalized_link,
                    "thumb": thumb,
                    "action": "recommened.link",
                }
            });
            if ttl > 0 {
                raw["ttl"] = json!(ttl);
            }
            match mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_seconds,
                &ralo_mode,
            )
            .await
            {
                Ok(value) => Json(value).into_response(),
                Err(resp) => resp,
            }
        }
        Err(e) => mobile_upstream_error(e),
    }
}

async fn mobile_sendcontact(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match kind(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let is_group = kind == "group";
    let contact_id = match text(&body, "contact_id") {
        Ok(v) => v.trim(),
        Err(e) => return e,
    };
    if contact_id.is_empty() {
        return bad("contact_id rong");
    }
    for key in ["name", "avatar", "qr_code_url", "oa_short_link", "g_contact_id"] {
        if let Err(e) = text(&body, key) {
            return e;
        }
    }
    let recall_after = match recall::parse_after(body.get("recall_after")) {
        Ok(v) => v,
        Err(e) => return bad(e),
    };
    let (ralo_seconds, ralo_mode) = match parse_ralo_auto_delete(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ttl_arg = match explicit_ttl_given(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let id_map = app.zalo.mobile.id_map();
    let wire_contact = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, contact_id);
    if crate::mobile::id_map::is_pc_id(&wire_contact) {
        return error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai");
    }
    if !wire_contact.parse::<i64>().is_ok_and(|v| v > 0) {
        return bad("contact_id phai la so");
    }
    let canonical_contact = id_map.canonical_id(crate::mobile::id_map::IdKind::User, contact_id);
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let ttl = resolve_mobile_conv_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let name = text(&body, "name").unwrap_or("").trim();
    let avatar = text(&body, "avatar").unwrap_or("").trim();
    let qr = text(&body, "qr_code_url").unwrap_or("").trim();
    let oa = text(&body, "oa_short_link").unwrap_or("").trim();
    match app
        .zalo
        .mobile
        .send_contact(is_group, tid, &wire_contact, name, avatar, qr, oa, ttl)
        .await
    {
        Ok((cid, ack)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                ack.global_msg_id.to_string()
            } else {
                String::new()
            };
            let title = if name.is_empty() {
                canonical_contact.as_str()
            } else {
                name
            };
            let mut desc = json!({"qrCodeUrl": qr});
            if !oa.is_empty() {
                desc["oaShortLink"] = json!(oa);
            }
            let content = json!({
                "action": "recommened.user",
                "description": desc.to_string(),
                "params": &canonical_contact,
                "thumb": avatar,
                "title": title,
            });
            let mut raw = json!({
                "msgId": &mid,
                "cliMsgId": cid.to_string(),
                "uidFrom": ingress.own_uid(),
                "idTo": &canonical,
                "ts": cid,
                "msgType": "chat.recommended",
                "content": content,
            });
            if ttl > 0 {
                raw["ttl"] = json!(ttl);
            }
            match mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_seconds,
                &ralo_mode,
            )
            .await
            {
                Ok(value) => Json(value).into_response(),
                Err(resp) => resp,
            }
        }
        Err(e) => mobile_upstream_error(e),
    }
}

#[cfg(test)]
mod mobile_send_parity_tests {
    use std::{
        collections::{BTreeMap, VecDeque},
        sync::{Arc, Mutex},
    };

    use axum::{
        Json, Router,
        body::{Body, Bytes},
        extract::State,
        http::{HeaderMap, Uri, header},
        routing::{get, post},
    };
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::{
        mobile_test_harness::{
            FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
            spawn_fake_mobile_socket,
        },
        router,
        tests::{login_ok, send},
    };
    use crate::{
        mobile::crypto::aes_cbc_decrypt,
        test_support::{FakeZalo, Fixture},
    };

    fn read_u16_le(bytes: &[u8], pos: &mut usize) -> u16 {
        let val = u16::from_le_bytes(bytes[*pos..*pos + 2].try_into().unwrap());
        *pos += 2;
        val
    }

    fn read_i16_le(bytes: &[u8], pos: &mut usize) -> i16 {
        let val = i16::from_le_bytes(bytes[*pos..*pos + 2].try_into().unwrap());
        *pos += 2;
        val
    }

    fn read_i32_le(bytes: &[u8], pos: &mut usize) -> i32 {
        let val = i32::from_le_bytes(bytes[*pos..*pos + 4].try_into().unwrap());
        *pos += 4;
        val
    }

    fn read_i64_le(bytes: &[u8], pos: &mut usize) -> i64 {
        let val = i64::from_le_bytes(bytes[*pos..*pos + 8].try_into().unwrap());
        *pos += 8;
        val
    }

    struct ParsedTlvProps {
        tags: Vec<u8>,
        quote: Option<(i32, i64, i64, i64, i16, String, String, i64)>,
        ttl: Option<i64>,
        styles_json: Option<String>,
        mention_count: usize,
    }

    fn parse_tlv_props(bytes: &[u8], mut pos: usize, prop_count: u8) -> (ParsedTlvProps, usize) {
        let mut out = ParsedTlvProps {
            tags: Vec::new(),
            quote: None,
            ttl: None,
            styles_json: None,
            mention_count: 0,
        };
        for _ in 0..prop_count {
            let tag = bytes[pos];
            pos += 1;
            out.tags.push(tag);
            match tag {
                2 => {
                    let owner = read_i32_le(bytes, &mut pos);
                    let cli = read_i64_le(bytes, &mut pos);
                    let gmi = read_i64_le(bytes, &mut pos);
                    let ts = read_i64_le(bytes, &mut pos);
                    let wire_mt = read_i16_le(bytes, &mut pos);
                    let qmsg_len = read_u16_le(bytes, &mut pos) as usize;
                    let qmsg = String::from_utf8(bytes[pos..pos + qmsg_len].to_vec()).unwrap();
                    pos += qmsg_len;
                    let att_len = read_u16_le(bytes, &mut pos) as usize;
                    let att = String::from_utf8(bytes[pos..pos + att_len].to_vec()).unwrap();
                    pos += att_len;
                    let qttl = read_i64_le(bytes, &mut pos);
                    out.quote = Some((owner, cli, gmi, ts, wire_mt, qmsg, att, qttl));
                }
                5 => {
                    let _kind = read_i32_le(bytes, &mut pos);
                    let len = read_i32_le(bytes, &mut pos) as usize;
                    pos += len;
                }
                7 => {
                    pos += 1 + 8 + 4;
                    let len = read_i32_le(bytes, &mut pos) as usize;
                    pos += len;
                }
                8 => {
                    out.ttl = Some(read_i64_le(bytes, &mut pos));
                }
                11 => {
                    let count = read_u16_le(bytes, &mut pos) as usize;
                    out.mention_count = count;
                    for _ in 0..count {
                        let mtype = bytes[pos] as i8;
                        pos += 5;
                        if mtype == 0 {
                            pos += 4;
                        }
                    }
                }
                15 => {
                    let len = read_i32_le(bytes, &mut pos) as usize;
                    let s = String::from_utf8(bytes[pos..pos + len].to_vec()).unwrap();
                    pos += len;
                    out.styles_json = Some(s);
                }
                other => panic!("unexpected TLV tag {other}"),
            }
        }
        (out, pos)
    }

    async fn multipart_send(
        app: &Router,
        cookie: &str,
        path: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &str, &[u8])],
    ) -> (u16, Value) {
        let mut data = Vec::new();
        for (k, v) in fields {
            data.extend_from_slice(
                format!("--parity\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                    .as_bytes(),
            );
        }
        for (field, name, mime, bytes) in files {
            data.extend_from_slice(
                format!(
                    "--parity\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
                )
                .as_bytes(),
            );
            data.extend_from_slice(bytes);
            data.extend_from_slice(b"\r\n");
        }
        data.extend_from_slice(b"--parity--\r\n");
        let req = axum::http::Request::builder()
            .method("POST")
            .uri(path)
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=parity")
            .body(Body::from(data))
            .unwrap();
        let response = app.clone().oneshot(req).await.unwrap();
        let code = response.status().as_u16();
        let raw = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (code, serde_json::from_slice(&raw).unwrap())
    }

    #[derive(Default)]
    struct MockUploadState {
        base_url: String,
        config_queries: Vec<BTreeMap<String, String>>,
        responses: VecDeque<Value>,
    }

    async fn spawn_mock_upload(responses: Vec<Value>) -> (FakeZalo, Arc<Mutex<MockUploadState>>, String) {
        let state = Arc::new(Mutex::new(MockUploadState {
            responses: VecDeque::from(responses),
            ..Default::default()
        }));

        async fn handle_config(
            State(st): State<Arc<Mutex<MockUploadState>>>,
            uri: Uri,
        ) -> Json<Value> {
            let q: BTreeMap<String, String> = uri
                .query()
                .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let base_url = {
                let mut g = st.lock().unwrap();
                g.config_queries.push(q);
                g.base_url.clone()
            };
            Json(json!({
                "error_code": 0,
                "data": { "listUrls": [format!("{base_url}/upload")] }
            }))
        }

        async fn handle_upload(
            State(st): State<Arc<Mutex<MockUploadState>>>,
            _headers: HeaderMap,
            _body: Bytes,
        ) -> Json<Value> {
            let payload = st
                .lock()
                .unwrap()
                .responses
                .pop_front()
                .unwrap_or_else(|| json!({}));
            Json(payload)
        }

        let app_router = Router::new()
            .route("/upload-config", get(handle_config))
            .route("/upload", post(handle_upload))
            .with_state(Arc::clone(&state));
        let fake = FakeZalo::spawn(app_router).await;
        let base_url = format!("http://{}", fake.addr);
        state.lock().unwrap().base_url = base_url.clone();
        let cfg_url = format!("{base_url}/upload-config");
        (fake, state, cfg_url)
    }

    #[tokio::test]
    async fn mobile_send_supports_quote_styles_emoji_ttl_recall_and_rejects_1to1_mentions() {
        let root = Fixture::new();
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        let crypt_key = session.crypt_key.clone();
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        // 1. 1-1 mentions must return 501 khong_ap_dung_dien_thoai naming 1-1
        let (c_m, _, r_m) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            r#"{"message":"@An chao","mentions":[{"uid":"42","name":"An"}]}"#,
        )
        .await;
        assert_eq!(c_m, 501, "{r_m}");
        assert_eq!(r_m["error"], "khong_ap_dung_dien_thoai");
        assert_eq!(r_m["action"], "mentions_1to1");
        assert!(r_m["message"].as_str().unwrap().contains("1-1"));

        // 2. 1-1 quote + markdown + emoji + ttl + recall_after
        let (c1, _, r1) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "**Xin** chao",
                "format": "markdown",
                "emoji": "ok",
                "ttl": 30000,
                "recall_after": 60,
                "quote": {
                    "msg_id": "9001",
                    "owner_id": "42",
                    "cli_msg_id": "8001",
                    "ts": 1730538722000_i64,
                    "msg": "Tin goc"
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c1, 200, "{r1}");
        assert!(r1["recall_at"].as_f64().unwrap() > 0.0);
        assert_eq!(r1["message"]["reply_to"]["text"], "Tin goc");
        assert_eq!(r1["message"]["reply_to"]["global_msg_id"], "9001");
        assert_eq!(r1["message"]["ttl"], 30000);
        assert!(r1["message"]["raw"]["propertyExt"].as_str().is_some());

        // 3. 1-1 explicit styles
        let (c2, _, r2) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Chao ban",
                "styles": [{"start": 0, "len": 4, "st": "b"}]
            })
            .to_string(),
        )
        .await;
        assert_eq!(c2, 200, "{r2}");

        // 4. 1-1 zalo_emoji
        let (c3, _, r3) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            r#"{"message":"Hay qua","zalo_emoji":"like"}"#,
        )
        .await;
        assert_eq!(c3, 200, "{r3}");
        assert_eq!(r3["message"]["text"], "/-strong Hay qua");

        // 5. Group quote + style + mentions + ttl + recall_after
        let (c4, _, r4) = send(
            &app,
            "POST",
            "/api/thread/900/send",
            &cookie,
            json!({
                "type": "group",
                "message": "@An xem nhe",
                "mentions": [{"uid": "55", "name": "An"}],
                "style": {"bold": "on"},
                "ttl": 15000,
                "recall_after": 60,
                "quote": {
                    "msgId": "9002",
                    "ownerId": "55",
                    "cliMsgId": "8002",
                    "ts": 1730538723000_i64,
                    "msg": "Tin nhom"
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c4, 200, "{r4}");
        assert!(r4["recall_at"].as_f64().unwrap() > 0.0);
        assert_eq!(r4["message"]["reply_to"]["global_msg_id"], "9002");
        assert_eq!(r4["message"]["mentions"][0]["uid"], "55");
        assert_eq!(r4["message"]["ttl"], 15000);

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 4);

        // Verify 1-1 frame 0 (quote + ttl + styles + emoji)
        let f0 = &recorded[0];
        assert_eq!((f0.cmd, f0.sub_cmd, f0.destination, f0.destination_type), (113, 41, 42, 3));
        assert_eq!(&f0.body[..2], &41_i16.to_le_bytes());
        let (props0, after0) = parse_tlv_props(&f0.body, 3, f0.body[2]);
        assert!(props0.tags.contains(&2));
        assert!(props0.tags.contains(&8));
        assert!(props0.tags.contains(&15));
        assert_eq!(props0.quote.as_ref().unwrap().2, 9001);
        assert_eq!(props0.quote.as_ref().unwrap().5, "Tin goc");
        assert_eq!(props0.ttl, Some(30_000));
        let st0: Value = serde_json::from_str(props0.styles_json.as_deref().unwrap()).unwrap();
        assert!(!st0["styles"].as_array().unwrap().is_empty());
        assert_eq!(f0.body[after0], 1);
        let iv0: [u8; 16] = f0.body[after0 + 1..after0 + 17].try_into().unwrap();
        let ct0_len = u16::from_le_bytes(f0.body[after0 + 17..after0 + 19].try_into().unwrap()) as usize;
        let pt0 = aes_cbc_decrypt(&crypt_key, &iv0, &f0.body[after0 + 19..after0 + 19 + ct0_len]).unwrap();
        assert_eq!(String::from_utf8(pt0).unwrap(), "✅ Xin chao");

        // Verify 1-1 frame 1 (explicit styles)
        let f1 = &recorded[1];
        let (props1, _) = parse_tlv_props(&f1.body, 3, f1.body[2]);
        assert!(props1.tags.contains(&15));
        let st1: Value = serde_json::from_str(props1.styles_json.as_deref().unwrap()).unwrap();
        assert_eq!(st1["styles"][0]["st"], "b");

        // Verify 1-1 frame 2 (zalo_emoji)
        let f2 = &recorded[2];
        let (_props2, after2) = parse_tlv_props(&f2.body, 3, f2.body[2]);
        let iv2: [u8; 16] = f2.body[after2 + 1..after2 + 17].try_into().unwrap();
        let ct2_len = u16::from_le_bytes(f2.body[after2 + 17..after2 + 19].try_into().unwrap()) as usize;
        let pt2 = aes_cbc_decrypt(&crypt_key, &iv2, &f2.body[after2 + 19..after2 + 19 + ct2_len]).unwrap();
        assert_eq!(String::from_utf8(pt2).unwrap(), "/-strong Hay qua");

        // Verify group frame 3 (Tag 2 + Tag 11 + Tag 8 + Tag 15)
        let f3 = &recorded[3];
        assert_eq!((f3.cmd, f3.sub_cmd, f3.destination, f3.destination_type), (207, 1, 900, 4));
        assert_eq!(&f3.body[..2], &1_i16.to_le_bytes());
        let (props3, after3) = parse_tlv_props(&f3.body, 3, f3.body[2]);
        assert_eq!(props3.tags, vec![11, 2, 8, 15]);
        assert_eq!(props3.quote.as_ref().unwrap().2, 9002);
        assert_eq!(props3.mention_count, 1);
        assert_eq!(props3.ttl, Some(15_000));
        assert_eq!(&f3.body[after3..], b"@An xem nhe");

        let recall_raw = std::fs::read_to_string(root.0.join("recall_queue.json")).unwrap();
        let recall_items: Value = serde_json::from_str(&recall_raw).unwrap();
        assert_eq!(recall_items.as_array().unwrap().len(), 2);

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_sendfile_video_and_sendvoice_support_recall() {
        let root = Fixture::new();
        let (_fake_http, up_state, cfg_url) = spawn_mock_upload(vec![
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.zdn.vn/clip.mp4",
                    "thumbUrl": "https://cdn.zdn.vn/poster.jpg"
                }
            }),
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.zdn.vn/voice.aac",
                    "m4aUrl": "https://cdn.zdn.vn/voice.m4a"
                }
            }),
        ])
        .await;
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let mut session = session_with_fake_socket_and_http(100, port, None, &[]);
        session.service_hosts.insert("upload_config".into(), cfg_url);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let thumb_jpg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9";
        let (c_vid, r_vid) = multipart_send(
            &app,
            &cookie,
            "/api/thread/42/sendfile",
            &[
                ("kind", "video"),
                ("width", "1280"),
                ("height", "720"),
                ("duration", "4500"),
                ("desc", "Clip thu"),
                ("recall_after", "60"),
            ],
            &[
                ("file", "clip.mp4", "video/mp4", b"fake-mp4-data".as_slice()),
                ("thumb", "poster.jpg", "image/jpeg", thumb_jpg.as_slice()),
            ],
        )
        .await;
        assert_eq!(c_vid, 200, "{r_vid}");
        assert_eq!(r_vid["message"]["kind"], "video");
        assert!(r_vid["recall_at"].as_f64().unwrap() > 0.0);

        let aac_bytes = STANDARD
            .decode(include_str!("../../tests/contract/voice-aac.b64").trim())
            .unwrap();
        let (c_voice, r_voice) = multipart_send(
            &app,
            &cookie,
            "/api/thread/42/sendvoice",
            &[("recall_after", "60")],
            &[("file", "voice.aac", "audio/aac", &aac_bytes)],
        )
        .await;
        assert_eq!(c_voice, 200, "{r_voice}");
        assert_eq!(r_voice["message"]["kind"], "voice");
        assert!(r_voice["recall_at"].as_f64().unwrap() > 0.0);

        {
            let g = up_state.lock().unwrap();
            assert_eq!(g.config_queries.len(), 2);
            assert_eq!(g.config_queries[0].get("uploadFeature").map(String::as_str), Some("2"));
            assert_eq!(g.config_queries[1].get("uploadFeature").map(String::as_str), Some("2"));
        }

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd), (113, 44));
        let vid_wire = String::from_utf8_lossy(&recorded[0].body);
        assert!(vid_wire.contains("chat.video.msg"));
        assert!(vid_wire.contains(r#""video_width":1280"#));
        assert!(vid_wire.contains(r#""video_height":720"#));
        assert!(vid_wire.contains(r#""duration":4500"#));
        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (113, 31));

        let recall_raw = std::fs::read_to_string(root.0.join("recall_queue.json")).unwrap();
        let recall_items: Value = serde_json::from_str(&recall_raw).unwrap();
        assert_eq!(recall_items.as_array().unwrap().len(), 2);

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_sendlink_and_sendcontact_parity_and_recall() {
        let root = Fixture::new();
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (c_lnk, _, r_lnk) = send(
            &app,
            "POST",
            "/api/thread/42/sendlink",
            &cookie,
            json!({
                "link": "example.com/news",
                "title": "Tin nong",
                "desc": "Mo ta",
                "thumbnail": "https://cdn.example/t.jpg",
                "message": "Xem ngay",
                "ttl": 10000,
                "recall_after": 60
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_lnk, 200, "{r_lnk}");
        assert!(r_lnk["recall_at"].as_f64().unwrap() > 0.0);
        assert_eq!(r_lnk["message"]["file_url"], "https://example.com/news");
        assert_eq!(r_lnk["message"]["ttl"], 10000);

        let (c_cnt, _, r_cnt) = send(
            &app,
            "POST",
            "/api/thread/900/sendcontact",
            &cookie,
            json!({
                "type": "group",
                "contact_id": "200002",
                "name": "Nguyen Van A",
                "avatar": "https://ava.zdn.vn/a.jpg",
                "qr_code_url": "https://qr.zdn.vn/u/200002",
                "oa_short_link": "https://zalo.me/nva",
                "ttl": 5000,
                "recall_after": 60
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_cnt, 200, "{r_cnt}");
        assert!(r_cnt["recall_at"].as_f64().unwrap() > 0.0);
        assert_eq!(r_cnt["message"]["ttl"], 5000);
        assert_eq!(r_cnt["message"]["raw"]["content"]["action"], "recommened.user");
        assert_eq!(r_cnt["message"]["raw"]["content"]["params"], "200002");
        let cnt_desc: Value = serde_json::from_str(
            r_cnt["message"]["raw"]["content"]["description"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(cnt_desc["qrCodeUrl"], "https://qr.zdn.vn/u/200002");
        assert_eq!(cnt_desc["oaShortLink"], "https://zalo.me/nva");

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd, recorded[0].destination, recorded[0].destination_type), (113, 38, 42, 3));
        let lnk_wire = String::from_utf8_lossy(&recorded[0].body);
        assert!(lnk_wire.contains("recommened.link"));
        assert!(lnk_wire.contains("https://example.com/news"));
        assert!(lnk_wire.contains("Tin nong"));

        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd, recorded[1].destination, recorded[1].destination_type), (207, 38, 900, 4));
        let cnt_wire = String::from_utf8_lossy(&recorded[1].body);
        assert!(cnt_wire.contains("recommened.user"));
        assert!(cnt_wire.contains("Nguyen Van A"));
        assert!(cnt_wire.contains("200002"));
        assert!(cnt_wire.contains("qrCodeUrl"));
        assert!(cnt_wire.contains("oaShortLink"));

        let recall_raw = std::fs::read_to_string(root.0.join("recall_queue.json")).unwrap();
        let recall_items: Value = serde_json::from_str(&recall_raw).unwrap();
        assert_eq!(recall_items.as_array().unwrap().len(), 2);

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_send_quote_high_uid_qmsg_ttl_and_object_content() {
        let high_uid = 3_000_000_000_u32;
        let parsed = super::ParsedMobileQuote {
            owner_id: high_uid as i32,
            cli_msg_id: 8101,
            global_msg_id: 9101,
            ts_ms: 1_730_538_724_000_i64,
            qmsg_type: "webchat".to_owned(),
            wire_mt: 1,
            qmsg: "Tin goc".to_owned(),
            attach_json: String::new(),
            qmsg_ttl: 0,
        };
        assert_eq!(parsed.raw_json()["ownerId"], "3000000000");

        let root = Fixture::new();
        let replies = vec![FakeSocketReply::send_ack()];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (c_neg, _, r_neg) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Tra loi loi ttl",
                "quote": {
                    "msg_id": "9102",
                    "owner_id": "3000000000",
                    "cli_msg_id": "8102",
                    "ts": 1_730_538_724_000_i64,
                    "msg": "Tin goc",
                    "qmsg_ttl": -1
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_neg, 400, "{r_neg}");
        assert_eq!(r_neg["error"], "qmsg_ttl khong hop le");

        let (c_bad_type, _, r_bad_type) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Tra loi sai kieu qmsg_ttl",
                "quote": {
                    "msg_id": "9103",
                    "owner_id": "3000000000",
                    "cli_msg_id": "8103",
                    "ts": 1_730_538_724_000_i64,
                    "msg": "Tin goc",
                    "qmsg_ttl": "abc"
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_bad_type, 400, "{r_bad_type}");
        assert_eq!(r_bad_type["error"], "qmsg_ttl khong hop le");

        let (c_ok, _, r_ok) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Tra loi anh",
                "tu_xoa_sau": "90s",
                "quote": {
                    "msg_id": "9104",
                    "owner_id": "3000000000",
                    "cli_msg_id": "8104",
                    "ts": 1_730_538_724_000_i64,
                    "msg_type": "chat.photo",
                    "content": {
                        "href": "https://cdn.example/1.jpg",
                        "thumb": "https://cdn.example/t.jpg"
                    }
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_ok, 200, "{r_ok}");
        assert_eq!(r_ok["message"]["raw"]["quote"]["ownerId"], "3000000000");
        assert_eq!(r_ok["message"]["reply_to"]["owner"], "3000000000");
        assert_eq!(r_ok["message"]["ttl"], 90_000);

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        let (props, _) = parse_tlv_props(&recorded[0].body, 3, recorded[0].body[2]);
        assert_eq!(props.ttl, Some(90_000));
        let q = props.quote.as_ref().unwrap();
        assert_eq!(q.0, high_uid as i32);
        assert_eq!(q.7, 0);
        let att: Value = serde_json::from_str(&q.6).unwrap();
        assert_eq!(att["href"], "https://cdn.example/1.jpg");
        assert_eq!(att["thumb"], "https://cdn.example/t.jpg");

        fake_sock.peer.abort();
    }
}
