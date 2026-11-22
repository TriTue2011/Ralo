use std::{sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}}, time::Duration};
use axum::{Router, Json, extract::{Path, State, ws::{Message, WebSocketUpgrade}},
    http::{HeaderMap, Uri}, routing::{get, post}};
use futures_util::StreamExt;
use serde_json::{Value, json};
use crate::{test_support::{FakeZalo, Fixture}, zalo::{crypto, http::ZaloEndpoints, session::{Session, SessionStore}, ws}};
use super::router_with_endpoints;

struct Gateway {
    base: String,
    client: reqwest::Client,
    task: tokio::task::JoinHandle<()>,
}

impl Gateway {
    async fn serve(app: Router) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap();
        });
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
        Self { base, client, task }
    }

    async fn request(&self, method: &str, path: &str, cookie: &str, body: String) -> reqwest::Response {
        self.client.request(method.parse().unwrap(), format!("{}{path}", self.base))
            .header("cookie", cookie).body(body).send().await.unwrap()
    }
}

impl Drop for Gateway {
    fn drop(&mut self) { self.task.abort(); }
}

async fn send(app: &Gateway, method: &str, path: &str, cookie: &str, body: impl Into<String>) -> (u16, HeaderMap, Value) {
    let response = app.request(method, path, cookie, body.into()).await;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    (status, headers, value)
}

fn key(uid: &str) -> &'static str {
    if uid == "one" { "MDEyMzQ1Njc4OWFiY2RlZg==" } else { "ZmVkY2JhOTg3NjU0MzIxMA==" }
}
fn identity(headers: &HeaderMap) -> &'static str {
    match headers["cookie"].to_str().unwrap() {
        "zpw_sek=fake-cookie-one" => "one",
        "zpw_sek=fake-cookie-two" => "two",
        _ => panic!("cookie jar crossed accounts"),
    }
}
fn envelope(uid: &str, data: Value) -> Value {
    json!({"error_code":0,"data":crypto::session_encrypt(key(uid),&json!({"error_code":0,"data":data})).unwrap()})
}
fn batch(uid: &str) -> Value {
    json!({"msgs":[{"msgId":"same-id","uidFrom":"shared-peer","idTo":uid,"content":format!("private-{uid}"),"ts":1700000000000i64}],
        "controls":[{"content":{"act_type":"voip","data":json!({"act":"request","callId":777,
            "callerId":"shared-peer","callerName":format!("caller-{uid}"),"session":format!("fake-session-{uid}"),
            "rtpAddress":"127.0.0.1:14400","rtcpAddress":"127.0.0.1:14401"}).to_string()}}]})
}
#[derive(Clone, Default)]
struct Fake {
    armed: Arc<AtomicBool>, ready: Arc<AtomicUsize>,
    captured: Arc<Mutex<Vec<(String, String, Value)>>>,
    hooks: Arc<Mutex<Vec<(String, Value)>>>,
}
impl Fake {
    async fn wait(&self) {
        self.ready.fetch_add(1, Ordering::Relaxed);
        while !self.armed.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(5)).await; }
    }
}
async fn upstream(State(fake): State<Fake>, headers: HeaderMap, uri: Uri) -> Json<Value> {
    let uid=identity(&headers);
    let data=match uri.path() {
        "/msg/" | "/ctrl/" => {
            fake.wait().await;
            let mut data=batch(uid);data["lastActionId"]=json!(format!("cursor-{uid}"));data
        },
        "/api/social/friend/getfriends" => json!({"friends":[{"userId":format!("friend-{uid}"),"displayName":format!("name-{uid}")}]}),
        "/api/group/getlg/v4" => json!({"gridVerMap":{}}),
        "/api/social/group/members" => {
            let query=reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
            let encoded=query.query_pairs().find(|(k,_)|k=="params").unwrap().1.into_owned();
            let wire=crypto::postlogin(&json!({"data":encoded}),key(uid)).unwrap();
            fake.captured.lock().unwrap().push((uid.into(),uri.path().into(),wire));
            json!({"changed_profiles":{"shared-peer":{"displayName":format!("profile-{uid}"),"avatar":format!("avatar-{uid}")}}})
        },
        _ => {
            let query=reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap();
            let encoded=query.query_pairs().find(|(k,_)|k=="params").unwrap().1.into_owned();
            let wire=crypto::postlogin(&json!({"data":encoded}),key(uid)).unwrap();
            fake.captured.lock().unwrap().push((uid.into(),uri.path().into(),wire));
            json!({"msgId":format!("sent-{uid}")})
        },
    };
    Json(envelope(uid,data))
}

