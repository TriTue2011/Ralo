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
    router, router_with_endpoints,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        call::*,
        constants::*,
        crypto::{SocketCrypto, pack_chat_element_frame, unpack_chat_element_frame},
        session::{MobileSession, MobileSessionStore, MobileStateFile, SocketServerEntry},
        x25519::x25519_public_key,
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
    zalo::{crypto as zalo_crypto, http::ZaloEndpoints},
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

#[allow(dead_code)]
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
                let size_u32 = socket.read_u32_le().await.ok()?;
                let size = size_u32 as usize;
                if size < 4 {
                    return None;
                }
                let mut bytes = vec![0_u8; size];
                bytes[..4].copy_from_slice(&size_u32.to_le_bytes());
                socket.read_exact(&mut bytes[4..]).await.ok()?;
                Some(bytes)
            })
            .await
            else {
                return;
            };
            let (auth_plain, _, _) =
                SocketCrypto::open_authen_frame(&bytes, SERVER_PRIV_KEY, |_| Some(KEY_SET_RAW))
                    .unwrap();
            let auth = unpack_chat_element_frame(&auth_plain, SOCKET_KEY_DATA).unwrap();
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
                                assert_eq!(
                                    ec, frame.cmd,
                                    "queued reply expected cmd {ec}, got {}",
                                    frame.cmd
                                );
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

    fn enqueue_reply(&self, cmd: i16, val: Value) {
        self.replies.lock().unwrap().push_back((Some(cmd), val));
    }

    fn push_json(&self, cmd: i16, sub_cmd: i8, msg_type: i8, src_id: i32, payload: Value) {
        self.push_raw(
            cmd,
            sub_cmd,
            msg_type,
            src_id,
            payload.to_string().into_bytes(),
        );
    }

    fn push_raw(&self, cmd: i16, sub_cmd: i8, msg_type: i8, src_id: i32, body: Vec<u8>) {
        let _ = self.push_tx.send(PushFrame {
            cmd,
            sub_cmd,
            msg_type,
            src_id,
            seq_id: 9001,
            ret_code: 0,
            body,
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

#[derive(Clone, Default)]
struct PcCounterState {
    hits: Arc<AtomicUsize>,
    paths: Arc<Mutex<Vec<String>>>,
}

async fn spawn_pc_counter_zalo() -> (FakeZalo, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let state = PcCounterState::default();
    let hits = Arc::clone(&state.hits);
    let paths = Arc::clone(&state.paths);
    let router = Router::new()
        .route(
            "/api/voicecall/{*path}",
            get(|State(st): State<PcCounterState>, req: HttpRequest| async move {
                let path = req.uri().path().to_owned();
                st.hits.fetch_add(1, Ordering::SeqCst);
                st.paths.lock().unwrap().push(path.clone());
                let reply = if path.ends_with("/requestcall") {
                    json!({
                        "sessId": "sess_pc_counter_30_bytes_padding_1",
                        "fromId": 100_u32,
                        "toId": 202_u32,
                        "servers": [{"rtpaddr": "1.2.3.4:4400", "rtcpaddr": "1.2.3.4:4401"}]
                    })
                } else {
                    json!({"ok": true})
                };
                let enc = zalo_crypto::session_encrypt(
                    CALL_KEY,
                    &json!({"error_code": 0, "data": reply}),
                )
                .unwrap();
                Json(json!({"error_code": 0, "data": enc}))
            }),
        )
        .fallback(|State(st): State<PcCounterState>, req: HttpRequest| async move {
            st.hits.fetch_add(1, Ordering::SeqCst);
            st.paths.lock().unwrap().push(req.uri().path().to_owned());
            let enc = zalo_crypto::session_encrypt(
                CALL_KEY,
                &json!({"error_code": 0, "data": {}}),
            )
            .unwrap();
            Json(json!({"error_code": 0, "data": enc}))
        })
        .with_state(state);
    let fake = FakeZalo::spawn(router).await;
    (fake, hits, paths)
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
            updated_at_ms: 1_700_000_000_000,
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

fn read_u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap())
}

fn parse_401_params_json(body: &[u8]) -> Value {
    let codec_len = read_u16_le(body, 10) as usize;
    let source_off = 12 + codec_len;
    assert_eq!(read_i32_le(body, source_off), 1);
    let params_len = read_u16_le(body, source_off + 4) as usize;
    serde_json::from_slice(&body[source_off + 6..source_off + 6 + params_len]).unwrap()
}

fn read_str16(bytes: &[u8], off: &mut usize) -> String {
    let len = read_u16_le(bytes, *off) as usize;
    *off += 2;
    let s = std::str::from_utf8(&bytes[*off..*off + len])
        .unwrap()
        .to_owned();
    *off += len;
    s
}

fn parse_402_answer_codec_and_extend(body: &[u8]) -> (String, Value) {
    let mut off = 9_usize;
    let _session_id = read_str16(body, &mut off);
    let _rtp_addr = read_str16(body, &mut off);
    let _rtp_server = read_str16(body, &mut off);
    let codec = read_str16(body, &mut off);
    let params_raw = read_str16(body, &mut off);
    let extend: Value = if params_raw.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&params_raw).unwrap()
    };
    (codec, extend)
}

fn parse_407_ring_json(body: &[u8]) -> Value {
    let mut off = 16_usize;
    let payload = read_str16(body, &mut off);
    serde_json::from_str(&payload).unwrap()
}

