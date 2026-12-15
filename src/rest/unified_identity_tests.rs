use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Request as HttpRequest, State},
    http::{StatusCode, header},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    sync::{Notify, mpsc},
};
use tower::ServiceExt;

use super::{
    mobile_timeline_tests::sample_mobile_session,
    router_with_endpoints,
    tests::{login_ok, send},
};
use crate::{
    auto_delete::Scheduler,
    mobile::{
        call::*,
        constants::*,
        crypto::{SocketCrypto, pack_chat_element_frame, unpack_chat_element_frame},
        id_map::{IdKind, IdMapStore},
        session::{MobileSession, MobileSessionStore, MobileStateFile, SocketServerEntry},
        x25519::x25519_public_key,
    },
    storage::write_private_atomic,
    store::Store,
    test_support::{FakeZalo, Fixture},
    zalo::{
        crypto as zalo_crypto,
        http::ZaloEndpoints,
        session::{Session, SessionStore},
    },
};

const CALL_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
const SERVER_PRIV_KEY: [u8; 32] = [0x42_u8; 32];
const KEY_SET_ID: &str = "ks_test_00000001";
const KEY_SET_RAW: [u8; 32] = [0x61_u8; 32];

#[allow(dead_code)]
#[derive(Clone, Debug)]
struct RecordedFrame {
    cmd: i16,
    sub_cmd: i8,
    msg_type: i8,
    need_ack: u8,
    src_id: i32,
    seq_id: i32,
    body: Vec<u8>,
}

struct PushFrame {
    cmd: i16,
    sub_cmd: i8,
    msg_type: i8,
    src_id: i32,
    seq_id: i32,
    ret_code: i32,
    body: Vec<u8>,
}

struct FakeMobileServer {
    addr: SocketAddr,
    recorded: Arc<Mutex<Vec<RecordedFrame>>>,
    notify: Arc<Notify>,
    #[allow(dead_code)]
    replies: Arc<Mutex<VecDeque<(Option<i16>, Value)>>>,
    push_tx: mpsc::UnboundedSender<PushFrame>,
    connected_count: Arc<AtomicUsize>,
    connected_notify: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeMobileServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeMobileServer {
    async fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let notify = Arc::new(Notify::new());
        let replies: Arc<Mutex<VecDeque<(Option<i16>, Value)>>> =
            Arc::new(Mutex::new(VecDeque::new()));
        let (push_tx, mut push_rx) = mpsc::unbounded_channel::<PushFrame>();
        let connected_count = Arc::new(AtomicUsize::new(0));
        let connected_notify = Arc::new(Notify::new());

        let rec_srv = Arc::clone(&recorded);
        let notify_srv = Arc::clone(&notify);
        let replies_srv = Arc::clone(&replies);
        let conn_count_srv = Arc::clone(&connected_count);
        let conn_notify_srv = Arc::clone(&connected_notify);

        let task = tokio::spawn(async move {
            let Ok(Ok((mut socket, _))) =
                tokio::time::timeout(Duration::from_secs(15), listener.accept()).await
            else {
                return;
            };
            let Ok(Some(bytes)) = tokio::time::timeout(Duration::from_secs(15), async {
                let mut preamble = Vec::new();
                while !preamble.ends_with(b"\r\n\r\n") {
                    let b = socket.read_u8().await.ok()?;
                    preamble.push(b);
                }
                let size = socket.read_u32_le().await.ok()? as usize;
                if size < 4 {
                    return None;
                }
                let mut buf = vec![0_u8; size];
                buf[..4].copy_from_slice(&(size as u32).to_le_bytes());
                socket.read_exact(&mut buf[4..]).await.ok()?;
                Some(buf)
            })
            .await
            else {
                return;
            };

            let (auth_bytes, _, _) =
                SocketCrypto::open_authen_frame(&bytes, SERVER_PRIV_KEY, |_| Some(KEY_SET_RAW))
                    .unwrap();
            let auth = unpack_chat_element_frame(&auth_bytes, SOCKET_KEY_DATA).unwrap();
            let crypto = Arc::new(
                SocketCrypto::new(KEY_SET_ID, &STANDARD.encode(KEY_SET_RAW)).unwrap(),
            );
            let ack = pack_chat_element_frame(
                b"",
                auth.src_id,
                3,
                3,
                1,
                5,
                auth.seq_id,
                0,
                0,
                0,
                0,
                0,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            if socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.is_err() {
                return;
            }
            if socket
                .write_all(&crypto.seal_data_frame(&ack).unwrap())
                .await
                .is_err()
            {
                return;
            }
            conn_count_srv.fetch_add(1, Ordering::SeqCst);
            conn_notify_srv.notify_waiters();

            let (mut read_half, mut write_half) = socket.into_split();
            let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<Vec<u8>>();

            let writer_crypto = Arc::clone(&crypto);
            let writer_handle = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        maybe_wire = outbound_rx.recv() => {
                            let Some(wire) = maybe_wire else { break; };
                            if write_half.write_all(&wire).await.is_err() {
                                break;
                            }
                            let _ = write_half.flush().await;
                        }
                        maybe_push = push_rx.recv() => {
                            let Some(push) = maybe_push else { break; };
                            let ce = pack_chat_element_frame(
                                &push.body,
                                push.src_id,
                                3,
                                push.msg_type,
                                push.cmd,
                                push.sub_cmd,
                                push.seq_id,
                                0,
                                0,
                                0,
                                0,
                                push.ret_code,
                                CHAT_ELEMENT_VERSION,
                                SOCKET_KEY_DATA,
                            );
                            if let Ok(wire) = writer_crypto.seal_data_frame(&ce) {
                                if write_half.write_all(&wire).await.is_err() {
                                    break;
                                }
                                let _ = write_half.flush().await;
                            }
                        }
                    }
                }
            });