#[tokio::test]
async fn profile_route_validates_batches_and_keeps_cache_and_cooldown_per_account() {
    let fake=Fake::default();
    let upstream=FakeZalo::spawn(Router::new().fallback(upstream).with_state(fake.clone())).await;
    let root=Fixture::new();
    let extra=crate::accounts::Accounts::open(&root.0,None).prepare_additional("two").unwrap();
    for (uid,dir) in [("one",&root.0),("two",&extra)] {
        let session:Session=serde_json::from_value(json!({"uid":uid,"zpw_sek":format!("fake-cookie-{uid}"),"zpw_enk":key(uid),"device_id":format!("device-{uid}"),"client":"pc"})).unwrap();
        SessionStore::new(dir).save(&session).unwrap();
    }
    let app=Gateway::serve(router_with_endpoints(root.config(&[]).unwrap(),ZaloEndpoints::loopback(upstream.addr))).await;
    let (_,headers,_)=send(&app,"POST","/api/app/login","",r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await;
    let cookie=headers["set-cookie"].to_str().unwrap().split(';').next().unwrap();
    for input in [json!({}),json!({"ids":[1]}),json!({"ids":[""]}),json!({"ids":vec!["fake";51]})] {
        assert_eq!(send(&app,"POST","/api/contacts/profiles",cookie,input.to_string()).await.0,400);
    }
    assert_eq!(send(&app,"POST","/api/contacts/profiles?account=one",cookie,json!({"ids":[],"account":"two"}).to_string()).await.0,400);
    assert_eq!(send(&app,"POST","/api/contacts/profiles?account=missing",cookie,json!({"ids":[]}).to_string()).await.0,404);
    assert_eq!(send(&app,"POST","/api/contacts/profiles",cookie,json!({"ids":[]}).to_string()).await.2["rows"],json!([]));
    for _ in 0..2 {
        for uid in ["one","two"] {
            let result=send(&app,"POST","/api/contacts/profiles",cookie,json!({"account":uid,"ids":["shared-peer"]}).to_string()).await;
            assert_eq!(result.0,200);assert_eq!(result.2["rows"][0]["name"],format!("profile-{uid}"));
            assert_eq!(result.2["rows"][0]["avatar"],format!("avatar-{uid}"));
        }
    }
    let captured=fake.captured.lock().unwrap();assert_eq!(captured.len(),2);
    for (_,_,wire) in captured.iter(){assert_eq!(wire,&json!({"friend_pversion_map":["shared-peer_0"]}));}
}
async fn socket(State(fake): State<Fake>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> axum::response::Response {
    let uid=identity(&headers);
    upgrade.on_upgrade(move |mut socket| async move {
        socket.send(Message::Binary(ws::encode(1,1,&json!({"key":key(uid)})).into())).await.unwrap();
        fake.wait().await;
        socket.send(Message::Binary(ws::encode(501,1,&json!({"encrypt":0,"data":json!({"data":batch(uid)}).to_string()})).into())).await.unwrap();
        while let Some(Ok(frame))=socket.recv().await { if let Message::Ping(p)=frame { let _=socket.send(Message::Pong(p)).await; } }
    })
}
async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(6),async { while !condition() {tokio::time::sleep(Duration::from_millis(10)).await;} }).await.unwrap();
}

