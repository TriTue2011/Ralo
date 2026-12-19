//! Shared test harness for mobile `/api/svc/*` end-to-end tests (FakeMobileHttp + FakeMobileSocket).
#![allow(dead_code)]

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    task::JoinHandle,
};

use super::mobile_timeline_tests::sample_mobile_session;
use crate::{
    mobile::{
        constants::*,
        crypto::{
            SocketCrypto, decrypt_zcid_params, pack_chat_element_frame, unpack_chat_element_frame,
        },
        session::{MobileSession, MobileSessionStore, MobileStateFile, SocketServerEntry},
        x25519::x25519_public_key,
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
};

pub(super) fn seed_mobile_account(root: &Fixture, session: MobileSession) {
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

#[derive(Clone)]
pub(super) struct CapturedHttpCall {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub decrypted_post: Value,
    pub has_session_cookie: bool,
    pub has_zcid_header: bool,
}

#[derive(Clone)]
pub(super) struct FakeMobileHttpState {
    pub zcid: String,
    pub calls: Arc<Mutex<Vec<CapturedHttpCall>>>,
    pub handler: Arc<dyn Fn(&str, &BTreeMap<String, String>, &Value) -> (StatusCode, Value) + Send + Sync>,
}

async fn handle_fake_http(
    State(state): State<FakeMobileHttpState>,
    request: Request,
) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let parsed_url =
        reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
    let query: BTreeMap<String, String> = parsed_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let cookie_header = request
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let has_session_cookie = cookie_header.contains("session_key=sk_isolated_secret");
    let has_zcid_header = request
        .headers()
        .get("zcid")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| !s.is_empty());

    let extra = if request.method() == Method::POST {
        assert!(
            has_session_cookie,
            "missing mobile session_key cookie on POST {path}: {cookie_header}"
        );
        assert!(has_zcid_header, "missing zcid header on POST {path}");
        let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let body_str = String::from_utf8(bytes.to_vec()).unwrap();
        let form_url = reqwest::Url::parse(&format!("http://fake.invalid/?{body_str}")).unwrap();
        let form: BTreeMap<String, String> = form_url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(form.get("encryptParams").map(String::as_str), Some("1"));
        let enc_data = form.get("data").expect("missing encrypted data form field");
        decrypt_zcid_params(enc_data, &state.zcid).unwrap()
    } else {
        Value::Null
    };

    state.calls.lock().unwrap().push(CapturedHttpCall {
        method,
        path: path.clone(),
        query: query.clone(),
        decrypted_post: extra.clone(),
        has_session_cookie,
        has_zcid_header,
    });

    let (status, payload) = (state.handler)(&path, &query, &extra);
    (status, Json(payload)).into_response()
}

pub(super) async fn spawn_fake_mobile_http<F>(
    zcid: &str,
    handler: F,
) -> (FakeZalo, Arc<Mutex<Vec<CapturedHttpCall>>>)
where
    F: Fn(&str, &BTreeMap<String, String>, &Value) -> (StatusCode, Value) + Send + Sync + 'static,
{
    let calls = Arc::new(Mutex::new(Vec::new()));
    let state = FakeMobileHttpState {
        zcid: zcid.to_owned(),
        calls: Arc::clone(&calls),
        handler: Arc::new(handler),
    };
    let fake = FakeZalo::spawn(Router::new().fallback(handle_fake_http).with_state(state)).await;
    (fake, calls)
}

#[derive(Debug, Clone)]
pub(super) struct CapturedSocketCall {
    pub cmd: i16,
    pub sub_cmd: i8,
    pub msg_type: i8,
    pub destination: i32,
    pub destination_type: i8,
    pub client_id: i64,
    pub body: Vec<u8>,
}

pub(super) enum FakeSocketReply {
    Json(Value),
    DelayedJson(Duration, Value),
    RawAck { ret_code: i32, msg_type: i8, body: Vec<u8> },
}

impl FakeSocketReply {
    /// Standard empty receipt ACK (`msg_type = 4, ret_code = 0`) returned by Zalo for chat send frames.
    pub(super) fn send_ack() -> Self {
        Self::RawAck {
            ret_code: 0,
            msg_type: 4,
            body: Vec::new(),
        }
    }
}