async fn read_calltrace_text(app: &Router, cookie: &str, call_id: u32) -> String {
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/api/calltrace/{call_id}"))
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn mobile_outgoing_1to1_voice_and_video_call_end_and_isolation() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    // 1. Outgoing voice call -> cancel before answer (405/0 + 406/3)
    server.enqueue_reply(
        CMD_CALL_REQUEST,
        json!({
            "error_code": 0,
            "data": {
                "status": 3,
                "sessId": "sess_mobile_out_voice_30_bytes_ok",
                "rtpIP": "1.2.3.4:4400",
                "rtcpIP": "1.2.3.4:4401"
            }
        }),
    );
    let (code, _, req_voice) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        r#"{"callee_id":"202","type":"user","srtp":"off"}"#,
    )
    .await;
    assert_eq!(code, 200, "{req_voice}");
    assert_eq!(req_voice["ok"], true);
    assert_eq!(req_voice["request_sent"], true);
    let voice_cid = req_voice["call_id"].as_u64().unwrap() as u32;

    server
        .wait_recorded(|frames| {
            frames
                .iter()
                .any(|f| f.cmd == CMD_ZRTP_REQUEST && f.sub_cmd == SUBCMD_ZRTP_VOICE)
        })
        .await;
    let snap1 = server.snapshot();
    let f425 = snap1.iter().find(|f| f.cmd == CMD_PRESELECT).unwrap();
    assert_eq!(f425.sub_cmd, SUBCMD_PRESELECT);
    assert_eq!(f425.need_ack, 1);
    assert_eq!(f425.body.len(), 8);
    assert_eq!(read_i32_le(&f425.body, 0), 202);
    assert_eq!(read_i32_le(&f425.body, 4), voice_cid as i32);

    let f401 = snap1.iter().find(|f| f.cmd == CMD_CALL_REQUEST).unwrap();
    assert_eq!(f401.sub_cmd, SUBCMD_CALL_REQUEST);
    assert_eq!(f401.msg_type, 1);
    assert_eq!(f401.body[0], 1);
    assert_eq!(f401.body[1], 4);
    assert_eq!(read_i32_le(&f401.body, 2), 202);
    assert_eq!(read_i32_le(&f401.body, 6), voice_cid as i32);
    let params_voice = parse_401_params_json(&f401.body);
    assert_eq!(params_voice["callType"], 0);

    let (code, _, calls_snap) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(calls_snap["active"]["call_id"], voice_cid.to_string());
    assert_eq!(calls_snap["active"]["status"], "sent");
    assert_eq!(calls_snap["active"]["direction"], "out");

    let (code, _, ended_voice) = send(&app, "POST", "/api/call/end", &cookie, "{}").await;
    assert_eq!(code, 200, "{ended_voice}");
    assert_eq!(ended_voice["ended_call_id"], voice_cid);
    assert_eq!(ended_voice["zalo_endcall_ok"], true);

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| f.cmd == CMD_CANCEL)
                && frames.iter().any(|f| f.cmd == CMD_FINISH_LOG)
        })
        .await;
    let snap_after_cancel = server.snapshot();
    let f405 = snap_after_cancel
        .iter()
        .find(|f| f.cmd == CMD_CANCEL)
        .unwrap();
    assert_eq!(f405.sub_cmd, SUBCMD_CANCEL);
    assert_eq!(read_i32_le(&f405.body, 0), 202);
    assert_eq!(read_i32_le(&f405.body, 4), voice_cid as i32);
    assert_eq!(read_i32_le(&f405.body, 12), 2);

    // 2. Outgoing video call -> peer 403 answer -> 408/0 answerack -> end (409/0 + 406/3)
    server.enqueue_reply(
        CMD_CALL_REQUEST,
        json!({
            "error_code": 0,
            "data": {
                "status": 3,
                "sessId": "sess_mobile_out_video_30_bytes_ok",
                "rtpIP": "1.2.3.4:4402",
                "rtcpIP": "1.2.3.4:4403"
            }
        }),
    );
    let (code, _, req_video) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        r#"{"callee_id":"202","type":"video","srtp":"off"}"#,
    )
    .await;
    assert_eq!(code, 200, "{req_video}");
    assert_eq!(req_video["ok"], true);
    assert_eq!(req_video["request_sent"], true);
    let video_cid = req_video["call_id"].as_u64().unwrap() as u32;

    server
        .wait_recorded(|frames| {
            frames
                .iter()
                .any(|f| f.cmd == CMD_ZRTP_REQUEST && f.sub_cmd == SUBCMD_ZRTP_VIDEO)
        })
        .await;
    let snap2 = server.snapshot();
    let f401_video = snap2
        .iter()
        .filter(|f| f.cmd == CMD_CALL_REQUEST)
        .next_back()
        .unwrap();
    assert_eq!(f401_video.body[0], 3);
    let params_video = parse_401_params_json(&f401_video.body);
    assert_eq!(params_video["callType"], 1);

    server.push_json(
        CMD_PEER_ANSWER,
        0,
        3,
        202,
        json!({
            "id": video_cid,
            "partnerId": 202,
            "status": 0
        }),
    );
    server
        .wait_recorded(|frames| frames.iter().any(|f| f.cmd == CMD_ANSWER_ACK))
        .await;
    let f408 = server
        .snapshot()
        .into_iter()
        .find(|f| f.cmd == CMD_ANSWER_ACK)
        .unwrap();
    assert_eq!(f408.sub_cmd, SUBCMD_ANSWER_ACK);
    assert_eq!(read_i32_le(&f408.body, 0), 202);
    assert_eq!(read_i32_le(&f408.body, 4), video_cid as i32);

    let (code, _, calls_answered) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(calls_answered["active"]["call_id"], video_cid.to_string());
    assert_eq!(calls_answered["active"]["status"], "answered");
    assert_eq!(calls_answered["active"]["type"], "video");

    let (code, _, ended_video) = send(
        &app,
        "POST",
        "/api/call/end",
        &cookie,
        json!({"call_id": video_cid}).to_string(),
    )
    .await;
    assert_eq!(code, 200, "{ended_video}");
    assert_eq!(ended_video["ended_call_id"], video_cid);
    assert_eq!(ended_video["zalo_endcall_ok"], true);

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| f.cmd == CMD_END)
                && frames
                    .iter()
                    .filter(|f| f.cmd == CMD_FINISH_LOG && f.sub_cmd == SUBCMD_FINISH_LOG_V3)
                    .count()
                    >= 2
        })
        .await;
    let f409 = server
        .snapshot()
        .into_iter()
        .find(|f| f.cmd == CMD_END)
        .unwrap();
    assert_eq!(f409.sub_cmd, SUBCMD_END);
    assert_eq!(read_i32_le(&f409.body, 0), 202);
    assert_eq!(read_i32_le(&f409.body, 5), video_cid as i32);

    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn mobile_incoming_call_push_emits_sse_webhook_and_answers_without_401() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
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
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    let (wh_code, _, wh_resp) = send(
        &app,
        "POST",
        "/api/webhooks",
        &cookie,
        json!({"call_webhook_url": format!("http://{}/hook", webhook_srv.addr)}).to_string(),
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
    let retry_chunk = tokio::time::timeout(Duration::from_secs(3), sse_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&retry_chunk).contains("retry: 2000"));

    // Push incoming call 402 with signal timestamp 5s in the past so min_ring is satisfied immediately.
    let signal_ts_ms = ((crate::auth::now() - 5.0) * 1000.0) as i64;
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": 7771,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Caller 202",
            "callType": 3,
            "sessId": "sess_mobile_7771_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "codec": r##"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":113}]"##,
            "extendData": r##"{"callType":0,"srtpMode":0}"##,
            "needACK": 1,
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
    assert_eq!(f415.sub_cmd, SUBCMD_INCOMING_ACK);
    assert_eq!(read_i32_le(&f415.body, 0), 202);
    assert_eq!(read_i32_le(&f415.body, 4), 7771);
    assert_eq!(read_i32_le(&f415.body, 8), 1);

    let f423 = snap.iter().find(|f| f.cmd == CMD_COMMAND_ACK).unwrap();
    assert_eq!(f423.sub_cmd, SUBCMD_COMMAND_ACK);
    assert_eq!(read_i32_le(&f423.body, 0), 202);
    assert_eq!(read_i32_le(&f423.body, 4), 7771);
    assert_eq!(read_i32_le(&f423.body, 8), 402);

    let f407 = snap.iter().find(|f| f.cmd == CMD_RINGING).unwrap();
    assert_eq!(f407.sub_cmd, SUBCMD_RINGING);
    assert_eq!(read_i32_le(&f407.body, 0), 202);
    assert_eq!(read_i32_le(&f407.body, 4), 7771);

    let (code, _, calls) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(code, 200);
    assert_eq!(calls["active"]["call_id"], "7771");
    assert_eq!(calls["active"]["status"], "incoming");
    assert_eq!(calls["active"]["peer"], "Caller 202");
    assert_eq!(calls["active"]["direction"], "in");
    assert_eq!(calls["active"]["thread_id"], "202");

    // Verify SSE event: call arrived
    let sse_data: Value = tokio::time::timeout(Duration::from_secs(3), async {
        let mut buf = String::new();
        loop {
            let chunk = sse_stream.next().await.unwrap().unwrap();
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(pos) = buf.find("\n\n") {
                let block = buf[..pos].to_owned();
                buf.drain(..pos + 2);
                let is_call = block.lines().any(|l| l.trim() == "event: call");
                if is_call {
                    if let Some(data_line) = block.lines().find_map(|l| l.strip_prefix("data: ")) {
                        return serde_json::from_str::<Value>(data_line).unwrap();
                    }
                }
            }
        }
    })
    .await
    .expect("timed out waiting for SSE call event");
    assert_eq!(sse_data["type"], "call");

    // Verify webhook call.incoming delivered
    until(|| {
        webhook_hits
            .lock()
            .unwrap()
            .iter()
            .any(|v| v["type"] == "call.incoming" && v["call_id"] == "7771")
    })
    .await;

    // Answer incoming call -> must send 402/3 (status == 0) and NEVER send cmd == 401
    let (ans_code, _, ans_body) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        r#"{"call_id": 7771}"#,
    )
    .await;
    assert_eq!(ans_code, 200, "{ans_body}");
    assert_eq!(ans_body["ok"], true);
    assert_eq!(ans_body["status"], "answered");

    server
        .wait_recorded(|frames| {
            frames
                .iter()
                .any(|f| f.cmd == CMD_INCOMING_OR_ANSWER && f.sub_cmd == SUBCMD_ANSWER)
        })
        .await;
    let after_ans = server.snapshot();
    let f402_ans = after_ans
        .iter()
        .find(|f| f.cmd == CMD_INCOMING_OR_ANSWER && f.sub_cmd == SUBCMD_ANSWER)
        .unwrap();
    assert_eq!(read_i32_le(&f402_ans.body, 0), 202);
    assert_eq!(f402_ans.body[4], 0);
    assert_eq!(read_i32_le(&f402_ans.body, 5), 7771);
    assert!(!after_ans.iter().any(|f| f.cmd == CMD_CALL_REQUEST));
    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn mobile_incoming_reject_and_remote_cancel_push() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    // 1. Incoming 7772 -> POST /api/call/reject -> 402/3 (status == 3) + 406/3 (status == 158)
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": 7772,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Caller 7772",
            "callType": 3,
            "sessId": "sess_mobile_7772_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "extendData": r##"{"callType":0,"srtpMode":0}"##
        }),
    );
    wait_active_call_id(&app, &cookie, "7772").await;

    let (rej_code, _, rej_body) = send(
        &app,
        "POST",
        "/api/call/reject",
        &cookie,
        r#"{"call_id": 7772}"#,
    )
    .await;
    assert_eq!(rej_code, 200, "{rej_body}");
    assert_eq!(rej_body["ok"], true);
    assert_eq!(rej_body["ended_call_id"], 7772);
    assert_eq!(rej_body["zalo_ok"], true);

    server
        .wait_recorded(|frames| {
            frames
                .iter()
                .any(|f| f.cmd == CMD_INCOMING_OR_ANSWER && f.sub_cmd == SUBCMD_ANSWER)
                && frames
                    .iter()
                    .any(|f| f.cmd == CMD_FINISH_LOG && f.sub_cmd == SUBCMD_FINISH_LOG_V3)
        })
        .await;
    let snap = server.snapshot();
    let f402_rej = snap
        .iter()
        .find(|f| f.cmd == CMD_INCOMING_OR_ANSWER && f.sub_cmd == SUBCMD_ANSWER)
        .unwrap();
    assert_eq!(read_i32_le(&f402_rej.body, 0), 202);
    assert_eq!(f402_rej.body[4], 3);
    assert_eq!(read_i32_le(&f402_rej.body, 5), 7772);

    let f406_rej = snap
        .iter()
        .find(|f| f.cmd == CMD_FINISH_LOG && f.sub_cmd == SUBCMD_FINISH_LOG_V3)
        .unwrap();
    assert_eq!(read_i32_le(&f406_rej.body, 0), 202);
    assert_eq!(read_i32_le(&f406_rej.body, 4), 158);
    assert_eq!(read_i32_le(&f406_rej.body, 12), 7772);

    // 2. Incoming 7773 -> remote 405 cancel push -> active becomes null and 7773 ended
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": 7773,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Caller 7773",
            "callType": 3,
            "sessId": "sess_mobile_7773_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "extendData": r##"{"callType":0,"srtpMode":0}"##
        }),
    );
    wait_active_call_id(&app, &cookie, "7773").await;

    let mut cancel_bin = Vec::with_capacity(16);
    cancel_bin.extend_from_slice(&202_i32.to_le_bytes());
    cancel_bin.extend_from_slice(&7773_i32.to_le_bytes());
    cancel_bin.extend_from_slice(&1_i32.to_le_bytes());
    cancel_bin.extend_from_slice(&2_i32.to_le_bytes());
    server.push_raw(CMD_CANCEL, 0, 2, 202, cancel_bin);

    let final_calls = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (_, _, body) = send(&app, "GET", "/api/calls", &cookie, "").await;
            let ended_7773 = body["calls"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|c| c["call_id"] == "7773" && c["status"] == "ended"));
            if body["active"].is_null() && ended_7773 {
                break body;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for 7773 to end after 405 cancel push");
    assert!(final_calls["active"].is_null());
    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}

