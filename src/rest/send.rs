use std::sync::Arc;
use axum::{Json,extract::{State,Path,Request},http::StatusCode,response::{IntoResponse,Response}};
#[cfg(test)]
use axum::body::to_bytes; // chỉ test (qua `use super::*`) còn dùng; mã chạy thật đọc thân bằng `read_body` có hạn giờ
use serde_json::{Value,json};
use super::{App,authenticated,error,MAX_JSON};
use crate::{receive::Receive,zalo::{chat::{self,Sent},recall,rich_text}};

pub(super) fn receiving(app:&App,request:&Request)->Result<Arc<Receive>,Response> {
    if !authenticated(app,request.headers()){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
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
pub(super) async fn record(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str)->Result<Value,Response> {
    record_with_recall(receive,kind,id,sent,message_kind,text,filename,0).await
}
async fn record_with_recall(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str,recall_after:u64)->Result<Value,Response> {
    record_full(receive,kind,id,sent,message_kind,text,filename,recall_after,None,&[]).await
}
/// Như Zalo gửi cho bên NHẬN (raw.content.params): ảnh gửi theo album phải giữ vị trí album trong bản ghi tự gửi, không thì
/// giao diện bên GỬI hiện từng ảnh rời (đo 27/11: 3 ảnh go2rtc HA gửi — bên nhận có group_layout_id, bên gửi raw chỉ 4 khoá).
fn album_params(bundle:&Value)->Option<Value>{
    bundle.get("groupLayoutId").filter(|v|v.as_str().is_some_and(|s|!s.is_empty())).map(|gid|json!({"params":{
        "group_layout_id":gid,"id_in_group":bundle["idInGroup"],"total_item_in_group":bundle["totalItemInGroup"],"is_group_layout":bundle["isGroupLayout"]}}))
}
/// `mentions`: đúng danh sách đã gửi lên Zalo (mentionInfo) — bản ghi tự gửi phải mang như tin nhận (ingress `mentions`), không thì giao diện
/// không tô màu/không bấm được @Tên trong tin của mình (chủ máy 29/11: «tôi đánh mới cũng bị»).
async fn record_full(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str,recall_after:u64,content:Option<Value>,mentions:&[Value])->Result<Value,Response> {
    let mid=crate::store::first(&sent.data,&["msgId","msgID","messageId","globalMsgId"]);
    let mut local=json!({"id":mid,"client_id":sent.client_id.to_string(),"sender_id":receive.chat.own(),"sender_name":"Tôi","text":text,
        "time":crate::auth::now() as u64,"kind":message_kind,"direction":"out","is_self":true,"file_name":filename,"file_url":sent.file_url.clone().map_or(Value::Null,|u|json!(u)),
        "raw":{"msgId":mid,"cliMsgId":sent.client_id.to_string(),"uidFrom":receive.chat.own(),"ts":sent.client_id}});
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
pub(super) async fn send(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let raw_msg_in=match text(&body,"message"){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let fmt_in=match text(&body,"format"){Ok(v)=>v.trim().to_lowercase(),Err(e)=>return e};
    let mut fmt=if fmt_in.is_empty(){"plain".to_owned()}else{fmt_in};
    if !matches!(fmt.as_str(),"plain"|"markdown"){return bad("format phải là plain hoặc markdown");}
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
            Err(e)=>return bad(&e),
        }
    } else {
        match rich_text::normalize_style(body.get("style")) {Ok(s)=>s,Err(e)=>return bad(&e)}
    };
    let emphasis=match rich_text::normalize_emphasis(body.get("auto_emphasis")){Ok(v)=>v,Err(e)=>return bad(&e)};
    let emoji_present=body.get("emoji").is_some_and(|v|!v.is_null()&&*v!=false&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
    let zalo_emoji_present=body.get("zalo_emoji").is_some_and(|v|!v.is_null()&&*v!=false&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
    let need_render=fmt!="plain"||emphasis.is_some()||has_styles||emoji_present||zalo_emoji_present||rich_text::style_is_active(&style_parsed)||auto_emoji;
    let (message,styles)=if need_render {
        match rich_text::render(&raw_msg,&fmt,emphasis,body.get("styles"),body.get("emoji"),auto_emoji,body.get("zalo_emoji"),&style_parsed) {
            Ok((rendered,list))=>(rendered,if list.is_empty(){None}else{Some(Value::Array(list))}),
            Err(e)=>return bad(&e),
        }
    } else {
        (raw_msg.trim().to_owned(),None)
    };
    if message.trim().is_empty(){return bad("message rong");}
    let ttl=match ttl(&body){Ok(0)=>receive.chat.conversation_ttl(&id).await,Ok(n)=>n,Err(e)=>return e};   // hội thoại bật «tin tự xoá»: MỌI loại tin mang ttl của nó (chủ máy 27/11)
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
        match record_full(&receive,kind,&id,part.sent,"text",&part.text,"",recall_after,None,&part.mentions).await {
            Ok(value)=>{saved.push(value["message"].clone());last=Some(value);},Err(e)=>return e,
        }
    }
    match outcome.error {
        None=>match last {
            Some(mut value)=>{value["ai_style"]=json!(ai_used);if total>1{value["parts"]=json!(total);}Json(value).into_response()},
            None=>bad("message rong"),
        },
        Some(e)=>if saved.is_empty() {upstream(e)} else {
            // Đã gửi được một phần: trả lỗi kèm bản ghi các đoạn đã lưu + phần chưa gửi,
            // để phía gọi retry chỉ gửi phần còn lại, không gửi trùng đoạn đã tới Zalo.
            let status=if matches!(e,chat::Error::LoggedOut){StatusCode::UNAUTHORIZED}else{StatusCode::BAD_GATEWAY};
            (status,Json(json!({"error":e.to_string(),"partial":true,"sent":saved,"sent_parts":sent_count,"parts":total,"remaining":chat::unsent_text(&message,sent_count),"ai_style":ai_used}))).into_response()
        },
    }
}
pub(super) async fn sendlink(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let link=match text(&body,"link"){Ok(v)=>v.trim(),Err(e)=>return e};
    if link.is_empty(){return bad("link rong");}
    for key in ["message","title","desc","thumbnail","thumb"]{if let Err(e)=text(&body,key){return e;}}
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ttl=match ttl(&body){Ok(0)=>receive.chat.conversation_ttl(&id).await,Ok(n)=>n,Err(e)=>return e};   // hội thoại bật «tin tự xoá»: MỌI loại tin mang ttl của nó (chủ máy 27/11)
    match receive.chat.send_link(kind,&id,&body,ttl).await {
        Ok(sent)=>{let message=text(&body,"message").unwrap();
            match record_with_recall(&receive,kind,&id,sent,"text",if message.is_empty(){link}else{message},"",recall_after).await {Ok(value)=>Json(value).into_response(),Err(e)=>e}},
        Err(e)=>upstream(e),
    }
}
pub(super) async fn sendcontact(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let contact_id=match text(&body,"contact_id"){Ok(v)=>v.trim(),Err(e)=>return e};
    if contact_id.is_empty(){return bad("contact_id rong");}
    for key in ["name","avatar","qr_code_url","oa_short_link","g_contact_id"]{if let Err(e)=text(&body,key){return e;}}
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ttl=match ttl(&body){Ok(0)=>receive.chat.conversation_ttl(&id).await,Ok(n)=>n,Err(e)=>return e};   // hội thoại bật «tin tự xoá»: MỌI loại tin mang ttl của nó (chủ máy 27/11)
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
            match record_full(&receive,kind,&id,sent,"contact",title,"",recall_after,Some(content),&[]).await {
                Ok(value)=>Json(value).into_response(),Err(e)=>e
            }
        },
        Err(e)=>upstream(e),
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
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(input.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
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
    let ttl=match ttl(&input){Ok(0)=>receive.chat.conversation_ttl(&id).await,Ok(n)=>n,Err(e)=>return e};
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
            match record_full(&receive,kind,&id,sent,if photo{"photo"}else if video{"video"}else{"file"},if (photo||video)&&!caption.is_empty(){&caption}else{&file.filename},&file.filename,recall_after,album,&sent_mentions).await{Ok(v)=>Json(v).into_response(),Err(e)=>e}
        },
        Err(e)=>upstream(e),
    }
}
pub(super) async fn sendvoice(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let mut attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(input.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let Some(file)=attachment.files.remove("file")else{return bad("thieu file (field 'file')")};
    if file.filename.trim().is_empty(){return bad("dinh kem: thieu ten file");}
    if file.data.is_empty(){return bad("file rong (0 byte)");}
    let (aac,converted)=match crate::zalo::voice::ensure_aac(file.data,receive.valid.clone()).await {
        Ok(result)=>result,Err(e)=>return error(StatusCode::BAD_GATEWAY,&format!("khong_chuyen_duoc_sang_aac: {e}")),
    };
    let ttl=receive.chat.conversation_ttl(&id).await;
    match receive.chat.send_voice(kind,&id,&aac,ttl).await {
        Ok((sent,url))=>match record_with_recall(&receive,kind,&id,sent,"voice","voice.aac","voice.aac",recall_after).await {
            Ok(mut value)=>{value["voice_url"]=json!(url);value["converted_to_aac"]=json!(converted);value["note"]=json!("AAC-LC mono 16 kHz ADTS; asyncfile/upload, file_done, forward msgType=3.");Json(value).into_response()},Err(e)=>e,
        },Err(e)=>upstream(e),
    }
}