            loop {
                let Ok(Ok(frame_size_u32)) =
                    tokio::time::timeout(Duration::from_secs(15), read_half.read_u32_le()).await
                else {
                    break;
                };
                let frame_size = frame_size_u32 as usize;
                if frame_size < 4 {
                    break;
                }
                let mut frame_bytes = vec![0_u8; frame_size];
                frame_bytes[..4].copy_from_slice(&frame_size_u32.to_le_bytes());
                let Ok(Ok(_)) = tokio::time::timeout(
                    Duration::from_secs(5),
                    read_half.read_exact(&mut frame_bytes[4..]),
                )
                .await
                else {
                    break;
                };
                let frame = unpack_chat_element_frame(
                    &crypto.open_data_frame(&frame_bytes).unwrap(),
                    SOCKET_KEY_DATA,
                )
                .unwrap();
                if matches!(frame.cmd, 2 | 121 | 122 | 224) {
                    continue;
                }
                rec_srv.lock().unwrap().push(RecordedFrame {
                    cmd: frame.cmd,
                    sub_cmd: frame.sub_cmd,
                    msg_type: frame.msg_type,
                    need_ack: frame.need_ack,
                    src_id: frame.src_id,
                    seq_id: frame.seq_id,
                    body: frame.decoded_body_data.clone(),
                });
                notify_srv.notify_waiters();

                if matches!(
                    frame.cmd,
                    CMD_CALL_REQUEST
                        | CMD_GROUP_REQUEST
                        | CMD_GROUP_INIT
                        | CMD_GROUP_JOIN
                        | CMD_GROUP_PING
                ) {
                    let reply_json = {
                        let mut guard = replies_srv.lock().unwrap();
                        if let Some((expected_cmd, val)) = guard.pop_front() {
                            if let Some(ec) = expected_cmd {
                                assert_eq!(ec, frame.cmd);
                            }
                            val
                        } else {
                            json!({"error_code": 0, "data": {}})
                        }
                    };
                    let body_bytes = serde_json::to_vec(&reply_json).unwrap();
                    let resp = pack_chat_element_frame(
                        &body_bytes,
                        auth.src_id,
                        3,
                        3,
                        frame.cmd,
                        frame.sub_cmd,
                        frame.seq_id,
                        0,
                        0,
                        0,
                        0,
                        0,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    );
                    if let Ok(wire) = crypto.seal_data_frame(&resp) {
                        let _ = outbound_tx.send(wire);
                    }
                }
            }
            writer_handle.abort();
        });

        Self {
            addr,
            recorded,
            notify,
            replies,
            push_tx,
            connected_count,
            connected_notify,
            task,
        }
    }

    fn session_with_server(&self, uid: i64) -> MobileSession {
        let mut session = sample_mobile_session(uid);
        session.key_set_id = Some(KEY_SET_ID.into());
        session.key_set_value = Some(STANDARD.encode(KEY_SET_RAW));
        session.socket_servers = vec![SocketServerEntry {
            host_name: "127.0.0.1".into(),
            host_port: self.addr.port(),
            key: 5,
            pub_key: STANDARD.encode(x25519_public_key(SERVER_PRIV_KEY)),
            tag_name: String::new(),
            aes_key: String::new(),
        }];
        session
    }

    fn push_json(&self, cmd: i16, sub_cmd: i8, msg_type: i8, src_id: i32, payload: Value) {
        let _ = self.push_tx.send(PushFrame {
            cmd,
            sub_cmd,
            msg_type,
            src_id,
            seq_id: 9001,
            ret_code: 0,
            body: payload.to_string().into_bytes(),
        });
    }

    async fn wait_connected(&self) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.connected_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.connected_count.load(Ordering::SeqCst) > 0 {
                    break;
                }
                tokio::select! {
                    _ = &mut notified => {}
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        })
        .await
        .expect("timed out waiting for FakeMobileServer AUTHEN");
    }

    async fn wait_recorded(&self, mut predicate: impl FnMut(&[RecordedFrame]) -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let guard = self.recorded.lock().unwrap();
                    if predicate(&guard) {
                        break;
                    }
                }
                tokio::select! {
                    _ = &mut notified => {}
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        })
        .await
        .expect("timed out waiting for recorded mobile socket frame");
    }

    fn snapshot(&self) -> Vec<RecordedFrame> {
        self.recorded.lock().unwrap().clone()
    }
}