pub(super) struct FakeMobileSocket {
    pub recorded: Arc<Mutex<Vec<CapturedSocketCall>>>,
    pub peer: JoinHandle<()>,
}

pub(super) fn session_with_fake_socket_and_http(
    uid: i64,
    socket_port: u16,
    http_base: Option<&str>,
    host_keys: &[&str],
) -> MobileSession {
    let mut session = sample_mobile_session(uid);
    session.key_set_id = Some("ks_test_00000001".into());
    session.key_set_value = Some(STANDARD.encode([0x61_u8; 32]));
    session.socket_servers = vec![SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: socket_port,
        key: 5,
        pub_key: STANDARD.encode(x25519_public_key([0x42_u8; 32])),
        tag_name: String::new(),
        aes_key: String::new(),
    }];
    if let Some(base) = http_base {
        session.tapi_host = base.to_owned();
        session.friend_host = base.to_owned();
        session.group_api_host = base.to_owned();
        session.femc_host = base.to_owned();
        session.mfetch_host = base.to_owned();
        for &key in host_keys {
            session.service_hosts.insert(key.to_owned(), base.to_owned());
        }
    }
    session
}

pub(super) async fn spawn_fake_mobile_socket(
    uid: i32,
    replies: Vec<FakeSocketReply>,
) -> (u16, FakeMobileSocket) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let queue_srv = Arc::clone(&queue);
    let recorded_srv = Arc::clone(&recorded);

    let peer = tokio::spawn(async move {
        let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(Duration::from_secs(30), listener.accept()).await
        else {
            return;
        };
        let Ok(Some(bytes)) = tokio::time::timeout(Duration::from_secs(30), async {
            let mut preamble = Vec::new();
            while !preamble.ends_with(b"\r\n\r\n") {
                preamble.push(socket.read_u8().await.ok()?);
            }
            let size = socket.read_u32_le().await.ok()? as usize;
            if size < 4 {
                return None;
            }
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            socket.read_exact(&mut bytes[4..]).await.ok()?;
            Some(bytes)
        })
        .await
        else {
            return;
        };
        let (auth, _, _) =
            SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32]))
                .unwrap();
        let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
        let crypto =
            SocketCrypto::new("ks_test_00000001", &STANDARD.encode([0x61_u8; 32])).unwrap();
        let ack = pack_chat_element_frame(
            b"",
            uid,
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
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        socket
            .write_all(&crypto.seal_data_frame(&ack).unwrap())
            .await
            .unwrap();

        loop {
            let Ok(Ok(size)) =
                tokio::time::timeout(Duration::from_secs(30), socket.read_u32_le()).await
            else {
                break;
            };
            let size = size as usize;
            if size < 4 {
                break;
            }
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            let Ok(Ok(_)) =
                tokio::time::timeout(Duration::from_secs(10), socket.read_exact(&mut bytes[4..]))
                    .await
            else {
                break;
            };
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&bytes).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if matches!(frame.cmd, 2 | 121 | 122 | 224) {
                continue;
            }
            recorded_srv.lock().unwrap().push(CapturedSocketCall {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                msg_type: frame.msg_type,
                destination: frame.des_id,
                destination_type: frame.des_type,
                client_id: frame.global_msg_id,
                body: frame.decoded_body_data.clone(),
            });
            let reply = queue_srv
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra socket command");
            let (resp_msg_type, resp_ret, body_bytes) = match reply {
                FakeSocketReply::Json(val) => (3_i8, 0_i32, serde_json::to_vec(&val).unwrap()),
                FakeSocketReply::DelayedJson(delay, val) => {
                    tokio::time::sleep(delay).await;
                    (3_i8, 0_i32, serde_json::to_vec(&val).unwrap())
                }
                FakeSocketReply::RawAck {
                    ret_code,
                    msg_type,
                    body,
                } => (msg_type, ret_code, body),
            };
            let resp = pack_chat_element_frame(
                &body_bytes,
                uid,
                3,
                resp_msg_type,
                frame.cmd,
                frame.sub_cmd,
                frame.seq_id,
                0,
                frame.des_id,
                frame.des_type,
                frame.global_msg_id,
                resp_ret,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            socket
                .write_all(&crypto.seal_data_frame(&resp).unwrap())
                .await
                .unwrap();
        }
    });

    (port, FakeMobileSocket { recorded, peer })
}
