use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};

use super::{
    mobile_test_harness::{
        CapturedSocketCall, FakeMobileSocket, FakeSocketReply, seed_mobile_account,
        session_with_fake_socket_and_http, spawn_fake_mobile_http,
    },
    router,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        constants::*,
        crypto::{
            SocketCrypto, aes_cbc_decrypt, pack_chat_element_frame, unpack_chat_element_frame,
        },
        msg_ops::*,
    },
    store::Store,
    test_support::Fixture,
};

/// Local fake socket helper that also ignores `cmd == 224` (group offline drain sent by `chat::spawn_listener` on connect).
async fn spawn_msg_fake_socket(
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
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut preamble = Vec::new();
        while !preamble.ends_with(b"\r\n\r\n") {
            preamble.push(socket.read_u8().await.unwrap());
        }
        let size = socket.read_u32_le().await.unwrap() as usize;
        let mut bytes = vec![0_u8; size];
        bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
        socket.read_exact(&mut bytes[4..]).await.unwrap();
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
            let Ok(size) = socket.read_u32_le().await else {
                break;
            };
            let size = size as usize;
            if size < 4 {
                break;
            }
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            if socket.read_exact(&mut bytes[4..]).await.is_err() {
                break;
            }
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

fn read_i16_le(bytes: &[u8], pos: &mut usize) -> i16 {
    let val = i16::from_le_bytes(bytes[*pos..*pos + 2].try_into().unwrap());
    *pos += 2;
    val
}

fn read_u16_le(bytes: &[u8], pos: &mut usize) -> u16 {
    let val = u16::from_le_bytes(bytes[*pos..*pos + 2].try_into().unwrap());
    *pos += 2;
    val
}

fn read_i32_le(bytes: &[u8], pos: &mut usize) -> i32 {
    let val = i32::from_le_bytes(bytes[*pos..*pos + 4].try_into().unwrap());
    *pos += 4;
    val
}

fn read_i64_le(bytes: &[u8], pos: &mut usize) -> i64 {
    let val = i64::from_le_bytes(bytes[*pos..*pos + 8].try_into().unwrap());
    *pos += 8;
    val
}

fn read_str_i32(bytes: &[u8], pos: &mut usize) -> String {
    let len = read_i32_le(bytes, pos) as usize;
    let s = String::from_utf8(bytes[*pos..*pos + len].to_vec()).unwrap();
    *pos += len;
    s
}

fn read_str_u16(bytes: &[u8], pos: &mut usize) -> String {
    let len = read_u16_le(bytes, pos) as usize;
    let s = String::from_utf8(bytes[*pos..*pos + len].to_vec()).unwrap();
    *pos += len;
    s
}

// ---------------------------------------------------------------------------
// 1. Unit tests for wire builders, normalizers, and local filters
// ---------------------------------------------------------------------------

#[test]
fn parse_link_normalizes_and_encodes_1793_1() {
    assert_eq!(normalize_link_url("example.com/a?x=1").unwrap(), "https://example.com/a?x=1");
    assert_eq!(normalize_link_url("//cdn.example/x").unwrap(), "https://cdn.example/x");
    assert_eq!(normalize_link_url("http://example.com").unwrap(), "http://example.com");
    assert!(normalize_link_url("").is_err());
    assert!(normalize_link_url("javascript:alert(1)").is_err());
    assert!(normalize_link_url("ftp://example.com/file").is_err());

    let wire = build_parse_link_params("zalo.me/app", 0).unwrap();
    let mut pos = 0;
    assert_eq!(read_i16_le(&wire, &mut pos), 0);
    assert_eq!(wire[pos], 1);
    pos += 1;
    assert_eq!(read_i32_le(&wire, &mut pos), CLIENT_VERSION_IOS);
    assert_eq!(read_i16_le(&wire, &mut pos), 0);
    assert_eq!(read_str_i32(&wire, &mut pos), r#"{"source":0}"#);
    assert_eq!(read_str_u16(&wire, &mut pos), "https://zalo.me/app");
    assert_eq!(read_i16_le(&wire, &mut pos), 1);
    assert_eq!(pos, wire.len());
}

#[test]
fn quick_message_wire_builders_2085_to_2088() {
    let b_get = build_get_quick_message_params(42).unwrap();
    let mut pos = 0;
    assert_eq!(b_get[pos], CLIENT_TYPE_IOS);
    pos += 1;
    assert_eq!(read_i32_le(&b_get, &mut pos), CLIENT_VERSION_IOS);
    assert_eq!(read_str_i32(&b_get, &mut pos), "");
    assert_eq!((b_get[pos], b_get[pos + 1]), (0, 0));
    pos += 2;
    assert_eq!(read_i64_le(&b_get, &mut pos), 42);
    assert_eq!(pos, b_get.len());

    let b_add = build_add_quick_message_params("/hi", "Xin chao", 0, "").unwrap();
    pos = 0;
    assert_eq!(b_add[pos], CLIENT_TYPE_IOS);
    pos += 1;
    assert_eq!(read_i32_le(&b_add, &mut pos), CLIENT_VERSION_IOS);
    assert_eq!(read_str_i32(&b_add, &mut pos), "");
    assert_eq!((b_add[pos], b_add[pos + 1]), (0, 0));
    pos += 2;
    assert_eq!(read_str_i32(&b_add, &mut pos), "/hi");
    assert_eq!(read_i32_le(&b_add, &mut pos), 0);
    let msg_json: Value = serde_json::from_str(&read_str_i32(&b_add, &mut pos)).unwrap();
    assert_eq!(msg_json, json!({ "title": "Xin chao" }));
    assert_eq!(read_str_i32(&b_add, &mut pos), "");
    assert_eq!(pos, b_add.len());

    let b_upd = build_update_quick_message_params(99, "/bye", "Tam biet", 1, r#"{"k":1}"#).unwrap();
    pos = 0;
    assert_eq!(b_upd[pos], CLIENT_TYPE_IOS);
    pos += 1;
    assert_eq!(read_i32_le(&b_upd, &mut pos), CLIENT_VERSION_IOS);
    assert_eq!(read_str_i32(&b_upd, &mut pos), "");
    assert_eq!((b_upd[pos], b_upd[pos + 1]), (0, 0));
    pos += 2;
    assert_eq!(read_i64_le(&b_upd, &mut pos), 99);
    assert_eq!(read_str_i32(&b_upd, &mut pos), "/bye");
    assert_eq!(read_i32_le(&b_upd, &mut pos), 1);
    let upd_json: Value = serde_json::from_str(&read_str_i32(&b_upd, &mut pos)).unwrap();
    assert_eq!(upd_json, json!({ "title": "Tam biet" }));
    assert_eq!(read_str_i32(&b_upd, &mut pos), r#"{"k":1}"#);
    assert_eq!(pos, b_upd.len());

    let b_del = build_remove_quick_message_params(777).unwrap();
    pos = 0;
    assert_eq!(b_del[pos], CLIENT_TYPE_IOS);
    pos += 1;
    assert_eq!(read_i32_le(&b_del, &mut pos), CLIENT_VERSION_IOS);
    assert_eq!(read_str_i32(&b_del, &mut pos), "");
    assert_eq!((b_del[pos], b_del[pos + 1]), (0, 0));
    pos += 2;
    assert_eq!(read_i64_le(&b_del, &mut pos), 777);
    assert_eq!(pos, b_del.len());
}

#[test]
fn quote_and_forward_builders_encode_tlv_and_decrypt_1to1() {
    let key = [0x22_u8; 16];
    let iv = [0x11_u8; 16];
    let tracking = "11111111111111111111111111111111";
    let quote = QuoteData {
        owner_id: 42,
        cli_msg_id: 1001,
        global_msg_id: 2002,
        ts_ms: 1_700_000_000_000,
        qmsg_type: "chat.photo",
        qmsg: "",
        attach_json: r#"{"href":"https://cdn.example/1.jpg"}"#,
        qmsg_ttl: 5000,
    };
    let wire_mt = resolve_qmsg_wire_type(quote.qmsg_type, None);
    assert_eq!(wire_mt, 32);

    let dm_quote =
        build_quote_1to1_body("Tra loi anh", &key, &iv, 3003, tracking, &quote, wire_mt, 90_000)
            .unwrap();
    let mut pos = 0;
    assert_eq!(read_i16_le(&dm_quote, &mut pos), 41);
    assert_eq!(dm_quote[pos], 4); // Tag 7, Tag 5, Tag 2, Tag 8
    pos += 1;
    // Tag 7
    assert_eq!(dm_quote[pos], 7);
    pos += 1 + 1 + 8 + 4;
    let _ext = read_str_i32(&dm_quote, &mut pos);
    // Tag 5
    assert_eq!(dm_quote[pos], 5);
    pos += 1;
    assert_eq!(read_i32_le(&dm_quote, &mut pos), 3);
    let ref_str = read_str_i32(&dm_quote, &mut pos);
    let ref_val: Value = serde_json::from_str(&ref_str).unwrap();
    assert_eq!(ref_val["id"], tracking);
    // Tag 2
    assert_eq!(dm_quote[pos], 2);
    pos += 1;
    assert_eq!(read_i32_le(&dm_quote, &mut pos), 42);
    assert_eq!(read_i64_le(&dm_quote, &mut pos), 1001);
    assert_eq!(read_i64_le(&dm_quote, &mut pos), 2002);
    assert_eq!(read_i64_le(&dm_quote, &mut pos), 1_700_000_000_000);
    assert_eq!(read_i16_le(&dm_quote, &mut pos), 32);
    assert_eq!(read_str_u16(&dm_quote, &mut pos), "");
    assert_eq!(
        read_str_u16(&dm_quote, &mut pos),
        r#"{"href":"https://cdn.example/1.jpg"}"#
    );
    assert_eq!(read_i64_le(&dm_quote, &mut pos), 5000);
    // Tag 8
    assert_eq!(dm_quote[pos], 8);
    pos += 1;
    assert_eq!(read_i64_le(&dm_quote, &mut pos), 90_000);
    // Ciphertext envelope
    assert_eq!(dm_quote[pos], 1);
    pos += 1;
    assert_eq!(&dm_quote[pos..pos + 16], &iv);
    pos += 16;
    let ct_len = read_u16_le(&dm_quote, &mut pos) as usize;
    let plain = aes_cbc_decrypt(&key, &iv, &dm_quote[pos..pos + ct_len]).unwrap();
    assert_eq!(String::from_utf8(plain).unwrap(), "Tra loi anh");
    assert_eq!(pos + ct_len, dm_quote.len());

    // Group quote with Tag 11 mentions -> Tag 2 quote -> Tag 8 TTL
    let mentions = vec![json!({"uid": 42, "pos": 0, "len": 3, "type": 0})];
    let grp_quote =
        build_quote_group_body("@An ok", &quote, wire_mt, &mentions, 60_000).unwrap();
    pos = 0;
    assert_eq!(read_i16_le(&grp_quote, &mut pos), 1);
    assert_eq!(grp_quote[pos], 3); // Tag 11, Tag 2, Tag 8
    pos += 1;
    // Tag 11 (mentions)
    assert_eq!(grp_quote[pos], 11);
    pos += 1;
    assert_eq!(read_u16_le(&grp_quote, &mut pos), 1);
    assert_eq!(grp_quote[pos] as i8, 0);
    pos += 1;
    assert_eq!(read_i16_le(&grp_quote, &mut pos), 0);
    assert_eq!(read_i16_le(&grp_quote, &mut pos), 3);
    assert_eq!(read_i32_le(&grp_quote, &mut pos), 42);
    // Tag 2 (quote)
    assert_eq!(grp_quote[pos], 2);
    pos += 1;
    assert_eq!(read_i32_le(&grp_quote, &mut pos), 42);
    assert_eq!(read_i64_le(&grp_quote, &mut pos), 1001);
    assert_eq!(read_i64_le(&grp_quote, &mut pos), 2002);
    assert_eq!(read_i64_le(&grp_quote, &mut pos), 1_700_000_000_000);
    assert_eq!(read_i16_le(&grp_quote, &mut pos), 32);
    assert_eq!(read_str_u16(&grp_quote, &mut pos), "");
    assert_eq!(
        read_str_u16(&grp_quote, &mut pos),
        r#"{"href":"https://cdn.example/1.jpg"}"#
    );
    assert_eq!(read_i64_le(&grp_quote, &mut pos), 5000);
    // Tag 8 (reply TTL)
    assert_eq!(grp_quote[pos], 8);
    pos += 1;
    assert_eq!(read_i64_le(&grp_quote, &mut pos), 60_000);
    // Plaintext suffix
    assert_eq!(&grp_quote[pos..], b"@An ok");

    // Forward 1-1 & group
    let fwd_ref = r#"{"id":"abc","ts":999,"logSrcType":5,"fwLvl":1}"#;
    let dm_fwd = build_forward_1to1_body("Chuyen tiep", &key, &iv, fwd_ref, 30_000).unwrap();
    pos = 0;
    assert_eq!(read_i16_le(&dm_fwd, &mut pos), 41);
    assert_eq!(dm_fwd[pos], 3); // Tag 7, Tag 5, Tag 8
    pos += 1;
    assert_eq!(dm_fwd[pos], 7);
    pos += 1 + 1 + 8 + 4;
    let _ = read_str_i32(&dm_fwd, &mut pos);
    assert_eq!(dm_fwd[pos], 5);
    pos += 1;
    assert_eq!(read_i32_le(&dm_fwd, &mut pos), 3);
    assert_eq!(read_str_i32(&dm_fwd, &mut pos), fwd_ref);
    assert_eq!(dm_fwd[pos], 8);
    pos += 1;
    assert_eq!(read_i64_le(&dm_fwd, &mut pos), 30_000);
    assert_eq!(dm_fwd[pos], 1);
    pos += 1 + 16;
    let ct_len = read_u16_le(&dm_fwd, &mut pos) as usize;
    let plain = aes_cbc_decrypt(&key, &iv, &dm_fwd[pos..pos + ct_len]).unwrap();
    assert_eq!(String::from_utf8(plain).unwrap(), "Chuyen tiep");

    let grp_fwd = build_forward_group_body("Chuyen tiep nhom", fwd_ref, 0).unwrap();
    pos = 0;
    assert_eq!(read_i16_le(&grp_fwd, &mut pos), 1);
    assert_eq!(grp_fwd[pos], 1);
    pos += 1;
    assert_eq!(grp_fwd[pos], 5);
    pos += 1;
    assert_eq!(read_i32_le(&grp_fwd, &mut pos), 3);
    assert_eq!(read_str_i32(&grp_fwd, &mut pos), fwd_ref);
    assert_eq!(&grp_fwd[pos..], b"Chuyen tiep nhom");
}

#[test]
fn mfetch_media_filter_and_delivered_ack_unit_tests() {
    let payload = build_mfetch_payload(&[MfetchGroupRange {
        gid: 888,
        from_gmi: 10,
        from_cmi: 20,
        to_gmi: 30,
        to_cmi: 40,
        load: 50,
    }])
    .unwrap();
    let inner: Value = serde_json::from_str(payload["data"].as_str().unwrap()).unwrap();
    assert_eq!(
        inner,
        json!({"gIds": [{"gId": "888", "fGmi": 10, "fCmi": 20, "tGmi": 30, "tCmi": 40, "load": 50}]})
    );

    let history = vec![
        json!({"id": "1", "kind": "text", "text": "xin chao", "raw": {"msgType": "webchat"}}),
        json!({"id": "2", "kind": "photo", "text": "", "raw": {"msgType": "chat.photo"}}),
        json!({"id": "3", "kind": "video", "text": "", "raw": {"msgType": "chat.video.msg"}}),
        json!({"id": "4", "kind": "file", "text": "doc.pdf", "raw": {"msgType": "share.file"}}),
        json!({"id": "5", "kind": "voice", "text": "", "raw": {"msgType": "chat.voice"}}),
        json!({"id": "6", "kind": "text", "text": "xem https://zalo.me", "raw": {"msgType": "webchat"}}),
        json!({"id": "7", "kind": "photo", "recalled": true, "raw": {"msgType": "chat.photo"}}),
    ];
    assert_eq!(filter_conversation_media(&history, None, 20).unwrap().len(), 5);
    assert_eq!(filter_conversation_media(&history, Some("media"), 20).unwrap().len(), 2);
    assert_eq!(filter_conversation_media(&history, Some("image"), 20).unwrap()[0]["id"], "2");
    assert_eq!(filter_conversation_media(&history, Some("video"), 20).unwrap()[0]["id"], "3");
    assert_eq!(filter_conversation_media(&history, Some("file"), 20).unwrap()[0]["id"], "4");
    assert_eq!(filter_conversation_media(&history, Some("audio"), 20).unwrap()[0]["id"], "5");
    assert_eq!(filter_conversation_media(&history, Some("link"), 20).unwrap()[0]["id"], "6");
    assert!(filter_conversation_media(&history, Some("bogus"), 20).is_err());

    let ack_items = build_delivered_items_from_history(
        false,
        202,
        100,
        &[json!({
            "id": "5001",
            "direction": "in",
            "is_self": false,
            "raw": {"msgId": "5001", "cliMsgId": "4001", "uidFrom": "202", "idTo": "100", "ts": 1700000100, "msgType": "chat.photo"}
        })],
        &["5001".into()],
    );
    let ack_bytes = build_delivered_ack_body(&ack_items).unwrap();
    let ack_val: Value = serde_json::from_slice(&ack_bytes).unwrap();
    assert_eq!(ack_val["seen"], 0);
    assert_eq!(ack_val["data"][0]["gmi"], 5001);
    assert_eq!(ack_val["data"][0]["cmi"], 4001);
    assert_eq!(ack_val["data"][0]["mt"], 32);
    assert_eq!(ack_val["data"][0]["st"], 5);
}

#[test]
fn message_status_wire_builders_2131_and_2132() {
    let b_dm = build_get_direct_message_status_params(&[202, 203]).unwrap();
    let mut pos = 0;
    assert_eq!(b_dm[pos], CLIENT_TYPE_IOS);
    pos += 1;
    assert_eq!(read_i32_le(&b_dm, &mut pos), CLIENT_VERSION_IOS);
    assert_eq!(read_str_i32(&b_dm, &mut pos), r#"{"last_reason_pull":0}"#);
    assert_eq!((b_dm[pos], b_dm[pos + 1]), (0, 0));
    pos += 2;
    assert_eq!(read_i32_le(&b_dm, &mut pos), 2);
    assert_eq!(read_i32_le(&b_dm, &mut pos), 202);
    assert_eq!(read_i32_le(&b_dm, &mut pos), 203);
    assert_eq!(pos, b_dm.len());

    assert!(build_get_direct_message_status_params(&[]).is_err());
    assert!(build_get_direct_message_status_params(&vec![1_i32; 201]).is_err());

    let b_grp = build_get_group_message_status_params(&[(888, vec![202, 203]), (889, vec![])])
        .unwrap();
    pos = 0;
    assert_eq!(b_grp[pos], CLIENT_TYPE_IOS);
    pos += 1;
    assert_eq!(read_i32_le(&b_grp, &mut pos), CLIENT_VERSION_IOS);
    assert_eq!(read_str_i32(&b_grp, &mut pos), r#"{"last_reason_pull":0}"#);
    assert_eq!((b_grp[pos], b_grp[pos + 1]), (0, 0));
    pos += 2;
    assert_eq!(read_i32_le(&b_grp, &mut pos), 2);
    assert_eq!(read_i32_le(&b_grp, &mut pos), 888);
    assert_eq!(read_i32_le(&b_grp, &mut pos), 2);
    assert_eq!(read_i32_le(&b_grp, &mut pos), 202);
    assert_eq!(read_i32_le(&b_grp, &mut pos), 203);
    assert_eq!(read_i32_le(&b_grp, &mut pos), 889);
    assert_eq!(read_i32_le(&b_grp, &mut pos), 0);
    assert_eq!(pos, b_grp.len());

    assert!(build_get_group_message_status_params(&[]).is_err());
    let too_many_groups: Vec<(i32, Vec<i32>)> = (1..=201).map(|g| (g, vec![])).collect();
    assert!(build_get_group_message_status_params(&too_many_groups).is_err());
}

// ---------------------------------------------------------------------------
// 2. End-to-end REST tests (/api/svc/{action})
// ---------------------------------------------------------------------------

#[tokio::test]
async fn e2e_mfetch_group_history_offline_jump_path_multi() {
    let root = Fixture::new();
    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let (http_fake, http_calls) = spawn_fake_mobile_http(zcid, |path, _q, _post| {
        (StatusCode::OK, json!({ "error_code": 0, "data": { "path": path, "msgs": [] } }))
    })
    .await;
    let base_http = format!("http://{}", http_fake.addr);
    let session = session_with_fake_socket_and_http(100, 1, Some(&base_http), &["fe_gr"]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_group_chat_history
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_group_chat_history",
        &cookie,
        r#"{"thread_id":"9001","from_gmi":10,"from_cmi":11,"to_gmi":20,"to_cmi":21,"load":25}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["ok"], true);
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.method, "POST");
        assert_eq!(last.path, "/api/cm/mfetch");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            inner["gIds"][0],
            json!({"gId": "9001", "fGmi": 10, "fCmi": 11, "tGmi": 20, "tCmi": 21, "load": 25})
        );
    }

    // 2a. get_conv_offline_messages (default -> /api/cm/mfetch)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conv_offline_messages",
        &cookie,
        r#"{"group_id":"9002","count":30}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(http_calls.lock().unwrap().last().unwrap().path, "/api/cm/mfetch");

    // 2b. get_conv_offline_messages (preload: true -> /api/preload)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conv_offline_messages",
        &cookie,
        r#"{"preload":true,"queueInfo":{"gIds":[{"gId":"9002","fGmi":0,"fCmi":0,"tGmi":0,"tCmi":0,"load":15}]}}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.path, "/api/preload");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(inner["loadType"], 0);
        assert_eq!(
            inner["group"],
            json!([{"gid": 9002, "glbMsgId": 0, "tsJoinGroup": 0}])
        );
        assert!(inner.get("gIds").is_none());
    }

    // 2c. get_conv_offline_messages (preload: true with group_id -> /api/preload)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conv_offline_messages",
        &cookie,
        r#"{"preload":true,"group_id":"9006","count":15}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.path, "/api/preload");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            inner,
            json!({"loadType": 0, "group": [{"gid": 9006, "glbMsgId": 0, "tsJoinGroup": 0}]})
        );
    }

    // 2d. get_conv_offline_messages (preload: true with preload-schema queueInfo -> /api/preload)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conv_offline_messages",
        &cookie,
        r#"{"preload":true,"queueInfo":{"loadType":0,"group":[{"gid":9007,"glbMsgId":12,"tsJoinGroup":34}]}}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.path, "/api/preload");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(inner["loadType"], 0);
        assert_eq!(inner["group"][0]["glbMsgId"], 12);
        assert_eq!(inner["group"][0]["tsJoinGroup"], 34);
    }

    // 2e. get_conv_offline_messages (preload: true with JSON-string queueInfo, object data, JSON-string data -> same preload payload for group 9002)
    let gids_9002_str = json!({"gIds": [{"gId": "9002"}]}).to_string();
    for payload_body in [
        json!({"preload": true, "queueInfo": &gids_9002_str}).to_string(),
        json!({"preload": true, "data": {"gIds": [{"gId": "9002"}]}}).to_string(),
        json!({"preload": true, "data": &gids_9002_str}).to_string(),
    ] {
        let (c, _, b) = send(
            &app,
            "POST",
            "/api/svc/get_conv_offline_messages",
            &cookie,
            payload_body.clone(),
        )
        .await;
        assert_eq!(c, 200, "{b}");
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.path, "/api/preload");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            inner,
            json!({"loadType": 0, "group": [{"gid": 9002, "glbMsgId": 0, "tsJoinGroup": 0}]})
        );
        assert!(inner.get("gIds").is_none());
    }

    // 2f. get_conv_offline_messages (preload-schema JSON-string data preserved; preload=false JSON-string queueInfo keeps gIds)
    let preload_data_str = json!({"loadType": 0, "group": [{"gid": 9007, "glbMsgId": 12, "tsJoinGroup": 34}]}).to_string();
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conv_offline_messages",
        &cookie,
        json!({"preload": true, "data": preload_data_str}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.path, "/api/preload");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(inner["loadType"], 0);
        assert_eq!(inner["group"][0]["gid"], 9007);
        assert_eq!(inner["group"][0]["glbMsgId"], 12);
        assert_eq!(inner["group"][0]["tsJoinGroup"], 34);
    }

    let mfetch_qi_str = json!({"gIds": [{"gId": "9002", "fGmi": 1, "fCmi": 2, "tGmi": 3, "tCmi": 4, "load": 15}]}).to_string();
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conv_offline_messages",
        &cookie,
        json!({"preload": false, "queueInfo": mfetch_qi_str}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.path, "/api/cm/mfetch");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            inner["gIds"][0],
            json!({"gId": "9002", "fGmi": 1, "fCmi": 2, "tGmi": 3, "tCmi": 4, "load": 15})
        );
    }

    // 3. get_group_cloud_message_jump (centered around global_msg_id)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_group_cloud_message_jump",
        &cookie,
        r#"{"groupId":"9003","globalMsgId":"5000","count":20}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!(last.path, "/api/cm/mfetch");
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(inner["gIds"][0]["gId"], "9003");
        assert_eq!(inner["gIds"][0]["fGmi"], 4990);
        assert_eq!(inner["gIds"][0]["tGmi"], 5010);
        assert_eq!(inner["gIds"][0]["load"], 20);
    }

    // 4. get_group_cloud_message_path
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_group_cloud_message_path",
        &cookie,
        r#"{"groupId":"9004","globalMsgId":"100","rGlobalMsgId":"250","cliMsgId":"101","rClientMsgId":"251","count":40}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            inner["gIds"][0],
            json!({"gId": "9004", "fGmi": 100, "fCmi": 101, "tGmi": 250, "tCmi": 251, "load": 40})
        );
    }

    // 5. get_multi_group_cloud_messages
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_multi_group_cloud_messages",
        &cookie,
        r#"{"groupIds":["9005","9006"],"load":15}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    {
        let calls = http_calls.lock().unwrap();
        let last = calls.last().unwrap();
        let inner: Value = serde_json::from_str(last.decrypted_post["data"].as_str().unwrap()).unwrap();
        assert_eq!(inner["gIds"].as_array().unwrap().len(), 2);
        assert_eq!(inner["gIds"][0]["gId"], "9005");
        assert_eq!(inner["gIds"][1]["gId"], "9006");
        assert_eq!(inner["gIds"][0]["load"], 15);
    }

    // Validation errors -> 400 without hitting HTTP
    let before = http_calls.lock().unwrap().len();
    for (act, body) in [
        ("get_group_chat_history", "{}"),
        ("get_conv_offline_messages", "{}"),
        ("get_conv_offline_messages", r#"{"preload":true,"data":{"gIds":"invalid"}}"#),
        ("get_conv_offline_messages", r#"{"preload":true,"queueInfo":{"gIds":[]}}"#),
        ("get_group_cloud_message_jump", r#"{"groupId":"9001"}"#),
        ("get_group_cloud_message_path", r#"{"groupId":"9001"}"#),
        ("get_multi_group_cloud_messages", r#"{"groupIds":[]}"#),
    ] {
        let (code, _, _) = send(&app, "POST", &format!("/api/svc/{act}"), &cookie, body).await;
        assert_eq!(code, 400, "{act}");
    }
    assert_eq!(http_calls.lock().unwrap().len(), before);
}

#[tokio::test]
async fn e2e_socket_parse_link_and_quick_messages() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"title": "Zalo", "url": "https://zalo.me"}})),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"items": [{"id": 1, "keyword": "/hi"}]}})),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"id": 2}})),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"updated": true}})),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"deleted": 10}})),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"deleted": 20}})),
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. parse_link
    let (c, _, b) = send(&app, "POST", "/api/svc/parse_link", &cookie, r#"{"link":"zalo.me"}"#).await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["title"], "Zalo");

    // 2. get_quick_message
    let (c, _, b) = send(&app, "POST", "/api/svc/get_quick_message", &cookie, r#"{"version":5}"#).await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["items"][0]["keyword"], "/hi");

    // 3. add_quick_message
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/add_quick_message",
        &cookie,
        r#"{"keyword":"/chao","title":"Xin chao ban"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 4. update_quick_message
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/update_quick_message",
        &cookie,
        r#"{"item_id":"2","keyword":"/chao2","title":"Chao moi"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 5. remove_quick_message (multi IDs -> loops cmd 2088/0 twice)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/remove_quick_message",
        &cookie,
        r#"{"item_ids":"10,20"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["removed"], json!(["10", "20"]));

    // Validation failures -> 400
    for (act, body) in [
        ("parse_link", "{}"),
        ("add_quick_message", r#"{"keyword":[],"title":"x"}"#),
        ("update_quick_message", r#"{"item_id":true}"#),
        ("remove_quick_message", r#"{"item_ids":{}}"#),
    ] {
        let (code, _, _) = send(&app, "POST", &format!("/api/svc/{act}"), &cookie, body).await;
        assert_eq!(code, 400, "{act}");
    }

    let calls = fake_sock.recorded.lock().unwrap();
    let cmds: Vec<(i16, i8)> = calls.iter().map(|c| (c.cmd, c.sub_cmd)).collect();
    assert_eq!(
        cmds,
        vec![(1793, 1), (2085, 0), (2086, 0), (2087, 0), (2088, 0), (2088, 0)]
    );
    fake_sock.peer.abort();
}

#[tokio::test]
async fn e2e_quote_and_forward_1to1_and_group_record_in_store() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. quote_message 1-1
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "user",
            "thread_id": "202",
            "msg_id": "555",
            "qmsg_cli_id": "554",
            "qmsg_owner": "202",
            "qmsg_ts": 1700000000100_i64,
            "qmsg_msg_type": "webchat",
            "qmsg": "tin goc",
            "text": "tra loi 1-1",
            "ttl": 5000,
            "tu_xoa_sau": "90s"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert!(b["data"]["cliMsgId"].as_str().is_some_and(|s| !s.is_empty()));

    // 2. quote_message group (photo attach + mentions)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "group",
            "thread_id": "888",
            "msg_id": "666",
            "qmsg_cli_id": "665",
            "qmsg_owner": "303",
            "text": "@An dep qua",
            "mentions": [{"uid": "303", "name": "An"}],
            "qmsg_msg_type": "chat.photo",
            "qmsg_content": {"href": "https://cdn.example/a.jpg", "thumb": "https://cdn.example/t.jpg"}
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 3. forward_message 1-1 (single dest) and group (2 dests)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/forward_message",
        &cookie,
        json!({
            "type": "user",
            "dest_thread_ids": ["202"],
            "message": "fwd 1-1",
            "reference": {"id": "ref-1", "ts": 1700000000200_i64, "logSrcType": 5, "fwLvl": 2}
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["results"].as_array().unwrap().len(), 1);

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/forward_message",
        &cookie,
        json!({
            "type": "group",
            "dest_thread_ids": ["888", "889"],
            "message": "fwd nhom",
            "ttl": 60000
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["results"].as_array().unwrap().len(), 2);

    // Reject unsupported poll quote & object webchat quote
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        r#"{"type":"group","thread_id":"888","msg_id":"1","qmsg_owner":"2","text":"x","qmsg_msg_type":"group.poll","qmsg_content":"p"}"#,
    )
    .await;
    assert_eq!(c, 400);
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        r#"{"type":"group","thread_id":"888","msg_id":"1","qmsg_owner":"2","text":"x","qmsg_msg_type":"webchat","qmsg_content":{"href":"https://x.com"}}"#,
    )
    .await;
    assert_eq!(c, 400);

    // Inspect recorded socket frames
    {
        let calls = fake_sock.recorded.lock().unwrap();
        assert_eq!(calls.len(), 5);
        assert_eq!((calls[0].cmd, calls[0].sub_cmd, calls[0].msg_type, calls[0].destination, calls[0].destination_type), (113, 41, 2, 202, 3));
        assert_eq!((calls[1].cmd, calls[1].sub_cmd, calls[1].msg_type, calls[1].destination, calls[1].destination_type), (207, 1, 2, 888, 4));
        assert_eq!((calls[2].cmd, calls[2].sub_cmd, calls[2].msg_type, calls[2].destination, calls[2].destination_type), (113, 41, 2, 202, 3));
        assert_eq!((calls[3].cmd, calls[3].sub_cmd, calls[3].msg_type, calls[3].destination, calls[3].destination_type), (207, 1, 2, 888, 4));
        assert_eq!((calls[4].cmd, calls[4].sub_cmd, calls[4].msg_type, calls[4].destination, calls[4].destination_type), (207, 1, 2, 889, 4));
    }

    // Verify local SQLite Store recorded quoted & forwarded messages
    let store = Store::open(&root.0, "100").unwrap();
    let (dm_hist, _) = store.history("user", "202", 20, 0, None).unwrap();
    assert_eq!(dm_hist.len(), 2);
    assert_eq!(dm_hist[0]["text"], "tra loi 1-1");
    assert_eq!(dm_hist[0]["reply_to"]["global_msg_id"], "555");
    assert_eq!(dm_hist[1]["text"], "fwd 1-1");

    let (grp_hist, _) = store.history("group", "888", 20, 0, None).unwrap();
    assert_eq!(grp_hist.len(), 2);
    assert_eq!(grp_hist[0]["text"], "@An dep qua");
    assert_eq!(grp_hist[1]["text"], "fwd nhom");

    fake_sock.peer.abort();
}

#[tokio::test]
async fn e2e_delivered_undo_multi_and_media_store() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            // send_delivered_event (1-1 -> 102/3)
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            // undo_multi_message (group -> 204/2 x2)
            FakeSocketReply::Json(json!({"error_code": 0})),
            FakeSocketReply::Json(json!({"error_code": 0})),
            // remove_conversation_media delete_for="me" (group -> 205/3)
            FakeSocketReply::Json(json!({"error_code": 0})),
            // remove_conversation_media delete_for="all" (group -> 204/2)
            FakeSocketReply::Json(json!({"error_code": 0})),
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    // Seed local SQLite Store with incoming DM, group media, and group text messages
    {
        let store = Store::open(&root.0, "100").unwrap();
        store
            .record(
                "user",
                "202",
                &json!({
                    "id": "7001",
                    "client_id": "7101",
                    "sender_id": "202",
                    "text": "alo",
                    "time": 1700000100,
                    "kind": "text",
                    "direction": "in",
                    "is_self": false,
                    "raw": {"msgId": "7001", "cliMsgId": "7101", "uidFrom": "202", "idTo": "100", "ts": 1700000100000_i64, "msgType": "webchat"}
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                "888",
                &json!({
                    "id": "8001",
                    "client_id": "8101",
                    "sender_id": "100",
                    "text": "",
                    "time": 1700000200,
                    "kind": "photo",
                    "file_url": "https://cdn.example/p1.jpg",
                    "direction": "out",
                    "is_self": true,
                    "raw": {"msgId": "8001", "cliMsgId": "8101", "uidFrom": "100", "idTo": "888", "ts": 1700000200000_i64, "msgType": "chat.photo"}
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                "888",
                &json!({
                    "id": "8002",
                    "client_id": "8102",
                    "sender_id": "100",
                    "text": "spec.pdf",
                    "time": 1700000210,
                    "kind": "file",
                    "file_url": "https://cdn.example/spec.pdf",
                    "direction": "out",
                    "is_self": true,
                    "raw": {"msgId": "8002", "cliMsgId": "8102", "uidFrom": "100", "idTo": "888", "ts": 1700000210000_i64, "msgType": "share.file"}
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                "888",
                &json!({
                    "id": "8003",
                    "client_id": "8103",
                    "sender_id": "100",
                    "text": "xem https://zalo.me/news",
                    "time": 1700000220,
                    "kind": "text",
                    "direction": "out",
                    "is_self": true,
                    "raw": {"msgId": "8003", "cliMsgId": "8103", "uidFrom": "100", "idTo": "888", "ts": 1700000220000_i64, "msgType": "webchat"}
                }),
            )
            .unwrap();
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_conversation_media (all + filtered)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"groupId":"888","limit":10}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["hasMore"], false);
    assert_eq!(b["data"]["items"].as_array().unwrap().len(), 3);

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"groupId":"888","mediaType":"file"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(b["data"]["items"][0]["id"], "8002");

    // 2. send_delivered_event (looks up 7001 from store, builds seen: 0)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/send_delivered_event",
        &cookie,
        r#"{"type":"user","thread_id":"202","msg_ids":"7001"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["delivered"], 1);

    // 3. undo_multi_message (omits cmi/wire_mt/sender_id on 8002 -> looked up in store)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/undo_multi_message",
        &cookie,
        json!({
            "type": "group",
            "thread_id": "888",
            "msgs": [
                {"msg_id": "8002"},
                {"msg_id": "8003", "cli_msg_id": "8103"}
            ]
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["recalled"], json!(["8002", "8003"]));

    // 4a. remove_conversation_media delete_for="me" (8002 -> delete_message 205/3)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/remove_conversation_media",
        &cookie,
        r#"{"groupId":"888","mediaId":"8002","delete_for":"me"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["delete_for"], "me");

    // 4b. remove_conversation_media delete_for="all" (8001 -> recall_message 204/2)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/remove_conversation_media",
        &cookie,
        r#"{"groupId":"888","mediaId":"8001","delete_for":"all"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["delete_for"], "all");

    // Verify socket frames
    {
        let calls = fake_sock.recorded.lock().unwrap();
        assert_eq!(calls.len(), 5);
        // msgType=1 carries a 23-byte header with no des_id/des_type on the wire (kqv.java:130-137, ZolaCrypto.swift:1481-1505).
        assert_eq!(
            (calls[0].cmd, calls[0].sub_cmd, calls[0].msg_type, calls[0].destination, calls[0].destination_type),
            (102, 3, 1, 0, 0)
        );
        let ack_json: Value = serde_json::from_slice(&calls[0].body).unwrap();
        assert_eq!(ack_json["seen"], 0);
        assert_eq!(ack_json["data"][0]["gmi"], 7001);
        assert_eq!(ack_json["data"][0]["cmi"], 7101);

        assert_eq!((calls[1].cmd, calls[1].sub_cmd), (204, 2));
        assert_eq!(calls[1].body.len(), 28);
        assert_eq!((calls[2].cmd, calls[2].sub_cmd), (204, 2));
        assert_eq!((calls[3].cmd, calls[3].sub_cmd), (205, 3));
        assert_eq!((calls[4].cmd, calls[4].sub_cmd), (204, 2));
    }

    // Verify local store state: 8002 deleted, 8001 & 8003 recalled
    let store = Store::open(&root.0, "100").unwrap();
    let (grp_hist, _) = store.history("group", "888", 20, 0, None).unwrap();
    assert_eq!(grp_hist.len(), 2);
    assert!(grp_hist.iter().all(|m| m["recalled"] == true));
    assert!(filter_conversation_media(&grp_hist, None, 20).unwrap().is_empty());

    fake_sock.peer.abort();
}

#[tokio::test]
async fn e2e_fetch_important_not_applicable_and_error_handling() {
    let root = Fixture::new();
    let (http_fake, _) = spawn_fake_mobile_http("1_ABCDEF0123456789ABCDEF0123456789", |_, _, _| {
        (StatusCode::OK, json!({ "error_code": 102, "error_message": "session expired" }))
    })
    .await;
    let base_http = format!("http://{}", http_fake.addr);
    let session = session_with_fake_socket_and_http(100, 1, Some(&base_http), &["fe_gr"]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

    // Unauthenticated -> 401
    let (c, _, _) = send(&app, "POST", "/api/svc/get_quick_message", "", "{}").await;
    assert_eq!(c, 401);

    let cookie = login_ok(&app).await;

    // fetch_important -> 501 khong_ap_dung_dien_thoai in mobile mode
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/fetch_important",
        &cookie,
        r#"{"thread_id":"202","type":"user"}"#,
    )
    .await;
    assert_eq!(c, 501);
    assert_eq!(b["error"], "khong_ap_dung_dien_thoai");

    // Session expired 102 from mfetch -> 401 and marks mobile session expired
    let (c, _, _) = send(
        &app,
        "POST",
        "/api/svc/get_group_chat_history",
        &cookie,
        r#"{"thread_id":"9001"}"#,
    )
    .await;
    assert_eq!(c, 401);
}

#[tokio::test]
async fn e2e_media_store_preview_and_personal_media() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            // remove_personal_media delete_for="me" (118/3)
            FakeSocketReply::Json(json!({"error_code": 0})),
            // remove_personal_media delete_for="all" (114/2)
            FakeSocketReply::Json(json!({"error_code": 0})),
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    let send2me_str = DEFAULT_SEND_TO_ME_ID.to_string();
    {
        let store = Store::open(&root.0, "100").unwrap();
        // Group 888 items
        for item in [
            json!({
                "id": "8001", "client_id": "8101", "sender_id": "100", "text": "",
                "time": 1700000200, "kind": "photo", "file_url": "https://cdn.example/p1.jpg",
                "direction": "out", "is_self": true,
                "raw": {"msgId": "8001", "cliMsgId": "8101", "uidFrom": "100", "idTo": "888", "ts": 1700000200000_i64, "msgType": "chat.photo"}
            }),
            json!({
                "id": "8002", "client_id": "8102", "sender_id": "100", "text": "spec.pdf",
                "time": 1700000210, "kind": "file", "file_url": "https://cdn.example/spec.pdf",
                "direction": "out", "is_self": true,
                "raw": {"msgId": "8002", "cliMsgId": "8102", "uidFrom": "100", "idTo": "888", "ts": 1700000210000_i64, "msgType": "share.file"}
            }),
            json!({
                "id": "8003", "client_id": "8103", "sender_id": "100", "text": "xem https://zalo.me/news",
                "time": 1700000220, "kind": "text", "direction": "out", "is_self": true,
                "raw": {"msgId": "8003", "cliMsgId": "8103", "uidFrom": "100", "idTo": "888", "ts": 1700000220000_i64, "msgType": "webchat"}
            }),
            json!({
                "id": "8004", "client_id": "8104", "sender_id": "100", "text": "plain text",
                "time": 1700000230, "kind": "text", "direction": "out", "is_self": true,
                "raw": {"msgId": "8004", "cliMsgId": "8104", "uidFrom": "100", "idTo": "888", "ts": 1700000230000_i64, "msgType": "webchat"}
            }),
            json!({
                "id": "8005", "client_id": "8105", "sender_id": "100", "text": "",
                "time": 1700000240, "kind": "photo", "recalled": true, "direction": "out", "is_self": true,
                "raw": {"msgId": "8005", "cliMsgId": "8105", "uidFrom": "100", "idTo": "888", "ts": 1700000240000_i64, "msgType": "chat.photo"}
            }),
        ] {
            store.record("group", "888", &item).unwrap();
        }
        // Personal Send2Me items
        for item in [
            json!({
                "id": "9001", "client_id": "9101", "sender_id": "100", "text": "",
                "time": 1700000300, "kind": "photo", "file_url": "https://cdn.example/s1.jpg",
                "direction": "out", "is_self": true,
                "raw": {"msgId": "9001", "cliMsgId": "9101", "uidFrom": "100", "idTo": send2me_str, "ts": 1700000300000_i64, "msgType": "chat.photo"}
            }),
            json!({
                "id": "9002", "client_id": "9102", "sender_id": "100", "text": "",
                "time": 1700000310, "kind": "video", "file_url": "https://cdn.example/s2.mp4",
                "direction": "out", "is_self": true,
                "raw": {"msgId": "9002", "cliMsgId": "9102", "uidFrom": "100", "idTo": send2me_str, "ts": 1700000310000_i64, "msgType": "chat.video.msg"}
            }),
            json!({
                "id": "9003", "client_id": "9103", "sender_id": "100", "text": "cloud.zip",
                "time": 1700000320, "kind": "file", "file_url": "https://cdn.example/cloud.zip",
                "direction": "out", "is_self": true,
                "raw": {"msgId": "9003", "cliMsgId": "9103", "uidFrom": "100", "idTo": send2me_str, "ts": 1700000320000_i64, "msgType": "share.file"}
            }),
            json!({
                "id": "9004", "client_id": "9104", "sender_id": "100", "text": "doc https://zalo.me/cloud",
                "time": 1700000330, "kind": "text", "direction": "out", "is_self": true,
                "raw": {"msgId": "9004", "cliMsgId": "9104", "uidFrom": "100", "idTo": send2me_str, "ts": 1700000330000_i64, "msgType": "webchat"}
            }),
            json!({
                "id": "9005", "client_id": "9105", "sender_id": "100", "text": "note only",
                "time": 1700000340, "kind": "text", "direction": "out", "is_self": true,
                "raw": {"msgId": "9005", "cliMsgId": "9105", "uidFrom": "100", "idTo": send2me_str, "ts": 1700000340000_i64, "msgType": "webchat"}
            }),
        ] {
            store.record("user", &send2me_str, &item).unwrap();
        }
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_media_store_preview
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_media_store_preview",
        &cookie,
        r#"{"groupId":"888","limit":10}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["hasMore"], false);
    assert_eq!(b["data"]["medias"].as_array().unwrap().len(), 1);
    assert_eq!(b["data"]["files"].as_array().unwrap().len(), 1);
    assert_eq!(b["data"]["links"].as_array().unwrap().len(), 1);
    assert_eq!(b["data"]["items"].as_array().unwrap().len(), 3);

    // 2. get_personal_media (default "media" + explicit "file")
    let (c, _, b) = send(&app, "POST", "/api/svc/get_personal_media", &cookie, "{}").await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["hasMore"], false);
    assert_eq!(b["data"]["items"].as_array().unwrap().len(), 2);

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_personal_media",
        &cookie,
        r#"{"mediaType":"file","limit":10}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(b["data"]["items"][0]["id"], "9003");

    // 3. get_personal_media_preview
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_personal_media_preview",
        &cookie,
        r#"{"limit":10}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["hasMore"], false);
    assert_eq!(b["data"]["medias"].as_array().unwrap().len(), 2);
    assert_eq!(b["data"]["files"].as_array().unwrap().len(), 1);
    assert_eq!(b["data"]["links"].as_array().unwrap().len(), 1);
    assert_eq!(b["data"]["items"].as_array().unwrap().len(), 4);

    // 4a. remove_personal_media delete_for="me" (9003 -> 118/3)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/remove_personal_media",
        &cookie,
        r#"{"mediaId":"9003","delete_for":"me"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["delete_for"], "me");
    assert_eq!(b["data"]["removed"], json!(["9003"]));

    // 4b. remove_personal_media delete_for="all" (9001 -> 114/2)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/remove_personal_media",
        &cookie,
        r#"{"mediaId":"9001","delete_for":"all"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["data"]["delete_for"], "all");
    assert_eq!(b["data"]["removed"], json!(["9001"]));

    // Verify socket frames target send_to_me_id
    {
        let calls = fake_sock.recorded.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!((calls[0].cmd, calls[0].sub_cmd), (118, 3));
        let del_json: Value = serde_json::from_slice(&calls[0].body).unwrap();
        assert_eq!(del_json["data"][0]["t"], 1);
        assert_eq!(del_json["data"][0]["ti"], DEFAULT_SEND_TO_ME_ID);
        assert_eq!(del_json["data"][0]["gmi"], "9003");
        assert_eq!(del_json["data"][0]["cmi"], "9103");

        assert_eq!(
            (
                calls[1].cmd,
                calls[1].sub_cmd,
                calls[1].msg_type,
                calls[1].destination,
                calls[1].destination_type
            ),
            (114, 2, 2, DEFAULT_SEND_TO_ME_ID as i32, 3)
        );
        assert_eq!(calls[1].body.len(), 28);
        assert_eq!(
            &calls[1].body[0..4],
            &(DEFAULT_SEND_TO_ME_ID as i32).to_le_bytes()
        );
    }

    // Verify local store updated: 9003 deleted, 9001 recalled
    let store = Store::open(&root.0, "100").unwrap();
    let (s2m_hist, _) = store.history("user", &send2me_str, 20, 0, None).unwrap();
    assert!(!s2m_hist.iter().any(|m| m["id"] == "9003"));
    assert!(
        s2m_hist
            .iter()
            .any(|m| m["id"] == "9001" && m["recalled"] == true)
    );
    assert_eq!(
        filter_conversation_media(&s2m_hist, None, 20).unwrap().len(),
        2
    );

    // Validation errors -> 400
    for (act, body) in [
        ("get_media_store_preview", "{}"),
        ("get_personal_media", r#"{"mediaType":"bogus"}"#),
        ("remove_personal_media", "{}"),
    ] {
        let (code, _, _) = send(&app, "POST", &format!("/api/svc/{act}"), &cookie, body).await;
        assert_eq!(code, 400, "{act}");
    }

    fake_sock.peer.abort();
}

#[tokio::test]
async fn e2e_socket_message_status_direct_and_group() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {"202": {"deliver": 1, "seen": 1}, "203": {"deliver": 1, "seen": 0}}
            })),
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {"888": {"202": 2, "203": 1}}
            })),
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {"888": {"202": 2}}
            })),
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_direct_message_status
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_direct_message_status",
        &cookie,
        r#"{"data":["202",{"tId":"203"}]}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["ok"], true);
    assert_eq!(b["data"]["202"]["seen"], 1);
    assert_eq!(b["data"]["203"]["seen"], 0);

    // 2. get_group_message_status (array form with g-prefixed group ID)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_group_message_status",
        &cookie,
        r#"{"groupIdOrItems":[{"tId":"g888","ids":["202","203"]}]}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["ok"], true);
    assert_eq!(b["data"]["888"]["202"], 2);

    // 3. get_group_message_status (single group form)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_group_message_status",
        &cookie,
        r#"{"group_id":"888","memberIds":["202"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["ok"], true);
    assert_eq!(b["data"]["888"]["202"], 2);

    // Validation failures -> 400 without hitting socket
    for (act, body) in [
        ("get_direct_message_status", "{}"),
        ("get_direct_message_status", r#"{"data":[]}"#),
        ("get_group_message_status", "{}"),
        ("get_group_message_status", r#"{"groupIdOrItems":[]}"#),
    ] {
        let (code, _, _) = send(&app, "POST", &format!("/api/svc/{act}"), &cookie, body).await;
        assert_eq!(code, 400, "{act}: {body}");
    }

    let calls = fake_sock.recorded.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        (calls[0].cmd, calls[0].sub_cmd),
        (CMD_GET_DIRECT_MSG_STATUS, SUBCMD_GET_DIRECT_MSG_STATUS)
    );
    assert_eq!(
        calls[0].body,
        build_get_direct_message_status_params(&[202, 203]).unwrap()
    );
    assert_eq!(
        (calls[1].cmd, calls[1].sub_cmd),
        (CMD_GET_GROUP_MSG_STATUS, SUBCMD_GET_GROUP_MSG_STATUS)
    );
    assert_eq!(
        calls[1].body,
        build_get_group_message_status_params(&[(888, vec![202, 203])]).unwrap()
    );
    assert_eq!(
        (calls[2].cmd, calls[2].sub_cmd),
        (CMD_GET_GROUP_MSG_STATUS, SUBCMD_GET_GROUP_MSG_STATUS)
    );
    assert_eq!(
        calls[2].body,
        build_get_group_message_status_params(&[(888, vec![202])]).unwrap()
    );
    fake_sock.peer.abort();
}

