use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Request as HttpRequest},
    http::{HeaderMap, header},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    sync::{Notify, mpsc},
};
use tower::ServiceExt;

use super::{
    mobile_timeline_tests::sample_mobile_session,
    router_and_app_with_endpoints,
    router_with_endpoints,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        constants::*,
        crypto::{SocketCrypto, pack_chat_element_frame, unpack_chat_element_frame},
        id_map::{IdKind, IdMapStore},
        session::{MobileSession, MobileSessionStore, MobileStateFile, SocketServerEntry},
        x25519::x25519_public_key,
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
    zalo::{crypto::session_encrypt, http::ZaloEndpoints},
};

const CALL_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
const SERVER_PRIV_KEY: [u8; 32] = [0x42_u8; 32];
const KEY_SET_ID: &str = "ks_test_00000001";
const KEY_SET_RAW: [u8; 32] = [0x61_u8; 32];

#[allow(dead_code)]
#[derive(Clone, Debug)]
struct RecordedChatFrame {
    cmd: i16,
    sub_cmd: i8,
    msg_type: i8,
    des_id: i32,
    des_type: i8,
    global_msg_id: i64,
    seq_id: i32,
    body: Vec<u8>,
}

fn is_text_reply_frame(f: &RecordedChatFrame) -> bool {
    (f.cmd == 113 || matches!(f.cmd, 201 | 207)) && f.msg_type == 2
}