#[tokio::test]
async fn two_cookie_jars_poll_ws_dedup_contacts_send_history_calls_cursors_and_webhooks_stay_separate() {
    let fake=Fake::default();
    let upstream=FakeZalo::spawn(Router::new().route("/ws",get(socket)).fallback(upstream).with_state(fake.clone())).await;
    let hooks=fake.hooks.clone();
    let receiver=FakeZalo::spawn(Router::new().route("/hook/{uid}",post(move |Path(uid):Path<String>,Json(payload):Json<Value>|{
        let hooks=hooks.clone();async move {hooks.lock().unwrap().push((uid,payload));Json(json!({"ok":true}))}
    }))).await;
    let root=Fixture::new();
    let extra=crate::accounts::Accounts::open(&root.0,None).prepare_additional("two").unwrap();
    for (uid,dir) in [("one",&root.0),("two",&extra)] {
        let session:Session=serde_json::from_value(json!({"uid":uid,"zpw_sek":format!("fake-cookie-{uid}"),"zpw_enk":key(uid),
            "device_id":format!("device-{uid}"),"client":"pc","ws_endpoint":[format!("ws://{}/ws",upstream.addr)],
            "poll_msg_urls":[format!("http://{}/msg",upstream.addr)],"poll_ctl_urls":[format!("http://{}/ctrl",upstream.addr)]})).unwrap();
        SessionStore::new(dir).save(&session).unwrap();
        crate::storage::write_private_atomic(&dir.join("webhooks.json"),&serde_json::to_vec(&json!({
            "message_webhook_url":format!("http://{}/hook/{uid}",receiver.addr),"call_webhook_url":format!("http://{}/hook/{uid}",receiver.addr)})).unwrap()).unwrap();
    }
    let endpoints=ZaloEndpoints::loopback(upstream.addr);
    let app = Gateway::serve(router_with_endpoints(root.config(&[]).unwrap(), endpoints.clone())).await;
    let (status, headers, _) = send(&app, "POST", "/api/app/login", "",
        r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await;
    assert_eq!(status, 200);
    let cookie = headers["set-cookie"].to_str().unwrap().split(';').next().unwrap();
    let mut streams=Vec::new();
    for path in ["/api/events", "/api/events?account=one", "/api/events?account=two"] {
        let response = app.request("GET", path, cookie, String::new()).await;
        assert_eq!(response.status(),200);
        streams.push(response.bytes_stream());
    }
    until(||fake.ready.load(Ordering::Relaxed)>=6).await;
    fake.armed.store(true,Ordering::Release);
    until(||fake.hooks.lock().unwrap().iter().filter(|(_,h)|h["event"]=="message").count()==2).await;
    for (i,stream) in streams.iter_mut().enumerate() {
        let mut seen=std::collections::BTreeSet::new();
        let wanted=if i==0 {2}else{1};
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut pending = Vec::new();
            while seen.len() < wanted {
                pending.extend_from_slice(&stream.next().await.unwrap().unwrap());
                while let Some(end) = pending.iter().position(|&byte| byte == b'\n') {
                    let line: Vec<_> = pending.drain(..=end).collect();
                    let Some(data) = line.strip_prefix(b"data: ") else { continue; };
                    let value: Value = serde_json::from_slice(data).unwrap();
                    let uid = value["account"].as_str().unwrap();
                    if i > 0 { assert_eq!(uid, if i == 1 { "one" } else { "two" }); }
                    if value["type"] == "message" {
                        assert_eq!(value["msg"]["text"], format!("private-{uid}"));
                        seen.insert(uid.to_owned());
                    }
                }
            }
        }).await.unwrap_or_else(|_| panic!("SSE stream {i} stalled after receiving {seen:?}"));
    }
    let (one,two)=tokio::join!(send(&app,"GET","/api/contacts?account=one",&cookie,""),send(&app,"GET","/api/contacts?account=two",&cookie,""));
    for (uid,result) in [("one",&one),("two",&two)] {
        assert_eq!(result.0,200);assert_eq!(result.2["friends"]["rows"][0]["id"],format!("friend-{uid}"));
        let keys = result.2.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(keys, ["age_seconds", "cached", "fetched_at", "friends", "groups", "rate_limited", "retry_after_seconds", "source", "stale"]);
        let path=format!("/api/thread/shared-peer/send?account={uid}");
        assert_eq!(send(&app,"POST",&path,&cookie,json!({"message":format!("out-{uid}")}).to_string()).await.0,200);
        let history=send(&app,"GET",&format!("/api/thread/shared-peer/history?account={uid}"),&cookie,"").await.2;
        assert_eq!(history["messages"].as_array().unwrap().len(),2);
        assert_eq!(history["messages"][0]["text"],format!("private-{uid}"));
        assert_eq!(history["messages"][1]["text"],format!("out-{uid}"));
        let calls=send(&app,"GET",&format!("/api/calls?account={uid}"),&cookie,"").await.2;
        assert_eq!(calls["active"]["peer"],format!("caller-{uid}"));
        assert_eq!(calls["active"]["call_id"],"777");
        assert_eq!(calls.as_object().unwrap().len(),2);
    }
    assert_eq!(fake.captured.lock().unwrap().iter().filter(|(_,path,_)|path=="/api/message/sms").count(),2);
    for (uid,path,wire) in fake.captured.lock().unwrap().iter() {
        if path=="/api/message/sms" { assert_eq!(wire["message"],format!("out-{uid}"));assert_eq!(wire["imei"],format!("device-{uid}")); }
    }
    assert_eq!(send(&app,"POST","/api/call/reject",&cookie,r#"{"account":"two","call_id":777}"#).await.2["ok"],true);
    assert_eq!(send(&app,"GET","/api/calls?account=one",&cookie,"").await.2["active"]["status"],"incoming");
    until(||fake.hooks.lock().unwrap().iter().any(|(_,payload)|payload["type"]=="call.ended"&&payload["account"]=="two")).await;
    for (dest,payload) in fake.hooks.lock().unwrap().iter() {
        assert_eq!(payload["account"],*dest);
        assert_eq!(payload["account_id"],*dest);
        if payload["event"]=="message" { assert_eq!(payload["content"],format!("private-{dest}")); }
    }
    for (uid,dir) in [("one",&root.0),("two",&extra)] {
        until(||std::fs::read(dir.join("sync_cursor.json")).ok().is_some_and(|raw|{
            let value:Value=serde_json::from_slice(&raw).unwrap();
            value["uid"]==uid&&value["msg"]["lastActionId"]==format!("cursor-{uid}")&&value["ctrl"]["lastActionId"]==format!("cursor-{uid}")
        })).await;
    }
    assert_eq!(send(&app,"POST","/api/zalo/logout",&cookie,r#"{"account":"two"}"#).await.0,200);
    assert_eq!(send(&app,"GET","/api/thread/shared-peer/history?account=one",&cookie,"").await.2["returned"],2);
    assert_eq!(send(&app,"GET","/api/thread/shared-peer/history?account=two",&cookie,"").await.0,401);
    assert!(extra.join("messages.db").is_file());
    send(&app,"POST","/api/zalo/logout",&cookie,r#"{"account":"one"}"#).await;
    drop(streams);drop(app);
    let restarted = Gateway::serve(router_with_endpoints(root.config(&[]).unwrap(),endpoints)).await;
    assert_eq!(send(&restarted,"GET","/api/status?account=two",&cookie,"").await.2["login"],false);
    std::fs::write("target/m10-multi-contract.json", serde_json::to_vec(&[one.2, two.2]).unwrap()).unwrap();
}
