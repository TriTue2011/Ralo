use std::{sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}},time::Duration};
use axum::{Router,Json,body::Body,extract::{State,ws::{WebSocketUpgrade,Message}},http::{HeaderMap,Request},routing::{get,post}};
use base64::{Engine as _,engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use serde_json::{Value,json};
use tokio::sync::Notify;
use tower::ServiceExt;
use super::{router,router_with_endpoints,tests::{send,login_ok}};
use crate::{test_support::{Fixture,FakeZalo},zalo::{crypto,http::ZaloEndpoints,session::{Session,SessionStore},ws}};

fn fake_key()->String{STANDARD.encode([b'x';32])}
fn batch()->Value{json!({"msgs":[{"msgId":"fake-message-id","uidFrom":"fake-peer","idTo":"fake-own","content":"FAKE-CONTENT-MUST-NOT-BE-LOGGED","ts":1700000000000i64}]})}
fn envelope(value:&Value)->Value{json!({"error_code":0,"data":crypto::session_encrypt(&fake_key(),&json!({"error_code":0,"data":value})).unwrap()})}
#[derive(Clone)]
struct FakeState { armed:Arc<AtomicBool>,ready:Arc<AtomicUsize>,gate:Arc<Notify>,msg:Arc<AtomicUsize>,ctrl:Arc<AtomicUsize> }
impl FakeState {
    async fn wait(&self){if !self.armed.load(Ordering::Acquire){self.ready.fetch_add(1,Ordering::Relaxed);while !self.armed.load(Ordering::Acquire){tokio::select!{_=self.gate.notified()=>(),_=tokio::time::sleep(Duration::from_millis(10))=>()}}}}
}
async fn poll_msg(State(state):State<FakeState>,headers:HeaderMap)->Json<Value>{
    assert_eq!(headers["Cookie"],"zpw_sek=fake-cookie");state.msg.fetch_add(1,Ordering::Relaxed);state.wait().await;
    let mut data=batch();data["lastActionId"]=json!("fake-msg-cursor");Json(envelope(&data))
}
async fn poll_ctrl(State(state):State<FakeState>,headers:HeaderMap)->Json<Value>{
    assert_eq!(headers["Cookie"],"zpw_sek=fake-cookie");state.ctrl.fetch_add(1,Ordering::Relaxed);state.wait().await;
    let mut data=batch();data["lastActionId"]=json!("fake-ctrl-cursor");Json(envelope(&data))
}
async fn socket(State(state):State<FakeState>,upgrade:WebSocketUpgrade)->axum::response::Response{
    upgrade.on_upgrade(move |mut socket|async move{
        socket.send(Message::Binary(ws::encode(1,1,&json!({"key":fake_key()})).into())).await.unwrap();state.wait().await;
        socket.send(Message::Binary(ws::encode(501,1,&json!({"encrypt":0,"data":json!({"data":batch()}).to_string()})).into())).await.unwrap();
        while let Some(Ok(frame))=socket.recv().await{if let Message::Ping(p)=frame{let _=socket.send(Message::Pong(p)).await;}}
    })
}
async fn until(mut condition:impl FnMut()->bool){tokio::time::timeout(Duration::from_secs(5),async{while !condition(){tokio::time::sleep(Duration::from_millis(10)).await;}}).await.unwrap();}

async fn next_sse_event<S,B,E>(stream:&mut S)->(String,Value) where S:futures_util::Stream<Item=Result<B,E>>+Unpin,B:AsRef<[u8]>,E:std::fmt::Debug {
    let chunk=tokio::time::timeout(Duration::from_secs(3),stream.next()).await.unwrap().unwrap().unwrap();
    let text=String::from_utf8(chunk.as_ref().to_vec()).unwrap();
    let event=text.lines().find_map(|line|line.strip_prefix("event: ")).unwrap_or("").to_owned();
    let data=text.lines().find_map(|line|line.strip_prefix("data: ")).unwrap();
    (event,serde_json::from_str(data).unwrap())
}

#[tokio::test]
async fn same_event_ws_and_both_polls_one_sqlite_row_one_webhook_one_sse_restart_and_logout() {
    let state=FakeState{armed:Arc::new(AtomicBool::new(false)),ready:Arc::new(AtomicUsize::new(0)),gate:Arc::new(Notify::new()),msg:Arc::new(AtomicUsize::new(0)),ctrl:Arc::new(AtomicUsize::new(0))};
    let upstream=FakeZalo::spawn(Router::new().route("/ws",get(socket)).route("/99100/",get(poll_msg)).route("/99101/",get(poll_ctrl)).with_state(state.clone())).await;
    let hooks=Arc::new(AtomicUsize::new(0));let h=hooks.clone();
    let webhook=FakeZalo::spawn(Router::new().route("/ha",post(move |Json(payload):Json<Value>|{let h=h.clone();async move{
        assert_eq!(payload["event"],"message");assert_eq!(payload["thread_id"],"fake-peer");assert_eq!(payload["content"],"FAKE-CONTENT-MUST-NOT-BE-LOGGED");h.fetch_add(1,Ordering::Relaxed);Json(json!({"ok":true}))
    }}))).await;
    let root=Fixture::new();let session:Session=serde_json::from_value(json!({"uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":fake_key(),"device_id":"fake-device","client":"pc",
        "ws_endpoint":[format!("ws://{}/ws",upstream.addr)],"poll_msg_urls":[format!("http://{}/99100",upstream.addr)],"poll_ctl_urls":[format!("http://{}/99101",upstream.addr)]})).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();
    crate::storage::write_private_atomic(&root.0.join("webhooks.json"),&serde_json::to_vec(&json!({"message_webhook_url":format!("http://{}/ha",webhook.addr)})).unwrap()).unwrap();
    let endpoints=ZaloEndpoints::loopback(upstream.addr);let app=router_with_endpoints(root.config(&[]).unwrap(),endpoints.clone());let cookie=login_ok(&app).await;
    let response=app.clone().oneshot(Request::builder().uri("/api/events").header("Cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(),200);assert_eq!(response.headers()["Content-Type"],"text/event-stream");assert_eq!(response.headers()["X-Accel-Buffering"],"no");
    let mut stream=response.into_body().into_data_stream();assert!(String::from_utf8(stream.next().await.unwrap().unwrap().to_vec()).unwrap().contains("retry: 2000"));
    until(||state.ready.load(Ordering::Relaxed)>=3).await;state.armed.store(true,Ordering::Release);state.gate.notify_waiters();
    let next=tokio::time::timeout(Duration::from_secs(3),stream.next()).await.unwrap().unwrap().unwrap();
    assert!(String::from_utf8(next.to_vec()).unwrap().contains("event: message"));
    let ping=tokio::time::timeout(Duration::from_secs(16),async {
        loop {
            let chunk=stream.next().await.unwrap().unwrap();
            let text=String::from_utf8(chunk.to_vec()).unwrap();
            if text.contains("event: ping") {break text;}
        }
    }).await.unwrap();
    assert!(ping.contains("event: ping\ndata: 15"));
    until(||hooks.load(Ordering::Relaxed)==1).await;
    until(||crate::zalo::cursor::CursorStore::open(&root.0).load(crate::zalo::cursor::Channel::Ctrl,"fake-own").param().starts_with("fake-ctrl-cursor,")).await;
    let (_,_,history)=send(&app,"GET","/api/thread/fake-peer/history?count=1",&cookie,"").await;
    assert_eq!(history["returned"],1);assert_eq!(history["messages"][0]["id"],"fake-message-id");assert_eq!(history["source"],"db");
    let (ev,seen)=next_sse_event(&mut stream).await;
    assert_eq!((ev.as_str(),seen["type"].as_str(),seen["account"].as_str(),seen["thread_type"].as_str(),seen["thread_id"].as_str(),seen["unread"].as_u64()),( "mark_seen",Some("mark_seen"),Some("fake-own"),Some("user"),Some("fake-peer"),Some(0) ));
    assert!(seen["at"].as_f64().is_some_and(|n|n>0.0));
    assert_eq!(send(&app,"GET","/api/thread/fake-peer/history?count=1001",&cookie,"").await.0,400);
    assert_eq!(send(&app,"GET","/api/thread/fake-peer/history?type=other",&cookie,"").await.0,400);
    assert_eq!(send(&app,"GET","/api/thread/fake-peer/updates?after=0",&cookie,"").await.2["has_new"],true);
    assert_eq!(send(&app,"GET","/api/conversations",&cookie,"").await.2["threads"].as_array().unwrap().len(),1);
    let (_,_,retention)=send(&app,"GET","/api/retention",&cookie,"").await;assert_eq!(retention["usage"]["messages"],1);
    assert!(tokio::time::timeout(Duration::from_millis(80),stream.next()).await.is_err());
    drop(stream);drop(app);
    let restarted=router_with_endpoints(root.config(&[]).unwrap(),endpoints);let n=state.msg.load(Ordering::Relaxed);until(||state.msg.load(Ordering::Relaxed)>n).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(hooks.load(Ordering::Relaxed),1);assert_eq!(send(&restarted,"GET","/api/retention",&cookie,"").await.2["usage"]["messages"],1);
    assert_eq!(send(&restarted,"POST","/api/zalo/logout",&cookie,"{}").await.0,200);
    let before=(state.msg.load(Ordering::Relaxed),state.ctrl.load(Ordering::Relaxed));tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!((state.msg.load(Ordering::Relaxed),state.ctrl.load(Ordering::Relaxed)),before);
    assert_eq!(send(&restarted,"GET","/api/thread/fake-peer/history",&cookie,"").await.2,json!({"error":"chua_dang_nhap"}));
}

#[tokio::test]
async fn every_receive_route_requires_app_and_zalo_except_sse_app_only() {
    let root=Fixture::new();let app=router(root.config(&[]).unwrap());let cookie=login_ok(&app).await;
    for (method,path) in [("GET","/api/contacts"),("POST","/api/contacts/profiles"),("GET","/api/thread/fake/history"),("GET","/api/thread/fake/updates"),("GET","/api/conversations"),("GET","/api/watch"),("GET","/api/inbox/summary"),("GET","/api/webhooks"),("POST","/api/webhooks"),("POST","/api/webhooks/test"),("GET","/api/retention"),("POST","/api/retention"),("POST","/api/retention/run"),("GET","/api/history-sync/status"),("POST","/api/history-sync/start"),("POST","/api/history-sync/cancel"),("POST","/api/history-sync/retry"),("POST","/api/history-sync/import")] {
        assert_eq!(send(&app,method,path,"","{}").await.2,json!({"error":"chua_dang_nhap_app"}),"{method} {path}");
        assert_eq!(send(&app,method,path,&cookie,"{}").await.2,json!({"error":"chua_dang_nhap"}),"{method} {path}");
    }
    assert_eq!(send(&app,"GET","/api/events","","").await.0,401);
    let response=app.clone().oneshot(Request::builder().uri("/api/events").header("Cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();assert_eq!(response.status(),200);
}

#[tokio::test]
async fn poll_stop_or_repeated_auth_invalidates_only_zalo_session_and_stops_workers() {
    for code in [-69,600] {
        let hits=Arc::new(AtomicUsize::new(0));let h=hits.clone();
        let probe_hits = Arc::new(AtomicUsize::new(0)); let ph = probe_hits.clone();
        let fake=FakeZalo::spawn(
            Router::new()
                .route("/poll/",get(move ||{let h=h.clone();async move{h.fetch_add(1,Ordering::Relaxed);Json(json!({"error_code":code,"data":{}}))}}))
                .route("/keepalive", get(move || { let ph = ph.clone(); async move { ph.fetch_add(1, Ordering::Relaxed); axum::http::StatusCode::UNAUTHORIZED } }))
        ).await;
        let root=Fixture::new();let session:Session=serde_json::from_value(json!({"uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":fake_key(),"poll_msg_urls":[format!("http://{}/poll",fake.addr)]})).unwrap();
        SessionStore::new(&root.0).save(&session).unwrap();let app=router_with_endpoints(root.config(&[]).unwrap(),ZaloEndpoints::loopback(fake.addr));let cookie=login_ok(&app).await;
        until(||!root.0.join("session.json").exists()).await;
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.2["login"],false);
        assert_eq!(send(&app,"GET","/api/app/status",&cookie,"").await.2["logged_in"],true);
        assert_eq!(hits.load(Ordering::Relaxed),if code==-69{1}else{2});
        assert_eq!(probe_hits.load(Ordering::Relaxed), if code == -69 { 0 } else { 1 });
    }
}

#[tokio::test]
async fn history_and_updates_emit_mark_seen_only_when_unread_changes_per_account() {
    let armed=Arc::new(AtomicBool::new(false));
    let sent=Arc::new(AtomicBool::new(false));
    let gate=Arc::new(Notify::new());
    let (a,s,g)=(armed.clone(),sent.clone(),gate.clone());
    let upstream=FakeZalo::spawn(Router::new().route("/poll/",get(move ||{
        let (a,s,g)=(a.clone(),s.clone(),g.clone());
        async move {
            while !a.load(Ordering::Acquire) { tokio::select!{_=g.notified()=>(),_=tokio::time::sleep(Duration::from_millis(10))=>()} }
            let mut data=if !s.swap(true,Ordering::AcqRel) {
                json!({"groupMsgs":[{"msgId":"g1","uidFrom":"peer-2","dName":"Ban B","idTo":"grp-1","content":"chao nhom","ts":1700000001000i64}]})
            } else {
                json!({})
            };
            data["lastActionId"]=json!("c1");
            Json(envelope(&data))
        }
    }))).await;

    let root=Fixture::new();
    let store=crate::store::Store::open(&root.0,"one").unwrap();
    store.record("user","peer-1",&json!({
        "id":"m1","sender_id":"peer-1","sender_name":"Nguoi Gui","text":"xin chao","time":1700000000.0,"is_self":false,
        "raw":{"msgId":"m1","uidFrom":"peer-1","idTo":"one","ts":1700000000}
    })).unwrap();
    drop(store);

    let extra=crate::accounts::Accounts::open(&root.0,None).prepare_additional("two").unwrap();
    let s_one:Session=serde_json::from_value(json!({
        "uid":"one","zpw_sek":"fake-cookie-one","zpw_enk":fake_key(),"device_id":"device-one","client":"pc",
        "poll_msg_urls":[format!("http://{}/poll",upstream.addr)]
    })).unwrap();
    let s_two:Session=serde_json::from_value(json!({
        "uid":"two","zpw_sek":"fake-cookie-two","zpw_enk":fake_key(),"device_id":"device-two","client":"pc"
    })).unwrap();
    SessionStore::new(&root.0).save(&s_one).unwrap();
    SessionStore::new(&extra).save(&s_two).unwrap();

    let app=router_with_endpoints(
        root.config(&[("ZALO_PC_WS","0"),("ZALO_PC_CONTACTS_WARM_DELAY_MS","60000")]).unwrap(),
        ZaloEndpoints::loopback(upstream.addr),
    );
    let cookie=login_ok(&app).await;

    let r1=app.clone().oneshot(Request::builder().uri("/api/events?account=one").header("Cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
    let r2=app.clone().oneshot(Request::builder().uri("/api/events?account=two").header("Cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!((r1.status().as_u16(),r2.status().as_u16()),(200,200));
    let (mut s1,mut s2)=(r1.into_body().into_data_stream(),r2.into_body().into_data_stream());
    assert!(String::from_utf8(s1.next().await.unwrap().unwrap().to_vec()).unwrap().contains("retry: 2000"));
    assert!(String::from_utf8(s2.next().await.unwrap().unwrap().to_vec()).unwrap().contains("retry: 2000"));

    // 1) Đọc lịch sử lần đầu khi còn tin chưa đọc -> phát mark_seen đúng cho tài khoản "one".
    let (code,_,hist)=send(&app,"GET","/api/thread/peer-1/history?account=one",&cookie,"").await;
    assert_eq!((code,hist["returned"].as_u64()),(200,Some(1)));
    let (ev,seen)=next_sse_event(&mut s1).await;
    assert_eq!((ev.as_str(),seen["type"].as_str(),seen["account"].as_str(),seen["thread_type"].as_str(),seen["thread_id"].as_str(),seen["unread"].as_u64()),("mark_seen",Some("mark_seen"),Some("one"),Some("user"),Some("peer-1"),Some(0)));
    assert!(seen["at"].as_f64().is_some_and(|n|n>0.0));
    assert!(tokio::time::timeout(Duration::from_millis(80),s2.next()).await.is_err());

    // 2) Đọc lại history / updates khi đã đọc rồi -> không phát trùng mark_seen.
    assert_eq!(send(&app,"GET","/api/thread/peer-1/history?account=one",&cookie,"").await.0,200);
    assert_eq!(send(&app,"GET","/api/thread/peer-1/updates?account=one&after=0",&cookie,"").await.0,200);
    assert!(tokio::time::timeout(Duration::from_millis(80),s1.next()).await.is_err());

    // 3) Có tin nhóm mới tới qua poll -> gọi /updates đánh dấu đã đọc và phát mark_seen cho group.
    armed.store(true,Ordering::Release);
    gate.notify_waiters();
    let (ev_msg,msg_ev)=next_sse_event(&mut s1).await;
    assert_eq!((ev_msg.as_str(),msg_ev["thread_type"].as_str(),msg_ev["thread_id"].as_str()),("message",Some("group"),Some("grp-1")));
    let (code,_,upd)=send(&app,"GET","/api/thread/grp-1/updates?type=group&account=one&after=0",&cookie,"").await;
    assert_eq!((code,upd["has_new"].as_bool()),(200,Some(true)));
    let (ev_grp,seen_grp)=next_sse_event(&mut s1).await;
    assert_eq!((ev_grp.as_str(),seen_grp["type"].as_str(),seen_grp["account"].as_str(),seen_grp["thread_type"].as_str(),seen_grp["thread_id"].as_str(),seen_grp["unread"].as_u64()),("mark_seen",Some("mark_seen"),Some("one"),Some("group"),Some("grp-1"),Some(0)));
    assert!(seen_grp["at"].as_f64().is_some_and(|n|n>0.0));
    assert!(tokio::time::timeout(Duration::from_millis(80),s2.next()).await.is_err());
}

#[tokio::test]
async fn conversations_hides_left_groups_without_deleting_db_history_and_leave_group_emits_sse() {
    let upstream=FakeZalo::spawn(Router::new()
        .route("/api/social/friend/getfriends",get(||async{
            Json(envelope(&json!([{"userId":"peer-1","displayName":"Ban A","avatar":""}])))
        }))
        .route("/api/group/getlg/v4",get(||async{
            Json(envelope(&json!({"gridVerMap":{"grp-active":"1"}})))
        }))
        .route("/api/group/getmg-v2",post(||async{
            Json(envelope(&json!({"gridInfoMap":{"grp-active":{"name":"Nhom Con Hoat Dong","totalMember":5,"topMember":[],"memVerList":[]}}})))
        }))
        .route("/api/group/leave",post(||async{
            Json(envelope(&json!({"ok":true})))
        }))
    ).await;

    let root=Fixture::new();
    let store=crate::store::Store::open(&root.0,"one").unwrap();
    store.record("group","7207174697869896661",&json!({
        "id":"old-left-1","sender_id":"peer-1","sender_name":"Ban A","text":"tin cu da roi","time":1700000000.0,"is_self":false
    })).unwrap();
    store.record("group","grp-active",&json!({
        "id":"act-1","sender_id":"peer-1","sender_name":"Ban A","text":"tin con hoat dong","time":1700000001.0,"is_self":false
    })).unwrap();
    drop(store);

    let session:Session=serde_json::from_value(json!({
        "uid":"one","zpw_sek":"fake-cookie","zpw_enk":fake_key(),"device_id":"fake-device","client":"pc"
    })).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();
    let app=router_with_endpoints(
        root.config(&[("ZALO_PC_WS","0"),("ZALO_PC_CONTACTS_WARM_DELAY_MS","60000")]).unwrap(),
        ZaloEndpoints::loopback(upstream.addr),
    );
    let cookie=login_ok(&app).await;
    let sse=app.clone().oneshot(Request::builder().uri("/api/events?account=one").header("Cookie",&cookie).body(Body::empty()).unwrap()).await.unwrap();
    let mut stream=sse.into_body().into_data_stream();
    assert!(String::from_utf8(stream.next().await.unwrap().unwrap().to_vec()).unwrap().contains("retry: 2000"));

    // Nạp danh bạ: chỉ có grp-active, không có nhóm 7207174697869896661 đã rời trước đó
    assert_eq!(send(&app,"GET","/api/contacts",&cookie,"").await.0,200);
    let convs=send(&app,"GET","/api/conversations",&cookie,"").await.2;
    let ids:Vec<_>=convs["threads"].as_array().unwrap().iter().map(|t|t["thread_id"].as_str().unwrap()).collect();
    assert_eq!(ids,vec!["grp-active"]);
    // DB tin cũ vẫn còn nguyên
    let old_hist=send(&app,"GET","/api/thread/7207174697869896661/history?type=group",&cookie,"").await.2;
    assert_eq!(old_hist["returned"],1);

    // Tự bấm Rời nhóm trên app -> ẩn ngay khỏi /api/conversations + phát SSE thread_removed + giữ nguyên lịch sử
    let left=send(&app,"POST","/api/svc/leave_group",&cookie,r#"{"type":"group","thread_id":"grp-active"}"#).await;
    assert_eq!(left.0,200);
    // Bỏ qua sự kiện khác đến trước (vd mark_seen do vừa mở lịch sử nhóm cũ) — chỉ đòi thread_removed đúng nhóm.
    let (mut ev,mut data)=next_sse_event(&mut stream).await;
    for _ in 0..5 { if ev=="thread_removed" {break;} (ev,data)=next_sse_event(&mut stream).await; }
    assert_eq!((ev.as_str(),data["type"].as_str(),data["thread_type"].as_str(),data["thread_id"].as_str()),
        ("thread_removed",Some("thread_removed"),Some("group"),Some("grp-active")));
    let convs_after=send(&app,"GET","/api/conversations",&cookie,"").await.2;
    assert_eq!(convs_after["threads"],json!([]));
    assert_eq!(send(&app,"GET","/api/thread/grp-active/history?type=group",&cookie,"").await.2["returned"],1);
}

#[tokio::test]
async fn history_sync_routes_return_real_status_start_cancel_retry_and_import() {
    let upstream=FakeZalo::spawn(Router::new().fallback(||async{Json(envelope(&json!({})))})).await;
    let root=Fixture::new();
    let session:Session=serde_json::from_value(json!({
        "uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":fake_key(),"device_id":"fake-device","client":"pc"
    })).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();
    let app=router_with_endpoints(
        root.config(&[("ZALO_PC_WS","0"),("ZALO_PC_CONTACTS_WARM_DELAY_MS","60000")]).unwrap(),
        ZaloEndpoints::loopback(upstream.addr),
    );
    let cookie=login_ok(&app).await;

    let (code,_,st)=send(&app,"GET","/api/history-sync/status",&cookie,"").await;
    assert_eq!(code,200);
    assert_eq!(st["stage"],"idle");
    assert_eq!(st["busy"],false);
    assert!(st.get("error").is_none());
    assert!(!st["detail"].as_str().unwrap_or("").contains("M2b"));

    let (code,_,started)=send(&app,"POST","/api/history-sync/start",&cookie,"{}").await;
    assert_eq!(code,200);
    assert_eq!(started["ok"],true);
    assert!(started["status"]["stage"].as_str().is_some_and(|s|s!="idle"));

    let (code,_,cancelled)=send(&app,"POST","/api/history-sync/cancel",&cookie,"{}").await;
    assert_eq!(code,200);
    assert_eq!(cancelled["ok"],true);
    assert_eq!(cancelled["status"]["stage"],"cancelled");
    assert_eq!(cancelled["status"]["busy"],false);

    let (code,_,started_full)=send(&app,"POST","/api/history-sync/start",&cookie,"{\"full\":true}").await;
    assert_eq!(code,200);
    assert_eq!(started_full["ok"],true);
    assert!(started_full["status"]["stage"].as_str().is_some_and(|s|s!="idle"));

    let (code,_,cancelled_full)=send(&app,"POST","/api/history-sync/cancel",&cookie,"{}").await;
    assert_eq!(code,200);
    assert_eq!(cancelled_full["ok"],true);
    assert_eq!(cancelled_full["status"]["stage"],"cancelled");
    assert_eq!(cancelled_full["status"]["busy"],false);

    let (code,_,retried)=send(&app,"POST","/api/history-sync/retry",&cookie,"{}").await;
    assert_eq!(code,409);
    assert!(retried["error"].is_string());

    let (code,_,imported)=send(&app,"POST","/api/history-sync/import",&cookie,"{}").await;
    assert_eq!(code,200);
    assert_eq!(imported["ok"],true);
    assert!(imported["status"]["import_state"].is_object());
}

#[tokio::test]
async fn history_search_returns_local_matches_with_scope_and_pagination() {
    let upstream=FakeZalo::spawn(Router::new().fallback(||async{Json(envelope(&json!({})))})).await;
    let root=Fixture::new();
    let store=crate::store::Store::open(&root.0,"one").unwrap();
    let seed=|kind:&str,thread:&str,id:&str,text:&str,at:f64|{
        store.record(kind,thread,&json!({"id":id,"sender_id":"fake-peer","sender_name":"Nguoi Gui","text":text,"time":at,"is_self":false,"raw":{"msgId":id,"uidFrom":"fake-peer","idTo":"one","ts":(at*1000.0) as i64}})).unwrap();
    };
    seed("user","peer-a","m1","Hà Nội họp lúc 9h",1.0);
    seed("user","peer-a","m2","đã xong báo cáo",2.0);
    seed("user","peer-b","m3","hà nội mưa to",3.0);
    seed("group","grp-1","m4","Hà Nội đi chơi",4.0);
    drop(store);
    let extra=crate::accounts::Accounts::open(&root.0,None).prepare_additional("two").unwrap();
    let store2=crate::store::Store::open(&extra,"two").unwrap();
    store2.record("user","peer-c",&json!({"id":"n1","sender_id":"fake-peer","text":"Hà Nội của tài khoản hai","time":1.0,"is_self":false,"raw":{"msgId":"n1"}})).unwrap();
    drop(store2);
    let s_one:Session=serde_json::from_value(json!({
        "uid":"one","zpw_sek":"fake-cookie-one","zpw_enk":fake_key(),"device_id":"device-one","client":"pc",
        "poll_msg_urls":[format!("http://{}/poll",upstream.addr)]
    })).unwrap();
    let s_two:Session=serde_json::from_value(json!({
        "uid":"two","zpw_sek":"fake-cookie-two","zpw_enk":fake_key(),"device_id":"device-two","client":"pc"
    })).unwrap();
    SessionStore::new(&root.0).save(&s_one).unwrap();
    SessionStore::new(&extra).save(&s_two).unwrap();
    let app=router_with_endpoints(
        root.config(&[("ZALO_PC_WS","0"),("ZALO_PC_CONTACTS_WARM_DELAY_MS","60000")]).unwrap(),
        ZaloEndpoints::loopback(upstream.addr),
    );
    let (_, login_headers, _) = send(&app, "POST", "/api/app/login", "", r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await;
    let cookie = login_headers.get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();

    assert_eq!(send(&app,"GET","/api/history/search","", "").await.0,401);
    assert_eq!(send(&app,"GET","/api/history/search",&cookie,"").await.2["error"],"q_khong_duoc_trong");
    assert_eq!(send(&app,"GET","/api/history/search?q=%20%20",&cookie,"").await.2["error"],"q_khong_duoc_trong");
    assert_eq!(send(&app,"GET","/api/history/search?q=x&type=bad",&cookie,"").await.2["error"],"type phai la user|group");
    assert_eq!(send(&app,"GET","/api/history/search?q=x&count=0",&cookie,"").await.2["error"],"count phai la so nguyen tu 1 den 50");

    // Không dấu + không phân biệt hoa-thường, mới nhất trước, phạm vi local.
    let (code,_,found)=send(&app,"GET","/api/history/search?q=ha%20noi",&cookie,"").await;
    assert_eq!(code,200);
    assert_eq!(found["ok"],true);
    assert_eq!(found["scope"],"local");
    assert_eq!(found["source"],"db");
    assert_eq!(found["account_uid"],"one");
    assert_eq!(found["total"],3);
    assert_eq!(found["returned"],3);
    assert_eq!(found["has_more"],false);
    assert_eq!(found["messages"][0]["id"],"m4");
    assert_eq!(found["messages"][0]["thread_type"],"group");
    assert_eq!(found["messages"][0]["thread_id"],"grp-1");
    assert!(found["notice"].as_str().unwrap().contains("KHÔNG phải toàn bộ"));
    assert_eq!(found["sync"]["stage"],"idle");
    assert_eq!(found["sync"]["busy"],false);

    // Phạm vi theo hội thoại + phân trang.
    let (_,_,f2)=send(&app,"GET","/api/history/search?q=ha%20noi&type=user&thread_id=peer-a",&cookie,"").await;
    assert_eq!(f2["total"],1);
    assert_eq!(f2["messages"][0]["id"],"m1");
    let (_,_,p1)=send(&app,"GET","/api/history/search?q=ha%20noi&count=2&offset=0",&cookie,"").await;
    assert_eq!((&p1["total"],&p1["returned"],&p1["has_more"],&p1["next_offset"]),(&json!(3),&json!(2),&json!(true),&json!(2)));
    let (_,_,p2)=send(&app,"GET","/api/history/search?q=ha%20noi&count=2&offset=2",&cookie,"").await;
    assert_eq!((&p2["total"],&p2["returned"],&p2["has_more"],&p2["next_offset"]),(&json!(3),&json!(1),&json!(false),&json!(null)));
    assert_eq!(p2["messages"][0]["id"],"m1");

    // Cô lập tài khoản: tài khoản hai chỉ thấy tin của nó.
    let (_,_,f3)=send(&app,"GET","/api/history/search?q=ha%20noi&account=two",&cookie,"").await;
    assert_eq!(f3["total"],1);
    assert_eq!(f3["messages"][0]["id"],"n1");
    assert_eq!(f3["account_uid"],"two");
    let (_,_,f4)=send(&app,"GET","/api/history/search?q=khong%20co&account=two",&cookie,"").await;
    assert_eq!(f4["total"],0);
    assert_eq!(f4["returned"],0);
}

#[tokio::test]
async fn absolute_form_uri_does_not_panic_in_receive_query() {
    let upstream=FakeZalo::spawn(Router::new()).await;
    let root=Fixture::new();
    let session:Session=serde_json::from_value(json!({
        "uid":"one","zpw_sek":"fake-cookie","zpw_enk":fake_key(),"device_id":"fake-device","client":"pc"
    })).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();
    let app=router_with_endpoints(
        root.config(&[("ZALO_PC_WS","0"),("ZALO_PC_CONTACTS_WARM_DELAY_MS","60000")]).unwrap(),
        ZaloEndpoints::loopback(upstream.addr),
    );
    let cookie=login_ok(&app).await;
    let mut req=Request::builder()
        .uri("https://localhost:8765/api/thread/fake-peer/history?limit=10")
        .header("Cookie",&cookie)
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(axum::extract::ConnectInfo(
        "127.0.0.1:1234".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let response=app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(),axum::http::StatusCode::OK);
}

#[tokio::test]
async fn my_documents_and_oa_expose_cloud_endpoints_and_never_mark_strangers() {
    let polled = Arc::new(AtomicBool::new(false));
    let recent_hits = Arc::new(AtomicUsize::new(0));
    let sms_hits = Arc::new(AtomicUsize::new(0));
    let p = polled.clone();
    let rh = recent_hits.clone();
    let sh = sms_hits.clone();

    let upstream = FakeZalo::spawn(
        Router::new()
            .route(
                "/poll/",
                get(move || {
                    let p = p.clone();
                    async move {
                        let mut data = if !p.swap(true, Ordering::AcqRel) {
                            json!({
                                "pageMsgs": [{
                                    "msgId": "oa-msg-1",
                                    "uidFrom": "oa-123456",
                                    "dName": "Zalo OA Test",
                                    "idTo": "fake-own",
                                    "content": "Tin nhan OA",
                                    "ts": 1_700_000_200_000_i64,
                                    "isOA": 1
                                }]
                            })
                        } else {
                            json!({})
                        };
                        data["lastActionId"] = json!("c-oa-1");
                        Json(envelope(&data))
                    }
                }),
            )
            .route(
                "/api/social/friend/getfriends",
                get(|| async {
                    Json(envelope(&json!([{"userId": "peer-1", "displayName": "Ban A", "avatar": ""}])))
                }),
            )
            .route(
                "/api/group/getlg/v4",
                get(|| async { Json(envelope(&json!({"gridVerMap": {}}))) }),
            )
            .route(
                "/api/conv/autodelete/getConvers",
                get(|| async { Json(envelope(&json!({"convers": []}))) }),
            )
            .route(
                "/api/cm/getrecentv2",
                get(move |uri: axum::http::Uri| {
                    let rh = rh.clone();
                    async move {
                        rh.fetch_add(1, Ordering::Relaxed);
                        let req_body = reqwest::Url::parse(&format!("http://localhost{uri}"))
                            .ok()
                            .and_then(|u| {
                                u.query_pairs()
                                    .find(|(k, _)| k == "params")
                                    .map(|(_, v)| v.into_owned())
                            })
                            .and_then(|enc| crypto::postlogin(&json!({"data": enc}), &fake_key()).ok())
                            .unwrap_or(Value::Null);
                        assert_eq!(req_body["groupId"], "2000999");
                        assert_eq!(req_body["isOA"], 1);
                        Json(envelope(&json!({
                            "msgs": [{
                                "msgId": "cloud-msg-1",
                                "globalMsgId": "9001",
                                "uidFrom": "fake-own",
                                "idTo": "0",
                                "content": "Luu tru cloud",
                                "ts": 1_700_000_100_000_i64
                            }],
                            "hasMore": 0
                        })))
                    }
                }),
            )
            .route(
                "/api/message/sms",
                get(move |uri: axum::http::Uri| {
                    let sh = sh.clone();
                    async move {
                        sh.fetch_add(1, Ordering::Relaxed);
                        let req_body = reqwest::Url::parse(&format!("http://localhost{uri}"))
                            .ok()
                            .and_then(|u| {
                                u.query_pairs()
                                    .find(|(k, _)| k == "params")
                                    .map(|(_, v)| v.into_owned())
                            })
                            .and_then(|enc| crypto::postlogin(&json!({"data": enc}), &fake_key()).ok())
                            .unwrap_or(Value::Null);
                        assert_eq!(req_body["toid"], "2000999");
                        assert_eq!(req_body["message"], "Ghi chu My Documents");
                        Json(envelope(&json!({"msgId": "sent-cloud-1"})))
                    }
                }),
            ),
    )
    .await;

    let root = Fixture::new();
    let session: Session = serde_json::from_value(json!({
        "uid": "fake-own",
        "zpw_sek": "fake-cookie",
        "zpw_enk": fake_key(),
        "device_id": "fake-device",
        "client": "pc",
        "send2me_id": "2000999",
        "poll_msg_urls": [format!("http://{}/poll", upstream.addr)]
    }))
    .unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();

    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000")]).unwrap(),
        ZaloEndpoints::loopback(upstream.addr),
    );
    let cookie = login_ok(&app).await;

    let (code, _, st) = send(&app, "GET", "/api/status", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(st["send2me_id"], "2000999");

    let convs = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let convs = send(&app, "GET", "/api/conversations", &cookie, "").await.2;
            if convs["threads"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["thread_id"] == "oa-123456"))
            {
                break convs;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(convs["send2me_id"], "2000999");
    let threads = convs["threads"].as_array().unwrap();
    let cloud_row = threads.iter().find(|r| r["thread_id"] == "2000999").unwrap();
    assert_eq!(cloud_row["count"], 0);
    assert_eq!(cloud_row["name"], "My Documents");
    assert_eq!(cloud_row["is_cloud"], true);
    assert_eq!(cloud_row["verified"], true);
    assert_eq!(cloud_row["stranger"], false);
    assert_eq!(cloud_row["pinned_default"], true);
    let oa_row = threads.iter().find(|r| r["thread_id"] == "oa-123456").unwrap();
    assert_eq!(oa_row["is_oa"], true);
    assert_eq!(oa_row["verified"], true);
    assert_eq!(oa_row["stranger"], false);

    let (code, _, contacts) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(contacts["send2me_id"], "2000999");
    let friend_rows = contacts["friends"]["rows"].as_array().unwrap();
    assert_eq!(friend_rows[0]["id"], "2000999");
    assert_eq!(friend_rows[0]["name"], "My Documents");
    assert_eq!(friend_rows[0]["is_cloud"], true);
    let oa_contact = friend_rows.iter().find(|r| r["id"] == "oa-123456").unwrap();
    assert_eq!(oa_contact["is_oa"], true);
    assert_eq!(oa_contact["verified"], true);

    let (code, _, watch) = send(&app, "GET", "/api/watch", &cookie, "").await;
    assert_eq!(code, 200);
    let strangers = watch["strangers"].as_array().unwrap();
    assert!(!strangers.iter().any(|r| r["thread_id"] == "2000999" || r["thread_id"] == "oa-123456"));

    let (code, _, hist) = send(&app, "GET", "/api/thread/2000999/history", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(hist["cloud_synced"], 1);
    assert_eq!(hist["cloud_has_more"], false);
    assert_eq!(hist["returned"], 1);
    assert_eq!(hist["messages"][0]["id"], "cloud-msg-1");
    assert_eq!(recent_hits.load(Ordering::Relaxed), 1);

    let (code, _, sent) = send(
        &app,
        "POST",
        "/api/thread/2000999/send",
        &cookie,
        r#"{"message":"Ghi chu My Documents"}"#,
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(sent["ok"], true);
    assert_eq!(sent["data"]["msgId"], "sent-cloud-1");
    assert_eq!(sms_hits.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn zalo_ttl_expired_messages_are_hidden_by_default_and_exposed_with_include_expired_across_rest_routes() {
    async fn send_bytes(app: &Router, path: &str, cookie: &str) -> (u16, Vec<u8>) {
        let mut req = Request::builder()
            .method("GET")
            .uri(path)
            .header("Cookie", cookie)
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(axum::extract::ConnectInfo(
            "127.0.0.1:1234".parse::<std::net::SocketAddr>().unwrap(),
        ));
        let resp = app.clone().oneshot(req).await.unwrap();
        let code = resp.status().as_u16();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (code, bytes.to_vec())
    }

    let upstream = FakeZalo::spawn(Router::new().fallback(|| async { Json(envelope(&json!({}))) })).await;
    let root = Fixture::new();
    let now = crate::auth::now();
    let store = crate::store::Store::open(&root.0, "fake-own").unwrap();

    store.record("user", "peer-mixed", &json!({
        "id": "m-exp",
        "sender_id": "peer-mixed",
        "sender_name": "Ban A",
        "text": "tin tu huy",
        "time": now - 120.0,
        "kind": "file",
        "is_self": false,
        "ttl": 10_000,
        "file_name": "secret.pdf",
        "file_url": "https://cdn.example/secret.pdf",
        "raw": {"msgId": "m-exp", "ttl": 10_000, "msgType": "share.file"}
    })).unwrap();
    store.record("user", "peer-mixed", &json!({
        "id": "m-keep",
        "sender_id": "peer-mixed",
        "sender_name": "Ban A",
        "text": "tin thuong",
        "time": now - 60.0,
        "is_self": false,
        "raw": {"msgId": "m-keep"}
    })).unwrap();
    store.record("user", "peer-mixed", &json!({
        "id": "m-active",
        "sender_id": "peer-mixed",
        "sender_name": "Ban A",
        "text": "tin dang chay",
        "time": now - 10.0,
        "is_self": false,
        "ttl": 600_000,
        "raw": {"msgId": "m-active", "ttl": 600_000}
    })).unwrap();
    store.record("user", "peer-all-exp", &json!({
        "id": "m-only-exp",
        "sender_id": "peer-all-exp",
        "sender_name": "Ban B",
        "text": "an hoan toan",
        "time": now - 90.0,
        "is_self": false,
        "ttl": 10_000,
        "raw": {"msgId": "m-only-exp", "ttl": 10_000}
    })).unwrap();
    store.record("user", "peer-stranger-exp", &json!({
        "id": "m-stranger-exp",
        "sender_id": "peer-stranger-exp",
        "sender_name": "Nguoi La",
        "text": "nguoi la tu huy",
        "time": now - 80.0,
        "is_self": false,
        "ttl": 10_000,
        "raw": {"msgId": "m-stranger-exp", "ttl": 10_000}
    })).unwrap();
    drop(store);

    let cache_dir = root.0.join(format!("m7-downloads-{}", crate::auth::digest("fake-own")));
    std::fs::create_dir_all(&cache_dir).unwrap();
    let cache_key = crate::auth::digest(
        &json!(["user", "peer-mixed", "m-exp", "https://cdn.example/secret.pdf"]).to_string(),
    );
    std::fs::write(cache_dir.join(cache_key), b"SECRET-PDF-BYTES").unwrap();

    let session: Session = serde_json::from_value(json!({
        "uid": "fake-own",
        "zpw_sek": "fake-cookie",
        "zpw_enk": fake_key(),
        "device_id": "fake-device",
        "client": "pc"
    }))
    .unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();

    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000")]).unwrap(),
        ZaloEndpoints::loopback(upstream.addr),
    );
    let cookie = login_ok(&app).await;

    let (code, _, convs_def) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(convs_def["unread_total"], 2);
    let threads_def = convs_def["threads"].as_array().unwrap();
    assert_eq!(threads_def.len(), 1);
    assert_eq!(threads_def[0]["thread_id"], "peer-mixed");
    assert_eq!(threads_def[0]["count"], 2);
    assert_eq!(threads_def[0]["unread"], 2);
    assert_eq!(threads_def[0]["last_text"], "tin dang chay");
    assert!(threads_def[0].get("last_expired").is_none());

    let (code, _, convs_inc) = send(&app, "GET", "/api/conversations?include_expired=1", &cookie, "").await;
    assert_eq!(code, 200);
    let threads_inc = convs_inc["threads"].as_array().unwrap();
    assert_eq!(threads_inc.len(), 3);
    assert_eq!(threads_inc.iter().find(|r| r["thread_id"] == "peer-all-exp").unwrap()["last_expired"], true);
    assert_eq!(threads_inc.iter().find(|r| r["thread_id"] == "peer-mixed").unwrap()["count"], 3);

    // nạp danh bạ trước (như test người lạ sẵn có): chưa có danh bạ thì chưa phân loại được ai là người lạ
    let (code, _, _) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(code, 200);
    let (code, _, watch_def) = send(&app, "GET", "/api/watch", &cookie, "").await;
    assert_eq!(code, 200);
    assert!(!watch_def["strangers"].as_array().unwrap().iter().any(|r| r["thread_id"] == "peer-stranger-exp"));
    let (code, _, watch_inc) = send(&app, "GET", "/api/watch?include_expired=true", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(
        watch_inc["strangers"].as_array().unwrap().iter().find(|r| r["thread_id"] == "peer-stranger-exp").unwrap()["last_expired"],
        true
    );

    let (code, _, inbox_def) = send(&app, "GET", "/api/inbox/summary", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(inbox_def["threads"].as_array().unwrap().len(), 1);
    let (code, _, inbox_inc) = send(&app, "GET", "/api/inbox/summary?include_expired=1", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(inbox_inc["threads"].as_array().unwrap().len(), 3);

    let (code, _, hist_def) = send(&app, "GET", "/api/thread/peer-mixed/history?mark_read=0", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(hist_def["returned"], 2);
    assert!(!hist_def["messages"].as_array().unwrap().iter().any(|m| m["id"] == "m-exp"));

    let (code, _, hist_inc) = send(&app, "GET", "/api/thread/peer-mixed/history?mark_read=0&include_expired=1", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(hist_inc["returned"], 3);
    let exp_msg = hist_inc["messages"].as_array().unwrap().iter().find(|m| m["id"] == "m-exp").unwrap();
    assert_eq!(exp_msg["expired"], true);

    let (code, _, upd_def) = send(&app, "GET", "/api/thread/peer-mixed/updates?after=0&mark_read=0", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(upd_def["messages"].as_array().unwrap().len(), 2);
    let (code, _, upd_inc) = send(&app, "GET", "/api/thread/peer-mixed/updates?after=0&mark_read=0&include_expired=1", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(upd_inc["messages"].as_array().unwrap().len(), 3);

    let (code, _, search_def) = send(&app, "GET", "/api/history/search?q=tu%20huy", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(search_def["total"], 0);
    let (code, _, search_inc) = send(&app, "GET", "/api/history/search?q=tu%20huy&include_expired=1", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(search_inc["total"], 2);
    assert!(search_inc["messages"].as_array().unwrap().iter().all(|m| m["expired"] == true));

    let (code, _, exp_json_def) = send(&app, "GET", "/api/thread/peer-mixed/export?format=json", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(exp_json_def["count"], 2);
    assert!(exp_json_def["messages"].as_array().unwrap().iter().all(|m| m.get("expired").is_none()));

    let (code, _, exp_json_inc) = send(&app, "GET", "/api/thread/peer-mixed/export?format=json&include_expired=1", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(exp_json_inc["count"], 3);
    let exp_json_rows = exp_json_inc["messages"].as_array().unwrap();
    assert_eq!(exp_json_rows[0]["expired"], true);
    assert!(exp_json_rows[1].get("expired").is_none());
    assert!(exp_json_rows[2].get("expired").is_none());

    let (code, txt_def_bytes) = send_bytes(&app, "/api/thread/peer-mixed/export?format=txt", &cookie).await;
    assert_eq!(code, 200);
    let txt_def = String::from_utf8(txt_def_bytes).unwrap();
    assert!(!txt_def.contains("tin tu huy"));
    assert!(!txt_def.contains("[Đã tự huỷ trên Zalo]"));

    let (code, txt_inc_bytes) = send_bytes(&app, "/api/thread/peer-mixed/export?format=txt&include_expired=1", &cookie).await;
    assert_eq!(code, 200);
    let txt_inc = String::from_utf8(txt_inc_bytes).unwrap();
    assert!(txt_inc.contains("tin tu huy"));
    assert!(txt_inc.contains("[Đã tự huỷ trên Zalo]"));

    let (code, html_inc_bytes) = send_bytes(&app, "/api/thread/peer-mixed/export?format=html&include_expired=1", &cookie).await;
    assert_eq!(code, 200);
    let html_inc = String::from_utf8(html_inc_bytes).unwrap();
    assert!(html_inc.contains("tin tu huy"));
    assert!(html_inc.contains("[Đã tự huỷ trên Zalo]"));

    let (code, _, files_def) = send(&app, "GET", "/api/file/list?thread_type=user&thread_id=peer-mixed", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(files_def["files"].as_array().unwrap().len(), 0);
    let (code, _, files_inc) = send(&app, "GET", "/api/file/list?thread_type=user&thread_id=peer-mixed&include_expired=1", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(files_inc["files"].as_array().unwrap().len(), 1);
    assert_eq!(files_inc["files"][0]["msg_id"], "m-exp");
    assert_eq!(files_inc["files"][0]["expired"], true);

    let (code, dl_bytes) = send_bytes(&app, "/api/file/download?thread_type=user&thread_id=peer-mixed&msg_id=m-exp", &cookie).await;
    assert_eq!(code, 200);
    assert_eq!(dl_bytes, b"SECRET-PDF-BYTES");

    let (code, _, retention) = send(&app, "GET", "/api/retention", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(retention["usage"]["messages"], 5);
}