#[tokio::test]
async fn e2e_renew_message_link_and_scan_url_not_applicable() {
    let root = Fixture::new();
    let session = session_with_fake_socket_and_http(100, 1, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (action, body) in [
        (
            "renew_message_link",
            r#"{"toId":"202","msgType":32,"msgInfo":{}}"#,
        ),
        ("scan_u_r_l", r#"{"url":"https://example.com/check"}"#),
    ] {
        let (c, _, resp) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, body).await;
        assert_eq!(c, 501, "{action}: {resp}");
        assert_eq!(
            resp["error"], "khong_ap_dung_dien_thoai",
            "{action}: {resp}"
        );
    }
}

#[tokio::test]
async fn e2e_sticker_quote_and_forward_inherit_conversation_ttl_on_wire() {
    fn has_tag8_ttl(body: &[u8], ttl_ms: i64) -> bool {
        let mut pattern = [0_u8; 9];
        pattern[0] = 8_u8;
        pattern[1..].copy_from_slice(&ttl_ms.to_le_bytes());
        body.windows(9).any(|w| w == pattern)
    }

    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    {
        let store = Store::open(&root.0, "100").unwrap();
        store
            .set_conversation_ttl("group", "888", 604_800_000, 1_730_538_900.0)
            .unwrap();
        store
            .set_conversation_ttl("user", "202", 86_400_000, 1_730_538_900.0)
            .unwrap();
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. send_sticker to group 888 (inherits 604_800_000)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        r#"{"type":"group","thread_id":"888","sticker_id":123,"cate_id":45}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 2. quote_message to group 888 (inherits 604_800_000)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        r#"{"type":"group","thread_id":"888","msg_id":"666","qmsg_cli_id":"665","qmsg_owner":"303","text":"tra loi","qmsg_msg_type":"webchat","qmsg":"goc"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 3. forward_message to groups 888 (inherits) & 889 (no TTL)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/forward_message",
        &cookie,
        r#"{"type":"group","dest_thread_ids":["888","889"],"message":"fwd"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 4. forward_message to user 202 (inherits 86_400_000)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/forward_message",
        &cookie,
        r#"{"type":"user","dest_thread_ids":["202"],"message":"fwd dm"}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 5. send_sticker to group 888 with explicit ttl: 0 (does not inherit)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        r#"{"type":"group","thread_id":"888","sticker_id":124,"cate_id":45,"ttl":0}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");

    {
        let calls = fake_sock.recorded.lock().unwrap();
        assert_eq!(calls.len(), 6);
        assert!(has_tag8_ttl(&calls[0].body, 604_800_000_i64));
        assert!(has_tag8_ttl(&calls[1].body, 604_800_000_i64));
        assert!(has_tag8_ttl(&calls[2].body, 604_800_000_i64));
        assert!(!has_tag8_ttl(&calls[3].body, 604_800_000_i64));
        assert_eq!(calls[3].body[2], 1);
        assert!(has_tag8_ttl(&calls[4].body, 86_400_000_i64));
        assert!(!has_tag8_ttl(&calls[5].body, 604_800_000_i64));
    }

    let store = Store::open(&root.0, "100").unwrap();
    let (grp888_hist, _) = store.history("group", "888", 20, 0, None).unwrap();
    assert_eq!(grp888_hist.len(), 4);
    assert_eq!(grp888_hist[0]["ttl"], 604_800_000);
    assert_eq!(grp888_hist[1]["ttl"], 604_800_000);
    assert_eq!(grp888_hist[2]["ttl"], 604_800_000);
    assert_eq!(grp888_hist[3]["ttl"], 604_800_000);

    let (grp889_hist, _) = store.history("group", "889", 20, 0, None).unwrap();
    assert_eq!(grp889_hist.len(), 1);
    assert!(grp889_hist[0]["ttl"].is_null());

    let (dm202_hist, _) = store.history("user", "202", 20, 0, None).unwrap();
    assert_eq!(dm202_hist.len(), 1);
    assert_eq!(dm202_hist[0]["ttl"], 86_400_000);

    fake_sock.peer.abort();
}

#[tokio::test]
async fn ttl_may_chu_dt_nhom_quote_va_forward_ap_han_nhom() {
    fn has_tag8_ttl(body: &[u8], ttl_ms: i64) -> bool {
        let mut pattern = [0_u8; 9];
        pattern[0] = 8_u8;
        pattern[1..].copy_from_slice(&ttl_ms.to_le_bytes());
        body.windows(9).any(|w| w == pattern)
    }

    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    {
        let store = Store::open(&root.0, "100").unwrap();
        store
            .set_conversation_ttl("group", "888", 86_400_000, 1_730_538_900.0)
            .unwrap();
        store
            .set_conversation_ttl("group", "889", 0, 1_730_538_900.0)
            .unwrap();
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        r#"{"type":"group","thread_id":"888","msg_id":"666","qmsg_cli_id":"665","qmsg_owner":"303","text":"tra loi","qmsg_msg_type":"webchat","qmsg":"goc","ttl":30000}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["ttl_ap_dung_ms"], 86_400_000);
    assert_eq!(
        b["ttl_canh_bao"],
        json!({"xin_ms": 30_000, "ap_dung_ms": 86_400_000, "ly_do": "nhom"})
    );
    assert!(b["warning"].as_str().is_some_and(|w| !w.is_empty()));

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/forward_message",
        &cookie,
        r#"{"type":"group","dest_thread_ids":["888","889"],"message":"fwd","ttl":30000}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["ttl_ap_dung_ms"], 86_400_000);
    assert_eq!(
        b["ttl_canh_bao"],
        json!({"xin_ms": 30_000, "ap_dung_ms": 86_400_000, "ly_do": "nhom"})
    );
    assert!(b["warning"].as_str().is_some_and(|w| !w.is_empty()));
    assert_eq!(b["data"]["results"][0]["ttl_ap_dung_ms"], 86_400_000);
    assert_eq!(b["data"]["results"][0]["ttl_canh_bao"]["ly_do"], "nhom");
    assert_eq!(b["data"]["results"][1]["ttl_ap_dung_ms"], 0);
    assert_eq!(b["data"]["results"][1]["ttl_canh_bao"]["ly_do"], "nhom");

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/send_sticker",
        &cookie,
        r#"{"type":"group","thread_id":"888","sticker_id":123,"cate_id":45,"ttl":30000}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["ttl_ap_dung_ms"], 86_400_000);
    assert_eq!(
        b["ttl_canh_bao"],
        json!({"xin_ms": 30_000, "ap_dung_ms": 86_400_000, "ly_do": "nhom"})
    );
    assert!(b["warning"].as_str().is_some_and(|w| !w.is_empty()));

    {
        let calls = fake_sock.recorded.lock().unwrap();
        assert_eq!(calls.len(), 4);
        for (idx, call) in calls.iter().enumerate() {
            assert!(has_tag8_ttl(&call.body, 30_000_i64), "call {idx}");
        }
    }

    let store = Store::open(&root.0, "100").unwrap();
    let (grp888_hist, _) = store.history("group", "888", 20, 0, None).unwrap();
    assert_eq!(grp888_hist.len(), 3);
    for (idx, msg) in grp888_hist.iter().enumerate() {
        assert_eq!(msg["ttl"], 86_400_000, "grp888 msg {idx}");
    }

    let (grp889_hist, _) = store.history("group", "889", 20, 0, None).unwrap();
    assert_eq!(grp889_hist.len(), 1);
    assert!(grp889_hist[0]["ttl"].is_null());

    fake_sock.peer.abort();
}

#[tokio::test]
async fn mobile_msg_quote_separates_reply_ttl_from_qmsg_ttl_and_orders_tag11_before_tag2() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(
        100,
        vec![
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
            FakeSocketReply::RawAck { ret_code: 0, msg_type: 4, body: vec![] },
        ],
    )
    .await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. Group quote with mentions + ttl=30000 (no qmsg_ttl, no tu_xoa_sau)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "group",
            "thread_id": "888",
            "msg_id": "666",
            "qmsg_cli_id": "665",
            "qmsg_owner": "303",
            "qmsg_ts": 1_700_000_000_100_i64,
            "qmsg_msg_type": "webchat",
            "qmsg": "tin goc",
            "text": "@An tra loi",
            "mentions": [{"uid": "303", "name": "An"}],
            "ttl": 30_000
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 2. Group quote with explicit qmsg_ttl=5000 + ttl=30000
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "group",
            "thread_id": "888",
            "msg_id": "667",
            "qmsg_cli_id": "664",
            "qmsg_owner": "303",
            "qmsg_ts": 1_700_000_000_200_i64,
            "qmsg_msg_type": "webchat",
            "qmsg": "tin goc 2",
            "text": "tra loi co qmsg_ttl",
            "qmsg_ttl": 5_000,
            "ttl": 30_000
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 3. 1-1 quote with only ttl=30000 (no qmsg_ttl, no tu_xoa_sau)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "user",
            "thread_id": "202",
            "msg_id": "555",
            "qmsg_cli_id": "554",
            "qmsg_owner": "202",
            "qmsg_ts": 1_700_000_000_300_i64,
            "qmsg_msg_type": "webchat",
            "qmsg": "tin goc 1-1",
            "text": "tra loi 1-1 chi ttl",
            "ttl": 30_000
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");

    // 4. 1-1 quote with ttl=5000 + tu_xoa_sau="90s" (legacy compatibility)
    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/quote_message",
        &cookie,
        json!({
            "type": "user",
            "thread_id": "202",
            "msg_id": "556",
            "qmsg_cli_id": "553",
            "qmsg_owner": "202",
            "qmsg_ts": 1_700_000_000_400_i64,
            "qmsg_msg_type": "webchat",
            "qmsg": "tin goc cu",
            "text": "tra loi 1-1 tu_xoa_sau",
            "ttl": 5_000,
            "tu_xoa_sau": "90s"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");

    {
        let calls = fake_sock.recorded.lock().unwrap();
        assert_eq!(calls.len(), 4);

        // Call 0: Group quote Tag 11 -> Tag 2 (qmsg_ttl=0) -> Tag 8 (30_000)
        let b0 = &calls[0].body;
        let mut pos = 0;
        assert_eq!(read_i16_le(b0, &mut pos), 1);
        assert_eq!(b0[pos], 3);
        pos += 1;
        assert_eq!(b0[pos], 11);
        pos += 1;
        assert_eq!(read_u16_le(b0, &mut pos), 1);
        assert_eq!(b0[pos] as i8, 0);
        pos += 1;
        assert_eq!(read_i16_le(b0, &mut pos), 0);
        assert_eq!(read_i16_le(b0, &mut pos), 3);
        assert_eq!(read_i32_le(b0, &mut pos), 303);
        assert_eq!(b0[pos], 2);
        pos += 1;
        assert_eq!(read_i32_le(b0, &mut pos), 303);
        assert_eq!(read_i64_le(b0, &mut pos), 665);
        assert_eq!(read_i64_le(b0, &mut pos), 666);
        assert_eq!(read_i64_le(b0, &mut pos), 1_700_000_000_100);
        assert_eq!(read_i16_le(b0, &mut pos), 1);
        assert_eq!(read_str_u16(b0, &mut pos), "tin goc");
        assert_eq!(read_str_u16(b0, &mut pos), "");
        assert_eq!(read_i64_le(b0, &mut pos), 0);
        assert_eq!(b0[pos], 8);
        pos += 1;
        assert_eq!(read_i64_le(b0, &mut pos), 30_000);
        assert_eq!(&b0[pos..], b"@An tra loi");

        // Call 1: Group quote Tag 2 (qmsg_ttl=5_000) -> Tag 8 (30_000)
        let b1 = &calls[1].body;
        pos = 0;
        assert_eq!(read_i16_le(b1, &mut pos), 1);
        assert_eq!(b1[pos], 2);
        pos += 1;
        assert_eq!(b1[pos], 2);
        pos += 1;
        assert_eq!(read_i32_le(b1, &mut pos), 303);
        assert_eq!(read_i64_le(b1, &mut pos), 664);
        assert_eq!(read_i64_le(b1, &mut pos), 667);
        assert_eq!(read_i64_le(b1, &mut pos), 1_700_000_000_200);
        assert_eq!(read_i16_le(b1, &mut pos), 1);
        assert_eq!(read_str_u16(b1, &mut pos), "tin goc 2");
        assert_eq!(read_str_u16(b1, &mut pos), "");
        assert_eq!(read_i64_le(b1, &mut pos), 5_000);
        assert_eq!(b1[pos], 8);
        pos += 1;
        assert_eq!(read_i64_le(b1, &mut pos), 30_000);
        assert_eq!(&b1[pos..], b"tra loi co qmsg_ttl");

        // Call 2: 1-1 quote Tag 7 -> Tag 5 -> Tag 2 (qmsg_ttl=0) -> Tag 8 (30_000) -> Tag 1
        let b2 = &calls[2].body;
        pos = 0;
        assert_eq!(read_i16_le(b2, &mut pos), 41);
        assert_eq!(b2[pos], 4);
        pos += 1;
        assert_eq!(b2[pos], 7);
        pos += 1 + 1 + 8 + 4;
        let _ext2 = read_str_i32(b2, &mut pos);
        assert_eq!(b2[pos], 5);
        pos += 1;
        assert_eq!(read_i32_le(b2, &mut pos), 3);
        let _ref2 = read_str_i32(b2, &mut pos);
        assert_eq!(b2[pos], 2);
        pos += 1;
        assert_eq!(read_i32_le(b2, &mut pos), 202);
        assert_eq!(read_i64_le(b2, &mut pos), 554);
        assert_eq!(read_i64_le(b2, &mut pos), 555);
        assert_eq!(read_i64_le(b2, &mut pos), 1_700_000_000_300);
        assert_eq!(read_i16_le(b2, &mut pos), 1);
        assert_eq!(read_str_u16(b2, &mut pos), "tin goc 1-1");
        assert_eq!(read_str_u16(b2, &mut pos), "");
        assert_eq!(read_i64_le(b2, &mut pos), 0);
        assert_eq!(b2[pos], 8);
        pos += 1;
        assert_eq!(read_i64_le(b2, &mut pos), 30_000);
        assert_eq!(b2[pos], 1);
        pos += 1;
        let iv2: &[u8; 16] = b2[pos..pos + 16].try_into().unwrap();
        pos += 16;
        let ct_len2 = read_u16_le(b2, &mut pos) as usize;
        let plain2 = aes_cbc_decrypt(&[0x22_u8; 16], iv2, &b2[pos..pos + ct_len2]).unwrap();
        assert_eq!(String::from_utf8(plain2).unwrap(), "tra loi 1-1 chi ttl");
        assert_eq!(pos + ct_len2, b2.len());

        // Call 3: 1-1 quote Tag 7 -> Tag 5 -> Tag 2 (qmsg_ttl=5_000) -> Tag 8 (90_000) -> Tag 1
        let b3 = &calls[3].body;
        pos = 0;
        assert_eq!(read_i16_le(b3, &mut pos), 41);
        assert_eq!(b3[pos], 4);
        pos += 1;
        assert_eq!(b3[pos], 7);
        pos += 1 + 1 + 8 + 4;
        let _ext3 = read_str_i32(b3, &mut pos);
        assert_eq!(b3[pos], 5);
        pos += 1;
        assert_eq!(read_i32_le(b3, &mut pos), 3);
        let _ref3 = read_str_i32(b3, &mut pos);
        assert_eq!(b3[pos], 2);
        pos += 1;
        assert_eq!(read_i32_le(b3, &mut pos), 202);
        assert_eq!(read_i64_le(b3, &mut pos), 553);
        assert_eq!(read_i64_le(b3, &mut pos), 556);
        assert_eq!(read_i64_le(b3, &mut pos), 1_700_000_000_400);
        assert_eq!(read_i16_le(b3, &mut pos), 1);
        assert_eq!(read_str_u16(b3, &mut pos), "tin goc cu");
        assert_eq!(read_str_u16(b3, &mut pos), "");
        assert_eq!(read_i64_le(b3, &mut pos), 5_000);
        assert_eq!(b3[pos], 8);
        pos += 1;
        assert_eq!(read_i64_le(b3, &mut pos), 90_000);
        assert_eq!(b3[pos], 1);
        pos += 1;
        let iv3: &[u8; 16] = b3[pos..pos + 16].try_into().unwrap();
        pos += 16;
        let ct_len3 = read_u16_le(b3, &mut pos) as usize;
        let plain3 = aes_cbc_decrypt(&[0x22_u8; 16], iv3, &b3[pos..pos + ct_len3]).unwrap();
        assert_eq!(
            String::from_utf8(plain3).unwrap(),
            "tra loi 1-1 tu_xoa_sau"
        );
        assert_eq!(pos + ct_len3, b3.len());
    }

    fake_sock.peer.abort();
}

#[tokio::test]
async fn get_conversation_media_pages_past_500_texts_and_sets_has_more() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(100, vec![]).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    {
        let store = Store::open(&root.0, "100").unwrap();
        for (idx, (id, ts_sec)) in [
            ("9000", 1_700_000_000_i64),
            ("9001", 1_700_000_001_i64),
        ]
        .into_iter()
        .enumerate()
        {
            store
                .record(
                    "group",
                    "999",
                    &json!({
                        "id": id,
                        "client_id": format!("901{idx}"),
                        "sender_id": "100",
                        "text": "",
                        "time": ts_sec,
                        "kind": "photo",
                        "file_url": format!("https://cdn.example/{id}.jpg"),
                        "direction": "out",
                        "is_self": true,
                        "raw": {
                            "msgId": id,
                            "cliMsgId": format!("901{idx}"),
                            "uidFrom": "100",
                            "idTo": "999",
                            "ts": ts_sec * 1000_i64,
                            "msgType": "chat.photo",
                        },
                    }),
                )
                .unwrap();
        }
        for i in 0_i64..500_i64 {
            let id = format!("91{i:03}");
            let cli_id = format!("92{i:03}");
            let ts_sec = 1_700_000_002_i64 + i;
            store
                .record(
                    "group",
                    "999",
                    &json!({
                        "id": id,
                        "client_id": cli_id,
                        "sender_id": "100",
                        "text": format!("msg {i}"),
                        "time": ts_sec,
                        "kind": "text",
                        "direction": "out",
                        "is_self": true,
                        "raw": {
                            "msgId": id,
                            "cliMsgId": cli_id,
                            "uidFrom": "100",
                            "idTo": "999",
                            "ts": ts_sec * 1000_i64,
                            "msgType": "webchat",
                        },
                    }),
                )
                .unwrap();
        }
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"groupId":"999","limit":50}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    let items = b["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], "9001");
    assert_eq!(items[1]["id"], "9000");
    assert_eq!(b["data"]["hasMore"], false);

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"groupId":"999","mediaType":"photo","limit":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    let items = b["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "9001");
    assert_eq!(b["data"]["hasMore"], true);

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_media_store_preview",
        &cookie,
        r#"{"groupId":"999","limit":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{b}");
    let medias = b["data"]["medias"].as_array().unwrap();
    assert_eq!(medias.len(), 1);
    assert_eq!(medias[0]["id"], "9001");
    assert_eq!(b["data"]["hasMore"], true);

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{}"#,
    )
    .await;
    assert_eq!(c, 400, "{b}");

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"groupId":"999","mediaType":"bogus"}"#,
    )
    .await;
    assert_eq!(c, 400, "{b}");

    fake_sock.peer.abort();
}

#[tokio::test]
async fn get_conversation_media_and_personal_media_honor_last_id_cursors() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(100, vec![]).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    {
        let store = Store::open(&root.0, "100").unwrap();
        for (idx, (id, ts_sec)) in [
            ("9000", 1_700_000_000_i64),
            ("9001", 1_700_000_001_i64),
        ]
        .into_iter()
        .enumerate()
        {
            store
                .record(
                    "group",
                    "999",
                    &json!({
                        "id": id,
                        "client_id": format!("901{idx}"),
                        "sender_id": "100",
                        "text": "",
                        "time": ts_sec,
                        "kind": "photo",
                        "file_url": format!("https://cdn.example/{id}.jpg"),
                        "direction": "out",
                        "is_self": true,
                        "raw": {
                            "msgId": id,
                            "cliMsgId": format!("901{idx}"),
                            "uidFrom": "100",
                            "idTo": "999",
                            "ts": ts_sec * 1000_i64,
                            "msgType": "chat.photo",
                        },
                    }),
                )
                .unwrap();
        }
        let s2m = DEFAULT_SEND_TO_ME_ID.to_string();
        for (idx, (id, ts_sec)) in [
            ("9500", 1_700_000_010_i64),
            ("9501", 1_700_000_011_i64),
        ]
        .into_iter()
        .enumerate()
        {
            store
                .record(
                    "user",
                    &s2m,
                    &json!({
                        "id": id,
                        "client_id": format!("951{idx}"),
                        "sender_id": "100",
                        "text": "",
                        "time": ts_sec,
                        "kind": "photo",
                        "file_url": format!("https://cdn.example/{id}.jpg"),
                        "direction": "out",
                        "is_self": true,
                        "raw": {
                            "msgId": id,
                            "cliMsgId": format!("951{idx}"),
                            "uidFrom": "100",
                            "idTo": s2m,
                            "ts": ts_sec * 1000_i64,
                            "msgType": "chat.photo",
                        },
                    }),
                )
                .unwrap();
        }
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (payload, expected_ids, expected_has_more) in [
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1}"#,
            vec!["9001"],
            true,
        ),
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1,"lastId":"9001"}"#,
            vec!["9000"],
            false,
        ),
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1,"lastFetchId":9001}"#,
            vec!["9000"],
            false,
        ),
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1,"lastId":"0","lastFetchId":"9001"}"#,
            vec!["9000"],
            false,
        ),
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1,"last_id":"9001"}"#,
            vec!["9000"],
            false,
        ),
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1,"lastId":"9000"}"#,
            Vec::<&str>::new(),
            false,
        ),
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1,"lastId":"missing"}"#,
            Vec::<&str>::new(),
            false,
        ),
    ] {
        let (c, _, b) = send(
            &app,
            "POST",
            "/api/svc/get_conversation_media",
            &cookie,
            payload,
        )
        .await;
        assert_eq!(c, 200, "{payload} => {b}");
        let ids: Vec<&str> = b["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, expected_ids, "{payload}");
        assert_eq!(b["data"]["hasMore"], expected_has_more, "{payload}");
    }

    let (c, _, b) = send(
        &app,
        "POST",
        "/api/svc/get_conversation_media",
        &cookie,
        r#"{"groupId":"999","mediaType":"photo","limit":1,"lastId":true}"#,
    )
    .await;
    assert_eq!(c, 400, "{b}");

    for (payload, expected_ids, expected_has_more) in [
        (r#"{"mediaType":"photo","limit":1}"#, vec!["9501"], true),
        (
            r#"{"mediaType":"photo","limit":1,"lastFetchId":"9501"}"#,
            vec!["9500"],
            false,
        ),
    ] {
        let (c, _, b) = send(
            &app,
            "POST",
            "/api/svc/get_personal_media",
            &cookie,
            payload,
        )
        .await;
        assert_eq!(c, 200, "{payload} => {b}");
        let ids: Vec<&str> = b["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, expected_ids, "{payload}");
        assert_eq!(b["data"]["hasMore"], expected_has_more, "{payload}");
    }

    fake_sock.peer.abort();
}

#[tokio::test]
async fn get_conversation_media_cursor_ignores_newer_message_client_id_collision() {
    let root = Fixture::new();
    let (port, fake_sock) = spawn_msg_fake_socket(100, vec![]).await;
    let session = session_with_fake_socket_and_http(100, port, None, &[]);
    seed_mobile_account(&root, session);

    {
        let store = Store::open(&root.0, "100").unwrap();
        for (idx, (id, ts_sec)) in [
            ("9000", 1_700_000_000_i64),
            ("9001", 1_700_000_001_i64),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(store
                .record(
                    "group",
                    "999",
                    &json!({
                        "id": id,
                        "global_msg_id": id,
                        "client_id": format!("901{idx}"),
                        "sender_id": "100",
                        "text": "",
                        "time": ts_sec,
                        "kind": "photo",
                        "file_url": format!("https://cdn.example/{id}.jpg"),
                        "direction": "out",
                        "is_self": true,
                        "raw": {
                            "msgId": id,
                            "cliMsgId": format!("901{idx}"),
                            "uidFrom": "100",
                            "idTo": "999",
                            "ts": ts_sec * 1000_i64,
                            "msgType": "chat.photo",
                        },
                    }),
                )
                .unwrap());
        }
        assert!(store
            .record(
                "group",
                "999",
                &json!({
                    "id": "9002",
                    "global_msg_id": "9002",
                    "client_id": "9001",
                    "sender_id": "200",
                    "text": "tin chu trung client_id",
                    "time": 1_700_000_002_i64,
                    "kind": "text",
                    "direction": "in",
                    "is_self": false,
                    "raw": {
                        "msgId": "9002",
                        "cliMsgId": "9001",
                        "uidFrom": "200",
                        "idTo": "999",
                        "ts": 1_700_000_002_000_i64,
                        "msgType": "webchat",
                    },
                }),
            )
            .unwrap());
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    for (payload, expected_ids, expected_has_more) in [
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1}"#,
            vec!["9001"],
            true,
        ),
        (
            r#"{"groupId":"999","mediaType":"photo","limit":1,"lastId":"9001"}"#,
            vec!["9000"],
            false,
        ),
    ] {
        let (c, _, b) = send(
            &app,
            "POST",
            "/api/svc/get_conversation_media",
            &cookie,
            payload,
        )
        .await;
        assert_eq!(c, 200, "{payload} => {b}");
        let ids: Vec<&str> = b["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, expected_ids, "{payload}");
        assert_eq!(b["data"]["hasMore"], expected_has_more, "{payload}");
    }

    fake_sock.peer.abort();
}