fn count_text_replies(frames: &[RecordedChatFrame]) -> usize {
    frames.iter().filter(|f| is_text_reply_frame(f)).count()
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

struct FakeMobileChatServer {
    addr: SocketAddr,
    recorded: Arc<Mutex<Vec<RecordedChatFrame>>>,
    notify: Arc<Notify>,
    active_push_tx: Arc<Mutex<Option<mpsc::UnboundedSender<PushFrame>>>>,
    connected_count: Arc<AtomicUsize>,
    connected_notify: Arc<Notify>,
    conn_handles: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeMobileChatServer {
    fn drop(&mut self) {
        self.task.abort();
        for handle in self.conn_handles.lock().unwrap().drain(..) {
            handle.abort();
        }
    }
}

impl FakeMobileChatServer {
    async fn spawn() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let notify = Arc::new(Notify::new());
        let active_push_tx: Arc<Mutex<Option<mpsc::UnboundedSender<PushFrame>>>> =
            Arc::new(Mutex::new(None));
        let connected_count = Arc::new(AtomicUsize::new(0));
        let connected_notify = Arc::new(Notify::new());
        let conn_handles: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>> =
            Arc::new(Mutex::new(Vec::new()));

        let rec_srv = Arc::clone(&recorded);
        let notify_srv = Arc::clone(&notify);
        let push_tx_srv = Arc::clone(&active_push_tx);
        let conn_count_srv = Arc::clone(&connected_count);
        let conn_notify_srv = Arc::clone(&connected_notify);
        let conn_handles_srv = Arc::clone(&conn_handles);

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let rec_conn = Arc::clone(&rec_srv);
                let notify_conn = Arc::clone(&notify_srv);
                let push_slot = Arc::clone(&push_tx_srv);
                let conn_count = Arc::clone(&conn_count_srv);
                let conn_notify = Arc::clone(&conn_notify_srv);

                let handle = tokio::spawn(async move {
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

                    let (auth_bytes, _, _) = SocketCrypto::open_authen_frame(
                        &bytes,
                        SERVER_PRIV_KEY,
                        |_| Some(KEY_SET_RAW),
                    )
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

                    let (tx, mut rx) = mpsc::unbounded_channel::<PushFrame>();
                    *push_slot.lock().unwrap() = Some(tx);
                    conn_count.fetch_add(1, Ordering::SeqCst);
                    conn_notify.notify_waiters();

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
                                maybe_push = rx.recv() => {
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
                            tokio::time::timeout(Duration::from_secs(30), read_half.read_u32_le())
                                .await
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
                        if (frame.cmd == 113 && frame.msg_type == 2)
                            || (matches!(frame.cmd, 201 | 207) && frame.msg_type == 2)
                        {
                            let resp = pack_chat_element_frame(
                                b"",
                                auth.src_id,
                                3,
                                4,
                                frame.cmd,
                                frame.sub_cmd,
                                frame.seq_id,
                                0,
                                frame.des_id,
                                frame.des_type,
                                990_000_i64 + i64::from(frame.seq_id),
                                0,
                                CHAT_ELEMENT_VERSION,
                                SOCKET_KEY_DATA,
                            );
                            if let Ok(wire) = crypto.seal_data_frame(&resp) {
                                let _ = outbound_tx.send(wire);
                            }
                        }
                        rec_conn.lock().unwrap().push(RecordedChatFrame {
                            cmd: frame.cmd,
                            sub_cmd: frame.sub_cmd,
                            msg_type: frame.msg_type,
                            des_id: frame.des_id,
                            des_type: frame.des_type,
                            global_msg_id: frame.global_msg_id,
                            seq_id: frame.seq_id,
                            body: frame.decoded_body_data.clone(),
                        });
                        notify_conn.notify_waiters();
                    }
                    writer_handle.abort();
                });
                conn_handles_srv.lock().unwrap().push(handle);
            }
        });

        Self {
            addr,
            recorded,
            notify,
            active_push_tx,
            connected_count,
            connected_notify,
            conn_handles,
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
        let tx = self
            .active_push_tx
            .lock()
            .unwrap()
            .clone()
            .expect("FakeMobileChatServer has no active connection");
        let _ = tx.send(PushFrame {
            cmd,
            sub_cmd,
            msg_type,
            src_id,
            seq_id: 9001,
            ret_code: 0,
            body: payload.to_string().into_bytes(),
        });
    }

    async fn wait_connected_count(&self, expected: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.connected_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.connected_count.load(Ordering::SeqCst) >= expected {
                    break;
                }
                tokio::select! {
                    _ = &mut notified => {}
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!("timed out waiting for FakeMobileChatServer connection #{expected}")
        });
    }

    async fn wait_connected(&self) {
        self.wait_connected_count(1).await;
    }

    async fn wait_recorded(&self, mut predicate: impl FnMut(&[RecordedChatFrame]) -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let snapshot = self.recorded.lock().unwrap().clone();
                if predicate(&snapshot) {
                    break;
                }
                tokio::select! {
                    _ = &mut notified => {}
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        })
        .await
        .expect("timed out waiting for recorded mobile chat frame");
    }

    fn text_replies(&self) -> Vec<RecordedChatFrame> {
        self.recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|f| is_text_reply_frame(f))
            .cloned()
            .collect()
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
                let enc = session_encrypt(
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

async fn send_raw(
    app: &Router,
    method: &str,
    path: &str,
    cookie: &str,
    ctype: &str,
    body: Vec<u8>,
) -> (u16, HeaderMap, Value) {
    let mut builder = HttpRequest::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, cookie);
    if !ctype.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, ctype);
    }
    let mut request = builder.body(Body::from(body)).unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    let response = app.clone().oneshot(request).await.unwrap();
    let code = response.status().as_u16();
    let headers = response.headers().clone();
    let raw = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        code,
        headers,
        if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap()
        },
    )
}

