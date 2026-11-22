use std::{sync::Arc,time::Duration};
use axum::{extract::{State,Request},http::{header,StatusCode},response::{Response,IntoResponse}};
use super::{App,error};

fn query_param(request:&Request,key:&str)->Option<String> {
    let mut query=reqwest::Url::parse("http://loopback.invalid/").unwrap();
    query.set_query(request.uri().query());
    query.query_pairs().find(|(name,_)|name==key).map(|(_,value)|value.into_owned())
}

pub(super) async fn snapshot(State(app):State<Arc<App>>,request:Request)->Response {
    if !super::authenticated(&app,request.headers()){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let id=match query_param(&request,"call_id").filter(|s|!s.is_empty()) {
        Some(id)=>match id.parse::<u32>().ok().filter(|id|*id>0){Some(id)=>Some(id),None=>return error(StatusCode::BAD_REQUEST,"call_id phai la so nguyen uint32")},None=>None,
    };
    let Some(receive)=app.zalo.receive()else{return error(StatusCode::NOT_FOUND,"no_live_call");};
    match receive.calls.video_snapshot(id) {
        Some(Some(jpeg))=>([(header::CONTENT_TYPE,"image/jpeg"),(header::CACHE_CONTROL,"no-store")],jpeg).into_response(),
        Some(None)=>error(StatusCode::CONFLICT,"chua_co_hinh"),
        None=>error(StatusCode::NOT_FOUND,"no_live_call"),
    }
}

pub(super) async fn view(State(app):State<Arc<App>>,request:Request)->Response {
    let token=query_param(&request,"token").unwrap_or_default();
    // Đường xem hình xác thực bằng token riêng của cuộc gọi (như audio out/tap): tìm token ở MỌI tài khoản,
    // hoặc đúng tài khoản nếu có ?account=.
    let runtimes={let accounts=app.accounts.lock().unwrap();
        if let Some(uid)=super::account_registry::query_account(request.uri()) {
            match accounts.select(&uid) {
                Ok(runtime) => vec![runtime],
                Err(_) => return error(StatusCode::NOT_FOUND,"token_khong_hop_le"),
            }
        }else{accounts.runtimes().cloned().collect::<Vec<_>>()}};
    let Some(rx)=runtimes.iter().find_map(|runtime|runtime.receive().and_then(|receive|receive.calls.subscribe_video(&token)))else{return error(StatusCode::NOT_FOUND,"token_khong_hop_le");};
    let mut tick=tokio::time::interval(Duration::from_millis(200));tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let stream=futures_util::stream::unfold((rx,true,tick),|(mut rx,first,mut tick)|async move {
        tick.tick().await;
        let current=if first{rx.borrow_and_update().clone()}else{None};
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
