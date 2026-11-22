use std::sync::Arc;
use axum::{Json,extract::{State,Request,Path},http::{StatusCode,HeaderMap,header,Uri},response::{IntoResponse,Response}};
use serde_json::{Value,json};

use super::{App,error,send};

fn id(body:&Value)->Result<Option<u32>,Response>{
    let Some(value)=body.get("call_id").filter(|value|!value.is_null()&&*value!="")else{return Ok(None)};
    let parsed=value.as_u64().or_else(||value.as_str()?.trim().parse::<u64>().ok());
    match parsed.filter(|number|(1..=u32::MAX as u64).contains(number)) {
        Some(number)=>Ok(Some(number as u32)),None=>Err(send::bad("call_id phai la so nguyen uint32")),
    }
}

fn result(result:Result<Value,crate::calls::service::CallServiceError>)->Response{
    use crate::calls::service::CallServiceError;
    match result {
        Ok(value)=>Json(value).into_response(),
        Err(CallServiceError::Business(code))=>Json(json!({"ok":false,"error":code})).into_response(),
        Err(CallServiceError::Unsupported("group_call_unsupported"))=>Json(json!({"ok":false,"error":"group_call_unsupported","hint":"app chua ho tro cuoc goi nhom"})).into_response(),
        Err(CallServiceError::Bad(code))=>error(StatusCode::BAD_REQUEST,code),
        Err(CallServiceError::Unsupported(code))=>error(StatusCode::BAD_REQUEST,code),
        Err(CallServiceError::BadGateway(code))=>error(StatusCode::BAD_GATEWAY,code),
        Err(CallServiceError::Upstream(upstream_error))=>error(StatusCode::BAD_GATEWAY,&upstream_error.to_string()),
    }
}

pub(super) async fn list(State(app):State<Arc<App>>,request:Request)->Response{
    let receive=match send::receiving(&app,&request){Ok(receive)=>receive,Err(error)=>return error};
    Json(receive.calls.snapshot()).into_response()
}

pub(super) async fn audio_out(State(app):State<Arc<App>>,Path(token):Path<String>,uri:Uri)->Response {
    let runtimes={let accounts=app.accounts.lock().unwrap();
        if let Some(uid)=super::account_registry::query_account(&uri) {
            match accounts.select(&uid) {
                Ok(runtime) => vec![runtime],
                Err(_) => return error(StatusCode::NOT_FOUND, "token_khong_hop_le"),
            }
        }else{accounts.runtimes().cloned().collect::<Vec<_>>()}};
    let Some(rx)=runtimes.iter().find_map(|runtime|runtime.receive().and_then(|r|r.calls.subscribe_audio(&token)))else{return error(StatusCode::NOT_FOUND,"token_khong_hop_le");};
    let stream=futures_util::stream::unfold((true,rx,tokio::time::interval(std::time::Duration::from_millis(20))),|(first,mut rx,mut tick)|async move {
        if first {return Some((Ok::<_,std::io::Error>(crate::calls::audio::wav_header()),(false,rx,tick)));}
        tick.tick().await;
        let frame=crate::calls::audio::output_frame(&mut rx)?;
        Some((Ok(frame),(false,rx,tick)))
    });
    ([(header::CONTENT_TYPE,"audio/wav"),(header::CACHE_CONTROL,"no-store")],axum::body::Body::from_stream(stream)).into_response()
}