async fn wait_active_call_id(app: &Router, cookie: &str, expected_id: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (code, _, body) = send(app, "GET", "/api/calls", cookie, "").await;
            if code == 200 && body["active"]["call_id"] == expected_id {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for active call_id");
}

#[tokio::test]
async fn mobile_svc_midcall_and_group_call_actions_and_group_push() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    // Establish an answered 1-1 call first
    server.enqueue_reply(
        CMD_CALL_REQUEST,
        json!({
            "error_code": 0,
            "data": {
                "status": 3,
                "sessId": "sess_mobile_svc_30_bytes_padding_1",
                "rtpIP": "1.2.3.4:4400",
                "rtcpIP": "1.2.3.4:4401"
            }
        }),
    );
    let (code, _, req) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        r#"{"callee_id":"202","type":"user","srtp":"off"}"#,
    )
    .await;
    assert_eq!(code, 200, "{req}");
    let cid = req["call_id"].as_u64().unwrap() as u32;
    server.push_json(
        CMD_PEER_ANSWER,
        0,
        3,
        202,
        json!({"id": cid, "partnerId": 202, "status": 0}),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (_, _, body) = send(&app, "GET", "/api/calls", &cookie, "").await;
            if body["active"]["status"] == "answered" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // Mid-call 1-1 actions
    let (c, _, r) = send(&app, "POST", "/api/svc/hold_voice_call", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(&app, "POST", "/api/svc/unhold_voice_call", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/request_audio_to_video_call",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/request_audio_to_video_call",
        &cookie,
        r#"{"accept": true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_call_media_state",
        &cookie,
        r#"{"is_on_cam": 1, "is_on_mic": 0}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    let (c, _, ctrl) = send(&app, "POST", "/api/svc/create_controller", &cookie, "{}").await;
    assert_eq!(c, 200, "{ctrl}");
    assert_eq!(ctrl["data"]["ready"], true);
    assert_eq!(ctrl["data"]["engine"], "ralo_call_service");
    let (c, _, rtc) = send(&app, "POST", "/api/svc/create_rtc_session", &cookie, "{}").await;
    assert_eq!(c, 200, "{rtc}");
    assert_eq!(rtc["data"]["call_id"], cid);

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| f.cmd == CMD_HOLD)
                && frames.iter().any(|f| f.cmd == CMD_UNHOLD)
                && frames.iter().any(|f| f.cmd == CMD_SWITCH_VIDEO)
                && frames.iter().filter(|f| f.cmd == CMD_CAMERA_STATE).count() >= 2
                && frames.iter().any(|f| f.cmd == CMD_MUTE)
        })
        .await;

    let mid_snap = server.snapshot();
    assert!(mid_snap.iter().any(|f| f.cmd == CMD_HOLD && f.sub_cmd == SUBCMD_HOLD));
    assert!(mid_snap.iter().any(|f| f.cmd == CMD_UNHOLD && f.sub_cmd == SUBCMD_UNHOLD));
    assert!(mid_snap.iter().any(|f| f.cmd == CMD_SWITCH_VIDEO && f.sub_cmd == SUBCMD_SWITCH_VIDEO));
    assert!(mid_snap.iter().any(|f| f.cmd == CMD_CAMERA_STATE && f.sub_cmd == SUBCMD_CAMERA_STATE));
    assert!(mid_snap.iter().any(|f| f.cmd == CMD_MUTE && f.sub_cmd == SUBCMD_MUTE));

    let (c, _, _) = send(&app, "POST", "/api/call/end", &cookie, "{}").await;
    assert_eq!(c, 200);

    // 12 Group call actions via /api/svc/*
    let gid = "3030";
    let g_cid: u32 = 9001;

    server.enqueue_reply(CMD_GROUP_REQUEST, json!({"error_code": 0, "data": {"callId": g_cid}}));
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/request_group_call",
        &cookie,
        json!({"group_id": gid, "call_id": g_cid, "member_ids": ["202", "203"]}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    server.enqueue_reply(CMD_GROUP_INIT, json!({"error_code": 0, "data": {"ok": true}}));
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_request_group_call",
        &cookie,
        json!({
            "group_id": gid,
            "call_id": g_cid,
            "member_ids": ["202", "203"],
            "session": "gsess",
            "rtp_address": "1.2.3.4:4500",
            "rtcp_address": "1.2.3.4:4501"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    for (action, payload) in [
        ("ring_ring_group_call", json!({"group_id": gid, "call_id": g_cid})),
        ("cancel_group_call", json!({"group_id": gid, "call_id": g_cid})),
        ("answer_group_call", json!({"group_id": gid, "call_id": g_cid})),
        ("end_group_call", json!({"group_id": gid, "call_id": g_cid})),
        (
            "add_user_group_call",
            json!({
                "group_id": gid,
                "call_id": g_cid,
                "member_ids": ["204"],
                "session": "add_sess",
                "extend_data": r#"{"k":"v"}"#,
                "host_call": 202
            }),
        ),
    ] {
        let (c, _, r) = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            payload.to_string(),
        )
        .await;
        assert_eq!(c, 200, "{action}: {r}");
    }

    server.enqueue_reply(CMD_GROUP_JOIN, json!({"error_code": 0, "data": {"ok": true}}));
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/join_group_call",
        &cookie,
        json!({"group_id": gid, "call_id": g_cid}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/finish_group_call",
        &cookie,
        json!({"group_id": gid, "call_id": g_cid, "member_ids": ["202"]}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    server.enqueue_reply(CMD_GROUP_PING, json!({"error_code": 0, "data": {"state": 2}}));
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/ping_group_call",
        &cookie,
        json!({"group_id": gid, "call_id": g_cid}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c_missing_cid, _, b_missing_cid) = send(
        &app,
        "POST",
        "/api/svc/get_group_call_state",
        &cookie,
        json!({"group_id": gid}).to_string(),
    )
    .await;
    assert_eq!(c_missing_cid, 400, "{b_missing_cid}");
    assert_eq!(b_missing_cid["error"], "thieu call_id");

    server.enqueue_reply(CMD_GROUP_PING, json!({"error_code": 0, "data": {"state": 1}}));
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_group_call_state",
        &cookie,
        json!({"group_id": gid, "call_id": g_cid}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/broadcast_group_call_state",
        &cookie,
        json!({
            "group_id": gid,
            "call_id": g_cid,
            "is_on_cam": 1,
            "is_on_mic": 1,
            "is_share_screen": 0
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/broadcast_group_call_state",
        &cookie,
        json!({
            "group_id": gid,
            "call_id": g_cid
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{r}");

    server
        .wait_recorded(|frames| {
            frames
                .iter()
                .filter(|f| f.cmd == CMD_GROUP_BROADCAST)
                .count()
                >= 2
        })
        .await;
    let grp_snap = server.snapshot();
    for expected_cmd in [
        CMD_GROUP_REQUEST,
        CMD_GROUP_INIT,
        CMD_GROUP_RING,
        CMD_GROUP_CANCEL,
        CMD_GROUP_ANSWER,
        CMD_GROUP_END,
        CMD_GROUP_ADD_USER,
        CMD_GROUP_JOIN,
        CMD_GROUP_FINISH,
        CMD_GROUP_PING,
        CMD_GROUP_BROADCAST,
    ] {
        assert!(
            grp_snap.iter().any(|f| f.cmd == expected_cmd && f.sub_cmd == 0),
            "missing cmd {expected_cmd}/0 in recorded frames"
        );
    }
    let ping_frames: Vec<&RecordedFrame> =
        grp_snap.iter().filter(|f| f.cmd == CMD_GROUP_PING).collect();
    assert_eq!(ping_frames.len(), 2);
    assert_eq!(ping_frames[0].body[12], 2);
    assert_eq!(ping_frames[1].body[12], 0xFF);

    let f456 = grp_snap
        .iter()
        .find(|f| f.cmd == CMD_GROUP_ADD_USER)
        .unwrap();
    assert_eq!(read_i32_le(&f456.body, 0), 100);
    let add_sess_len = read_u16_le(&f456.body, 4) as usize;
    assert_eq!(&f456.body[6..6 + add_sess_len], b"add_sess");
    let add_off = 6 + add_sess_len;
    assert_eq!(read_i32_le(&f456.body, add_off), g_cid as i32);
    assert_eq!(read_i32_le(&f456.body, add_off + 4), 202);
    let add_ext_len = read_u16_le(&f456.body, add_off + 9) as usize;
    assert_eq!(
        &f456.body[add_off + 11..add_off + 11 + add_ext_len],
        br#"{"k":"v"}"#
    );

    let f459 = grp_snap
        .iter()
        .find(|f| f.cmd == CMD_GROUP_FINISH)
        .unwrap();
    assert_eq!(read_i32_le(&f459.body, 0), g_cid as i32);
    assert_eq!(read_i32_le(&f459.body, 4), 100);
    let f459_codec_len = read_u16_le(&f459.body, 8) as usize;
    assert_eq!(read_i32_le(&f459.body, 10 + f459_codec_len), 150);

    let bc_frames: Vec<&RecordedFrame> = grp_snap
        .iter()
        .filter(|f| f.cmd == CMD_GROUP_BROADCAST)
        .collect();
    assert_eq!(bc_frames.len(), 2);
    assert_eq!(bc_frames[0].body[13], 1);
    assert_eq!(bc_frames[0].body[14], 1);
    assert_eq!(bc_frames[1].body[13], 0);
    assert_eq!(bc_frames[1].body[14], 0);

    // Push cmd=465 group invite -> GET /api/calls shows type == "group", status == "incoming"
    server.push_json(
        CMD_GROUP_PUSH_INVITE,
        0,
        2,
        202,
        json!({
            "id": 9002,
            "groupId": 3030,
            "hostCall": 202,
            "groupName": "Team Call"
        }),
    );
    let grp_calls = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (_, _, body) = send(&app, "GET", "/api/calls", &cookie, "").await;
            if body["active"]["call_id"] == "9002" {
                break body;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for 465 group invite in /api/calls");
    assert_eq!(grp_calls["active"]["type"], "group");
    assert_eq!(grp_calls["active"]["status"], "incoming");
    assert_eq!(grp_calls["active"]["thread_id"], "3030");

    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn pc_mode_uses_zero_mobile_commands_and_capability_matrix_matches() {
    // Part A: PC mode hits PC FakeZalo and sends 0 mobile commands
    let mobile_srv_pc = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, pc_paths) = spawn_pc_counter_zalo().await;
    let root_pc = Fixture::new();
    write_private_atomic(
        &root_pc.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "zpw_enk": CALL_KEY,
            "uid": "100",
            "client": "pc",
            "device_id": "synthetic-device",
        }))
        .unwrap(),
    )
    .unwrap();
    MobileSessionStore::new(&root_pc.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(mobile_srv_pc.session_with_server(100)),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();

    let app_pc = router_with_endpoints(
        root_pc.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie_pc = login_ok(&app_pc).await;

    let (code, _, req_pc) = send(
        &app_pc,
        "POST",
        "/api/call/request",
        &cookie_pc,
        r#"{"callee_id":"202","srtp":"off"}"#,
    )
    .await;
    assert_eq!(code, 200, "{req_pc}");
    assert_eq!(req_pc["request_sent"], true);

    let (code, _, hold_pc) = send(
        &app_pc,
        "POST",
        "/api/svc/hold_voice_call",
        &cookie_pc,
        "{}",
    )
    .await;
    assert_eq!(code, 200, "{hold_pc}");
    assert!(pc_hits.load(Ordering::SeqCst) >= 3);
    {
        let paths = pc_paths.lock().unwrap();
        for expected_path in [
            "/api/voicecall/requestcall",
            "/api/voicecall/request",
            "/api/voicecall/holdreq",
        ] {
            assert!(
                paths.iter().any(|p| p == expected_path),
                "expected PC path {expected_path}, got {paths:?}"
            );
        }
    }
    assert_eq!(mobile_srv_pc.connected_count.load(Ordering::SeqCst), 0);
    assert!(mobile_srv_pc.snapshot().is_empty());

    // Part B: Mobile account capability matrix & 501 gates
    let mobile_srv = FakeMobileServer::spawn().await;
    let root_mob = Fixture::new();
    seed_mobile_account(&root_mob, mobile_srv.session_with_server(100));
    let app_mob = router(root_mob.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie_mob = login_ok(&app_mob).await;

    let (code, _, caps) = send(&app_mob, "GET", "/api/account/100/mode", &cookie_mob, "").await;
    assert_eq!(code, 200, "{caps}");
    assert_eq!(caps["mode"], "mobile");
    let list = caps["capabilities"].as_array().unwrap();

    let enabled_call_actions = [
        "call",
        "request_voice_call",
        "send_request_voice_call",
        "send_voice_call",
        "ring_ring_voice_call",
        "answer_voice_call",
        "answer_ack_voice_call",
        "cancel_voice_call",
        "end_voice_call",
        "log_end_voice_call",
        "hold_voice_call",
        "unhold_voice_call",
        "request_audio_to_video_call",
        "update_call_media_state",
        "create_controller",
        "create_rtc_session",
        "request_group_call",
        "send_request_group_call",
        "ring_ring_group_call",
        "cancel_group_call",
        "answer_group_call",
        "end_group_call",
        "add_user_group_call",
        "join_group_call",
        "finish_group_call",
        "ping_group_call",
        "get_group_call_state",
        "broadcast_group_call_state",
    ];
    for action in enabled_call_actions {
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == true),
            "expected {action} to have mobile == true"
        );
    }
    for not_applicable in [
        "notify_group_call",
        "request_share_screen_call",
        "share_screen_group_call",
    ] {
        assert!(list.iter().any(|v| {
            v["action"] == not_applicable
                && v["mobile"] == false
                && v["mobile_error"] == "khong_ap_dung_dien_thoai"
        }));
    }

    for path in [
        "/api/svc/notify_group_call",
        "/api/svc/request_share_screen_call",
        "/api/svc/share_screen_group_call",
    ] {
        let (c, _, b) = send(&app_mob, "POST", path, &cookie_mob, "{}").await;
        assert_eq!(c, 501, "{path}");
        assert_eq!(b["error"], "khong_ap_dung_dien_thoai", "{path}");
    }
}

#[tokio::test]
async fn mobile_18_digit_account_uid_uses_32bit_mobile_uid_on_wire() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();

    let root_uid = "710000000000001393";
    let accounts_json = serde_json::to_vec(&json!({
        "root_uid": root_uid,
        "modes": { "710000000000001393": "mobile" },
        "mobile_uids": { "710000000000001393": 100 },
    }))
    .unwrap();
    write_private_atomic(&root.0.join("accounts.json"), &accounts_json).unwrap();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(server.session_with_server(100)),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    server.enqueue_reply(
        CMD_CALL_REQUEST,
        json!({
            "error_code": 0,
            "data": {
                "status": 3,
                "sessId": "sess_18digit_30_bytes_padding_01",
                "rtpIP": "1.2.3.4:4400",
                "rtcpIP": "1.2.3.4:4401"
            }
        }),
    );
    let (code, _, body) = send(
        &app,
        "POST",
        "/api/call/request?account=710000000000001393",
        &cookie,
        r#"{"callee_id":"202","type":"user","srtp":"off"}"#,
    )
    .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["request_sent"], true);
    let cid = body["call_id"].as_u64().unwrap() as u32;

    server
        .wait_recorded(|frames| frames.iter().any(|f| f.cmd == CMD_ZRTP_REQUEST))
        .await;
    let snap = server.snapshot();
    let f425 = snap.iter().find(|f| f.cmd == CMD_PRESELECT).unwrap();
    assert_eq!(f425.src_id, 100);
    assert_eq!(read_i32_le(&f425.body, 0), 202);
    assert_eq!(read_i32_le(&f425.body, 4), cid as i32);

    let f401 = snap.iter().find(|f| f.cmd == CMD_CALL_REQUEST).unwrap();
    assert_eq!(f401.src_id, 100);
    assert_eq!(read_i32_le(&f401.body, 2), 202);
    assert_eq!(read_i32_le(&f401.body, 6), cid as i32);

    let f416 = snap.iter().find(|f| f.cmd == CMD_ZRTP_REQUEST).unwrap();
    assert_eq!(f416.src_id, 100);
    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}

fn setup_mobile_call_runtime(
    session: MobileSession,
    call_id: u32,
) -> (
    Fixture,
    Arc<crate::mobile::MobileRuntime>,
    Arc<crate::calls::service::CallService>,
) {
    let root = Fixture::new();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();
    let events = Arc::new(crate::events::EventHub::default());
    let runtime = Arc::new(crate::mobile::MobileRuntime::new(
        root.0.clone(),
        root.0.join("proxy.json"),
        Arc::clone(&events),
        None,
    ));
    runtime.set_auto_reconcile_enabled(false);
    let calls = crate::calls::service::CallService::new_mobile(
        Arc::new(MobileCallSignaling::new(
            Arc::clone(&runtime),
            "100".to_owned(),
        )),
        crate::webhooks::Webhooks::open(&root.0, &json!({})),
        events,
        None,
        &root.0,
        Arc::new(crate::calls::trace::CallTrace::new(&root.0)),
    );
    runtime.set_call_service(Arc::clone(&calls));
    calls.handle_batch(&json!({
        "controls": [{
            "content": {
                "act_type": "voip",
                "data": {
                    "act": "request",
                    "callId": call_id,
                    "callerId": "202",
                    "uidFrom": "202",
                    "Dname": format!("Caller {call_id}"),
                    "callType": 0,
                    "sessId": format!("sess_{call_id}_padding_30_bytes_ok"),
                    "rtpAddress": "1.2.3.4:4400",
                    "rtcpAddress": "1.2.3.4:4401",
                }
            }
        }]
    }));
    (root, runtime, calls)
}

#[tokio::test]
async fn mobile_missing_relay_answer_fails_and_runtime_pause_logout_shuts_down_calls() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    let signal_ts_ms = ((crate::auth::now() - 5.0) * 1000.0) as i64;
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": 7780,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Caller No Relay",
            "callType": 3,
            "extendData": r##"{"callType":0,"srtpMode":0}"##,
            "ts": signal_ts_ms,
        }),
    );
    wait_active_call_id(&app, &cookie, "7780").await;

    let (ans_code, _, ans_body) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        r#"{"call_id": 7780}"#,
    )
    .await;
    assert_eq!(ans_code, 200, "{ans_body}");
    assert_eq!(ans_body["ok"], false);
    assert_eq!(ans_body["error"], "thieu_relay_info");
    let snap = server.snapshot();
    assert!(!snap.iter().any(|f| f.cmd == CMD_CALL_REQUEST));
    assert!(!snap
        .iter()
        .any(|f| f.cmd == CMD_INCOMING_OR_ANSWER && f.sub_cmd == SUBCMD_ANSWER));
    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);

    let (_root_pause, rt_pause, calls_pause) =
        setup_mobile_call_runtime(server.session_with_server(100), 8801);
    assert_eq!(calls_pause.snapshot()["active"]["call_id"], "8801");
    rt_pause.pause().await;
    let snap_pause = calls_pause.snapshot();
    assert!(snap_pause["active"].is_null(), "{snap_pause}");
    assert!(snap_pause["calls"].as_array().is_some_and(|arr| {
        arr.iter()
            .any(|c| c["call_id"] == "8801" && c["status"] == "ended")
    }));

    let (_root_logout, rt_logout, calls_logout) =
        setup_mobile_call_runtime(server.session_with_server(100), 8802);
    assert_eq!(calls_logout.snapshot()["active"]["call_id"], "8802");
    rt_logout.logout().await.unwrap();
    let snap_logout = calls_logout.snapshot();
    assert!(snap_logout["active"].is_null(), "{snap_logout}");
    assert!(snap_logout["calls"].as_array().is_some_and(|arr| {
        arr.iter()
            .any(|c| c["call_id"] == "8802" && c["status"] == "ended")
    }));
    assert!(rt_logout.call_service().is_none());
}