async fn spawn_fake_mobile_http(friends_data: Value, groups_data: Value) -> FakeZalo {
    FakeZalo::spawn(
        Router::new()
            .route(
                "/api/friend/loginfriend",
                get(move || {
                    let friends = friends_data.clone();
                    async move { Json(json!({ "error_code": 0, "data": friends })) }
                }),
            )
            .route(
                "/group/list",
                get(move || {
                    let groups = groups_data.clone();
                    async move { Json(json!({ "error_code": 0, "isNoised": 0, "data": groups })) }
                }),
            )
            .fallback(|_req: HttpRequest| async move {
                let enc = zalo_crypto::session_encrypt(
                    CALL_KEY,
                    &json!({"error_code": 0, "data": {"ok": true}}),
                )
                .unwrap();
                Json(json!({"error_code": 0, "data": enc}))
            }),
    )
    .await
}

fn attach_fake_hosts(session: &mut MobileSession, addr: SocketAddr) {
    let base = format!("http://{addr}");
    session.friend_host = base.clone();
    session.group_api_host = base.clone();
    session.tapi_host = base.clone();
    session.service_hosts.insert("friend".into(), base);
}

fn seed_mobile_account(root: &Fixture, session: MobileSession) {
    let uid_text = session.uid.to_string();
    let mut modes = serde_json::Map::new();
    modes.insert(uid_text.clone(), json!("mobile"));
    let mut mobile_uids = serde_json::Map::new();
    mobile_uids.insert(uid_text.clone(), json!(session.uid));
    let accounts_json = serde_json::to_vec(&json!({
        "root_uid": uid_text,
        "modes": modes,
        "mobile_uids": mobile_uids,
    }))
    .unwrap();
    write_private_atomic(&root.0.join("accounts.json"), &accounts_json).unwrap();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000_i64,
        })
        .unwrap();
}

async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("condition timed out");
}

fn read_i32_le(bytes: &[u8], off: usize) -> i32 {
    i32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
}

