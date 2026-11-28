use std::{sync::Arc,time::Duration};
use axum::{extract::{State,Request},http::{header,StatusCode},response::{Response,IntoResponse}};
use super::{App,error};

fn query_param(request:&Request,key:&str)->Option<String> {
    let mut query=reqwest::Url::parse("http://loopback.invalid/").unwrap();
    query.set_query(request.uri().query());
    query.query_pairs().find(|(name,_)|name==key).map(|(_,value)|value.into_owned())
}

pub(super) async fn snapshot(State(app):State<Arc<App>>,request:Request)->Response {
    let caller = super::call_api::caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    if !super::authenticated(&app,request.headers()){
        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), "");
        return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");
    }
    let id=match query_param(&request,"call_id").filter(|s|!s.is_empty()) {
        Some(id)=>match id.parse::<u32>().ok().filter(|id|*id>0){
            Some(id)=>Some(id),
            None=>{
                super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("call_id_khong_hop_le"), "");
                return error(StatusCode::BAD_REQUEST,"call_id phai la so nguyen uint32");
            }
        },
        None=>None,
    };
    let Some(receive)=app.zalo.receive()else{
        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
        return error(StatusCode::NOT_FOUND,"no_live_call");
    };
    match receive.calls.video_snapshot(id) {
        Some(Some(jpeg))=>([(header::CONTENT_TYPE,"image/jpeg"),(header::CACHE_CONTROL,"no-store")],jpeg).into_response(),
        Some(None)=>(StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, "no-store")]).into_response(),
        None=>{
            let existing = super::call_api::existing_call_id(&receive, id);
            super::call_api::trace_rest_call(&app.zalo.trace, existing, caller, &path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
            error(StatusCode::NOT_FOUND,"no_live_call")
        }
    }
}

pub(super) async fn view(State(app):State<Arc<App>>,request:Request)->Response {
    let caller = super::call_api::caller_kind(&app, request.headers());
    let path = request.uri().path().to_owned();
    let token=query_param(&request,"token").unwrap_or_default();
    let rx=if !token.is_empty() {
        // Đường xem hình xác thực bằng token riêng của cuộc gọi (như audio out/tap): tìm token ở MỌI tài khoản,
        // hoặc đúng tài khoản nếu có ?account=.
        let runtimes={let accounts=app.accounts.lock().unwrap();
            if let Some(uid)=super::account_registry::query_account(request.uri()) {
                match accounts.select(&uid) {
                    Ok(runtime) => vec![runtime],
                    Err(_) => {
                        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("token_khong_hop_le"), "");
                        return error(StatusCode::NOT_FOUND,"token_khong_hop_le");
                    }
                }
            }else{accounts.runtimes().cloned().collect::<Vec<_>>()}};
        let Some((trace, rx))=runtimes.iter().find_map(|runtime|runtime.receive().and_then(|receive|receive.calls.subscribe_video(&token).map(|rx|(runtime.trace.clone(),rx))))else{
            super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("token_khong_hop_le"), "");
            return error(StatusCode::NOT_FOUND,"token_khong_hop_le");
        };
        super::call_api::trace_rest_call(&trace, None, caller, &path, StatusCode::OK, None, "");
        rx
    } else {
        if !super::authenticated(&app,request.headers()){
            super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::UNAUTHORIZED, Some("chua_dang_nhap_app"), "");
            return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");
        }
        let id=match query_param(&request,"call_id").filter(|s|!s.is_empty()) {
            Some(id)=>match id.parse::<u32>().ok().filter(|id|*id>0){
                Some(id)=>Some(id),
                None=>{
                    super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::BAD_REQUEST, Some("call_id_khong_hop_le"), "");
                    return error(StatusCode::BAD_REQUEST,"call_id phai la so nguyen uint32");
                }
            },
            None=>None,
        };
        let runtime = {
            let accounts = app.accounts.lock().unwrap();
            if let Some(uid) = super::account_registry::query_account(request.uri()) {
                match accounts.select(&uid) {
                    Ok(runtime) => runtime,
                    Err(resp) => {
                        super::call_api::trace_rest_call(&app.zalo.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("khong_ro_tai_khoan"), "");
                        return resp;
                    }
                }
            } else {
                accounts.default().clone()
            }
        };
        let Some(receive)=runtime.receive()else{
            super::call_api::trace_rest_call(&runtime.trace, None, caller, &path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
            return error(StatusCode::NOT_FOUND,"no_live_call");
        };
        let existing = super::call_api::existing_call_id(&receive, id);
        match receive.calls.subscribe_video_for_call(id) {
            Ok(rx)=>{
                super::call_api::trace_rest_call(&runtime.trace, existing, caller, &path, StatusCode::OK, None, "");
                rx
            }
            Err(crate::calls::service::VideoViewError::NoLiveCall)=>{
                super::call_api::trace_rest_call(&runtime.trace, existing, caller, &path, StatusCode::NOT_FOUND, Some("no_live_call"), "");
                return error(StatusCode::NOT_FOUND,"no_live_call");
            }
            Err(crate::calls::service::VideoViewError::NoVideo)=>{
                super::call_api::trace_rest_call(&runtime.trace, existing, caller, &path, StatusCode::CONFLICT, Some("chua_co_hinh"), "");
                return error(StatusCode::CONFLICT,"chua_co_hinh");
            }
            Err(crate::calls::service::VideoViewError::TooManyViewers)=>{
                super::call_api::trace_rest_call(&runtime.trace, existing, caller, &path, StatusCode::TOO_MANY_REQUESTS, Some("qua_nhieu_nguoi_xem"), "");
                return error(StatusCode::TOO_MANY_REQUESTS,"qua_nhieu_nguoi_xem");
            }
        }
    };
    let mut tick=tokio::time::interval(Duration::from_millis(200));tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let stream=futures_util::stream::unfold((rx,true,tick),|(mut rx,first,mut tick)|async move {
        tick.tick().await;
        let current=if first{rx.borrow_and_update().clone().filter(|p|p.at.elapsed()<=crate::calls::video::FRESH)}else{None};
        let picture=match current {
            Some(picture)=>picture,
            None=>{
                if !tokio::time::timeout(crate::calls::video::FRESH,rx.changed()).await.is_ok_and(|result|result.is_ok()){return None;}
                let picture=rx.borrow_and_update().clone();picture?
            }
        };
        if picture.at.elapsed()>crate::calls::video::FRESH{return None;}
        let mut part=format!("--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",picture.jpeg.len()).into_bytes();
        part.extend_from_slice(&picture.jpeg);part.extend_from_slice(b"\r\n");
        Some((Ok::<_,std::io::Error>(part),(rx,false,tick)))
    });
    ([(header::CONTENT_TYPE,"multipart/x-mixed-replace;boundary=frame"),(header::CACHE_CONTROL,"no-store"),
        (header::X_CONTENT_TYPE_OPTIONS,"nosniff")],axum::body::Body::from_stream(stream)).into_response()
}