#[tokio::test]
async fn mobile_answered_incoming_end_sends_409_406_and_outgoing_416_wire_body() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    let signal_ts_ms = ((crate::auth::now() - 5.0) * 1000.0) as i64;
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": 7790,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Caller 7790",
            "callType": 3,
            "sessId": "sess_mobile_7790_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "extendData": r##"{"callType":0,"srtpMode":0}"##,
            "ts": signal_ts_ms,
        }),
    );
    wait_active_call_id(&app, &cookie, "7790").await;

    let (ans_code, _, ans_body) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        r#"{"call_id": 7790}"#,
    )
    .await;
    assert_eq!(ans_code, 200, "{ans_body}");
    assert_eq!(ans_body["ok"], true);
    assert_eq!(ans_body["status"], "answered");

    let (end_code, _, end_body) = send(
        &app,
        "POST",
        "/api/call/end",
        &cookie,
        r#"{"call_id": 7790}"#,
    )
    .await;
    assert_eq!(end_code, 200, "{end_body}");
    assert_eq!(end_body["ended_call_id"], 7790);
    assert_eq!(end_body["zalo_endcall_ok"], true);

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| f.cmd == CMD_END)
                && frames
                    .iter()
                    .any(|f| f.cmd == CMD_FINISH_LOG && f.sub_cmd == SUBCMD_FINISH_LOG_V3)
        })
        .await;
    let snap_end = server.snapshot();
    let f409 = snap_end.iter().find(|f| f.cmd == CMD_END).unwrap();
    assert_eq!(f409.sub_cmd, SUBCMD_END);
    assert_eq!(read_i32_le(&f409.body, 0), 202);
    assert_eq!(read_i32_le(&f409.body, 5), 7790);

    let f406 = snap_end
        .iter()
        .find(|f| f.cmd == CMD_FINISH_LOG && f.sub_cmd == SUBCMD_FINISH_LOG_V3)
        .unwrap();
    assert_eq!(read_i32_le(&f406.body, 0), 202);
    assert_eq!(read_i32_le(&f406.body, 12), 7790);

    server.enqueue_reply(
        CMD_CALL_REQUEST,
        json!({
            "error_code": 0,
            "data": {
                "status": 3,
                "sessId": "sess_mobile_zrtp_416_padding_30_bytes",
                "rtpIP": "1.2.3.4:4400",
                "rtcpIP": "1.2.3.4:4401"
            }
        }),
    );
    let (req_code, _, req_body) = send(
        &app,
        "POST",
        "/api/call/request",
        &cookie,
        r#"{"callee_id":"202","type":"user","srtp":"off"}"#,
    )
    .await;
    assert_eq!(req_code, 200, "{req_body}");
    assert_eq!(req_body["ok"], true);
    assert_eq!(req_body["request_sent"], true);
    let out_cid = req_body["call_id"].as_u64().unwrap() as u32;

    server
        .wait_recorded(|frames| {
            frames
                .iter()
                .any(|f| f.cmd == CMD_ZRTP_REQUEST && f.sub_cmd == SUBCMD_ZRTP_VOICE)
        })
        .await;
    let snap_out = server.snapshot();
    let f416 = snap_out
        .iter()
        .find(|f| f.cmd == CMD_ZRTP_REQUEST && f.sub_cmd == SUBCMD_ZRTP_VOICE)
        .unwrap();
    assert_eq!(read_i32_le(&f416.body, 0), 202);
    assert_eq!(read_i32_le(&f416.body, 4), out_cid as i32);
    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn mobile_incoming_voice_and_video_calls_report_pc_compatible_type() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    // 1. Incoming 402 voice call (extendData.callType == 0) -> GET /api/calls reports type == "user"
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": 7791,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Voice Caller 7791",
            "callType": 3,
            "sessId": "sess_mobile_7791_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "extendData": r##"{"callType":0,"srtpMode":0}"##
        }),
    );
    wait_active_call_id(&app, &cookie, "7791").await;
    let (code_voice, _, voice_calls) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(code_voice, 200);
    assert_eq!(voice_calls["active"]["call_id"], "7791");
    assert_eq!(voice_calls["active"]["type"], "user");

    // 2. End 7791 via remote 405 cancel push
    let mut cancel_bin = Vec::with_capacity(16);
    cancel_bin.extend_from_slice(&202_i32.to_le_bytes());
    cancel_bin.extend_from_slice(&7791_i32.to_le_bytes());
    cancel_bin.extend_from_slice(&1_i32.to_le_bytes());
    cancel_bin.extend_from_slice(&2_i32.to_le_bytes());
    server.push_raw(CMD_CANCEL, 0, 2, 202, cancel_bin);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (_, _, body) = send(&app, "GET", "/api/calls", &cookie, "").await;
            let ended_7791 = body["calls"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|c| c["call_id"] == "7791" && c["status"] == "ended"));
            if body["active"].is_null() && ended_7791 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out waiting for 7791 to end after 405 cancel push");

    // 3. Incoming 402 video call (extendData.callType == 1) -> GET /api/calls reports type == "video"
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": 7792,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Video Caller 7792",
            "callType": 3,
            "sessId": "sess_mobile_7792_padding_30_bytes_ok",
            "rtpIP": "1.2.3.4:4402",
            "rtcpIP": "1.2.3.4:4403",
            "extendData": r##"{"callType":1,"srtpMode":0}"##
        }),
    );
    wait_active_call_id(&app, &cookie, "7792").await;
    let (code_video, _, video_calls) = send(&app, "GET", "/api/calls", &cookie, "").await;
    assert_eq!(code_video, 200);
    assert_eq!(video_calls["active"]["call_id"], "7792");
    assert_eq!(video_calls["active"]["type"], "video");
    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn mobile_incoming_real_shape_answer_uses_platform1_and_consistent_srtp_for_voice_and_video() {
    let server = FakeMobileServer::spawn().await;
    let (pc_fake, pc_hits, _) = spawn_pc_counter_zalo().await;
    let root = Fixture::new();
    seed_mobile_account(&root, server.session_with_server(100));

    let app = router_with_endpoints(
        root.config(&[]).unwrap(),
        ZaloEndpoints::loopback(pc_fake.addr),
    );
    let cookie = login_ok(&app).await;
    server.wait_connected().await;

    // 1. Incoming real-trace-shaped voice call with extendData.srtpMode == 0 overriding zrtc_config.srtpMode == 1
    let voice_cid: u32 = 7795;
    let voice_signal_ts_ms = ((crate::auth::now() - 5.0) * 1000.0) as i64;
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": voice_cid,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Voice Real Shape",
            "callType": 3,
            "sessId": "sess_mobile_real_voice_30_bytes_1",
            "rtpIP": "1.2.3.4:4400",
            "rtcpIP": "1.2.3.4:4401",
            "zrtc_config": {
                "srtpMode": 1,
                "srtpKey": "ExplicitMasterKey16Salt14Bytes"
            },
            "codec": r##"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":113},{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]"##,
            "extendData": r##"{"callType":0,"platform":1,"packetMode":2,"srtpMode":0}"##,
            "needACK": 1,
            "ts": voice_signal_ts_ms,
        }),
    );

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| {
                f.cmd == CMD_RINGING
                    && f.body.len() >= 8
                    && read_i32_le(&f.body, 4) == voice_cid as i32
            })
        })
        .await;
    let snap_ring_voice = server.snapshot();
    let f407_voice = snap_ring_voice
        .iter()
        .find(|f| {
            f.cmd == CMD_RINGING
                && f.body.len() >= 8
                && read_i32_le(&f.body, 4) == voice_cid as i32
        })
        .unwrap();
    assert_eq!(f407_voice.sub_cmd, SUBCMD_RINGING);
    assert_eq!(read_i32_le(&f407_voice.body, 0), 202);
    let ring_voice_json = parse_407_ring_json(&f407_voice.body);
    assert_eq!(ring_voice_json["extendData"]["platform"], 1, "{ring_voice_json}");
    assert_eq!(ring_voice_json["extendData"]["packetMode"], 2, "{ring_voice_json}");
    assert_eq!(ring_voice_json["extendData"]["srtpMode"], 0, "{ring_voice_json}");
    assert_eq!(ring_voice_json["extendData"]["callType"], 0, "{ring_voice_json}");

    // 2. Answer voice call and verify 402/3 extendData + calltrace
    let (ans_voice_code, _, ans_voice_body) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        json!({"call_id": voice_cid}).to_string(),
    )
    .await;
    assert_eq!(ans_voice_code, 200, "{ans_voice_body}");
    assert_eq!(ans_voice_body["ok"], true, "{ans_voice_body}");
    assert_eq!(ans_voice_body["status"], "answered", "{ans_voice_body}");

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| {
                f.cmd == CMD_INCOMING_OR_ANSWER
                    && f.sub_cmd == SUBCMD_ANSWER
                    && f.body.len() >= 9
                    && read_i32_le(&f.body, 5) == voice_cid as i32
            })
        })
        .await;
    let after_voice_ans = server.snapshot();
    let f402_voice_ans = after_voice_ans
        .iter()
        .find(|f| {
            f.cmd == CMD_INCOMING_OR_ANSWER
                && f.sub_cmd == SUBCMD_ANSWER
                && f.body.len() >= 9
                && read_i32_le(&f.body, 5) == voice_cid as i32
        })
        .unwrap();
    assert_eq!(read_i32_le(&f402_voice_ans.body, 0), 202);
    assert_eq!(f402_voice_ans.body[4], 0);
    let (_voice_ans_codec, voice_ans_ext) =
        parse_402_answer_codec_and_extend(&f402_voice_ans.body);
    assert_eq!(voice_ans_ext["platform"], 1, "{voice_ans_ext}");
    assert_eq!(voice_ans_ext["packetMode"], 2, "{voice_ans_ext}");
    assert_eq!(voice_ans_ext["srtpMode"], 0, "{voice_ans_ext}");
    assert_eq!(voice_ans_ext["callType"], 0, "{voice_ans_ext}");

    let voice_trace = read_calltrace_text(&app, &cookie, voice_cid).await;
    assert!(
        voice_trace.contains("stage=srtp_decision mode=0 mode_src=extendData.srtpMode"),
        "{voice_trace}"
    );
    assert!(
        voice_trace.contains("stage=answer_payload platform=1 packet_mode=2 srtp_mode=0"),
        "{voice_trace}"
    );

    // 3. End voice call, then push incoming video call with srtpMode == 1
    let (end_voice_code, _, end_voice_body) = send(
        &app,
        "POST",
        "/api/call/end",
        &cookie,
        json!({"call_id": voice_cid}).to_string(),
    )
    .await;
    assert_eq!(end_voice_code, 200, "{end_voice_body}");
    assert_eq!(end_voice_body["ended_call_id"], voice_cid, "{end_voice_body}");

    let video_cid: u32 = 7796;
    let video_signal_ts_ms = ((crate::auth::now() - 5.0) * 1000.0) as i64;
    server.push_json(
        CMD_INCOMING_OR_ANSWER,
        0,
        2,
        202,
        json!({
            "id": video_cid,
            "userId": 100,
            "partnerId": 202,
            "Dname": "Video Real Shape",
            "callType": 3,
            "sessId": "sess_mobile_real_video_30_bytes_2",
            "rtpIP": "1.2.3.4:4402",
            "rtcpIP": "1.2.3.4:4403",
            "zrtc_config": {
                "srtpMode": 1,
                "srtpKey": "ExplicitMasterKey16Salt14Bytes"
            },
            "codec": r##"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":113},{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]"##,
            "extendData": r##"{"callType":1,"platform":1,"packetMode":2,"srtpMode":1}"##,
            "needACK": 1,
            "ts": video_signal_ts_ms,
        }),
    );

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| {
                f.cmd == CMD_RINGING
                    && f.body.len() >= 8
                    && read_i32_le(&f.body, 4) == video_cid as i32
            })
        })
        .await;
    let snap_ring_video = server.snapshot();
    let f407_video = snap_ring_video
        .iter()
        .find(|f| {
            f.cmd == CMD_RINGING
                && f.body.len() >= 8
                && read_i32_le(&f.body, 4) == video_cid as i32
        })
        .unwrap();
    assert_eq!(f407_video.sub_cmd, SUBCMD_RINGING);
    assert_eq!(read_i32_le(&f407_video.body, 0), 202);
    let ring_video_json = parse_407_ring_json(&f407_video.body);
    assert_eq!(ring_video_json["extendData"]["platform"], 1, "{ring_video_json}");
    assert_eq!(ring_video_json["extendData"]["packetMode"], 2, "{ring_video_json}");
    assert_eq!(ring_video_json["extendData"]["srtpMode"], 1, "{ring_video_json}");
    assert_eq!(ring_video_json["extendData"]["callType"], 1, "{ring_video_json}");
    assert_eq!(
        ring_video_json["extendData"]["video"]["codec"][0]["payload"],
        97,
        "{ring_video_json}"
    );

    let (ans_video_code, _, ans_video_body) = send(
        &app,
        "POST",
        "/api/call/answer",
        &cookie,
        json!({"call_id": video_cid}).to_string(),
    )
    .await;
    assert_eq!(ans_video_code, 200, "{ans_video_body}");
    assert_eq!(ans_video_body["ok"], true, "{ans_video_body}");
    assert_eq!(ans_video_body["status"], "answered", "{ans_video_body}");

    server
        .wait_recorded(|frames| {
            frames.iter().any(|f| {
                f.cmd == CMD_INCOMING_OR_ANSWER
                    && f.sub_cmd == SUBCMD_ANSWER
                    && f.body.len() >= 9
                    && read_i32_le(&f.body, 5) == video_cid as i32
            })
        })
        .await;
    let after_video_ans = server.snapshot();
    let f402_video_ans = after_video_ans
        .iter()
        .find(|f| {
            f.cmd == CMD_INCOMING_OR_ANSWER
                && f.sub_cmd == SUBCMD_ANSWER
                && f.body.len() >= 9
                && read_i32_le(&f.body, 5) == video_cid as i32
        })
        .unwrap();
    assert_eq!(read_i32_le(&f402_video_ans.body, 0), 202);
    assert_eq!(f402_video_ans.body[4], 0);
    let (_video_ans_codec, video_ans_ext) =
        parse_402_answer_codec_and_extend(&f402_video_ans.body);
    assert_eq!(video_ans_ext["platform"], 1, "{video_ans_ext}");
    assert_eq!(video_ans_ext["packetMode"], 2, "{video_ans_ext}");
    assert_eq!(video_ans_ext["srtpMode"], 1, "{video_ans_ext}");
    assert_eq!(video_ans_ext["callType"], 1, "{video_ans_ext}");
    assert_eq!(
        video_ans_ext["video"]["codec"][0]["payload"],
        97,
        "{video_ans_ext}"
    );
    assert_eq!(pc_hits.load(Ordering::SeqCst), 0);
}