async fn next_sse_event<S>(stream: &mut S, buf: &mut String, event_name: &str) -> Value
where
    S: futures_util::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin,
{
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            while let Some(pos) = buf.find("\n\n") {
                let block = buf[..pos].to_owned();
                buf.drain(..pos + 2);
                if block
                    .lines()
                    .any(|l| l.trim() == format!("event: {event_name}"))
                {
                    if let Some(data_line) = block.lines().find_map(|l| l.strip_prefix("data: ")) {
                        return serde_json::from_str::<Value>(data_line).unwrap();
                    }
                }
            }
            let chunk = stream.next().await.unwrap().unwrap();
            buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for SSE event `{event_name}`"))
}

#[tokio::test]
async fn mapped_mobile_message_and_call_emit_pc_id_on_all_surfaces_while_wire_acks_stay_mobile() {
    let pc_id = "7100000000000008601";
    let mobile_id = "900008325";
    let mobile_uid_i32 = 900_008_325_i32;

    let server = FakeMobileServer::spawn().await;
    let fake_http = spawn_fake_mobile_http(
        json!([
            {
                "userId": mobile_id,
                "displayName": "Nguyễn Thử",
                "avatar": "",
                "phoneNumber": "0901234567"
            }
        ]),
        json!({ "data": [], "hasMoreList": false }),
    )
    .await;

    let webhook_hits: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let wh_clone = Arc::clone(&webhook_hits);
    let webhook_srv = FakeZalo::spawn(Router::new().route(
        "/hook",
        post(move |Json(body): Json<Value>| {
            let wh = Arc::clone(&wh_clone);
            async move {
                wh.lock().unwrap().push(body);
                StatusCode::OK
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    IdMapStore::open(&root.0)
        .upsert_manual(IdKind::User, pc_id, mobile_id, None, 10.0_f64)
        .unwrap();

    let mut session = server.session_with_server(100);
    attach_fake_hosts(&mut session, fake_http.addr);
    seed_mobile_account(&root, session);

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(fake_http.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    let hook_url = format!("http://{}/hook", webhook_srv.addr);
    let (wh_code, _, wh_resp) = send(
        &app,
        "POST",
        "/api/webhooks",
        &cookie,
        json!({
            "message_webhook_url": hook_url,
            "call_webhook_url": hook_url,
        })
        .to_string(),
    )
    .await;
    assert_eq!(wh_code, 200, "{wh_resp}");

    let sse_resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/api/events")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let mut sse_stream = sse_resp.into_body().into_data_stream();
    let mut sse_buf = String::new();
    let first_chunk = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    sse_buf.push_str(&String::from_utf8_lossy(&first_chunk));

    // 1. /api/contacts returns canonical PC ID
    let (c_contacts, _, contacts) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(c_contacts, 200, "{contacts}");
    let friend_ids: Vec<&str> = contacts["friends"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(friend_ids.contains(&pc_id), "{contacts}");
    assert!(!friend_ids.contains(&mobile_id), "{contacts}");

    // 2. Incoming chat message from mobile_id -> webhook, SSE, /api/conversations all use pc_id
    server.push_json(
        113,
        41,
        2,
        mobile_uid_i32,
        json!({
            "id": 888_101_i64,
            "cliMsgId": 1_700_000_100_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": 1_700_000_100_000_i64,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Alo từ Nguyễn Thử (ĐT)",
            "dName": "Nguyễn Thử",
        }),
    );

    let sse_msg = next_sse_event(&mut sse_stream, &mut sse_buf, "message").await;
    assert_eq!(sse_msg["thread_id"], pc_id, "{sse_msg}");
    assert_eq!(sse_msg["msg"]["thread_id"], pc_id, "{sse_msg}");
    assert_eq!(sse_msg["msg"]["sender_id"], pc_id, "{sse_msg}");

    until(|| {
        webhook_hits
            .lock()
            .unwrap()
            .iter()
            .any(|v| v["type"] == "message.received")
    })
    .await;
    {
        let hits = webhook_hits.lock().unwrap();
        let msg_wh = hits
            .iter()
            .find(|v| v["type"] == "message.received")
            .unwrap();
        assert_eq!(msg_wh["thread_id"], pc_id, "{msg_wh}");
        assert_eq!(msg_wh["sender_id"], pc_id, "{msg_wh}");
    }

    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    assert!(threads.iter().any(|r| r["thread_id"] == pc_id), "{conv}");
    assert!(!threads.iter().any(|r| r["thread_id"] == mobile_id), "{conv}");

    // 3. Incoming VoIP call from mobile_id -> webhook call.incoming & /api/calls carry pc_id,
    // while wire ACKs still use raw 32-bit mobile_uid_i32.
    let signal_ts_ms = ((crate::auth::now() - 5.0) * 1000.0) as i64;
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        mobile_uid_i32,
        json!({
            "id": 7771_i64,
            "userId": 100_i64,
            "partnerId": 900_008_325_i64,
            "Dname": "Nguyễn Thử",
            "callType": 3_i64,
            "sessId": "sess_mobile_7771_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "codec": r##"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":113}]"##,
            "extendData": r##"{"callType":0,"srtpMode":0}"##,
            "needACK": 1_i64,
            "ts": signal_ts_ms,
        }),
    );

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| f.cmd == CMD_INCOMING_ACK)
                && frames.iter().any(|f| f.cmd == CMD_COMMAND_ACK)
                && frames.iter().any(|f| f.cmd == CMD_RINGING)
        })
        .await;
    let snap = server.snapshot();
    let f415 = snap.iter().find(|f| f.cmd == CMD_INCOMING_ACK).unwrap();
    assert_eq!(read_i32_le(&f415.body, 0), mobile_uid_i32);

    let sse_call = next_sse_event(&mut sse_stream, &mut sse_buf, "call").await;
    assert_eq!(sse_call["type"], "call");

    until(|| {
        webhook_hits
            .lock()
            .unwrap()
            .iter()
            .any(|v| v["type"] == "call.incoming" && v["call_id"] == "7771")
    })
    .await;
    {
        let hits = webhook_hits.lock().unwrap();
        let call_wh = hits
            .iter()
            .find(|v| v["type"] == "call.incoming" && v["call_id"] == "7771")
            .unwrap();
        assert_eq!(call_wh["thread_id"], pc_id, "{call_wh}");
        assert_eq!(call_wh["contact_status"], "friend", "{call_wh}");
    }

    let (c_calls, _, calls) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(c_calls, 200, "{calls}");
    assert_eq!(calls["active"]["thread_id"], pc_id, "{calls}");
    assert_eq!(calls["calls"][0]["thread_id"], pc_id, "{calls}");
}

#[tokio::test]
async fn unmapped_mobile_contact_keeps_mobile_id_until_late_merge_then_consolidates_all_surfaces() {
    let pc_id = "7100000000000008601";
    let mobile_id = "900008325";
    let unmapped_mob = "999888777";

    let server = FakeMobileServer::spawn().await;
    let fake_http = spawn_fake_mobile_http(
        json!([
            { "userId": mobile_id, "displayName": "Nguyễn Thử" },
            { "userId": unmapped_mob, "displayName": "Người Chưa Ghép" }
        ]),
        json!({ "data": [], "hasMoreList": false }),
    )
    .await;

    let webhook_hits: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let wh_clone = Arc::clone(&webhook_hits);
    let webhook_srv = FakeZalo::spawn(Router::new().route(
        "/hook",
        post(move |Json(body): Json<Value>| {
            let wh = Arc::clone(&wh_clone);
            async move {
                wh.lock().unwrap().push(body);
                StatusCode::OK
            }
        }),
    ))
    .await;

    let root = Fixture::new();

    // Seed pre-existing duplicate rules (both PC and mobile) for auto_delete before late merge
    let scheduler = Scheduler::open_resilient(root.0.join("auto_delete.json"));
    scheduler
        .rule_with_mode("user", pc_id, 7200, "hai_phia")
        .unwrap();
    scheduler
        .rule_with_mode("user", mobile_id, 3600, "phia_toi")
        .unwrap();
    scheduler
        .rule_with_mode("user", unmapped_mob, 1800, "phia_toi")
        .unwrap();
    drop(scheduler);

    let mut session = server.session_with_server(100);
    attach_fake_hosts(&mut session, fake_http.addr);
    seed_mobile_account(&root, session);

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(fake_http.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    let hook_url = format!("http://{}/hook", webhook_srv.addr);
    let (wh_code, _, _) = send(
        &app,
        "POST",
        "/api/webhooks",
        &cookie,
        json!({
            "message_webhook_url": hook_url,
            "call_webhook_url": hook_url,
        })
        .to_string(),
    )
    .await;
    assert_eq!(wh_code, 200);

    // Seed AI AutoReply rules with both PC and mobile rule for Nguyễn Thử + unmapped rule
    // (bat=false: quy tắc đang bật bắt buộc có nguồn AI; ở đây chỉ kiểm gộp danh tính quy tắc)
    let (c_ar_put, _, ar_put_resp) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "nguoi_cu_the": [
                { "id": pc_id, "label": "Nguyễn Thử PC", "bat": false },
                { "id": mobile_id, "label": "Nguyễn Thử ĐT", "bat": false },
                { "id": unmapped_mob, "label": "Chưa Ghép", "bat": false }
            ],
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_ar_put, 200, "{ar_put_resp}");

    // 1. Before mapping: unmapped_mob and mobile_id arrive with mobile IDs
    for (msg_id, uid_i32, uid_i64, text) in [
        (888_201_i64, 999_888_777_i32, 999_888_777_i64, "Tin chưa ghép"),
        (888_202_i64, 900_008_325_i32, 900_008_325_i64, "Tin trước khi ghép"),
    ] {
        server.push_json(
            113,
            41,
            2,
            uid_i32,
            json!({
                "id": msg_id,
                "cliMsgId": msg_id + 1_000_000_i64,
                "fromU": uid_i64,
                "to": 100_i64,
                "ts": 1_700_000_200_000_i64 + msg_id,
                "msgType": "webchat",
                "mcrypt": 0_i64,
                "msg": text,
            }),
        );
    }

    let signal_ts_ms = ((crate::auth::now() - 5.0) * 1000.0) as i64;
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        900_008_325_i32,
        json!({
            "id": 7772_i64,
            "userId": 100_i64,
            "partnerId": 900_008_325_i64,
            "Dname": "Nguyễn Thử",
            "callType": 3_i64,
            "sessId": "sess_mobile_7772_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "codec": r##"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":113}]"##,
            "extendData": r##"{"callType":0,"srtpMode":0}"##,
            "needACK": 1_i64,
            "ts": signal_ts_ms,
        }),
    );

    until(|| {
        webhook_hits
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v["type"] == "message.received")
            .count()
            >= 2
            && webhook_hits
                .lock()
                .unwrap()
                .iter()
                .any(|v| v["type"] == "call.incoming" && v["call_id"] == "7772")
    })
    .await;

    {
        let hits = webhook_hits.lock().unwrap();
        assert!(hits.iter().any(|v| v["type"] == "message.received" && v["thread_id"] == unmapped_mob));
        assert!(hits.iter().any(|v| v["type"] == "call.incoming" && v["thread_id"] == mobile_id));
    }

    // 2. Late merge via POST /api/mobile/id-map
    let (c_map, _, map_resp) = send(
        &app,
        "POST",
        "/api/mobile/id-map",
        &cookie,
        json!({
            "kind": "user",
            "pc_id": pc_id,
            "mobile_id": mobile_id,
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_map, 200, "{map_resp}");

    // 3. Conversations merged, unmapped kept, calls updated dynamically
    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    assert_eq!(
        threads.iter().filter(|r| r["thread_id"] == pc_id).count(),
        1,
        "{conv}"
    );
    assert!(!threads.iter().any(|r| r["thread_id"] == mobile_id), "{conv}");
    assert!(threads.iter().any(|r| r["thread_id"] == unmapped_mob), "{conv}");

    let (c_calls, _, calls) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(c_calls, 200, "{calls}");
    assert_eq!(calls["active"]["thread_id"], pc_id, "{calls}");

    // 4. AI AutoReply & AutoDelete consolidated without duplicate rules (PC rule kept)
    let (c_ar_get, _, ar_cfg) = send(&app, "GET", "/api/ai/autoreply", &cookie, "").await;
    assert_eq!(c_ar_get, 200, "{ar_cfg}");
    let ar_rules = ar_cfg["config"]["nguoi_cu_the"].as_array().unwrap();
    let viet_ar: Vec<&Value> = ar_rules.iter().filter(|r| r["id"] == pc_id).collect();
    assert_eq!(viet_ar.len(), 1, "{ar_cfg}");
    assert_eq!(viet_ar[0]["label"], "Nguyễn Thử PC");
    assert!(!ar_rules.iter().any(|r| r["id"] == mobile_id), "{ar_cfg}");
    assert!(ar_rules.iter().any(|r| r["id"] == unmapped_mob), "{ar_cfg}");

    let (c_ad_get, _, ad_list) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
    assert_eq!(c_ad_get, 200, "{ad_list}");
    let ad_rules = ad_list["rules"].as_array().unwrap();
    let viet_ad: Vec<&Value> = ad_rules.iter().filter(|r| r["thread_id"] == pc_id).collect();
    assert_eq!(viet_ad.len(), 1, "{ad_list}");
    assert_eq!(viet_ad[0]["seconds"], 7200_u64);
    assert!(!ad_rules.iter().any(|r| r["thread_id"] == mobile_id), "{ad_list}");
    assert!(ad_rules.iter().any(|r| r["thread_id"] == unmapped_mob), "{ad_list}");

    // 5. Subsequent message from mobile_id after late merge emits pc_id in webhook
    server.push_json(
        113,
        41,
        2,
        900_008_325_i32,
        json!({
            "id": 888_203_i64,
            "cliMsgId": 1_700_000_203_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": 1_700_000_203_000_i64,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Tin sau khi ghép muộn",
        }),
    );

    until(|| {
        webhook_hits.lock().unwrap().iter().any(|v| {
            v["type"] == "message.received" && v["content"] == "Tin sau khi ghép muộn"
        })
    })
    .await;
    {
        let hits = webhook_hits.lock().unwrap();
        let after_wh = hits
            .iter()
            .find(|v| v["type"] == "message.received" && v["content"] == "Tin sau khi ghép muộn")
            .unwrap();
        assert_eq!(after_wh["thread_id"], pc_id, "{after_wh}");
        assert_eq!(after_wh["sender_id"], pc_id, "{after_wh}");
    }
}

#[tokio::test]
async fn pc_mode_preserves_distinct_ids_even_when_id_map_exists() {
    let fake_pc = FakeZalo::spawn(
        Router::new().fallback(|| async { Json(json!({ "error_code": 0, "data": "" })) }),
    )
    .await;
    let root = Fixture::new();
    let pc_tid = "7100000000000008601";
    let mob_tid = "900008325";

    let store = Store::open(&root.0, "pc-own-1").unwrap();
    for (mid, tid, text, ts) in [
        ("m1", pc_tid, "Tin PC", 100.0_f64),
        ("m2", mob_tid, "Tin ID ngan", 200.0_f64),
    ] {
        store
            .record(
                "user",
                tid,
                &json!({
                    "id": mid,
                    "sender_id": tid,
                    "sender_name": "Peer",
                    "text": text,
                    "time": ts,
                    "is_self": false,
                    "raw": { "msgId": mid }
                }),
            )
            .unwrap();
    }
    drop(store);

    IdMapStore::open(&root.0)
        .upsert_manual(IdKind::User, pc_tid, mob_tid, None, 10.0_f64)
        .unwrap();

    let pc_session: Session = serde_json::from_value(json!({
        "uid": "pc-own-1",
        "zpw_sek": "fake-cookie",
        "zpw_enk": CALL_KEY,
        "device_id": "fake-device",
        "client": "pc",
    }))
    .unwrap();
    SessionStore::new(&root.0).save(&pc_session).unwrap();

    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake_pc.addr),
    );
    let cookie = login_ok(&app).await;

    let (c_map, _, map_resp) = send(&app, "GET", "/api/mobile/id-map", &cookie, "").await;
    assert_eq!(c_map, 501, "{map_resp}");
    assert_eq!(map_resp["error"], "chi_che_do_dien_thoai");

    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    assert!(threads.iter().any(|r| r["thread_id"] == pc_tid), "{conv}");
    assert!(threads.iter().any(|r| r["thread_id"] == mob_tid), "{conv}");
}