pub(super) async fn audio_in(State(app):State<Arc<App>>,Path(id):Path<u32>,request:Request)->Response {
    if !super::authenticated(&app,request.headers()){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let bytes=match axum::body::to_bytes(request.into_body(),64000).await {Ok(b)=>b,Err(_)=>return error(StatusCode::PAYLOAD_TOO_LARGE,"am_thanh_qua_lon")};
    let Some(receive)=app.zalo.receive()else{return error(StatusCode::CONFLICT,"chua_co_media");};
    match receive.calls.send_pcm(id,&bytes){Ok(())=>Json(json!({"ok":true,"call_id":id,"bytes":bytes.len()})).into_response(),Err(_)=>error(StatusCode::CONFLICT,"chua_co_media")}
}

pub(super) async fn request(State(app):State<Arc<App>>,request:Request)->Response{
    let receive=match send::receiving(&app,&request){Ok(receive)=>receive,Err(error)=>return error};
    let body=match send::body(request).await{Ok(body)=>body,Err(error)=>return error};
    if let Some(kind)=body.get("type").filter(|value|!value.is_null()).and_then(Value::as_str){if !matches!(kind,"user"|"group"){return send::bad("type phai la user|group");}}
    if body.get("type").is_some_and(|value|!value.is_null()&&!value.is_string()){return send::bad("type phai la chuoi");}
    if body.get("video").is_some_and(|value|!value.is_null()&&!value.is_boolean()){return send::bad("video phai la bool");}
    for key in ["peer_name","codec","srtp","extend_profile"]{if let Err(error)=send::text(&body,key){return error;}}
    if body["srtp"].as_str().is_some_and(|mode|!matches!(mode,""|"sess"|"off"|"key")){return send::bad("srtp phai la sess|off|key");}
    if body["extend_profile"].as_str().is_some_and(|mode|!matches!(mode,""|"native"|"pc"|"zca")){return send::bad("extend_profile khong hop le");}
    let settings=match call_options(&app,&body){Ok(settings)=>settings,Err(error)=>return error};
    let response=receive.calls.request(&body).await;
    if let Ok(value)=&response{if let Some(id)=value["call_id"].as_u64(){receive.calls.remember_devices(id as u32,settings);receive.calls.auto_media_devices(id as u32);}}
    result(response)
}

pub(super) async fn answer(State(app):State<Arc<App>>,request:Request)->Response{
    let receive=match send::receiving(&app,&request){Ok(receive)=>receive,Err(error)=>return error};
    let body=match send::body(request).await{Ok(body)=>body,Err(error)=>return error};
    let call_id=match id(&body){Ok(id)=>id,Err(error)=>return error};
    let settings=match call_options(&app,&body){Ok(settings)=>settings,Err(error)=>return error};
    if let Err(error)=send::text(&body,"codec"){return error;}
    let response=receive.calls.answer_with(call_id,&body).await;
    if let Ok(value)=&response {
        if value["already"]!=true {if let Some(id)=value["call_id"].as_u64(){receive.calls.remember_devices(id as u32,settings);receive.calls.auto_media_devices(id as u32);}}
    }
    match response {
        Err(error @ (crate::calls::service::CallServiceError::Upstream(_)|crate::calls::service::CallServiceError::BadGateway(_)))=>{
            if error.error()=="chua_dang_nhap"{return super::error(StatusCode::UNAUTHORIZED,"chua_dang_nhap");}business(error.error())
        },response=>result(response),
    }
}

pub(super) async fn reject(State(app):State<Arc<App>>,request:Request)->Response{
    let receive=match send::receiving(&app,&request){Ok(receive)=>receive,Err(error)=>return error};
    let body=match send::body(request).await{Ok(body)=>body,Err(error)=>return error};
    let call_id=match id(&body){Ok(id)=>id,Err(error)=>return error};
    match receive.calls.reject(call_id).await{
        Ok(mut value)=>{value.as_object_mut().unwrap().remove("call_id");Json(value).into_response()},
        Err(error)=>result(Err(error)),
    }
}

pub(super) async fn end(State(app):State<Arc<App>>,request:Request)->Response{
    let receive=match send::receiving(&app,&request){Ok(receive)=>receive,Err(error)=>return error};
    let body=match send::body(request).await{Ok(body)=>body,Err(error)=>return error};
    let call_id=match id(&body){Ok(id)=>id,Err(error)=>return error};
    result(receive.calls.end(call_id).await)
}

pub(super) async fn media(State(app):State<Arc<App>>,request:Request)->Response{
    media_command(app,request,None).await
}

async fn media_command(app:Arc<App>,request:Request,forced:Option<&str>)->Response {
    let upgrade=forced==Some("upgrade");
    let receive=match send::receiving(&app,&request){Ok(receive)=>receive,Err(error)=>return error};
    let mut body=match send::body(request).await{Ok(body)=>body,Err(error)=>return error};
    let call_id=match id(&body){Ok(id)=>id,Err(error)=>return error};
    if body.get("action").is_some_and(|value|!value.is_null()&&!value.is_string()){return error(StatusCode::BAD_REQUEST,"action_khong_hop_le");}
    if body.get("target").is_some_and(|value|!value.is_null()&&!value.is_string()){return error(StatusCode::BAD_REQUEST,"target_khong_hop_le");}
    let action=body.get("action").and_then(Value::as_str).unwrap_or("start").to_owned();
    let action=action.as_str();
    if !matches!(action,"start"|"stop"|"status"|"gain"|"standby"){return error(StatusCode::BAD_REQUEST,"action_khong_hop_le");}
    let target=forced.unwrap_or_else(||body.get("target").and_then(Value::as_str).unwrap_or("both")).to_owned();let target=target.as_str();
    if !matches!(target,"mic"|"speaker"|"video"|"both"|"accept_video"|"upgrade"){return error(StatusCode::BAD_REQUEST,"target_khong_hop_le");}
    for key in ["source","ha_device"]{if let Err(error)=send::text(&body,key){return error;}}
    let Some(call)=receive.calls.active_call(call_id)else{return business(if upgrade{"chua_nghe_may"}else{"no_live_call"})};
    let call_id=call.call_id.parse::<u32>().unwrap();
    let defaults=app.devices.get(app.zalo.summary().3);
    let mut settings=receive.calls.call_devices(call_id,defaults);
    if action=="standby" {
        let got=match remember_standby(&mut settings,&body){Ok(got)=>got,Err(error)=>return error};
        receive.calls.remember_devices(call_id,settings);
        return Json(json!({"ok":true,"call_id":call_id,"standby":got})).into_response();
    }
    if action=="gain" {
        if !matches!(target,"mic"|"speaker"){return send::bad("target phai la mic|speaker");}
        let level=body.get("level").filter(|v|!v.is_null());let step=body.get("step").filter(|v|!v.is_null());
        if level.is_some()==step.is_some(){return send::bad("can level hoac step");}
        let key=format!("{target}_gain");let current=settings[&key].as_f64().unwrap_or(0.0);let current=if current==0.0{100.0}else{current};
        let value=if let Some(level)=level{crate::calls::devices::number(level)}else{step.and_then(crate::calls::devices::number).map(|n|n+current)};
        let Some(value)=value else{return send::bad("gain phai la so");};settings[&key]=json!(value.round().clamp(0.0,300.0) as u64);
    }
    if let Some(picked)=body["ha_device"].as_str().filter(|v|!v.is_empty()) {
        let kind=if matches!(target,"video"|"upgrade"){"camera"}else{target};
        let Some(device)=app.devices.lookup(kind,picked)else{return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":"thiet_bi_ha_khong_co_trong_danh_sach"}))).into_response()};
        body[format!("{kind}_url")]=device["url"].clone();if kind=="mic"{body["mic_format"]=device["format"].clone();}
    }
    if let Some(source)=body.get("source").cloned() {let key=match target{"mic"=>"mic_url","speaker"=>"speaker_url",_=>"camera_url"};body[key]=source;}
    for key in ["mic_url","speaker_url","camera_url"]{if body[key].as_str().is_some_and(|s|s.eq_ignore_ascii_case("off")){body[key]=json!("");}}
    if let Some(flag)=body["echo_guard"].as_str(){body["echo_guard"]=json!(matches!(flag.to_lowercase().as_str(),"1"|"true"|"yes"|"on"));}
    for key in ["width","height","fps","bitrate_kbps"] {
        if let Some(value)=body.get(key).cloned() {
            if !body["video"].is_object(){body["video"]=json!({});}
            body["video"][key]=value;
        }
    }
    if let Err(code)=crate::calls::devices::merge(&mut settings,&body){return send::bad(&code);}
    if action=="start" {
        if call.status!="answered"{return business("chua_nghe_may");}
        if target=="accept_video"&&body.get("camera_url").is_none(){settings["camera_url"]=json!("");}
        for (key,kind) in [("mic_url","mic"),("speaker_url","speaker"),("camera_url","video")] {
            if target==kind||(key=="camera_url"&&target=="upgrade") {
                if settings[key]==""&&(key!="camera_url"||body.get(key).is_none()) {
                    settings[key]=settings["standby"][key].clone();
                    if key=="mic_url"&&body.get("mic_format").is_none() {
                        if let Some(format)=settings["standby"]["mic_format"].as_str(){settings["mic_format"]=json!(format);}
                    }
                }
                if settings[key].as_str().unwrap_or("").is_empty()&&target!="upgrade"{return business(match key{"mic_url"=>"chua_co_mic_url","speaker_url"=>"chua_co_speaker_url",_=>"chua_co_camera"});}
            }
        }
    }
    result(receive.calls.control_media(call_id,action,target,settings).await)
}

pub(super) async fn upgrade_video(State(app):State<Arc<App>>,request:Request)->Response{
    media_command(app,request,Some("upgrade")).await
}
pub(super) async fn video(State(app):State<Arc<App>>,request:Request)->Response{media_command(app,request,Some("video")).await}

fn business(code:&str)->Response {Json(json!({"ok":false,"error":code})).into_response()}

fn remember_standby(settings:&mut Value,body:&Value)->Result<Vec<&'static str>,Response> {
    let mut standby=settings.get("standby").cloned().unwrap_or_else(||json!({}));let mut got=Vec::new();
    for key in ["mic_url","mic_format","camera_url","speaker_url"] {
        if let Some(value)=body.get(format!("standby_{key}")) {
            if value.is_null()||value.as_str().is_some_and(|s|s.trim().is_empty()||s.trim().eq_ignore_ascii_case("off")){continue;}
            let mut patch=json!({});patch[key]=value.clone();let mut checked=crate::calls::devices::defaults();
            crate::calls::devices::merge(&mut checked,&patch).map_err(|code|send::bad(&code))?;
            standby[key]=checked[key].clone();got.push(key);
        }
    }
    if !got.is_empty(){settings["standby"]=standby;}
    let mut reasons=settings.get("standby_loi").cloned().unwrap_or_else(||json!({}));
    for kind in ["mic","camera","speaker"] {
        let reason=send::text(body,&format!("standby_loi_{kind}"))?;
        if !reason.is_empty() {
            reasons[kind]=json!(reason.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(110).collect::<String>());
        }
    }
    if reasons.as_object().is_some_and(|values|!values.is_empty()){settings["standby_loi"]=reasons;}
    got.sort_unstable();Ok(got)
}

fn call_options(app:&App,body:&Value)->Result<Value,Response> {
    let mut settings=app.devices.get(app.zalo.summary().3);let mut patch=body.clone();
    for key in ["mic_url","camera_url","speaker_url"]{if patch[key].as_str().is_some_and(|s|s.eq_ignore_ascii_case("off")){patch[key]=json!("");}}
    if let Some(flag)=patch["echo_guard"].as_str(){patch["echo_guard"]=json!(matches!(flag.to_lowercase().as_str(),"1"|"true"|"yes"|"on"));}
    crate::calls::devices::merge(&mut settings,&patch).map_err(|code|send::bad(&code))?;
    remember_standby(&mut settings,body)?;Ok(settings)
}

pub(super) async fn say(State(app):State<Arc<App>>,request:Request)->Response{
    let receive=match send::receiving(&app,&request){Ok(receive)=>receive,Err(error)=>return error};
    if request.headers().get(header::CONTENT_LENGTH).and_then(|value|value.to_str().ok()).and_then(|value|value.parse::<usize>().ok()).is_some_and(|size|size>8*1024*1024+4096){
        return error(StatusCode::PAYLOAD_TOO_LARGE,"am_thanh_qua_lon");
    }
    let ctype=request.headers().get(header::CONTENT_TYPE).and_then(|v|v.to_str().ok()).unwrap_or("").to_owned();
    let raw=match axum::body::to_bytes(request.into_body(),8*1024*1024+4096).await{Ok(raw)=>raw,Err(_)=>return error(StatusCode::PAYLOAD_TOO_LARGE,"am_thanh_qua_lon")};
    let attachment=match super::attachment::parse(&raw,&ctype){Ok(file)=>file,Err(_)=>return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":"thieu_file"}))).into_response()};
    let Some(file)=attachment.files.get("file")else{return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":"thieu_file"}))).into_response();};
    if file.data.is_empty(){return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":"thieu_file"}))).into_response();}
    if file.data.len()>8*1024*1024{return error(StatusCode::PAYLOAD_TOO_LARGE,"am_thanh_qua_lon");}
    let body=json!({"call_id":attachment.fields.get("call_id").cloned().unwrap_or_default()});
    let call_id=match id(&body){Ok(id)=>id,Err(error)=>return error};
    let Some(call)=receive.calls.active_call(call_id)else{return Json(json!({"ok":false,"error":"chua_nghe_may"})).into_response()};
    let call_id=call.call_id.parse::<u32>().unwrap_or(0);
    match receive.calls.send_audio(call_id,&file.data){
        Ok(())=>Json(json!({"ok":true,"call_id":call_id,"bytes":file.data.len()})).into_response(),
        Err(error)=>result(Err(error)),
    }
}

pub(super) async fn devices(State(app):State<Arc<App>>,request:Request)->Response {
    if let Err(error)=send::receiving(&app,&request){return error;}
    let active=app.zalo.summary().3;
    let params:std::collections::HashMap<String,String>=reqwest::Url::parse(&format!("http://loopback.invalid{}",request.uri())).unwrap().query_pairs().into_owned().collect();
    let client=match crate::calls::devices::Devices::which(active,params.get("client").map(String::as_str)){Ok(c)=>c,Err(code)=>return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":code}))).into_response()};
    Json(json!({"ok":true,"devices":crate::calls::devices::public(app.devices.get(client)),"client":client,"active":active,"all":app.devices.public_all(active)})).into_response()
}
pub(super) async fn save_devices(State(app):State<Arc<App>>,request:Request)->Response {
    if let Err(error)=send::receiving(&app,&request){return error;}
    let body=match send::body(request).await{Ok(body)=>body,Err(error)=>return error};let active=app.zalo.summary().3;
    if body.get("client").is_some_and(|v|!v.is_null()&&!v.is_string()){return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":"client phai la web hoac pc"}))).into_response();}
    let client=match crate::calls::devices::Devices::which(active,body["client"].as_str()){Ok(c)=>c,Err(code)=>return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":code}))).into_response()};
    match app.devices.update(client,&body) {
        Ok(devices)=>Json(json!({"ok":true,"devices":devices,"client":client,"active":active})).into_response(),
        Err(code)=>(StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":code}))).into_response(),
    }
}
pub(super) async fn ha_devices(State(app):State<Arc<App>>,request:Request)->Response {
    if let Err(error)=send::receiving(&app,&request){return error;}
    let body=match send::body(request).await{Ok(body)=>body,Err(error)=>return error};
    match app.devices.replace_ha(&body) {Ok(count)=>Json(json!({"ok":true,"count":count})).into_response(),Err(code)=>(StatusCode::BAD_REQUEST,Json(json!({"ok":false,"error":code}))).into_response()}
}

pub(super) async fn ha_devices_get(State(app):State<Arc<App>>,request:Request)->Response {
    if let Err(error)=send::receiving(&app,&request){return error;}
    Json(json!({"ok":true,"devices":app.devices.catalog()})).into_response()
}

pub(super) async fn calltrace(State(app):State<Arc<App>>,headers:HeaderMap)->Response{
    if !super::authenticated(&app,&headers){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let trace=crate::calls::trace::CallTrace::new(&app.zalo.dir);
    let receive=app.zalo.receive();
    let empty=crate::calls::CallStore::default();
    let store=receive.as_ref().map(|receive|receive.calls.store.as_ref()).unwrap_or(&empty);
    Json(json!({"ok":true,"enabled":true,"keep":3,"calls":trace.list(store)})).into_response()
}

pub(super) async fn calltrace_read(State(app):State<Arc<App>>,headers:HeaderMap,Path(id):Path<String>)->Response{
    if !super::authenticated(&app,&headers){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let trace=crate::calls::trace::CallTrace::new(&app.zalo.dir);
    let Some(text)=trace.read(&id)else{return error(StatusCode::NOT_FOUND,"khong_co_nhat_ky");};
    let disposition=format!("inline; filename=\"calltrace-{id}.log\"");
    ([(header::CONTENT_TYPE,"text/plain; charset=utf-8"),(header::CONTENT_DISPOSITION,disposition.as_str())],text).into_response()
}