fn multipart_doc(filename: &str, data: &[u8], fields: &[(&str, &str)]) -> (String, Vec<u8>) {
    let boundary = "kbbound987";
    let mut body: Vec<u8> = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: text/plain\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn wait_logs(
    app: &Router,
    cookie: &str,
    pred: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (code, _, body) = send(app, "GET", "/api/ai/autoreply/logs", cookie, "").await;
            assert_eq!(code, 200, "{body}");
            let logs = body["logs"].as_array().cloned().unwrap_or_default();
            if pred(&logs) {
                return logs;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("timed out waiting for autoreply logs")
}

async fn wait_history(
    app: &Router,
    cookie: &str,
    thread_id: &str,
    pred: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    let path = format!("/api/thread/{thread_id}/history");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (code, _, body) = send(app, "GET", &path, cookie, "").await;
            assert_eq!(code, 200, "{body}");
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            if pred(&messages) {
                return messages;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("timed out waiting for thread history")
}

async fn wait_outcomes(
    autoreply: &crate::ai::autoreply::AutoReplyService,
    mut predicate: impl FnMut(&[crate::ai::autoreply::RecordedOutcome]) -> bool,
) -> Vec<crate::ai::autoreply::RecordedOutcome> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let outcomes = autoreply.recorded_outcomes();
            if predicate(&outcomes) {
                return outcomes;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for autoreply outcomes")
}

async fn setup_ai_and_kb(app: &Router, cookie: &str, ai_addr: SocketAddr) -> String {
    let (c_src, _, b_src) = send(
        app,
        "PUT",
        "/api/ai/sources/s1",
        cookie,
        json!({
            "type": "openai",
            "name": "Local",
            "base_url": format!("http://{ai_addr}"),
            "api_key": "sk-rest-secret-4321",
            "model": "m1",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_src, 200, "{b_src}");

    let (c_cat, _, b_cat) = send(
        app,
        "POST",
        "/api/ai/kb/categories",
        cookie,
        json!({
            "label": "Gói cước",
            "cong_khai": true,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_cat, 200, "{b_cat}");
    let cat_id = b_cat["category"]["id"].as_str().unwrap().to_owned();

    let (c_doc, _, b_doc) = send(
        app,
        "POST",
        &format!("/api/ai/kb/categories/{cat_id}/docs"),
        cookie,
        json!({
            "filename": "goi-co-ban.txt",
            "content": "Gói cơ bản giá 199.000đ mỗi tháng, hỗ trợ 24/7.",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_doc, 200, "{b_doc}");
    cat_id
}

#[tokio::test]
async fn mobile_autoreply_configured_sender_replies_and_logs_while_unconfigured_and_offline_skip() {
    let pc_id = "7100000000000008601";
    let mobile_id = "900008325";
    let mobile_uid_i32 = 900_008_325_i32;
    let unconfigured_pc_id = "7100000000000009999";
    let unconfigured_mobile_id = "900008999";
    let unconfigured_mobile_i32 = 900_008_999_i32;

    let server = FakeMobileChatServer::spawn().await;
    let fake_http = spawn_fake_mobile_http(
        json!([
            {
                "userId": mobile_id,
                "displayName": "Nguyễn Thử",
                "avatar": "",
                "phoneNumber": "0901234567"
            },
            {
                "userId": unconfigured_mobile_id,
                "displayName": "Bạn Chưa Bật",
                "avatar": "",
                "phoneNumber": "0909998888"
            }
        ]),
        json!({ "data": [], "hasMoreList": false }),
    )
    .await;

    let ai_calls = Arc::new(AtomicUsize::new(0));
    let ai_calls_srv = Arc::clone(&ai_calls);
    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move || {
            let calls = Arc::clone(&ai_calls_srv);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "model": "m1",
                    "choices": [{
                        "message": {
                            "content": "Chào anh Việt, gói cơ bản giá 199.000đ/tháng ạ."
                        }
                    }]
                }))
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(IdKind::User, pc_id, mobile_id, None, 10.0_f64)
        .unwrap();
    id_map
        .upsert_manual(
            IdKind::User,
            unconfigured_pc_id,
            unconfigured_mobile_id,
            None,
            10.0_f64,
        )
        .unwrap();
    drop(id_map);

    let mut session = server.session_with_server(100);
    attach_fake_hosts(&mut session, fake_http.addr);
    seed_mobile_account(&root, session);

    let (app, app_state) = router_and_app_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(fake_http.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    let (c_contacts, _, contacts_body) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(c_contacts, 200, "{contacts_body}");

    let cat_id = setup_ai_and_kb(&app, &cookie, fake_ai.addr).await;
    let (c_ar, _, b_ar) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "cooldown_s": 60,
            "danh_ba": { "bat": false },
            "nguoi_la": { "bat": false },
            "nguoi_cu_the": [
                {
                    "id": pc_id,
                    "label": "Nguyễn Thử",
                    "bat": true,
                    "ai_source_id": "s1",
                    "che_do": "tu_gui",
                    "data_scope": [cat_id]
                }
            ],
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_ar, 200, "{b_ar}");

    let now_ms = (crate::auth::now() * 1000.0_f64) as i64;
    server.push_json(
        113,
        41,
        2,
        mobile_uid_i32,
        json!({
            "id": 888_101_i64,
            "cliMsgId": 1_700_000_101_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": now_ms,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Alo, gói cơ bản giá bao nhiêu?",
            "dName": "Nguyễn Thử"
        }),
    );

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| {
                f.cmd == 113
                    && f.sub_cmd == 41
                    && f.msg_type == 2
                    && f.des_id == 900_008_325_i32
            })
        })
        .await;
    assert_eq!(ai_calls.load(Ordering::SeqCst), 1);

    let logs = wait_logs(&app, &cookie, |entries| {
        entries.iter().any(|e| {
            e["outcome"] == "da_gui"
                && e["reason"] == "ok"
                && e["thread_id"] == pc_id
                && e["sender_id"] == pc_id
                && e["group_kind"] == "nguoi_cu_the"
        })
    })
    .await;
    assert_eq!(logs.len(), 1, "{logs:?}");

    let history = wait_history(&app, &cookie, pc_id, |msgs| {
        msgs.iter()
            .any(|m| m["text"].as_str().is_some_and(|t| t.contains("Alo")))
            && msgs.iter().any(|m| {
                m["text"] == "Chào anh Việt, gói cơ bản giá 199.000đ/tháng ạ."
                    && m["direction"] == "out"
                    && m["is_self"] == true
            })
    })
    .await;
    assert!(history.len() >= 2, "{history:?}");

    // Unconfigured friend must be skipped without calling AI or sending a reply
    let friend_ts_ms = (crate::auth::now() * 1000.0_f64) as i64;
    server.push_json(
        113,
        41,
        2,
        unconfigured_mobile_i32,
        json!({
            "id": 888_201_i64,
            "cliMsgId": 1_700_000_201_000_i64,
            "fromU": 900_008_999_i64,
            "to": 100_i64,
            "ts": friend_ts_ms,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Alo lạ, gói cơ bản giá bao nhiêu?",
            "dName": "Bạn Chưa Bật"
        }),
    );
    wait_history(&app, &cookie, unconfigured_pc_id, |msgs| {
        msgs.iter()
            .any(|m| m["text"] == "Alo lạ, gói cơ bản giá bao nhiêu?")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(ai_calls.load(Ordering::SeqCst), 1);
    assert_eq!(server.text_replies().len(), 1);
    let (_, _, logs_after_unconfigured) =
        send(&app, "GET", "/api/ai/autoreply/logs", &cookie, "").await;
    assert!(
        !logs_after_unconfigured["logs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["thread_id"] == unconfigured_pc_id || e["sender_id"] == unconfigured_pc_id),
        "{logs_after_unconfigured}"
    );

    let outcomes = wait_outcomes(&app_state.zalo.autoreply, |items| {
        items.iter().any(|o| {
            o.thread_id == unconfigured_pc_id && o.text == "Alo lạ, gói cơ bản giá bao nhiêu?"
        })
    })
    .await;
    let unconfigured_outcome = outcomes
        .iter()
        .find(|o| {
            o.thread_id == unconfigured_pc_id && o.text == "Alo lạ, gói cơ bản giá bao nhiêu?"
        })
        .unwrap();
    assert_eq!(unconfigured_outcome.contact_status, "friend");
    assert_eq!(unconfigured_outcome.outcome.outcome, "bo_qua");
    assert_eq!(unconfigured_outcome.outcome.reason, "nhom_da_tat");
    assert!(!unconfigured_outcome.outcome.sent);

    // Offline queue (cmd=121), stale live message, and self message must all skip
    let skip_now_ms = (crate::auth::now() * 1000.0_f64) as i64;
    let stale_ms = ((crate::auth::now() - 300.0_f64) * 1000.0_f64) as i64;
    server.push_json(
        121,
        1,
        2,
        mobile_uid_i32,
        json!({
            "msgs": [
                {
                    "id": 888_102_i64,
                    "cliMsgId": 1_700_000_102_000_i64,
                    "fromU": 900_008_325_i64,
                    "to": 100_i64,
                    "ts": skip_now_ms,
                    "msgType": "webchat",
                    "mcrypt": 0_i64,
                    "msg": "Tin hàng chờ gói cơ bản giá bao nhiêu?",
                    "dName": "Nguyễn Thử"
                }
            ]
        }),
    );
    server.push_json(
        113,
        41,
        2,
        mobile_uid_i32,
        json!({
            "id": 888_103_i64,
            "cliMsgId": 1_700_000_103_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": stale_ms,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Tin quá hạn gói cơ bản giá bao nhiêu?",
            "dName": "Nguyễn Thử"
        }),
    );
    server.push_json(
        113,
        41,
        2,
        100_i32,
        json!({
            "id": 888_104_i64,
            "cliMsgId": 1_700_000_104_000_i64,
            "fromU": 100_i64,
            "to": 900_008_325_i64,
            "ts": skip_now_ms,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Tin tự gửi gói cơ bản giá bao nhiêu?"
        }),
    );

    wait_history(&app, &cookie, pc_id, |msgs| {
        msgs.iter()
            .any(|m| m["text"] == "Tin hàng chờ gói cơ bản giá bao nhiêu?")
            && msgs
                .iter()
                .any(|m| m["text"] == "Tin quá hạn gói cơ bản giá bao nhiêu?")
            && msgs
                .iter()
                .any(|m| m["text"] == "Tin tự gửi gói cơ bản giá bao nhiêu?")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(ai_calls.load(Ordering::SeqCst), 1);
    assert_eq!(server.text_replies().len(), 1);
}

#[tokio::test]
async fn mobile_autoreply_mode_switch_keeps_single_worker_and_channel() {
    let pc_id = "7100000000000008601";
    let mobile_id = "900008325";
    let mobile_uid_i32 = 900_008_325_i32;

    let server = FakeMobileChatServer::spawn().await;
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

    let ai_calls = Arc::new(AtomicUsize::new(0));
    let ai_calls_srv = Arc::clone(&ai_calls);
    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move || {
            let calls = Arc::clone(&ai_calls_srv);
            async move {
                let idx = calls.fetch_add(1, Ordering::SeqCst) + 1;
                Json(json!({
                    "model": "m1",
                    "choices": [{
                        "message": {
                            "content": format!("Phản hồi #{idx}: gói cơ bản giá 199.000đ/tháng.")
                        }
                    }]
                }))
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

    let cat_id = setup_ai_and_kb(&app, &cookie, fake_ai.addr).await;
    let (c_ar, _, b_ar) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "cooldown_s": 0,
            "danh_ba": { "bat": false },
            "nguoi_la": { "bat": false },
            "nguoi_cu_the": [
                {
                    "id": pc_id,
                    "label": "Nguyễn Thử",
                    "bat": true,
                    "ai_source_id": "s1",
                    "che_do": "tu_gui",
                    "data_scope": [cat_id]
                }
            ],
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_ar, 200, "{b_ar}");

    let ts1 = (crate::auth::now() * 1000.0_f64) as i64;
    server.push_json(
        113,
        41,
        2,
        mobile_uid_i32,
        json!({
            "id": 888_301_i64,
            "cliMsgId": 1_700_000_301_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": ts1,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Gói cơ bản giá bao nhiêu?",
            "dName": "Nguyễn Thử"
        }),
    );
    server
        .wait_recorded(|frames| count_text_replies(frames) == 1)
        .await;
    wait_logs(&app, &cookie, |entries| entries.len() == 1).await;
    assert_eq!(ai_calls.load(Ordering::SeqCst), 1);

    // Switch Mobile -> PC -> Mobile
    let (c_pc, _, b_pc) = send(
        &app,
        "POST",
        "/api/account/100/mode",
        &cookie,
        r#"{"mode":"pc"}"#,
    )
    .await;
    assert_eq!(c_pc, 200, "{b_pc}");

    let (c_mob, _, b_mob) = send(
        &app,
        "POST",
        "/api/account/100/mode",
        &cookie,
        r#"{"mode":"mobile","risk_ack":true}"#,
    )
    .await;
    assert_eq!(c_mob, 200, "{b_mob}");
    server.wait_connected_count(2).await;

    let ts2 = (crate::auth::now() * 1000.0_f64) as i64;
    server.push_json(
        113,
        41,
        2,
        mobile_uid_i32,
        json!({
            "id": 888_302_i64,
            "cliMsgId": 1_700_000_302_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": ts2,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Hỗ trợ 24/7 gói cơ bản gồm gì?",
            "dName": "Nguyễn Thử"
        }),
    );

    server
        .wait_recorded(|frames| count_text_replies(frames) == 2)
        .await;
    wait_logs(&app, &cookie, |entries| entries.len() == 2).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(ai_calls.load(Ordering::SeqCst), 2);
    assert_eq!(server.text_replies().len(), 2);
}

#[tokio::test]
async fn mobile_parity_multipart_kb_upload_and_ingress_reattach() {
    let pc_id = "7100000000000008601";
    let mobile_id = "900008325";
    let mobile_uid_i32 = 900_008_325_i32;

    let server = FakeMobileChatServer::spawn().await;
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

    let ai_calls = Arc::new(AtomicUsize::new(0));
    let ai_calls_srv = Arc::clone(&ai_calls);
    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move || {
            let calls = Arc::clone(&ai_calls_srv);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "model": "m1",
                    "choices": [{
                        "message": {
                            "content": "Gói cơ bản giá 199.000đ/tháng ạ."
                        }
                    }]
                }))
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

    let (c_src, _, b_src) = send(
        &app,
        "PUT",
        "/api/ai/sources/s1",
        &cookie,
        json!({
            "type": "openai",
            "name": "Local",
            "base_url": format!("http://{}", fake_ai.addr),
            "api_key": "sk-rest-secret-4321",
            "model": "m1",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_src, 200, "{b_src}");

    let (c_cat, _, b_cat) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "Gói cước",
            "cong_khai": true,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_cat, 200, "{b_cat}");
    let cat_id = b_cat["category"]["id"].as_str().unwrap().to_owned();

    let (ctype, body) = multipart_doc(
        "goi-cuoc.txt",
        "Gói cơ bản giá 199.000đ mỗi tháng, hỗ trợ 24/7.".as_bytes(),
        &[("confirm", "mat-khau-gia-de-thu"), ("account", "100")],
    );
    let (c_up, _, b_up) = send_raw(
        &app,
        "POST",
        &format!("/api/ai/kb/categories/{cat_id}/docs"),
        &cookie,
        &ctype,
        body,
    )
    .await;
    assert_eq!(c_up, 200, "{b_up}");
    assert_eq!(b_up["ok"], true, "{b_up}");

    let (c_eng, _, b_eng) = send(&app, "GET", "/api/engine/status", &cookie, "").await;
    assert_eq!(c_eng, 200, "{b_eng}");
    assert_eq!(b_eng["ready"], true, "{b_eng}");

    let (c_ar, _, b_ar) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "cooldown_s": 0,
            "danh_ba": { "bat": false },
            "nguoi_la": { "bat": false },
            "nguoi_cu_the": [
                {
                    "id": pc_id,
                    "label": "Nguyễn Thử",
                    "bat": true,
                    "ai_source_id": "s1",
                    "che_do": "tu_gui",
                    "data_scope": [cat_id]
                }
            ],
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_ar, 200, "{b_ar}");

    assert_eq!(
        send(
            &app,
            "POST",
            "/api/account/100/mode",
            &cookie,
            r#"{"mode":"pc"}"#
        )
        .await
        .0,
        200
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/account/100/mode",
            &cookie,
            r#"{"mode":"mobile","risk_ack":true}"#
        )
        .await
        .0,
        200
    );
    server.wait_connected_count(2).await;

    let ts = (crate::auth::now() * 1000.0_f64) as i64;
    server.push_json(
        113,
        41,
        2,
        mobile_uid_i32,
        json!({
            "id": 888_401_i64,
            "cliMsgId": 1_700_000_401_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": ts,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Gói cơ bản giá bao nhiêu?",
            "dName": "Nguyễn Thử"
        }),
    );

    server
        .wait_recorded(|frames| count_text_replies(frames) == 1)
        .await;
    wait_logs(&app, &cookie, |entries| {
        entries
            .iter()
            .any(|e| e["outcome"] == "da_gui" && e["thread_id"] == pc_id)
    })
    .await;
    assert_eq!(ai_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn pc_logout_in_mobile_mode_preserves_mobile_autoreply_worker() {
    let pc_id = "7100000000000008601";
    let mobile_id = "900008325";
    let mobile_uid_i32 = 900_008_325_i32;

    let server = FakeMobileChatServer::spawn().await;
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

    let ai_calls = Arc::new(AtomicUsize::new(0));
    let ai_calls_srv = Arc::clone(&ai_calls);
    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move || {
            let calls = Arc::clone(&ai_calls_srv);
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Json(json!({
                    "model": "m1",
                    "choices": [{
                        "message": {
                            "content": "Chào anh Việt, gói cơ bản giá 199.000đ/tháng ạ."
                        }
                    }]
                }))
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

    let (app, app_state) = router_and_app_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(fake_http.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    let cat_id = setup_ai_and_kb(&app, &cookie, fake_ai.addr).await;
    let (c_ar, _, b_ar) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "cooldown_s": 0,
            "danh_ba": { "bat": false },
            "nguoi_la": { "bat": false },
            "nguoi_cu_the": [
                {
                    "id": pc_id,
                    "label": "Nguyễn Thử",
                    "bat": true,
                    "ai_source_id": "s1",
                    "che_do": "tu_gui",
                    "data_scope": [cat_id]
                }
            ],
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_ar, 200, "{b_ar}");

    let (c_logout, _, b_logout) = send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    assert_eq!(c_logout, 200, "{b_logout}");
    assert!(app_state.zalo.mobile.has_chat_autoreply());

    let ts_ms = (crate::auth::now() * 1000.0_f64) as i64;
    server.push_json(
        113,
        41,
        2,
        mobile_uid_i32,
        json!({
            "id": 888_501_i64,
            "cliMsgId": 1_700_000_501_000_i64,
            "fromU": 900_008_325_i64,
            "to": 100_i64,
            "ts": ts_ms,
            "msgType": "webchat",
            "mcrypt": 0_i64,
            "msg": "Gói cơ bản giá bao nhiêu?",
            "dName": "Nguyễn Thử"
        }),
    );

    server
        .wait_recorded(|frames| count_text_replies(frames) == 1)
        .await;
    wait_logs(&app, &cookie, |entries| {
        entries
            .iter()
            .any(|e| e["outcome"] == "da_gui" && e["thread_id"] == pc_id)
    })
    .await;
    assert_eq!(ai_calls.load(Ordering::SeqCst), 1);
}
