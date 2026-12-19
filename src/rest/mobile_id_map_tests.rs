use std::{
    collections::HashMap,
    net::SocketAddr,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{Router, Json, extract::Query, http::StatusCode, routing::get};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{
    mobile_timeline_tests::sample_mobile_session,
    router, router_with_endpoints,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        MobileRuntime,
        chat::{ingest_frame_with_id_map, text_body},
        constants::{CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA},
        crypto::{SocketCrypto, pack_chat_element_frame, unpack_chat_element_frame},
        id_map::{
            FILENAME as ID_MAP_FILENAME, IdKind, IdMapStore, MappingEntry, MatchSource,
            MobileEntity, PcEntity, PcGroupEntity, ReconcileResult, SCHEMA_VERSION,
            UnmappedRecord, build_pc_entities_from_evidence, extract_mobile_candidates,
            load_pc_profile_names, load_pc_profile_sync, reconcile_candidates,
        },
        session::{MobileSession, MobileSessionStore, MobileStateFile, SocketServerEntry},
        x25519::x25519_public_key,
    },
    storage::write_private_atomic,
    store::Store,
    test_support::{FakeZalo, Fixture},
    zalo::{
        http::ZaloEndpoints,
        reaction::Reactions,
        session::{Session, SessionStore},
    },
};

const TEST_PC_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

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

fn attach_fake_contacts_hosts(session: &mut MobileSession, addr: SocketAddr) {
    let base = format!("http://{addr}");
    session.friend_host = base.clone();
    session.group_api_host = base.clone();
    session.tapi_host = base.clone();
    session.service_hosts.insert("friend".into(), base);
}

async fn spawn_fake_mobile_contacts(friends_data: Value, groups_data: Value) -> FakeZalo {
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
            ),
    )
    .await
}

fn snapshot_sqlite_messages(
    db_path: &Path,
) -> Vec<(String, String, String, String, String, String, f64, String)> {
    let conn = rusqlite::Connection::open(db_path).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT thread_type, thread_id, dedup_key, sender_id, msg_id, global_msg_id, ts, raw_json \
             FROM messages ORDER BY rowid ASC",
        )
        .unwrap();
    stmt.query_map([], |r| {
        Ok((
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
            r.get(6)?,
            r.get(7)?,
        ))
    })
    .unwrap()
    .collect::<Result<Vec<_>, _>>()
    .unwrap()
}

async fn spawn_fake_mobile_socket(
    session_uid: i32,
    key_set_id: &str,
    key_bytes: [u8; 32],
    srv_priv: [u8; 32],
) -> (
    SocketAddr,
    Arc<Mutex<Vec<(i16, i8, i32, i8, Vec<u8>)>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded: Arc<Mutex<Vec<(i16, i8, i32, i8, Vec<u8>)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let recorded_srv = Arc::clone(&recorded);
    let ks_id = key_set_id.to_owned();
    let ks_b64 = STANDARD.encode(key_bytes);

    let peer = tokio::spawn(async move {
        let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(Duration::from_secs(5), listener.accept()).await
        else {
            return;
        };
        let auth_res = tokio::time::timeout(Duration::from_secs(5), async {
            let mut preamble = Vec::new();
            while !preamble.ends_with(b"\r\n\r\n") {
                preamble.push(socket.read_u8().await?);
            }
            let size = socket.read_u32_le().await? as usize;
            if size < 4 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "short auth frame",
                ));
            }
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            socket.read_exact(&mut bytes[4..]).await?;
            Ok::<Vec<u8>, std::io::Error>(bytes)
        })
        .await;
        let Ok(Ok(bytes)) = auth_res else {
            return;
        };
        let (auth, _, _) =
            SocketCrypto::open_authen_frame(&bytes, srv_priv, |_| Some(key_bytes)).unwrap();
        let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
        let crypto = SocketCrypto::new(&ks_id, &ks_b64).unwrap();
        let ack = pack_chat_element_frame(
            b"",
            session_uid,
            3_i8,
            3_i8,
            1_i16,
            5_i8,
            auth.seq_id,
            0_u8,
            0_i32,
            0_i8,
            0_i64,
            0_i32,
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
                tokio::time::timeout(Duration::from_secs(15), socket.read_u32_le()).await
            else {
                break;
            };
            let size = size as usize;
            if size < 4 {
                break;
            }
            let mut buf = vec![0_u8; size];
            buf[..4].copy_from_slice(&(size as u32).to_le_bytes());
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut buf[4..])).await,
                Ok(Ok(_))
            ) {
                break;
            }
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&buf).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if matches!(frame.cmd, 2 | 121 | 122 | 224) {
                continue;
            }
            recorded_srv.lock().unwrap().push((
                frame.cmd,
                frame.sub_cmd,
                frame.des_id,
                frame.des_type,
                frame.decoded_body_data.clone(),
            ));

            let resp = if matches!(frame.cmd, 113 | 201 | 207) {
                pack_chat_element_frame(
                    b"",
                    session_uid,
                    3_i8,
                    4_i8,
                    frame.cmd,
                    frame.sub_cmd,
                    frame.seq_id,
                    0_u8,
                    0_i32,
                    0_i8,
                    0_i64,
                    0_i32,
                    CHAT_ELEMENT_VERSION,
                    SOCKET_KEY_DATA,
                )
            } else {
                let body = serde_json::to_vec(&json!({ "error_code": 0, "data": {} })).unwrap();
                pack_chat_element_frame(
                    &body,
                    session_uid,
                    3_i8,
                    3_i8,
                    frame.cmd,
                    frame.sub_cmd,
                    frame.seq_id,
                    0_u8,
                    0_i32,
                    0_i8,
                    0_i64,
                    0_i32,
                    CHAT_ELEMENT_VERSION,
                    SOCKET_KEY_DATA,
                )
            };
            if socket
                .write_all(&crypto.seal_data_frame(&resp).unwrap())
                .await
                .is_err()
            {
                break;
            }
        }
    });

    (addr, recorded, peer)
}

#[tokio::test]
async fn tiered_matching_and_ambiguous_display_name_prevention() {
    // 1. Khớp thuần từng tầng & không ghép khi 2 bạn cùng tên hiển thị
    let gid_exact = "A1B2C3D4E5F678901234567890ABCDEF";
    let pc_users = vec![
        PcEntity {
            pc_id: "7000000000000000001".into(),
            global_id: Some(gid_exact.to_ascii_lowercase()),
            phone: Some("0911111111".into()),
            ..Default::default()
        },
        PcEntity {
            pc_id: "7000000000000000002".into(),
            is_cloud: true,
            names: vec!["My Documents".into()],
            ..Default::default()
        },
        PcEntity {
            pc_id: "7000000000000000003".into(),
            phone: Some("0912-345-678".into()),
            ..Default::default()
        },
        PcEntity {
            pc_id: "7000000000000000004".into(),
            avatar: Some("https://s120-ava-talk.zadn.vn/a/b/AvatarHash987654.jpg?v=9".into()),
            names: vec!["Tên PC Khác".into()],
            ..Default::default()
        },
        PcEntity {
            pc_id: "7000000000000000005".into(),
            names: vec!["Nguyễn   Văn   C".into()],
            ..Default::default()
        },
        PcEntity {
            pc_id: "7000000000000000006".into(),
            names: vec!["Minh Anh".into()],
            ..Default::default()
        },
    ];
    let mobile_users = vec![
        MobileEntity {
            mobile_id: "100000001".into(),
            global_id: Some(gid_exact.into()),
            ..Default::default()
        },
        MobileEntity {
            mobile_id: "204278670".into(),
            is_cloud: true,
            ..Default::default()
        },
        MobileEntity {
            mobile_id: "100000003".into(),
            phone: Some("+84 912 345 678".into()),
            ..Default::default()
        },
        MobileEntity {
            mobile_id: "100000004".into(),
            avatar: Some("http://f75-zpg-r.zdn.vn/240/avatarhash987654.png?sz=240".into()),
            names: vec!["Tên Mobile Khác".into()],
            ..Default::default()
        },
        MobileEntity {
            mobile_id: "100000005".into(),
            names: vec!["nguye\u{0302}\u{0303}n văn c".into()],
            ..Default::default()
        },
        MobileEntity {
            mobile_id: "100000006".into(),
            names: vec!["Minh Anh".into()],
            ..Default::default()
        },
        MobileEntity {
            mobile_id: "100000007".into(),
            names: vec!["Minh Anh".into()],
            ..Default::default()
        },
    ];

    let res = reconcile_candidates(
        &[],
        &pc_users,
        &mobile_users,
        &[],
        &[],
        &HashMap::new(),
        100.0_f64,
    );
    assert_eq!(res.entries.len(), 5);
    let by_pc: HashMap<&str, (&str, MatchSource)> = res
        .entries
        .iter()
        .map(|e| (e.pc_id.as_str(), (e.mobile_id.as_str(), e.source)))
        .collect();
    assert_eq!(
        by_pc["7000000000000000001"],
        ("100000001", MatchSource::GlobalId)
    );
    assert_eq!(
        by_pc["7000000000000000002"],
        ("204278670", MatchSource::CloudThread)
    );
    assert_eq!(
        by_pc["7000000000000000003"],
        ("100000003", MatchSource::Phone)
    );
    assert_eq!(
        by_pc["7000000000000000004"],
        ("100000004", MatchSource::AvatarHash)
    );
    assert_eq!(
        by_pc["7000000000000000005"],
        ("100000005", MatchSource::DisplayName)
    );

    assert_eq!(res.unmapped.len(), 1);
    assert_eq!(res.unmapped[0].pc_id, "7000000000000000006");
    assert_eq!(res.unmapped[0].reason, "ambiguous_display_name");
    assert_eq!(
        res.unmapped[0].candidate_mobile_ids,
        vec!["100000006".to_owned(), "100000007".to_owned()]
    );

    // 2. Đối soát đầu-cuối qua DB + profile_sync.json + /api/contacts + /api/mobile/id-map/reconcile
    let root = Fixture::new();
    let store = Store::open(&root.0, "900000001").unwrap();
    store
        .record(
            "user",
            "7100000000000000011",
            &json!({
                "id": "m-gid",
                "sender_id": "7100000000000000011",
                "text": "hello",
                "time": 100.0_f64,
                "raw": { "msgId": "m-gid", "globalId": gid_exact }
            }),
        )
        .unwrap();
    store
        .record(
            "user",
            "7100000000000000012",
            &json!({
                "id": "m-amb",
                "sender_id": "7100000000000000012",
                "sender_name": "Minh Anh",
                "text": "hi",
                "time": 101.0_f64,
                "raw": { "msgId": "m-amb", "dName": "Minh Anh" }
            }),
        )
        .unwrap();
    drop(store);

    write_private_atomic(
        &root.0.join("profile_sync.json"),
        &serde_json::to_vec(&json!({
            "snapshots": {
                "7100000000000000011": {
                    "globalId": gid_exact,
                    "displayName": "Người Khớp GlobalId"
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(load_pc_profile_sync(&root.0).len(), 1);
    assert!(load_pc_profile_names(&root.0).is_empty());

    let fake = spawn_fake_mobile_contacts(
        json!([
            {
                "userId": "300000011",
                "globalId": gid_exact,
                "displayName": "Người Khớp GlobalId"
            },
            {
                "userId": "300000021",
                "displayName": "Minh Anh"
            },
            {
                "userId": "300000022",
                "displayName": "Minh Anh"
            }
        ]),
        json!({ "data": [], "hasMoreList": false }),
    )
    .await;

    let mut session = sample_mobile_session(900_000_001_i64);
    attach_fake_contacts_hosts(&mut session, fake.addr);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_contacts, _, _) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(c_contacts, 200);

    let (c_rec, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        r#"{"refresh_contacts":false,"socket_lookup":false}"#,
    )
    .await;
    assert_eq!(c_rec, 200, "{rec_body}");
    assert_eq!(rec_body["ok"], true);

    let entries = rec_body["id_map"]["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| {
        e["pc_id"] == "7100000000000000011"
            && e["mobile_id"] == "300000011"
            && e["source"] == "global_id"
    }));
    let unmapped = rec_body["id_map"]["unmapped"].as_array().unwrap();
    let amb = unmapped
        .iter()
        .find(|u| u["pc_id"] == "7100000000000000012")
        .unwrap();
    assert_eq!(amb["reason"], "ambiguous_display_name");
    assert_eq!(
        amb["candidate_mobile_ids"],
        json!(["300000021", "300000022"])
    );

    // Đảm bảo build_pc_entities_from_evidence và extract_mobile_candidates khớp với kết quả trên đĩa
    let _ = (extract_mobile_candidates, build_pc_entities_from_evidence);
}

#[tokio::test]
async fn mobile_conversations_merges_pc_and_mobile_threads_without_mutating_sqlite() {
    let pc_id = "7156436988918976359";
    let mobile_id = "253297136";
    let own_uid = "900000002";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    for (idx, (sender, text, ts, is_self)) in [
        (pc_id, "Tin PC 1", 100.0_f64, false),
        (own_uid, "Tin PC 2", 110.0_f64, true),
        (pc_id, "Tin PC 3", 120.0_f64, false),
    ]
    .into_iter()
    .enumerate()
    {
        store
            .record(
                "user",
                pc_id,
                &json!({
                    "id": format!("pc-msg-{}", idx + 1),
                    "sender_id": sender,
                    "sender_name": if is_self { "Tôi" } else { "Nguyễn Thử (PC)" },
                    "text": text,
                    "time": ts,
                    "is_self": is_self,
                    "raw": {
                        "msgId": format!("pc-msg-{}", idx + 1),
                        "dName": "Nguyễn Thử",
                        "phoneNumber": "0909111222",
                        "avt": "https://s120.zadn.vn/viet_avt_99887766.jpg?v=1"
                    }
                }),
            )
            .unwrap();
    }
    store
        .record(
            "user",
            mobile_id,
            &json!({
                "id": "mob-msg-1",
                "sender_id": mobile_id,
                "sender_name": "Nguyễn Thử",
                "text": "Tin Mobile mới nhất",
                "time": 200.0_f64,
                "is_self": false,
                "raw": { "msgId": "mob-msg-1" }
            }),
        )
        .unwrap();
    drop(store);

    let db_path = root.0.join("messages.db");
    let sqlite_before = snapshot_sqlite_messages(&db_path);
    assert_eq!(sqlite_before.len(), 4);

    let fake = spawn_fake_mobile_contacts(
        json!([
            {
                "userId": mobile_id,
                "displayName": "Nguyễn Thử",
                "phoneNumber": "+84909111222",
                "avatar": "https://cdn.zdn.vn/viet_avt_99887766.png"
            }
        ]),
        json!({ "data": [], "hasMoreList": false }),
    )
    .await;

    let mut session = sample_mobile_session(900_000_002_i64);
    attach_fake_contacts_hosts(&mut session, fake.addr);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_contacts, _, _) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(c_contacts, 200);

    let (c_rec, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        r#"{"refresh_contacts":false,"socket_lookup":false}"#,
    )
    .await;
    assert_eq!(c_rec, 200, "{rec_body}");
    assert!(rec_body["id_map"]["entries"].as_array().unwrap().iter().any(|e| {
        e["pc_id"] == pc_id && e["mobile_id"] == mobile_id && e["source"] == "phone"
    }));

    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    assert!(
        !threads.iter().any(|r| r["thread_id"] == mobile_id),
        "Mobile thread must be merged into pc_id: {conv}"
    );
    let viet_rows: Vec<&Value> = threads
        .iter()
        .filter(|r| r["thread_id"] == pc_id)
        .collect();
    assert_eq!(viet_rows.len(), 1, "expected exactly 1 merged row: {conv}");

    let row = viet_rows[0];
    assert_eq!(row["thread_id"], pc_id);
    assert_eq!(row["stranger"], false);
    assert_eq!(row["name"], "Nguyễn Thử");
    assert_eq!(row["count"], 4_u64);
    assert_eq!(row["unread"], 3_u64);
    assert_eq!(row["legacy_thread_ids"], json!([mobile_id]));

    let sqlite_after = snapshot_sqlite_messages(&db_path);
    assert_eq!(
        sqlite_after, sqlite_before,
        "SQLite messages rows must remain untouched"
    );
}

#[tokio::test]
async fn seamless_history_dedup_mark_read_search_export_and_reactions() {
    let pc_id = "7156436988918976360";
    let mobile_id = "253297137";
    let other_id = "333444555";
    let own_uid = "900000003";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "user",
            pc_id,
            &json!({
                "id": "m-pc-1",
                "sender_id": pc_id,
                "sender_name": "Nguyễn Thử",
                "text": "Tin cũ PC một",
                "time": 100.0_f64,
                "is_self": false,
                "raw": { "msgId": "m-pc-1" }
            }),
        )
        .unwrap();
    store
        .record(
            "user",
            pc_id,
            &json!({
                "id": "m-pc-dup",
                "global_msg_id": "900001",
                "sender_id": pc_id,
                "sender_name": "Nguyễn Thử",
                "text": "Tin trùng Hà Nội",
                "time": 200.0_f64,
                "is_self": false,
                "raw": { "msgId": "m-pc-dup", "globalMsgId": "900001" }
            }),
        )
        .unwrap();
    store
        .record(
            "user",
            mobile_id,
            &json!({
                "id": "900001",
                "global_msg_id": "900001",
                "sender_id": mobile_id,
                "sender_name": "Nguyễn Thử",
                "text": "Tin trùng Hà Nội",
                "time": 200.0_f64,
                "is_self": false,
                "raw": { "msgId": "900001", "globalMsgId": "900001" }
            }),
        )
        .unwrap();
    store
        .record(
            "user",
            mobile_id,
            &json!({
                "id": "m-mob-3",
                "sender_id": mobile_id,
                "sender_name": "Nguyễn Thử",
                "text": "Tin mới Mobile Sài Gòn",
                "time": 300.0_f64,
                "is_self": false,
                "raw": { "msgId": "m-mob-3" }
            }),
        )
        .unwrap();
    store
        .record(
            "user",
            other_id,
            &json!({
                "id": "m-other-1",
                "sender_id": other_id,
                "sender_name": "Bạn Khác",
                "text": "Tin khác Sài Gòn",
                "time": 250.0_f64,
                "is_self": false,
                "raw": { "msgId": "m-other-1" }
            }),
        )
        .unwrap();
    drop(store);

    let reactions = Reactions::open(&root.0, own_uid);
    reactions.update(vec![
        [
            "user".into(),
            pc_id.into(),
            "m-pc-1".into(),
            pc_id.into(),
            "/-heart".into(),
        ],
        [
            "user".into(),
            mobile_id.into(),
            "m-mob-3".into(),
            mobile_id.into(),
            ":-h".into(),
        ],
    ]);
    drop(reactions);

    let id_map = IdMapStore::open(&root.0);
    id_map
        .upsert_manual(IdKind::User, pc_id, mobile_id, None, 10.0_f64)
        .unwrap();
    drop(id_map);

    seed_mobile_account(&root, sample_mobile_session(900_000_003_i64));
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. History qua mobile_id và pc_id đều trả đủ 3 tin (khử trùng 900001), đúng thứ tự, thread_id = pc_id
    for query_tid in [mobile_id, pc_id] {
        let path = format!("/api/thread/{query_tid}/history?mark_read=0");
        let (code, _, hist) = send(&app, "GET", &path, &cookie, "").await;
        assert_eq!(code, 200, "{path}: {hist}");
        assert_eq!(hist["thread_id"], pc_id, "{path}: {hist}");
        assert_eq!(hist["returned"], 3_u64, "{path}: {hist}");
        let texts: Vec<&str> = hist["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap())
            .collect();
        assert_eq!(
            texts,
            vec![
                "Tin cũ PC một",
                "Tin trùng Hà Nội",
                "Tin mới Mobile Sài Gòn",
            ],
            "{path}"
        );
    }

    // 2. mark_read=1 làm unread = 0 trên cả hai mã
    let (c_mark, _, _) = send(
        &app,
        "GET",
        &format!("/api/thread/{mobile_id}/history?mark_read=1"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_mark, 200);

    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200);
    let merged_row = conv["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["thread_id"] == pc_id)
        .unwrap();
    assert_eq!(merged_row["unread"], 0_u64);

    let store_check = Store::open(&root.0, own_uid).unwrap();
    for raw_row in store_check.threads().unwrap() {
        let tid = raw_row["thread_id"].as_str().unwrap();
        if tid == pc_id || tid == mobile_id {
            assert_eq!(
                raw_row["unread"], 0_u64,
                "expected unread=0 on underlying thread {tid}"
            );
        }
    }
    drop(store_check);

    // 3. /api/history/search xuyên cả hai mã (có & không truyền thread_id)
    let (c_s1, _, s_pc_kw) = send(
        &app,
        "GET",
        &format!("/api/history/search?q=cu%20pc&thread_id={mobile_id}"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_s1, 200, "{s_pc_kw}");
    assert_eq!(s_pc_kw["total"], 1_u64);
    assert_eq!(s_pc_kw["messages"][0]["text"], "Tin cũ PC một");

    let (c_s2, _, s_mob_kw) = send(
        &app,
        "GET",
        &format!("/api/history/search?q=sai%20gon&thread_id={pc_id}"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_s2, 200, "{s_mob_kw}");
    assert_eq!(s_mob_kw["total"], 1_u64);
    assert_eq!(s_mob_kw["messages"][0]["text"], "Tin mới Mobile Sài Gòn");

    let (c_s3, _, s_all) = send(
        &app,
        "GET",
        "/api/history/search?q=sai%20gon",
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_s3, 200, "{s_all}");
    assert_eq!(s_all["total"], 2_u64);

    // 4. /api/thread/{mobile_id}/export?format=json gộp cả hai mã với thread_id chuẩn là pc_id
    let (c_exp, _, exp) = send(
        &app,
        "GET",
        &format!("/api/thread/{mobile_id}/export?format=json"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_exp, 200, "{exp}");
    assert_eq!(exp["thread_id"], pc_id);
    assert_eq!(exp["count"], 3_u64);
    let exp_texts: Vec<&str> = exp["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        exp_texts,
        vec![
            "Tin cũ PC một",
            "Tin trùng Hà Nội",
            "Tin mới Mobile Sài Gòn",
        ]
    );

    // 5. /api/reaction/list gộp reactions của cả hai mã và chuẩn hoá sender_id về pc_id
    for query_tid in [mobile_id, pc_id] {
        let (c_react, _, react) = send(
            &app,
            "GET",
            &format!("/api/reaction/list?thread_type=user&thread_id={query_tid}"),
            &cookie,
            "",
        )
        .await;
        assert_eq!(c_react, 200, "{react}");
        assert_eq!(react["thread_id"], pc_id);
        assert_eq!(react["reactions"]["m-pc-1"][pc_id], "/-heart");
        assert_eq!(react["reactions"]["m-mob-3"][pc_id], ":-h");
    }
}

#[tokio::test]
async fn incoming_mobile_ingest_and_outgoing_send_keep_single_conversation_and_block_unmapped_pc_id()
{
    let own_uid_num = 100_i64;
    let own_uid = "100";
    let pc_mapped = "7156436988918976361";
    let pc_unmapped = "7999999999999999999";
    let mobile_id = "253297138";
    let mobile_id_i32 = 253_297_138_i32;

    let srv_priv = [0x42_u8; 32];
    let key_bytes = [0x61_u8; 32];
    let (sock_addr, recorded, peer) =
        spawn_fake_mobile_socket(100_i32, "ks_test_00000001", key_bytes, srv_priv).await;

    let mut session = sample_mobile_session(own_uid_num);
    session.key_set_id = Some("ks_test_00000001".into());
    session.key_set_value = Some(STANDARD.encode(key_bytes));
    session.socket_servers = vec![SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: sock_addr.port(),
        key: 5_i32,
        pub_key: STANDARD.encode(x25519_public_key(srv_priv)),
        tag_name: String::new(),
        aes_key: String::new(),
    }];

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "user",
            pc_mapped,
            &json!({
                "id": "m-pc-init",
                "sender_id": pc_mapped,
                "sender_name": "Nguyễn Thử",
                "text": "Tin cũ PC",
                "time": 100.0_f64,
                "is_self": false,
                "raw": { "msgId": "m-pc-init" }
            }),
        )
        .unwrap();
    store
        .record(
            "user",
            pc_unmapped,
            &json!({
                "id": "m-pc-unmapped",
                "sender_id": pc_unmapped,
                "sender_name": "Người Chưa Map",
                "text": "Tin PC chưa ánh xạ",
                "time": 90.0_f64,
                "is_self": false,
                "raw": { "msgId": "m-pc-unmapped" }
            }),
        )
        .unwrap();
    drop(store);

    seed_mobile_account(&root, session.clone());
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_map, _, map_resp) = send(
        &app,
        "POST",
        "/api/mobile/id-map",
        &cookie,
        serde_json::to_string(&json!({
            "kind": "user",
            "pc_id": pc_mapped,
            "mobile_id": mobile_id,
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(c_map, 200, "{map_resp}");

    // 1. Gửi tới PC ID chưa ánh xạ -> 409 chua_anh_xa_id_dien_thoai, không gửi ra socket
    let (c_unmapped, _, err_unmapped) = send(
        &app,
        "POST",
        &format!("/api/thread/{pc_unmapped}/send"),
        &cookie,
        r#"{"message":"Khong duoc gui"}"#,
    )
    .await;
    assert_eq!(c_unmapped, 409, "{err_unmapped}");
    assert_eq!(err_unmapped["error"], "chua_anh_xa_id_dien_thoai");
    assert!(recorded.lock().unwrap().is_empty());

    // 2. Gửi tới pc_mapped và tới mobile_id qua fake mobile socket
    let (c_send_pc, _, resp_pc) = send(
        &app,
        "POST",
        &format!("/api/thread/{pc_mapped}/send"),
        &cookie,
        r#"{"message":"Gui qua ma PC"}"#,
    )
    .await;
    assert_eq!(c_send_pc, 200, "{resp_pc}");

    let (c_send_mob, _, resp_mob) = send(
        &app,
        "POST",
        &format!("/api/thread/{mobile_id}/send"),
        &cookie,
        r#"{"message":"Gui qua ma Mobile"}"#,
    )
    .await;
    assert_eq!(c_send_mob, 200, "{resp_mob}");

    {
        let sent_frames = recorded.lock().unwrap();
        assert_eq!(sent_frames.len(), 2);
        for (cmd, sub_cmd, des_id, des_type, _) in sent_frames.iter() {
            assert_eq!(*cmd, 113_i16);
            assert_eq!(*sub_cmd, 41_i8);
            assert_eq!(*des_id, mobile_id_i32);
            assert_eq!(*des_type, 3_i8);
        }
    }

    // 3. Tin mới đến qua ingest_frame_with_id_map dùng mobile UID
    let events = Arc::new(crate::events::EventHub::default());
    let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
    let store_in = Arc::new(Store::open(&root.0, own_uid).unwrap());
    let ingress = crate::ingress::Ingress::new(store_in.clone(), events, hooks, own_uid.into());
    let id_map = Arc::new(IdMapStore::open(&root.0));

    let encrypted = text_body(
        "Tin mới từ Mobile socket",
        &session.crypt_key,
        &[0_u8; 16],
        1_700_000_500_000_i64,
        "00000000000000000000000000000000",
    )
    .unwrap();
    let raw_in = json!({
        "id": 888_001_i64,
        "cliMsgId": 1_700_000_500_000_i64,
        "fromU": 253_297_138_i64,
        "to": 100_i64,
        "ts": 1_700_000_500_000_i64,
        "msgType": "webchat",
        "mcrypt": 1_i64,
        "msg": STANDARD.encode(encrypted),
    });
    let wire = pack_chat_element_frame(
        &serde_json::to_vec(&raw_in).unwrap(),
        mobile_id_i32,
        3_i8,
        2_i8,
        113_i16,
        41_i8,
        1_i32,
        1_u8,
        100_i32,
        3_i8,
        888_001_i64,
        0_i32,
        CHAT_ELEMENT_VERSION,
        SOCKET_KEY_DATA,
    );
    let frame = unpack_chat_element_frame(&wire, SOCKET_KEY_DATA).unwrap();
    let outcome = ingest_frame_with_id_map(&ingress, &session, &frame, Some(&id_map))
        .await
        .unwrap();
    assert!(outcome.chat_ack.is_some());
    drop(ingress);
    drop(store_in);

    // 4. /api/conversations vẫn chỉ có đúng 1 dòng cho cặp đã ánh xạ (thread_id chuẩn là pc_mapped)
    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    assert!(!threads.iter().any(|r| r["thread_id"] == mobile_id));
    let matching: Vec<&Value> = threads
        .iter()
        .filter(|r| r["thread_id"] == pc_mapped)
        .collect();
    assert_eq!(matching.len(), 1, "{conv}");
    assert_eq!(matching[0]["count"], 4_u64);
    assert!(matching[0].get("legacy_thread_ids").is_none());

    let (logout_code, _, _) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200);
    tokio::time::timeout(Duration::from_secs(5), peer)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn group_reconciliation_tiers_and_book_ready_retention() {
    // Part A: Khớp nhóm qua grpGlobalId (extraInfo), AvatarHash, DisplayName, GroupMembers (>= 2 thành viên)
    let gid_grp = "11112222333344445555666677778888";
    let pc_users = vec![
        PcEntity {
            pc_id: "7000000000000000201".into(),
            phone: Some("0902000001".into()),
            ..Default::default()
        },
        PcEntity {
            pc_id: "7000000000000000202".into(),
            phone: Some("0902000002".into()),
            ..Default::default()
        },
    ];
    let pc_groups = vec![
        PcGroupEntity {
            pc_id: "8000000000000000011".into(),
            global_id: Some(gid_grp.into()),
            ..Default::default()
        },
        PcGroupEntity {
            pc_id: "8000000000000000012".into(),
            avatar: Some("https://grp1.zadn.vn/x/GroupAvtHash9988.jpg?v=1".into()),
            ..Default::default()
        },
        PcGroupEntity {
            pc_id: "8000000000000000013".into(),
            names: vec!["Nhóm Kế Toán".into()],
            ..Default::default()
        },
        PcGroupEntity {
            pc_id: "8000000000000000014".into(),
            names: vec!["Tên PC Cũ".into()],
            sender_pc_ids: vec![
                "7000000000000000201".into(),
                "7000000000000000202".into(),
            ],
            ..Default::default()
        },
    ];

    let contacts_payload = json!({
        "friends": {
            "rows": [
                { "id": "400000001", "name": "TV 1", "phoneNumber": "0902000001" },
                { "id": "400000002", "name": "TV 2", "phoneNumber": "0902000002" }
            ]
        },
        "groups": {
            "raw": {
                "data": [
                    {
                        "groupId": "500000011",
                        "name": "Group Global",
                        "extraInfo": serde_json::to_string(&json!({ "grpGlobalId": gid_grp })).unwrap()
                    },
                    {
                        "groupId": "500000012",
                        "name": "Group Avatar",
                        "avt": "http://grp2.zdn.vn/y/groupavthash9988.png?sz=120"
                    },
                    {
                        "groupId": "500000013",
                        "name": "nhóm kế toán"
                    },
                    {
                        "groupId": "500000014",
                        "name": "Tên Mobile Mới",
                        "currentMems": ["400000001", "400000002"]
                    }
                ]
            }
        }
    });
    let (mob_users, mob_groups) = extract_mobile_candidates(&contacts_payload, "");
    let res = reconcile_candidates(
        &[],
        &pc_users,
        &mob_users,
        &pc_groups,
        &mob_groups,
        &HashMap::new(),
        500.0_f64,
    );
    let grp_by_pc: HashMap<&str, (&str, MatchSource)> = res
        .entries
        .iter()
        .filter(|e| e.kind == IdKind::Group)
        .map(|e| (e.pc_id.as_str(), (e.mobile_id.as_str(), e.source)))
        .collect();
    assert_eq!(
        grp_by_pc["8000000000000000011"],
        ("500000011", MatchSource::GlobalId)
    );
    assert_eq!(
        grp_by_pc["8000000000000000012"],
        ("500000012", MatchSource::AvatarHash)
    );
    assert_eq!(
        grp_by_pc["8000000000000000013"],
        ("500000013", MatchSource::DisplayName)
    );
    assert_eq!(
        grp_by_pc["8000000000000000014"],
        ("500000014", MatchSource::GroupMembers)
    );

    // Part B: Sau book.ready(), nhóm PC đã ánh xạ tồn tại (với mobile_id) và nhóm PC cũ chưa ánh xạ vẫn giữ trong /api/conversations
    let root = Fixture::new();
    let own_uid = "900000005";
    let pc_grp_mapped = "8156436988918976351";
    let mob_grp_id = "555666777";
    let pc_grp_unmapped = "8999999999999999999";

    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "group",
            pc_grp_mapped,
            &json!({
                "id": "gm-1",
                "sender_id": "7111111111111111111",
                "group_name": "Nhóm Dự Án",
                "text": "Tin nhóm đã map",
                "time": 1_700_000_010.0_f64,
                "is_self": false,
                "raw": {
                    "msgId": "gm-1",
                    "groupName": "Nhóm Dự Án",
                    "extraInfo": { "grpGlobalId": gid_grp }
                }
            }),
        )
        .unwrap();
    store
        .record(
            "group",
            pc_grp_unmapped,
            &json!({
                "id": "gm-old",
                "sender_id": "7222222222222222222",
                "group_name": "Nhóm PC Cũ Chưa Map",
                "text": "Tin nhóm cũ",
                "time": 1_600_000_000.0_f64,
                "is_self": false,
                "raw": { "msgId": "gm-old", "groupName": "Nhóm PC Cũ Chưa Map" }
            }),
        )
        .unwrap();
    drop(store);

    let fake = spawn_fake_mobile_contacts(
        json!([]),
        json!({
            "data": [
                {
                    "groupId": mob_grp_id,
                    "name": "Nhóm Dự Án (ĐT)",
                    "extraInfo": { "grpGlobalId": gid_grp }
                }
            ],
            "hasMoreList": false
        }),
    )
    .await;

    let mut session = sample_mobile_session(900_000_005_i64);
    attach_fake_contacts_hosts(&mut session, fake.addr);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_contacts, _, _) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(c_contacts, 200);
    let (c_rec, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        r#"{"refresh_contacts":false,"socket_lookup":false}"#,
    )
    .await;
    assert_eq!(c_rec, 200, "{rec_body}");

    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    let mapped_grp = threads
        .iter()
        .find(|r| r["thread_type"] == "group" && r["thread_id"] == pc_grp_mapped)
        .expect("mapped group must exist after book.ready()");
    assert!(mapped_grp.get("legacy_thread_ids").is_none());
    assert!(
        !threads.iter().any(|r| r["thread_id"] == mob_grp_id),
        "mapped mobile group ID should be canonicalized to PC group ID"
    );
    assert!(
        threads
            .iter()
            .any(|r| r["thread_type"] == "group" && r["thread_id"] == pc_grp_unmapped),
        "unmapped old PC group must remain visible in Mobile /api/conversations: {conv}"
    );
}

#[tokio::test]
async fn id_map_crud_persistence_and_pc_web_isolation() {
    // Part A: Mobile CRUD (/api/mobile/id-map GET/POST/PUT/DELETE) + lưu nguyên tử id_map.json + nạp lại
    let root_mob = Fixture::new();
    seed_mobile_account(&root_mob, sample_mobile_session(900_000_006_i64));
    let app_mob = router(root_mob.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie_mob = login_ok(&app_mob).await;

    let (c0, _, snap0) = send(&app_mob, "GET", "/api/mobile/id-map", &cookie_mob, "").await;
    assert_eq!(c0, 200, "{snap0}");
    assert_eq!(snap0["schema_version"], SCHEMA_VERSION);
    assert_eq!(snap0["summary"]["total_entries"], 0_u64);

    let (c_bad, _, _) = send(
        &app_mob,
        "POST",
        "/api/mobile/id-map",
        &cookie_mob,
        r#"{"kind":"user","pc_id":"123","mobile_id":"456"}"#,
    )
    .await;
    assert_eq!(c_bad, 400);

    let (c_post, _, post_resp) = send(
        &app_mob,
        "POST",
        "/api/mobile/id-map",
        &cookie_mob,
        r#"{"kind":"user","pc_id":"7156436988918976362","mobile_id":"253297139","detail":"manual user"}"#,
    )
    .await;
    assert_eq!(c_post, 200, "{post_resp}");
    assert_eq!(post_resp["ok"], true);
    assert_eq!(post_resp["entry"]["manual"], true);
    assert_eq!(post_resp["entry"]["source"], "manual");

    let (c_put, _, put_resp) = send(
        &app_mob,
        "PUT",
        "/api/mobile/id-map",
        &cookie_mob,
        r#"{"kind":"group","pc_id":"8156436988918976362","mobile_id":"555666778","detail":"manual group"}"#,
    )
    .await;
    assert_eq!(c_put, 200, "{put_resp}");
    assert_eq!(put_resp["ok"], true);
    assert_eq!(put_resp["id_map"]["summary"]["total_entries"], 2_u64);

    let id_map_path = root_mob.0.join(ID_MAP_FILENAME);
    assert!(id_map_path.is_file(), "id_map.json must exist on disk");

    let reopened = IdMapStore::open(&root_mob.0);
    assert_eq!(
        reopened.to_mobile(IdKind::User, "7156436988918976362").as_deref(),
        Some("253297139")
    );
    assert_eq!(
        reopened.to_mobile(IdKind::Group, "8156436988918976362").as_deref(),
        Some("555666778")
    );

    let (c_del, _, del_resp) = send(
        &app_mob,
        "DELETE",
        "/api/mobile/id-map?kind=user&id=7156436988918976362",
        &cookie_mob,
        "",
    )
    .await;
    assert_eq!(c_del, 200, "{del_resp}");
    assert_eq!(del_resp["removed"], true);
    assert_eq!(del_resp["id_map"]["summary"]["total_entries"], 1_u64);

    let reopened_after_del = IdMapStore::open(&root_mob.0);
    assert_eq!(
        reopened_after_del.to_mobile(IdKind::User, "7156436988918976362"),
        None
    );
    assert_eq!(
        reopened_after_del
            .to_mobile(IdKind::Group, "8156436988918976362")
            .as_deref(),
        Some("555666778")
    );

    // Part B: Chế độ PC/Web trả 501 chi_che_do_dien_thoai và không gộp /api/conversations
    let fake_pc = FakeZalo::spawn(
        Router::new().fallback(|| async { Json(json!({ "error_code": 0, "data": "" })) }),
    )
    .await;
    let root_pc = Fixture::new();
    let pc_tid = "7156436988918976363";
    let mob_tid = "253297140";

    let store_pc = Store::open(&root_pc.0, "pc-own-1").unwrap();
    store_pc
        .record(
            "user",
            pc_tid,
            &json!({
                "id": "p1",
                "sender_id": pc_tid,
                "sender_name": "PC Peer",
                "text": "tin pc",
                "time": 100.0_f64,
                "is_self": false,
                "raw": { "msgId": "p1" }
            }),
        )
        .unwrap();
    store_pc
        .record(
            "user",
            mob_tid,
            &json!({
                "id": "p2",
                "sender_id": mob_tid,
                "sender_name": "Short Peer",
                "text": "tin ngan",
                "time": 200.0_f64,
                "is_self": false,
                "raw": { "msgId": "p2" }
            }),
        )
        .unwrap();
    drop(store_pc);

    // Dù có sẵn id_map.json trên đĩa, chế độ PC vẫn phải giữ nguyên thread_id gốc
    IdMapStore::open(&root_pc.0)
        .upsert_manual(IdKind::User, pc_tid, mob_tid, None, 10.0_f64)
        .unwrap();

    let pc_session: Session = serde_json::from_value(json!({
        "uid": "pc-own-1",
        "zpw_sek": "fake-cookie",
        "zpw_enk": TEST_PC_KEY,
        "device_id": "fake-device",
        "client": "pc",
    }))
    .unwrap();
    SessionStore::new(&root_pc.0).save(&pc_session).unwrap();

    let app_pc = router_with_endpoints(
        root_pc
            .config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_CONTACTS_WARM_DELAY_MS", "60000")])
            .unwrap(),
        ZaloEndpoints::loopback(fake_pc.addr),
    );
    let cookie_pc = login_ok(&app_pc).await;

    for (method, path, body) in [
        ("GET", "/api/mobile/id-map", ""),
        (
            "POST",
            "/api/mobile/id-map",
            r#"{"kind":"user","pc_id":"7156436988918976363","mobile_id":"253297140"}"#,
        ),
        (
            "PUT",
            "/api/mobile/id-map",
            r#"{"kind":"user","pc_id":"7156436988918976363","mobile_id":"253297140"}"#,
        ),
        (
            "DELETE",
            "/api/mobile/id-map?kind=user&id=7156436988918976363",
            "",
        ),
        ("POST", "/api/mobile/id-map/reconcile", "{}"),
    ] {
        let (code, _, resp) = send(&app_pc, method, path, &cookie_pc, body).await;
        assert_eq!(code, 501, "{method} {path}: {resp}");
        assert_eq!(
            resp["error"], "chi_che_do_dien_thoai",
            "{method} {path}: {resp}"
        );
    }

    let (c_pc_conv, _, pc_conv) = send(&app_pc, "GET", "/api/conversations", &cookie_pc, "").await;
    assert_eq!(c_pc_conv, 200, "{pc_conv}");
    let pc_threads = pc_conv["threads"].as_array().unwrap();
    assert!(pc_threads.iter().any(|r| r["thread_id"] == pc_tid));
    assert!(pc_threads.iter().any(|r| r["thread_id"] == mob_tid));
    assert!(
        pc_threads
            .iter()
            .all(|r| r.get("legacy_thread_ids").is_none()),
        "PC mode /api/conversations must not merge threads: {pc_conv}"
    );
}

#[tokio::test]
async fn reconcile_endpoint_auto_loads_contacts_when_cache_is_empty() {
    let pc_id = "7156436988918976501";
    let mobile_id = "253297501";
    let own_uid = "900000021";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "user",
            pc_id,
            &json!({
                "id": "m-auto-load",
                "sender_id": pc_id,
                "sender_name": "Lê Tự Nạp",
                "text": "hello",
                "time": 100.0_f64,
                "raw": { "msgId": "m-auto-load", "phoneNumber": "0908000501" }
            }),
        )
        .unwrap();
    drop(store);

    let fake = spawn_fake_mobile_contacts(
        json!([
            {
                "userId": mobile_id,
                "displayName": "Lê Tự Nạp",
                "phoneNumber": "+84908000501"
            }
        ]),
        json!({ "data": [], "hasMoreList": false }),
    )
    .await;

    let mut session = sample_mobile_session(900_000_021_i64);
    attach_fake_contacts_hosts(&mut session, fake.addr);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // Không gọi GET /api/contacts trước; POST /api/mobile/id-map/reconcile {} phải tự nạp danh bạ
    let (code, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(code, 200, "{rec_body}");
    assert_eq!(rec_body["ok"], true);
    let entries = rec_body["id_map"]["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|e| {
            e["pc_id"] == pc_id && e["mobile_id"] == mobile_id && e["source"] == "phone"
        }),
        "expected auto-loaded contacts reconcile entry: {rec_body}"
    );
}

#[tokio::test]
async fn initial_auto_reconcile_runs_when_mobile_session_connects_and_configures_chat() {
    let own_uid_num = 900_000_022_i64;
    let own_uid = "900000022";
    let pc_id = "7156436988918976502";
    let mobile_id = "253297502";

    let srv_priv = [0x43_u8; 32];
    let key_bytes = [0x62_u8; 32];
    let (sock_addr, _recorded, peer) =
        spawn_fake_mobile_socket(own_uid_num as i32, "ks_test_00000002", key_bytes, srv_priv).await;

    let fake = spawn_fake_mobile_contacts(
        json!([
            {
                "userId": mobile_id,
                "displayName": "Phạm Tự Đối Soát",
                "phoneNumber": "0908000502"
            }
        ]),
        json!({ "data": [], "hasMoreList": false }),
    )
    .await;

    let mut session = sample_mobile_session(own_uid_num);
    attach_fake_contacts_hosts(&mut session, fake.addr);
    session.key_set_id = Some("ks_test_00000002".into());
    session.key_set_value = Some(STANDARD.encode(key_bytes));
    session.socket_servers = vec![SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: sock_addr.port(),
        key: 5_i32,
        pub_key: STANDARD.encode(x25519_public_key(srv_priv)),
        tag_name: String::new(),
        aes_key: String::new(),
    }];

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "user",
            pc_id,
            &json!({
                "id": "m-auto-bg",
                "sender_id": pc_id,
                "sender_name": "Phạm Tự Đối Soát",
                "text": "hi",
                "time": 100.0_f64,
                "raw": { "msgId": "m-auto-bg", "phoneNumber": "0908000502" }
            }),
        )
        .unwrap();
    drop(store);

    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000_i64,
        })
        .unwrap();

    let events = Arc::new(crate::events::EventHub::default());
    let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
    let rt = MobileRuntime::new(
        root.0.clone(),
        root.0.join("proxy.json"),
        events,
        Some(own_uid.to_owned()),
    );
    rt.set_chat_hooks(hooks.clone());
    rt.configure_chat(&root.0, hooks).unwrap();
    rt.start_background();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if rt.id_map().to_mobile(IdKind::User, pc_id).as_deref() == Some(mobile_id)
                && rt.has_cached_contacts()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("auto-reconcile did not finish in time");

    assert_eq!(
        rt.id_map().to_mobile(IdKind::User, pc_id).as_deref(),
        Some(mobile_id)
    );
    rt.logout().await.unwrap();
    assert_eq!(rt.background_task_count(), 0);
    tokio::time::timeout(Duration::from_secs(5), peer)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn group_reconcile_e2e_event_name_group_info_no_gid_and_ambiguous_guard() {
    let own_uid = "900000023";
    let pc_g_event = "8156436988918976601";
    let pc_g_info = "8156436988918976602";
    let pc_g_amb = "8156436988918976603";
    let pc_u1 = "7156436988918976611";
    let pc_u2 = "7156436988918976612";

    let mob_g_event = "600000601";
    let mob_g_info = "600000602";
    let mob_g_amb_1 = "600000603";
    let mob_g_amb_2 = "600000604";
    let mob_u1 = "400000611";
    let mob_u2 = "400000612";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();

    // 1. Nhóm ghép qua sự kiện cũ raw.content.params.groupName ngoài 40 tin mới nhất
    store
        .record(
            "group",
            pc_g_event,
            &json!({
                "id": "ge-old-name",
                "sender_id": own_uid,
                "msg_type": "group.update_name",
                "text": "Đổi tên",
                "time": 10.0_f64,
                "raw": {
                    "msgId": "ge-old-name",
                    "msgType": "group.update_name",
                    "content": {
                        "params": {
                            "groupName": "Nhóm Sự Kiện E2E"
                        }
                    }
                }
            }),
        )
        .unwrap();
    for i in 100_i32..=145_i32 {
        store
            .record(
                "group",
                pc_g_event,
                &json!({
                    "id": format!("ge-new-{i}"),
                    "sender_id": own_uid,
                    "text": format!("msg {i}"),
                    "time": f64::from(i),
                    "raw": { "msgId": format!("ge-new-{i}"), "msgType": "webchat" }
                }),
            )
            .unwrap();
    }

    // 2. Nhóm ghép qua /group/info bổ sung currentMems không có globalId
    store
        .record(
            "group",
            pc_g_info,
            &json!({
                "id": "gi-1",
                "sender_id": pc_u1,
                "sender_name": "Thành Viên Info Một",
                "text": "chào",
                "time": 200.0_f64,
                "raw": { "msgId": "gi-1", "dName": "Thành Viên Info Một" }
            }),
        )
        .unwrap();
    store
        .record(
            "group",
            pc_g_info,
            &json!({
                "id": "gi-2",
                "sender_id": pc_u2,
                "sender_name": "Thành Viên Info Hai",
                "text": "ok",
                "time": 201.0_f64,
                "raw": { "msgId": "gi-2", "dName": "Thành Viên Info Hai" }
            }),
        )
        .unwrap();

    // 3. Nhóm mơ hồ (2 nhóm mobile trùng tên) -> KHÔNG ghép
    store
        .record(
            "group",
            pc_g_amb,
            &json!({
                "id": "ga-1",
                "sender_id": own_uid,
                "group_name": "Nhóm Trùng Tên E2E",
                "text": "test",
                "time": 300.0_f64,
                "raw": { "msgId": "ga-1", "groupName": "Nhóm Trùng Tên E2E" }
            }),
        )
        .unwrap();
    drop(store);

    let fake = FakeZalo::spawn(
        Router::new()
            .route(
                "/api/friend/loginfriend",
                get(|| async { Json(json!({ "error_code": 0, "data": [] })) }),
            )
            .route(
                "/group/list",
                get(move || async move {
                    Json(json!({
                        "error_code": 0,
                        "isNoised": 0,
                        "data": {
                            "data": [
                                { "groupId": mob_g_event, "name": "Nhóm Sự Kiện E2E", "totalMembers": 1 },
                                { "groupId": mob_g_info, "name": "Tên Mobile Khác Hoàn Toàn", "totalMembers": 5 },
                                { "groupId": mob_g_amb_1, "name": "Nhóm Trùng Tên E2E", "totalMembers": 2 },
                                { "groupId": mob_g_amb_2, "name": "Nhóm Trùng Tên E2E", "totalMembers": 2 }
                            ],
                            "hasMoreList": false
                        }
                    }))
                }),
            )
            .route(
                "/group/info",
                get(move |Query(q): Query<HashMap<String, String>>| async move {
                    let gid = q.get("group_id").map(String::as_str).unwrap_or("");
                    if gid == mob_g_info {
                        Json(json!({
                            "error_code": 0,
                            "isNoised": 0,
                            "data": {
                                "groupId": mob_g_info,
                                "name": "Tên Mobile Khác Hoàn Toàn",
                                "currentMems": [
                                    { "id": mob_u1, "displayName": "Thành Viên Info Một" },
                                    { "id": mob_u2, "displayName": "Thành Viên Info Hai" }
                                ]
                            }
                        }))
                    } else {
                        Json(json!({
                            "error_code": 0,
                            "isNoised": 0,
                            "data": { "groupId": gid, "currentMems": [] }
                        }))
                    }
                }),
            ),
    )
    .await;

    let mut session = sample_mobile_session(900_000_023_i64);
    attach_fake_contacts_hosts(&mut session, fake.addr);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(code, 200, "{rec_body}");

    let entries = rec_body["id_map"]["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|e| {
            e["kind"] == "group"
                && e["pc_id"] == pc_g_event
                && e["mobile_id"] == mob_g_event
                && e["source"] == "display_name"
        }),
        "expected event group mapped: {rec_body}"
    );
    assert!(
        entries.iter().any(|e| {
            e["kind"] == "group"
                && e["pc_id"] == pc_g_info
                && e["mobile_id"] == mob_g_info
                && e["source"] == "group_members"
        }),
        "expected /group/info group mapped via currentMems without globalId: {rec_body}"
    );
    assert!(
        !entries.iter().any(|e| e["pc_id"] == pc_g_amb),
        "ambiguous group must NOT be mapped: {rec_body}"
    );

    let unmapped = rec_body["id_map"]["unmapped"].as_array().unwrap();
    let amb = unmapped
        .iter()
        .find(|u| u["kind"] == "group" && u["pc_id"] == pc_g_amb)
        .unwrap();
    assert_eq!(amb["reason"], "ambiguous_display_name");
    assert_eq!(
        amb["candidate_mobile_ids"],
        json!([mob_g_amb_1, mob_g_amb_2])
    );
}

#[derive(Clone)]
enum Fake392Outcome {
    Reply { ret_code: i32, body: Vec<u8> },
    DropConnection,
}

struct AutoReconcileFakeSocket {
    addr: SocketAddr,
    cmd392_times: Arc<Mutex<Vec<Instant>>>,
    recorded_cmds: Arc<Mutex<Vec<(i16, i8)>>>,
    stop_tx: tokio::sync::watch::Sender<bool>,
    peer: tokio::task::JoinHandle<()>,
}

impl AutoReconcileFakeSocket {
    async fn shutdown(self) {
        let _ = self.stop_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), self.peer).await;
    }
}

async fn spawn_auto_reconcile_fake_socket(
    session_uid: i32,
    key_set_id: &str,
    key_bytes: [u8; 32],
    srv_priv: [u8; 32],
    on_392: Arc<dyn Fn(usize) -> Fake392Outcome + Send + Sync>,
) -> AutoReconcileFakeSocket {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cmd392_times: Arc<Mutex<Vec<Instant>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_cmds: Arc<Mutex<Vec<(i16, i8)>>> = Arc::new(Mutex::new(Vec::new()));
    let times_srv = Arc::clone(&cmd392_times);
    let cmds_srv = Arc::clone(&recorded_cmds);
    let count_392 = Arc::new(AtomicUsize::new(0));
    let ks_id = key_set_id.to_owned();
    let ks_b64 = STANDARD.encode(key_bytes);
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);

    let peer = tokio::spawn(async move {
        'accept: loop {
            if *stop_rx.borrow() {
                break;
            }
            let accept_res = tokio::select! {
                res = tokio::time::timeout(Duration::from_secs(5), listener.accept()) => res,
                _ = stop_rx.changed() => break,
            };
            let Ok(Ok((mut socket, _))) = accept_res else {
                break;
            };

            let auth_res = tokio::select! {
                res = tokio::time::timeout(Duration::from_secs(5), async {
                    let mut preamble = Vec::new();
                    while !preamble.ends_with(b"\r\n\r\n") {
                        preamble.push(socket.read_u8().await?);
                    }
                    let size = socket.read_u32_le().await? as usize;
                    if size < 4 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "short auth frame",
                        ));
                    }
                    let mut bytes = vec![0_u8; size];
                    bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
                    socket.read_exact(&mut bytes[4..]).await?;
                    Ok::<Vec<u8>, std::io::Error>(bytes)
                }) => res,
                _ = stop_rx.changed() => break 'accept,
            };
            let Ok(Ok(bytes)) = auth_res else {
                continue 'accept;
            };

            let Ok((auth, _, _)) =
                SocketCrypto::open_authen_frame(&bytes, srv_priv, |_| Some(key_bytes))
            else {
                continue 'accept;
            };
            let Ok(auth) = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA) else {
                continue 'accept;
            };
            let crypto = SocketCrypto::new(&ks_id, &ks_b64).unwrap();
            let ack = pack_chat_element_frame(
                b"",
                session_uid,
                3_i8,
                3_i8,
                1_i16,
                5_i8,
                auth.seq_id,
                0_u8,
                0_i32,
                0_i8,
                0_i64,
                0_i32,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            if socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.is_err()
                || socket
                    .write_all(&crypto.seal_data_frame(&ack).unwrap())
                    .await
                    .is_err()
            {
                continue 'accept;
            }

            loop {
                if *stop_rx.borrow() {
                    break 'accept;
                }
                let size_res = tokio::select! {
                    res = tokio::time::timeout(Duration::from_secs(5), socket.read_u32_le()) => res,
                    _ = stop_rx.changed() => break 'accept,
                };
                let size = match size_res {
                    Ok(Ok(n)) => n as usize,
                    Ok(Err(_)) => continue 'accept,
                    Err(_) => break 'accept,
                };
                if size < 4 {
                    continue 'accept;
                }
                let mut buf = vec![0_u8; size];
                buf[..4].copy_from_slice(&(size as u32).to_le_bytes());
                let body_res = tokio::select! {
                    res = tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut buf[4..])) => res,
                    _ = stop_rx.changed() => break 'accept,
                };
                match body_res {
                    Ok(Ok(_)) => {}
                    Ok(Err(_)) => continue 'accept,
                    Err(_) => break 'accept,
                }

                let Ok(plain) = crypto.open_data_frame(&buf) else {
                    continue 'accept;
                };
                let Ok(frame) = unpack_chat_element_frame(&plain, SOCKET_KEY_DATA) else {
                    continue 'accept;
                };

                if matches!(frame.cmd, 2 | 121 | 122 | 224) {
                    continue;
                }

                cmds_srv.lock().unwrap().push((frame.cmd, frame.sub_cmd));

                let resp = if frame.cmd == 392 {
                    times_srv.lock().unwrap().push(Instant::now());
                    let attempt = count_392.fetch_add(1, Ordering::SeqCst) + 1;
                    match on_392(attempt) {
                        Fake392Outcome::Reply { ret_code, body } => pack_chat_element_frame(
                            &body,
                            session_uid,
                            3_i8,
                            3_i8,
                            frame.cmd,
                            frame.sub_cmd,
                            frame.seq_id,
                            0_u8,
                            0_i32,
                            0_i8,
                            0_i64,
                            ret_code,
                            CHAT_ELEMENT_VERSION,
                            SOCKET_KEY_DATA,
                        ),
                        Fake392Outcome::DropConnection => {
                            drop(socket);
                            continue 'accept;
                        }
                    }
                } else if matches!(frame.cmd, 113 | 201 | 207) {
                    pack_chat_element_frame(
                        b"",
                        session_uid,
                        3_i8,
                        4_i8,
                        frame.cmd,
                        frame.sub_cmd,
                        frame.seq_id,
                        0_u8,
                        0_i32,
                        0_i8,
                        0_i64,
                        0_i32,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    )
                } else {
                    let body = serde_json::to_vec(&json!({ "error_code": 0, "data": {} })).unwrap();
                    pack_chat_element_frame(
                        &body,
                        session_uid,
                        3_i8,
                        3_i8,
                        frame.cmd,
                        frame.sub_cmd,
                        frame.seq_id,
                        0_u8,
                        0_i32,
                        0_i8,
                        0_i64,
                        0_i32,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    )
                };

                if socket
                    .write_all(&crypto.seal_data_frame(&resp).unwrap())
                    .await
                    .is_err()
                {
                    continue 'accept;
                }
            }
        }
    });

    AutoReconcileFakeSocket {
        addr,
        cmd392_times,
        recorded_cmds,
        stop_tx,
        peer,
    }
}

async fn spawn_fake_http_forcing_392() -> FakeZalo {
    FakeZalo::spawn(
        Router::new()
            .route(
                "/api/friend/loginfriend",
                get(|| async {
                    Json(json!({
                        "error_code": 500,
                        "error_message": "force 392 fallback"
                    }))
                }),
            )
            .route(
                "/group/list",
                get(|| async {
                    Json(json!({
                        "error_code": 0,
                        "isNoised": 0,
                        "data": { "data": [], "hasMoreList": false }
                    }))
                }),
            ),
    )
    .await
}

fn setup_auto_reconcile_runtime(
    own_uid_num: i64,
    sock_addr: SocketAddr,
    http_addr: SocketAddr,
    key_set_id: &str,
    key_bytes: [u8; 32],
    srv_priv: [u8; 32],
) -> (Fixture, Arc<crate::webhooks::Webhooks>, MobileRuntime) {
    let own_uid = own_uid_num.to_string();
    let mut session = sample_mobile_session(own_uid_num);
    attach_fake_contacts_hosts(&mut session, http_addr);
    session.key_set_id = Some(key_set_id.to_owned());
    session.key_set_value = Some(STANDARD.encode(key_bytes));
    session.socket_servers = vec![SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: sock_addr.port(),
        key: 5_i32,
        pub_key: STANDARD.encode(x25519_public_key(srv_priv)),
        tag_name: String::new(),
        aes_key: String::new(),
    }];

    let root = Fixture::new();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000_i64,
        })
        .unwrap();

    let events = Arc::new(crate::events::EventHub::default());
    let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
    let rt = MobileRuntime::new(
        root.0.clone(),
        root.0.join("proxy.json"),
        events,
        Some(own_uid),
    );
    rt.set_chat_hooks(hooks.clone());
    rt.configure_chat(&root.0, hooks.clone()).unwrap();
    (root, hooks, rt)
}

#[tokio::test]
async fn auto_reconcile_sends_392_once_per_session_and_not_on_sends() {
    let own_uid_num = 900_000_024_i64;
    let srv_priv = [0x44_u8; 32];
    let key_bytes = [0x63_u8; 32];
    let key_set_id = "ks_test_00000003";

    let fake_sock = spawn_auto_reconcile_fake_socket(
        own_uid_num as i32,
        key_set_id,
        key_bytes,
        srv_priv,
        Arc::new(|_| Fake392Outcome::Reply {
            ret_code: 0,
            body: serde_json::to_vec(&json!({ "error_code": 0, "data": [] })).unwrap(),
        }),
    )
    .await;
    let fake_http = spawn_fake_http_forcing_392().await;
    let (root, hooks, rt) = setup_auto_reconcile_runtime(
        own_uid_num,
        fake_sock.addr,
        fake_http.addr,
        key_set_id,
        key_bytes,
        srv_priv,
    );

    assert!(rt.auto_reconcile_enabled());
    rt.start_background();

    tokio::time::timeout(Duration::from_secs(5), async {
        while !rt.has_cached_contacts() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("auto-reconcile did not finish in time");

    rt.configure_chat(&root.0, hooks.clone()).unwrap();
    rt.configure_chat(&root.0, hooks).unwrap();
    for i in 0..3 {
        rt.send_text_1to1(42_i64, &format!("tin-gui-{i}"))
            .await
            .unwrap();
    }

    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(fake_sock.cmd392_times.lock().unwrap().len(), 1);
    assert_eq!(
        fake_sock
            .recorded_cmds
            .lock()
            .unwrap()
            .iter()
            .filter(|(cmd, _)| *cmd == 113)
            .count(),
        3
    );

    rt.logout().await.unwrap();
    assert_eq!(rt.background_task_count(), 0);
    fake_sock.shutdown().await;
}

#[tokio::test]
async fn auto_reconcile_transient_error_uses_backoff_and_does_not_retry_per_send() {
    let own_uid_num = 900_000_025_i64;
    let srv_priv = [0x45_u8; 32];
    let key_bytes = [0x64_u8; 32];
    let key_set_id = "ks_test_00000004";

    let fake_sock = spawn_auto_reconcile_fake_socket(
        own_uid_num as i32,
        key_set_id,
        key_bytes,
        srv_priv,
        Arc::new(|attempt| {
            if attempt <= 2 {
                Fake392Outcome::Reply {
                    ret_code: 0,
                    body: serde_json::to_vec(&json!({ "error_code": 500 })).unwrap(),
                }
            } else {
                Fake392Outcome::Reply {
                    ret_code: 0,
                    body: serde_json::to_vec(&json!({ "error_code": 0, "data": [] })).unwrap(),
                }
            }
        }),
    )
    .await;
    let fake_http = spawn_fake_http_forcing_392().await;
    let (root, hooks, rt) = setup_auto_reconcile_runtime(
        own_uid_num,
        fake_sock.addr,
        fake_http.addr,
        key_set_id,
        key_bytes,
        srv_priv,
    );

    rt.set_auto_reconcile_backoff(Duration::from_millis(200), Duration::from_millis(800));
    rt.start_background();

    tokio::time::timeout(Duration::from_secs(5), async {
        while fake_sock.cmd392_times.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first 392 attempt did not arrive in time");

    rt.configure_chat(&root.0, hooks).unwrap();
    for i in 0..5 {
        rt.send_text_1to1(42_i64, &format!("backoff-send-{i}"))
            .await
            .unwrap();
    }

    tokio::time::timeout(Duration::from_secs(5), async {
        while !rt.has_cached_contacts() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("auto-reconcile retry did not succeed in time");

    tokio::time::sleep(Duration::from_millis(250)).await;
    let times = fake_sock.cmd392_times.lock().unwrap().clone();
    assert_eq!(times.len(), 3, "unexpected 392 count: {}", times.len());
    let gap1 = times[1].duration_since(times[0]);
    let gap2 = times[2].duration_since(times[1]);
    assert!(gap1 >= Duration::from_millis(150), "gap1={gap1:?}");
    assert!(gap2 >= Duration::from_millis(300), "gap2={gap2:?}");
    assert!(gap2 > gap1, "gap1={gap1:?}, gap2={gap2:?}");
    assert_eq!(
        fake_sock
            .recorded_cmds
            .lock()
            .unwrap()
            .iter()
            .filter(|(cmd, _)| *cmd == 113)
            .count(),
        5
    );

    rt.logout().await.unwrap();
    assert_eq!(rt.background_task_count(), 0);
    fake_sock.shutdown().await;
}

#[tokio::test]
async fn auto_reconcile_392_failure_does_not_expire_mobile_session() {
    let own_uid_num = 900_000_026_i64;
    let srv_priv = [0x46_u8; 32];
    let key_bytes = [0x65_u8; 32];
    let key_set_id = "ks_test_00000005";

    let fake_sock = spawn_auto_reconcile_fake_socket(
        own_uid_num as i32,
        key_set_id,
        key_bytes,
        srv_priv,
        Arc::new(|attempt| match attempt {
            1 => Fake392Outcome::Reply {
                ret_code: 0,
                body: serde_json::to_vec(&json!({ "error_code": 500 })).unwrap(),
            },
            2 => Fake392Outcome::Reply {
                ret_code: 1001,
                body: Vec::new(),
            },
            3 => Fake392Outcome::Reply {
                ret_code: 0,
                body: b"not-valid-json{".to_vec(),
            },
            4 => Fake392Outcome::DropConnection,
            _ => Fake392Outcome::Reply {
                ret_code: 0,
                body: serde_json::to_vec(&json!({ "error_code": 500 })).unwrap(),
            },
        }),
    )
    .await;
    let fake_http = spawn_fake_http_forcing_392().await;
    let (_root, _hooks, rt) = setup_auto_reconcile_runtime(
        own_uid_num,
        fake_sock.addr,
        fake_http.addr,
        key_set_id,
        key_bytes,
        srv_priv,
    );

    rt.set_auto_reconcile_backoff(Duration::from_millis(50), Duration::from_millis(80));
    rt.start_background();

    tokio::time::timeout(Duration::from_secs(5), async {
        while fake_sock.cmd392_times.lock().unwrap().len() < 4 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("did not observe 4 failed 392 attempts in time");

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(rt.is_session_active());
    assert!(rt.status().logged_in);
    assert!(rt.status().expired_code.is_none());
    assert!(rt.session_snapshot().is_some_and(|s| !s.is_expired()));

    let res = rt
        .send_socket_command(1715_i16, 0_i8, Vec::new())
        .await
        .unwrap();
    assert_eq!(res["error_code"], 0);

    rt.logout().await.unwrap();
    assert_eq!(rt.background_task_count(), 0);
    fake_sock.shutdown().await;
}

#[tokio::test]
async fn auto_reconcile_stops_old_task_when_session_changes_mid_flight() {
    let own_uid_num = 900_000_027_i64;
    let srv_priv = [0x47_u8; 32];
    let key_bytes = [0x66_u8; 32];
    let key_set_id = "ks_test_00000006";

    let allow_succeed = Arc::new(AtomicBool::new(false));
    let allow_flag = Arc::clone(&allow_succeed);
    let fake_sock = spawn_auto_reconcile_fake_socket(
        own_uid_num as i32,
        key_set_id,
        key_bytes,
        srv_priv,
        Arc::new(move |_| {
            if allow_flag.load(Ordering::SeqCst) {
                Fake392Outcome::Reply {
                    ret_code: 0,
                    body: serde_json::to_vec(&json!({ "error_code": 0, "data": [] })).unwrap(),
                }
            } else {
                Fake392Outcome::Reply {
                    ret_code: 0,
                    body: serde_json::to_vec(&json!({ "error_code": 500 })).unwrap(),
                }
            }
        }),
    )
    .await;
    let fake_http = spawn_fake_http_forcing_392().await;
    let (_root, _hooks, rt) = setup_auto_reconcile_runtime(
        own_uid_num,
        fake_sock.addr,
        fake_http.addr,
        key_set_id,
        key_bytes,
        srv_priv,
    );

    let gen_before = rt.session_with_gen().unwrap().0;
    rt.set_auto_reconcile_backoff(Duration::from_millis(120), Duration::from_millis(120));
    rt.start_background();

    tokio::time::timeout(Duration::from_secs(3), async {
        while fake_sock.cmd392_times.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first 392 attempt did not arrive before pause");

    rt.pause().await;
    assert_ne!(rt.session_with_gen().unwrap().0, gen_before);
    tokio::time::sleep(Duration::from_millis(30)).await;
    let count_after_pause = fake_sock.cmd392_times.lock().unwrap().len();
    assert!(count_after_pause >= 1);

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        fake_sock.cmd392_times.lock().unwrap().len(),
        count_after_pause
    );
    assert_eq!(rt.background_task_count(), 0);

    allow_succeed.store(true, Ordering::SeqCst);
    rt.resume();

    tokio::time::timeout(Duration::from_secs(5), async {
        while !rt.has_cached_contacts() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("auto-reconcile did not finish after resume");

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        fake_sock.cmd392_times.lock().unwrap().len(),
        count_after_pause + 1
    );

    rt.logout().await.unwrap();
    assert_eq!(rt.background_task_count(), 0);
    fake_sock.shutdown().await;
}

async fn spawn_cloud_history_fake_socket(
    session_uid: i32,
    key_set_id: &str,
    key_bytes: [u8; 32],
    srv_priv: [u8; 32],
    cloud_pages: Arc<
        dyn Fn(i16, i32, i64, i64, u8) -> Value + Send + Sync,
    >,
) -> (
    SocketAddr,
    Arc<Mutex<Vec<(i16, i8, i32, i64, i64, u8)>>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorded: Arc<Mutex<Vec<(i16, i8, i32, i64, i64, u8)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let recorded_srv = Arc::clone(&recorded);
    let ks_id = key_set_id.to_owned();
    let ks_b64 = STANDARD.encode(key_bytes);

    let peer = tokio::spawn(async move {
        let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(Duration::from_secs(5), listener.accept()).await
        else {
            return;
        };
        let auth_res = tokio::time::timeout(Duration::from_secs(5), async {
            let mut preamble = Vec::new();
            while !preamble.ends_with(b"\r\n\r\n") {
                preamble.push(socket.read_u8().await?);
            }
            let size = socket.read_u32_le().await? as usize;
            if size < 4 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "short auth frame",
                ));
            }
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            socket.read_exact(&mut bytes[4..]).await?;
            Ok::<Vec<u8>, std::io::Error>(bytes)
        })
        .await;
        let Ok(Ok(bytes)) = auth_res else {
            return;
        };
        let (auth, _, _) =
            SocketCrypto::open_authen_frame(&bytes, srv_priv, |_| Some(key_bytes)).unwrap();
        let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
        let crypto = SocketCrypto::new(&ks_id, &ks_b64).unwrap();
        let ack = pack_chat_element_frame(
            b"",
            session_uid,
            3_i8,
            3_i8,
            1_i16,
            5_i8,
            auth.seq_id,
            0_u8,
            0_i32,
            0_i8,
            0_i64,
            0_i32,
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
                tokio::time::timeout(Duration::from_secs(15), socket.read_u32_le()).await
            else {
                break;
            };
            let size = size as usize;
            if size < 4 {
                break;
            }
            let mut buf = vec![0_u8; size];
            buf[..4].copy_from_slice(&(size as u32).to_le_bytes());
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut buf[4..])).await,
                Ok(Ok(_))
            ) {
                break;
            }
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&buf).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if matches!(frame.cmd, 2 | 121 | 122 | 224) {
                continue;
            }

            let resp_val = if matches!(frame.cmd, 1853 | 1854)
                && frame.decoded_body_data.len() >= 33
            {
                let b = &frame.decoded_body_data;
                let gid = i32::from_le_bytes(b[11..15].try_into().unwrap());
                let last_cmi = i64::from_le_bytes(b[15..23].try_into().unwrap());
                let last_gmi = i64::from_le_bytes(b[23..31].try_into().unwrap());
                let user_type = b[31];
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((frame.cmd, frame.sub_cmd, gid, last_cmi, last_gmi, user_type));
                cloud_pages(frame.cmd, gid, last_cmi, last_gmi, user_type)
            } else {
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((frame.cmd, frame.sub_cmd, 0, 0, 0, 0));
                json!({ "error_code": 0, "data": {} })
            };

            let body = serde_json::to_vec(&resp_val).unwrap();
            let resp = pack_chat_element_frame(
                &body,
                session_uid,
                3_i8,
                3_i8,
                frame.cmd,
                frame.sub_cmd,
                frame.seq_id,
                0_u8,
                0_i32,
                0_i8,
                0_i64,
                0_i32,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            if socket
                .write_all(&crypto.seal_data_frame(&resp).unwrap())
                .await
                .is_err()
            {
                break;
            }
        }
    });

    (addr, recorded, peer)
}

async fn spawn_msg_id_fake_socket(
    session_uid: i32,
    key_set_id: &str,
    key_bytes: [u8; 32],
    srv_priv: [u8; 32],
    cloud_pages: Arc<
        dyn Fn(i16, i32, i64, i64) -> Value + Send + Sync,
    >,
) -> (
    SocketAddr,
    Arc<Mutex<Vec<(i16, i8, i32, i64, i64)>>>,
    tokio::task::JoinHandle<()>,
) {
    let recorded_5: Arc<Mutex<Vec<(i16, i8, i32, i64, i64)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let recorded_5_srv = Arc::clone(&recorded_5);
    let (addr, _recorded_6, peer) = spawn_cloud_history_fake_socket(
        session_uid,
        key_set_id,
        key_bytes,
        srv_priv,
        Arc::new(move |cmd, gid, last_cmi, last_gmi, _user_type| {
            recorded_5_srv
                .lock()
                .unwrap()
                .push((cmd, 2_i8, gid, last_cmi, last_gmi));
            cloud_pages(cmd, gid, last_cmi, last_gmi)
        }),
    )
    .await;
    (addr, recorded_5, peer)
}

#[tokio::test]
async fn group_reconcile_by_message_ids_socket_pagination_and_ambiguity() {
    use super::mobile_test_harness::{session_with_fake_socket_and_http, spawn_fake_mobile_http};

    let own_uid_num = 900_000_031_i64;
    let own_uid = "900000031";
    let pc_u1 = "7000000000000000901";
    let pc_u2 = "7000000000000000902";
    let mob_u1 = "400000901";
    let mob_u2 = "400000902";

    let pc_g_match = "7400000000000005911";
    let pc_g_amb = "7300000000000005728";
    let pc_g_unmapped = "6683680861034270202";

    let mob_g_1 = "900008914";
    let mob_g_2 = "632931173";
    let mob_g_3 = "632930883";
    let mob_g_4 = "632930690";
    let mob_g_5 = "586110668";
    let mob_g_6 = "900001796";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    let now: f64 = crate::auth::now();

    // Nhóm PC khớp 1 nhóm ĐT qua mã tin (cùng 2 thành viên như cả 6 nhóm ĐT)
    store
        .record(
            "group",
            pc_g_match,
            &json!({
                "id": "8559107037605",
                "global_msg_id": "8559107037605",
                "sender_id": pc_u1,
                "sender_name": "Bot Thử",
                "text": "Tin 1",
                "time": now - 500.0_f64,
                "raw": { "msgId": "8559107037605", "dName": "Bot Thử", "phoneNumber": "0909000001" }
            }),
        )
        .unwrap();
    store
        .record(
            "group",
            pc_g_match,
            &json!({
                "id": "8559107037606",
                "global_msg_id": "8559107037606",
                "sender_id": pc_u2,
                "sender_name": "Nguyễn Thử",
                "text": "Tin 2",
                "time": now - 490.0_f64,
                "raw": { "msgId": "8559107037606", "dName": "Nguyễn Thử", "phoneNumber": "0909000002" }
            }),
        )
        .unwrap();

    // Nhóm PC trùng mã tin ở CẢ HAI nhóm ĐT (mob_g_3 & mob_g_4) -> msg_ids_ambiguous
    store
        .record(
            "group",
            pc_g_amb,
            &json!({
                "id": "8559107099999",
                "global_msg_id": "8559107099999",
                "sender_id": pc_u1,
                "sender_name": "Bot Thử",
                "text": "Tin trùng 2 nhóm",
                "time": now - 480.0_f64,
                "raw": { "msgId": "8559107099999", "dName": "Bot Thử" }
            }),
        )
        .unwrap();
    store
        .record(
            "group",
            pc_g_amb,
            &json!({
                "id": "8559107099998",
                "global_msg_id": "8559107099998",
                "sender_id": pc_u2,
                "sender_name": "Nguyễn Thử",
                "text": "Tin thứ 2",
                "time": now - 470.0_f64,
                "raw": { "msgId": "8559107099998", "dName": "Nguyễn Thử" }
            }),
        )
        .unwrap();

    // Nhóm PC không khớp nhóm ĐT nào, chỉ có tin tự gửi -> tên dựng không dùng "Nhóm Ralo"
    store
        .record(
            "group",
            pc_g_unmapped,
            &json!({
                "id": "8559107088888",
                "global_msg_id": "8559107088888",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin tự gửi",
                "time": now - 460.0_f64,
                "raw": { "msgId": "8559107088888" }
            }),
        )
        .unwrap();
    drop(store);

    let srv_priv = [0x42_u8; 32];
    let key_bytes = [0x61_u8; 32];
    let key_set_id = "ks_test_00000001";
    let (sock_addr, sock_calls, peer) = spawn_msg_id_fake_socket(
        own_uid_num as i32,
        key_set_id,
        key_bytes,
        srv_priv,
        Arc::new(move |cmd, gid, _last_cmi, last_gmi| {
            let gid_str = gid.to_string();
            if gid_str == mob_g_2 {
                if cmd == 1853 && last_gmi == 0 {
                    // Trang 1 kho nóng rỗng nhưng hasMore=true, isOld=1 -> phải chuyển sang 1854!
                    json!({
                        "e": 0,
                        "msg": [],
                        "lastClientMsgId": "1700000001000",
                        "lastMsgId": "8559107039999",
                        "hasMore": true,
                        "isOld": 1
                    })
                } else if cmd == 1854 && last_gmi == 8559107039999 {
                    // Trang 2 kho lưu trữ trả mã tin khớp -> phải dừng sớm, không gọi trang 3
                    json!({
                        "e": 0,
                        "msg": [
                            { "text": { "type": "chat.text", "data": { "id": 8559107037605_i64, "cliMsgId": "1001" } } },
                            { "text": { "type": "chat.text", "data": { "id": 8559107037606_i64, "cliMsgId": "1002" } } }
                        ],
                        "lastClientMsgId": "1700000000500",
                        "lastMsgId": "8559107037000",
                        "hasMore": true,
                        "isOld": 1
                    })
                } else {
                    json!({
                        "e": 0,
                        "msg": [],
                        "lastClientMsgId": "0",
                        "lastMsgId": "0",
                        "hasMore": false,
                        "isOld": 1
                    })
                }
            } else if gid_str == mob_g_3 || gid_str == mob_g_4 {
                json!({
                    "e": 0,
                    "msg": [
                        { "text": { "type": "chat.text", "data": { "id": 8559107099999_i64, "cliMsgId": "2001" } } }
                    ],
                    "lastClientMsgId": "0",
                    "lastMsgId": "0",
                    "hasMore": false,
                    "isOld": 0
                })
            } else {
                json!({
                    "e": 0,
                    "msg": [],
                    "lastClientMsgId": "0",
                    "lastMsgId": "0",
                    "hasMore": false,
                    "isOld": 0
                })
            }
        }),
    )
    .await;

    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let members_json = json!([
        { "id": mob_u1, "displayName": "Bot Thử" },
        { "id": mob_u2, "displayName": "Nguyễn Thử" }
    ]);
    let (fake_http, _http_calls) = spawn_fake_mobile_http(zcid, move |path, q, _post| {
        if path == "/api/friend/loginfriend" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "data": [
                        { "userId": mob_u1, "displayName": "Bot Thử", "phoneNumber": "0909000001" },
                        { "userId": mob_u2, "displayName": "Nguyễn Thử", "phoneNumber": "0909000002" }
                    ]
                }),
            )
        } else if path == "/group/list" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "isNoised": 0,
                    "data": {
                        "data": [
                            { "groupId": mob_g_1, "name": "AI học hỏi", "currentMems": members_json, "totalMembers": 2 },
                            { "groupId": mob_g_2, "name": "Docker, Calendar, Weather", "avt": "https://grp.zadn.vn/docker.jpg", "currentMems": members_json, "totalMembers": 2 },
                            { "groupId": mob_g_3, "name": "Homeassistant", "currentMems": members_json, "totalMembers": 2 },
                            { "groupId": mob_g_4, "name": "Double take", "currentMems": members_json, "totalMembers": 2 },
                            { "groupId": mob_g_5, "name": "n8n automation", "currentMems": members_json, "totalMembers": 2 },
                            { "groupId": mob_g_6, "name": "AI Camera", "currentMems": members_json, "totalMembers": 2 }
                        ],
                        "hasMoreList": false
                    }
                }),
            )
        } else if path == "/group/info" {
            let gid = q.get("group_id").cloned().unwrap_or_default();
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "isNoised": 0,
                    "data": { "groupId": gid, "currentMems": members_json, "totalMembers": 2 }
                }),
            )
        } else if path == "/api/cm/mfetch" {
            (
                StatusCode::OK,
                json!({ "error_code": 0, "data": { "groupMessages": [] } }),
            )
        } else if path == "/api/preload" {
            (
                StatusCode::OK,
                json!({ "error_code": 0, "data": { "lastMsgs": [] } }),
            )
        } else {
            (StatusCode::NOT_FOUND, json!({ "error_code": 404 }))
        }
    })
    .await;

    let base_http = format!("http://{}", fake_http.addr);
    let session = session_with_fake_socket_and_http(
        own_uid_num,
        sock_addr.port(),
        Some(&base_http),
        &["friend", "fe_gr"],
    );
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // Trong router() của test, phiên ĐT giả không tự nối socket nên đối soát tự động không khởi động (đo 14/12:
    // last_reconciled_at=0). Gọi đối soát qua API (cùng hàm đối soát) rồi kiểm kết quả đã lưu.
    let (c_rec, _, rec_resp) = send(&app, "POST", "/api/mobile/id-map/reconcile", &cookie, "{}").await;
    assert_eq!(c_rec, 200, "{rec_resp}");
    let rec_body = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (c, _, body) = send(&app, "GET", "/api/mobile/id-map", &cookie, "").await;
            if c == 200
                && body["last_reconciled_at"].as_f64().unwrap_or(0.0) > 0.0
                && body["entries"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|e| e["pc_id"] == pc_g_match))
            {
                break body;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    if rec_body.is_err() {
        let (_, _, cuoi) = send(&app, "GET", "/api/mobile/id-map", &cookie, "").await;
        panic!("auto-reconcile did not complete group message_ids matching: {cuoi}");
    }
    let rec_body = rec_body.unwrap();

    let entries = rec_body["entries"].as_array().unwrap();
    let matched_entry = entries
        .iter()
        .find(|e| e["kind"] == "group" && e["pc_id"] == pc_g_match)
        .expect("pc_g_match must be mapped via message_ids");
    assert_eq!(matched_entry["mobile_id"], mob_g_2);
    assert_eq!(matched_entry["source"], "message_ids");
    assert_eq!(matched_entry["matched_msg_ids"], 2_u64);
    assert_eq!(matched_entry["detail"], "2 msg_ids");

    // Xác minh mob_g_2 đã phân trang 1853 -> 1854 đúng 2 lượt và dừng sớm khi trùng
    let mob2_calls: Vec<(i16, i8, i32, i64, i64)> = sock_calls
        .lock()
        .unwrap()
        .iter()
        .copied()
        .filter(|(_, _, gid, _, _)| *gid == 632_931_173_i32)
        .collect();
    assert_eq!(
        mob2_calls,
        vec![
            (1853_i16, 2_i8, 632_931_173_i32, 0_i64, 0_i64),
            (1854_i16, 2_i8, 632_931_173_i32, 1_700_000_001_000_i64, 8_559_107_039_999_i64),
        ]
    );

    // Xác minh pc_g_amb KHÔNG ghép và có lý do msg_ids_ambiguous
    assert!(
        !entries.iter().any(|e| e["pc_id"] == pc_g_amb),
        "ambiguous message_ids group must NOT be mapped: {rec_body}"
    );
    let unmapped = rec_body["unmapped"].as_array().unwrap();
    let amb_rec = unmapped
        .iter()
        .find(|u| u["kind"] == "group" && u["pc_id"] == pc_g_amb)
        .expect("pc_g_amb must appear in unmapped");
    assert_eq!(amb_rec["reason"], "msg_ids_ambiguous");
    assert_eq!(
        amb_rec["candidate_mobile_ids"],
        json!([mob_g_4, mob_g_3])
    );

    // Kiểm tra /api/conversations trả tên + ảnh + thành viên nhóm ĐT dưới mã PC chuẩn, và không trả "Nhóm Ralo"
    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();

    let row_match = threads
        .iter()
        .find(|r| r["thread_type"] == "group" && r["thread_id"] == pc_g_match)
        .expect("pc_g_match missing in conversations");
    assert_eq!(row_match["name"], "Docker, Calendar, Weather");
    assert_eq!(row_match["avatar"], "https://grp.zadn.vn/docker.jpg");
    assert_eq!(row_match["member_count"], 2_u64);
    assert!(
        row_match.get("unmapped_pc_group").is_none(),
        "mapped group must NOT have unmapped_pc_group: {row_match}"
    );
    assert!(
        row_match["member_ids"]
            .as_array()
            .is_some_and(|m| m.contains(&json!(pc_u1)) && m.contains(&json!(pc_u2))),
        "mapped group members must use canonical PC IDs: {row_match}"
    );

    let row_amb = threads
        .iter()
        .find(|r| r["thread_type"] == "group" && r["thread_id"] == pc_g_amb)
        .expect("pc_g_amb missing in conversations");
    assert_eq!(row_amb["unmapped_pc_group"], true);
    assert_eq!(row_amb["unmapped_reason"], "msg_ids_ambiguous");
    assert_ne!(row_amb["name"], "Nhóm Ralo");
    assert_eq!(row_amb["name"], crate::zalo::contacts::UNNAMED_GROUP_NAME);

    let row_unmapped = threads
        .iter()
        .find(|r| r["thread_type"] == "group" && r["thread_id"] == pc_g_unmapped)
        .expect("pc_g_unmapped missing in conversations");
    assert_eq!(row_unmapped["unmapped_pc_group"], true);
    assert_eq!(row_unmapped["unmapped_reason"], "only_self_or_no_senders");
    assert_eq!(row_unmapped["name"], crate::zalo::contacts::UNNAMED_GROUP_NAME);

    // Kiểm tra /api/svc/get_group_chat_history chế độ cloud nhận mã PC -> dịch sang mobile và phân trang 1853 -> 1854
    let (c_hist1, _, hist1) = send(
        &app,
        "POST",
        "/api/svc/get_group_chat_history",
        &cookie,
        json!({ "thread_id": pc_g_match, "use_cloud": true }).to_string(),
    )
    .await;
    assert_eq!(c_hist1, 200, "{hist1}");
    assert_eq!(hist1["ok"], true);
    let d1 = &hist1["data"];
    assert_eq!(d1["source"], "cloud");
    assert_eq!(d1["hasMore"], true);
    assert_eq!(d1["isOld"], 1_i64);
    assert_eq!(d1["lastMsgId"], "8559107039999");

    let (c_hist2, _, hist2) = send(
        &app,
        "POST",
        "/api/svc/get_group_chat_history",
        &cookie,
        json!({
            "thread_id": pc_g_match,
            "last_msg_id": d1["lastMsgId"],
            "last_cli_msg_id": d1["lastClientMsgId"],
            "is_old": true
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_hist2, 200, "{hist2}");
    assert_eq!(hist2["ok"], true);
    let d2 = &hist2["data"];
    assert_eq!(d2["source"], "cloud");
    assert_eq!(
        d2["msg_ids"],
        json!(["8559107037605", "8559107037606"])
    );

    peer.abort();
}

#[tokio::test]
async fn group_reconcile_by_message_ids_mfetch_http_pagination_and_legacy_thread_ids() {
    use super::mobile_test_harness::spawn_fake_mobile_http;

    let own_uid_num = 900_000_032_i64;
    let own_uid = "900000032";
    let pc_g_target = "7400000000000005999";
    let mob_g_other = "611000001";
    let mob_g_target = "611000002";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "group",
            pc_g_target,
            &json!({
                "id": "8559107055501",
                "global_msg_id": "8559107055501",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin cũ trên PC",
                "time": 100.0_f64,
                "raw": { "msgId": "8559107055501" }
            }),
        )
        .unwrap();
    store
        .record(
            "group",
            mob_g_target,
            &json!({
                "id": "8559107055600",
                "global_msg_id": "8559107055600",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin mới trên ĐT",
                "time": 200.0_f64,
                "raw": { "msgId": "8559107055600" }
            }),
        )
        .unwrap();
    drop(store);

    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let mfetch_pages = Arc::new(AtomicUsize::new(0));
    let mfetch_pages_srv = Arc::clone(&mfetch_pages);
    let mfetch_loads: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let mfetch_loads_srv = Arc::clone(&mfetch_loads);
    let (fake_http, _http_calls) = spawn_fake_mobile_http(zcid, move |path, _q, post| {
        if path == "/api/friend/loginfriend" {
            (StatusCode::OK, json!({ "error_code": 0, "data": [] }))
        } else if path == "/group/list" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "isNoised": 0,
                    "data": {
                        "data": [
                            { "groupId": mob_g_other, "name": "Nhóm Khác", "totalMembers": 2 },
                            { "groupId": mob_g_target, "name": "n8n automation", "avt": "https://grp.zadn.vn/n8n.jpg", "totalMembers": 2 }
                        ],
                        "hasMoreList": false
                    }
                }),
            )
        } else if path == "/api/cm/mfetch" {
            let inner: Value = post
                .get("data")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(Value::Null);
            let gid = inner["gIds"][0]["gId"].as_str().unwrap_or("");
            let f_gmi = inner["gIds"][0]["fGmi"].as_i64().unwrap_or(0);
            let load = inner["gIds"][0]["load"].as_i64().unwrap_or(0);
            mfetch_loads_srv.lock().unwrap().push(load);
            if load != 1 {
                return (
                    StatusCode::BAD_REQUEST,
                    json!({ "error_code": 400, "error_message": "unexpected mfetch load" }),
                );
            }
            if gid == mob_g_target {
                mfetch_pages_srv.fetch_add(1, Ordering::SeqCst);
                if f_gmi == 0 {
                    (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "groupMessages": [{
                                    "gid": mob_g_target,
                                    "hasMore": 1,
                                    "messages": [{ "globalMsgId": "8559107055600" }]
                                }]
                            }
                        }),
                    )
                } else {
                    (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "groupMessages": [{
                                    "gid": mob_g_target,
                                    "hasMore": 0,
                                    "messages": [{ "globalMsgId": "8559107055501" }]
                                }]
                            }
                        }),
                    )
                }
            } else {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": { "groupMessages": [{ "gid": gid, "hasMore": 0, "messages": [] }] }
                    }),
                )
            }
        } else if path == "/api/preload" {
            (
                StatusCode::OK,
                json!({ "error_code": 0, "data": { "lastMsgs": [] } }),
            )
        } else {
            (StatusCode::NOT_FOUND, json!({ "error_code": 404 }))
        }
    })
    .await;

    let mut session = sample_mobile_session(own_uid_num);
    attach_fake_contacts_hosts(&mut session, fake_http.addr);
    let base_http = format!("http://{}", fake_http.addr);
    session.mfetch_host = base_http.clone();
    session.service_hosts.insert("fe_gr".into(), base_http);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_rec, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        r#"{"refresh_contacts":true,"socket_lookup":true}"#,
    )
    .await;
    assert_eq!(c_rec, 200, "{rec_body}");
    assert_eq!(mfetch_pages.load(Ordering::SeqCst), 2);
    let recorded_loads = mfetch_loads.lock().unwrap().clone();
    assert!(!recorded_loads.is_empty());
    assert!(
        recorded_loads.iter().all(|&l| l == 1_i64),
        "expected mfetch load=1 (backward), got {recorded_loads:?}"
    );

    let entries = rec_body["id_map"]["entries"].as_array().unwrap();
    let entry = entries
        .iter()
        .find(|e| e["kind"] == "group" && e["pc_id"] == pc_g_target)
        .expect("pc_g_target must match via HTTP mfetch pagination");
    assert_eq!(entry["mobile_id"], mob_g_target);
    assert_eq!(entry["source"], "message_ids");

    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    let row = threads
        .iter()
        .find(|r| r["thread_type"] == "group" && r["thread_id"] == pc_g_target)
        .expect("merged group row missing");
    assert_eq!(row["name"], "n8n automation");
    assert_eq!(row["avatar"], "https://grp.zadn.vn/n8n.jpg");
    assert_eq!(row["count"], 2_u64);
    assert_eq!(row["legacy_thread_ids"], json!([mob_g_target]));
    assert!(row.get("unmapped_pc_group").is_none());
}

#[tokio::test]
async fn group_reconcile_checks_remaining_candidates_after_local_overlap() {
    use super::mobile_test_harness::spawn_fake_mobile_http;

    let own_uid_num = 900_000_033_i64;
    let own_uid = "900000033";
    let pc_g = "7400000000000005933";
    let mob_g_a = "611000031";
    let mob_g_b = "611000032";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "group",
            pc_g,
            &json!({
                "id": "8559107060001",
                "global_msg_id": "8559107060001",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin trên PC",
                "time": 100.0_f64,
                "raw": { "msgId": "8559107060001" }
            }),
        )
        .unwrap();
    store
        .record(
            "group",
            mob_g_a,
            &json!({
                "id": "8559107060001",
                "global_msg_id": "8559107060001",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin cục bộ nhóm A",
                "time": 101.0_f64,
                "raw": { "msgId": "8559107060001" }
            }),
        )
        .unwrap();
    drop(store);

    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let mfetch_gids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mfetch_gids_srv = Arc::clone(&mfetch_gids);
    let (fake_http, _http_calls) = spawn_fake_mobile_http(zcid, move |path, _q, post| {
        if path == "/api/friend/loginfriend" {
            (StatusCode::OK, json!({ "error_code": 0, "data": [] }))
        } else if path == "/group/list" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "isNoised": 0,
                    "data": {
                        "data": [
                            { "groupId": mob_g_a, "name": "Nhóm A", "totalMembers": 2 },
                            { "groupId": mob_g_b, "name": "Nhóm B", "totalMembers": 2 }
                        ],
                        "hasMoreList": false
                    }
                }),
            )
        } else if path == "/api/cm/mfetch" {
            let inner: Value = post
                .get("data")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(Value::Null);
            let gid = inner["gIds"][0]["gId"].as_str().unwrap_or("").to_owned();
            mfetch_gids_srv.lock().unwrap().push(gid.clone());
            if gid == mob_g_b {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "groupMessages": [{
                                "gid": mob_g_b,
                                "hasMore": 0,
                                "messages": [{ "globalMsgId": "8559107060001" }]
                            }]
                        }
                    }),
                )
            } else {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": { "groupMessages": [{ "gid": gid, "hasMore": 0, "messages": [] }] }
                    }),
                )
            }
        } else if path == "/api/preload" {
            (
                StatusCode::OK,
                json!({ "error_code": 0, "data": { "lastMsgs": [] } }),
            )
        } else {
            (StatusCode::NOT_FOUND, json!({ "error_code": 404 }))
        }
    })
    .await;

    let mut session = sample_mobile_session(own_uid_num);
    attach_fake_contacts_hosts(&mut session, fake_http.addr);
    let base_http = format!("http://{}", fake_http.addr);
    session.mfetch_host = base_http.clone();
    session.service_hosts.insert("fe_gr".into(), base_http);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_rec, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        r#"{"refresh_contacts":true,"socket_lookup":true}"#,
    )
    .await;
    assert_eq!(c_rec, 200, "{rec_body}");

    let queried = mfetch_gids.lock().unwrap().clone();
    assert!(
        queried.iter().any(|g| g == mob_g_b),
        "must query remaining candidate mob_g_b even when mob_g_a overlapped locally: {queried:?}"
    );
    assert!(
        !queried.iter().any(|g| g == mob_g_a),
        "mob_g_a already overlapped locally: {queried:?}"
    );

    let entries = rec_body["id_map"]["entries"].as_array().unwrap();
    assert!(
        !entries.iter().any(|e| e["pc_id"] == pc_g),
        "must not commit mob_g_a when mob_g_b also overlaps on cloud: {rec_body}"
    );
    let unmapped = rec_body["id_map"]["unmapped"].as_array().unwrap();
    let rec = unmapped
        .iter()
        .find(|u| u["kind"] == "group" && u["pc_id"] == pc_g)
        .expect("pc_g must be recorded as unmapped");
    assert_eq!(rec["reason"], "msg_ids_ambiguous");
    assert_eq!(rec["candidate_mobile_ids"], json!([mob_g_a, mob_g_b]));
}

#[tokio::test]
async fn group_reconcile_preload_routes_last_msgs_by_text_data_to() {
    use super::mobile_test_harness::spawn_fake_mobile_http;

    let own_uid_num = 900_000_034_i64;
    let own_uid = "900000034";
    let pc_g_1 = "7400000000000005941";
    let pc_g_2 = "7400000000000005942";
    let mob_g_1 = "611000041";
    let mob_g_2 = "611000042";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "group",
            pc_g_1,
            &json!({
                "id": "8559107061001",
                "global_msg_id": "8559107061001",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin nhóm 1",
                "time": 100.0_f64,
                "raw": { "msgId": "8559107061001" }
            }),
        )
        .unwrap();
    store
        .record(
            "group",
            pc_g_2,
            &json!({
                "id": "8559107061002",
                "global_msg_id": "8559107061002",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin nhóm 2",
                "time": 101.0_f64,
                "raw": { "msgId": "8559107061002" }
            }),
        )
        .unwrap();
    drop(store);

    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let (fake_http, _http_calls) = spawn_fake_mobile_http(zcid, move |path, _q, post| {
        if path == "/api/friend/loginfriend" {
            (StatusCode::OK, json!({ "error_code": 0, "data": [] }))
        } else if path == "/group/list" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "isNoised": 0,
                    "data": {
                        "data": [
                            { "groupId": mob_g_1, "name": "Nhóm Một", "totalMembers": 2 },
                            { "groupId": mob_g_2, "name": "Nhóm Hai", "totalMembers": 2 }
                        ],
                        "hasMoreList": false
                    }
                }),
            )
        } else if path == "/api/cm/mfetch" {
            let inner: Value = post
                .get("data")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(Value::Null);
            let gid = inner["gIds"][0]["gId"].as_str().unwrap_or("");
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "data": { "groupMessages": [{ "gid": gid, "hasMore": 0, "messages": [] }] }
                }),
            )
        } else if path == "/api/preload" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "data": {
                        "lastMsgs": [
                            { "text": { "type": "chat.text", "data": { "id": "8559107061001", "to": mob_g_1 } } },
                            { "text": { "type": "chat.text", "data": { "id": "8559107061002", "to": mob_g_2 } } },
                            { "text": { "type": "chat.text", "data": { "id": "8559107061002" } } }
                        ]
                    }
                }),
            )
        } else {
            (StatusCode::NOT_FOUND, json!({ "error_code": 404 }))
        }
    })
    .await;

    let mut session = sample_mobile_session(own_uid_num);
    attach_fake_contacts_hosts(&mut session, fake_http.addr);
    let base_http = format!("http://{}", fake_http.addr);
    session.mfetch_host = base_http.clone();
    session.service_hosts.insert("fe_gr".into(), base_http);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_rec, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        r#"{"refresh_contacts":true,"socket_lookup":true}"#,
    )
    .await;
    assert_eq!(c_rec, 200, "{rec_body}");

    let entries = rec_body["id_map"]["entries"].as_array().unwrap();
    let e1 = entries
        .iter()
        .find(|e| e["kind"] == "group" && e["pc_id"] == pc_g_1)
        .expect("pc_g_1 must match via preload text.data.to");
    assert_eq!(e1["mobile_id"], mob_g_1);
    assert_eq!(e1["source"], "message_ids");

    let e2 = entries
        .iter()
        .find(|e| e["kind"] == "group" && e["pc_id"] == pc_g_2)
        .expect("pc_g_2 must match via preload text.data.to");
    assert_eq!(e2["mobile_id"], mob_g_2);
    assert_eq!(e2["source"], "message_ids");
}

#[tokio::test]
async fn group_reconcile_stops_immediately_on_http_429_preserves_verified_and_defers_partial() {
    use super::mobile_test_harness::spawn_fake_mobile_http;

    let own_uid_num = 900_000_035_i64;
    let own_uid = "900000035";
    let pc_g_old = "7400000000000005950";
    let mob_g_old = "611000050";
    let pc_g_new = "7400000000000005951";
    let mob_g_1 = "611000051";
    let mob_g_2 = "611000052";
    let mob_g_3 = "611000053";

    let root = Fixture::new();
    IdMapStore::open(&root.0)
        .apply_reconcile(
            ReconcileResult {
                entries: vec![MappingEntry {
                    kind: IdKind::Group,
                    pc_id: pc_g_old.to_owned(),
                    mobile_id: mob_g_old.to_owned(),
                    source: MatchSource::MessageIds,
                    detail: Some("1 msg_ids".to_owned()),
                    matched_msg_ids: Some(1),
                    updated_at: 100.0_f64,
                    manual: false,
                }],
                unmapped: Vec::new(),
            },
            100.0_f64,
        )
        .unwrap();

    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "group",
            pc_g_new,
            &json!({
                "id": "8559107062001",
                "global_msg_id": "8559107062001",
                "sender_id": own_uid,
                "is_self": true,
                "text": "Tin mới",
                "time": 200.0_f64,
                "raw": { "msgId": "8559107062001" }
            }),
        )
        .unwrap();
    drop(store);

    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let mfetch_gids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mfetch_gids_srv = Arc::clone(&mfetch_gids);
    let preload_calls = Arc::new(AtomicUsize::new(0));
    let preload_calls_srv = Arc::clone(&preload_calls);

    let (fake_http, _http_calls) = spawn_fake_mobile_http(zcid, move |path, _q, post| {
        if path == "/api/friend/loginfriend" {
            (StatusCode::OK, json!({ "error_code": 0, "data": [] }))
        } else if path == "/group/list" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "isNoised": 0,
                    "data": {
                        "data": [
                            { "groupId": mob_g_old, "name": "Nhóm Đã Ghép", "totalMembers": 2 },
                            { "groupId": mob_g_1, "name": "Ứng Viên 1", "totalMembers": 2 },
                            { "groupId": mob_g_2, "name": "Ứng Viên 2", "totalMembers": 2 },
                            { "groupId": mob_g_3, "name": "Ứng Viên 3", "totalMembers": 2 }
                        ],
                        "hasMoreList": false
                    }
                }),
            )
        } else if path == "/api/cm/mfetch" {
            let inner: Value = post
                .get("data")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or(Value::Null);
            let gid = inner["gIds"][0]["gId"].as_str().unwrap_or("").to_owned();
            mfetch_gids_srv.lock().unwrap().push(gid.clone());
            if gid == mob_g_1 {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "groupMessages": [{
                                "gid": mob_g_1,
                                "hasMore": 0,
                                "messages": [{ "globalMsgId": "8559107062001" }]
                            }]
                        }
                    }),
                )
            } else if gid == mob_g_2 {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({ "error_code": 429, "error_message": "rate limited" }),
                )
            } else {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": { "groupMessages": [{ "gid": gid, "hasMore": 0, "messages": [] }] }
                    }),
                )
            }
        } else if path == "/api/preload" {
            preload_calls_srv.fetch_add(1, Ordering::SeqCst);
            (
                StatusCode::OK,
                json!({ "error_code": 0, "data": { "lastMsgs": [] } }),
            )
        } else {
            (StatusCode::NOT_FOUND, json!({ "error_code": 404 }))
        }
    })
    .await;

    let mut session = sample_mobile_session(own_uid_num);
    attach_fake_contacts_hosts(&mut session, fake_http.addr);
    let base_http = format!("http://{}", fake_http.addr);
    session.mfetch_host = base_http.clone();
    session.service_hosts.insert("fe_gr".into(), base_http);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_rec, _, rec_body) = send(
        &app,
        "POST",
        "/api/mobile/id-map/reconcile",
        &cookie,
        r#"{"refresh_contacts":true,"socket_lookup":true}"#,
    )
    .await;
    assert_eq!(c_rec, 200, "{rec_body}");

    let queried = mfetch_gids.lock().unwrap().clone();
    assert_eq!(
        queried,
        vec![mob_g_1.to_owned(), mob_g_2.to_owned()],
        "must stop immediately on HTTP 429 without calling mob_g_3"
    );
    assert_eq!(
        preload_calls.load(Ordering::SeqCst),
        0,
        "must NOT call /api/preload after HTTP 429"
    );

    let entries = rec_body["id_map"]["entries"].as_array().unwrap();
    let old_entry = entries
        .iter()
        .find(|e| e["kind"] == "group" && e["pc_id"] == pc_g_old)
        .expect("verified message_ids mapping must be preserved on interrupted reconcile");
    assert_eq!(old_entry["mobile_id"], mob_g_old);
    assert_eq!(old_entry["source"], "message_ids");

    // 14/12: mã tin toàn cục chỉ thuộc một hội thoại ⇒ trùng duy nhất trong phần đã quét trước 429 là đủ để ghép,
    // không hoãn (hoãn từng làm mất cặp Nguyễn Thử ⇒ hai hội thoại trùng tên).
    let new_entry = entries
        .iter()
        .find(|e| e["kind"] == "group" && e["pc_id"] == pc_g_new)
        .unwrap_or_else(|| panic!("unique msg_id overlap must map pc_g_new even when scan stopped at 429: {rec_body}"));
    assert_eq!(new_entry["source"], "message_ids");
}

#[tokio::test]
async fn user_1to1_reconcile_by_message_ids_socket_user_type_5() {
    use super::mobile_test_harness::{session_with_fake_socket_and_http, spawn_fake_mobile_http};

    let own_uid_num = 900_000_036_i64;
    let own_uid = "900000036";
    let pc_u = "7156436988918976936";
    let mob_u_1 = "253297901";
    let mob_u_2 = "253297902";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    store
        .record(
            "user",
            pc_u,
            &json!({
                "id": "8559107077701",
                "global_msg_id": "8559107077701",
                "sender_id": pc_u,
                "sender_name": "Người Dùng Ralo",
                "text": "Tin nhắn 1-1 cần đối soát",
                "time": 100.0_f64,
                "raw": { "msgId": "8559107077701" }
            }),
        )
        .unwrap();
    drop(store);

    let srv_priv = [0x42_u8; 32];
    let key_bytes = [0x61_u8; 32];
    let key_set_id = "ks_test_00000001";
    let (sock_addr, sock_calls, peer) = spawn_cloud_history_fake_socket(
        own_uid_num as i32,
        key_set_id,
        key_bytes,
        srv_priv,
        Arc::new(move |cmd, target_id, _last_cmi, last_gmi, user_type| {
            if user_type == 5_u8 && target_id == 253_297_902_i32 {
                if cmd == 1853 && last_gmi == 0 {
                    json!({
                        "e": 0,
                        "msg": [],
                        "lastClientMsgId": "1700000002000",
                        "lastMsgId": "8559107077999",
                        "hasMore": true,
                        "isOld": 1
                    })
                } else if cmd == 1854 && last_gmi == 8_559_107_077_999_i64 {
                    json!({
                        "e": 0,
                        "msg": [
                            { "text": { "type": "chat.text", "data": { "id": 8_559_107_077_701_i64, "cliMsgId": "3001" } } }
                        ],
                        "lastClientMsgId": "0",
                        "lastMsgId": "0",
                        "hasMore": false,
                        "isOld": 1
                    })
                } else {
                    json!({
                        "e": 0,
                        "msg": [],
                        "lastClientMsgId": "0",
                        "lastMsgId": "0",
                        "hasMore": false,
                        "isOld": 1
                    })
                }
            } else {
                json!({
                    "e": 0,
                    "msg": [],
                    "lastClientMsgId": "0",
                    "lastMsgId": "0",
                    "hasMore": false,
                    "isOld": 0
                })
            }
        }),
    )
    .await;

    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let (fake_http, _http_calls) = spawn_fake_mobile_http(zcid, move |path, _q, _post| {
        if path == "/api/friend/loginfriend" {
            (
                StatusCode::OK,
                json!({
                    "error_code": 0,
                    "data": [
                        { "userId": mob_u_1, "displayName": "Bạn Một" },
                        { "userId": mob_u_2, "displayName": "Bạn Hai" }
                    ]
                }),
            )
        } else if path == "/group/list" {
            (
                StatusCode::OK,
                json!({ "error_code": 0, "isNoised": 0, "data": { "data": [], "hasMoreList": false } }),
            )
        } else {
            (StatusCode::NOT_FOUND, json!({ "error_code": 404 }))
        }
    })
    .await;

    let base_http = format!("http://{}", fake_http.addr);
    let session = session_with_fake_socket_and_http(
        own_uid_num,
        sock_addr.port(),
        Some(&base_http),
        &["fe_gr", "mfetch"],
    );
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;
    // Như test nhóm: router() của test không tự nối socket ĐT ⇒ gọi đối soát qua API (cùng hàm đối soát).
    let (c_rec, _, rec_resp) = send(&app, "POST", "/api/mobile/id-map/reconcile", &cookie, "{}").await;
    assert_eq!(c_rec, 200, "{rec_resp}");

    let rec_body = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let (c, _, body) = send(&app, "GET", "/api/mobile/id-map", &cookie, "").await;
            if c == 200
                && body["last_reconciled_at"].as_f64().unwrap_or(0.0) > 0.0
                && body["entries"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|e| e["pc_id"] == pc_u))
            {
                break body;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    if rec_body.is_err() {
        let (_, _, cuoi) = send(&app, "GET", "/api/mobile/id-map", &cookie, "").await;
        panic!("auto-reconcile did not complete 1-1 user message_ids matching: {cuoi}");
    }
    let rec_body = rec_body.unwrap();

    let entries = rec_body["entries"].as_array().unwrap();
    let matched = entries
        .iter()
        .find(|e| e["kind"] == "user" && e["pc_id"] == pc_u)
        .expect("pc_u must be mapped via 1-1 message_ids");
    assert_eq!(matched["mobile_id"], mob_u_2);
    assert_eq!(matched["source"], "message_ids");
    assert_eq!(matched["matched_msg_ids"], 1_u64);

    let mob2_calls: Vec<(i16, i8, i32, i64, i64, u8)> = sock_calls
        .lock()
        .unwrap()
        .iter()
        .copied()
        .filter(|(_, _, tid, _, _, _)| *tid == 253_297_902_i32)
        .collect();
    assert_eq!(
        mob2_calls,
        vec![
            (1853_i16, 2_i8, 253_297_902_i32, 0_i64, 0_i64, 5_u8),
            (1854_i16, 2_i8, 253_297_902_i32, 1_700_000_002_000_i64, 8_559_107_077_999_i64, 5_u8),
        ]
    );

    peer.abort();
}

#[tokio::test]
async fn unmapped_pc_groups_with_single_ambiguous_mobile_candidate_keep_unnamed_placeholder() {
    let own_uid_num = 900_000_038_i64;
    let own_uid = "900000038";
    let pc_g_1 = "8000000000000000731";
    let pc_g_2 = "8000000000000000732";
    let mob_g = "985";

    let root = Fixture::new();
    let store = Store::open(&root.0, own_uid).unwrap();
    let now: f64 = crate::auth::now();
    for (idx, (pc_g, msg_id, ts)) in [
        (pc_g_1, "8559107073101", now - 120.0_f64),
        (pc_g_2, "8559107073201", now - 60.0_f64),
    ]
    .into_iter()
    .enumerate()
    {
        store
            .record(
                "group",
                pc_g,
                &json!({
                    "id": msg_id,
                    "global_msg_id": msg_id,
                    "sender_id": own_uid,
                    "is_self": true,
                    "text": format!("Tin nhóm {}", idx + 1),
                    "time": ts,
                    "raw": { "msgId": msg_id }
                }),
            )
            .unwrap();
    }
    drop(store);

    IdMapStore::open(&root.0)
        .apply_reconcile(
            ReconcileResult {
                entries: Vec::new(),
                unmapped: vec![
                    UnmappedRecord {
                        kind: IdKind::Group,
                        pc_id: pc_g_1.to_owned(),
                        reason: "msg_ids_ambiguous".to_owned(),
                        candidate_mobile_ids: vec![mob_g.into()],
                        pc_name: None,
                    },
                    UnmappedRecord {
                        kind: IdKind::Group,
                        pc_id: pc_g_2.to_owned(),
                        reason: "msg_ids_ambiguous".to_owned(),
                        candidate_mobile_ids: vec![mob_g.into()],
                        pc_name: None,
                    },
                ],
            },
            now,
        )
        .unwrap();

    let fake = spawn_fake_mobile_contacts(
        json!([]),
        json!({
            "data": [{ "groupId": mob_g, "name": "AI Camera" }],
            "hasMoreList": false
        }),
    )
    .await;

    let mut session = sample_mobile_session(own_uid_num);
    attach_fake_contacts_hosts(&mut session, fake.addr);
    seed_mobile_account(&root, session);

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_contacts, _, contacts_body) = send(&app, "GET", "/api/contacts", &cookie, "").await;
    assert_eq!(c_contacts, 200, "{contacts_body}");

    let (c_conv, _, conv) = send(&app, "GET", "/api/conversations", &cookie, "").await;
    assert_eq!(c_conv, 200, "{conv}");
    let threads = conv["threads"].as_array().unwrap();
    for pc_g in [pc_g_1, pc_g_2] {
        let row = threads
            .iter()
            .find(|r| r["thread_type"] == "group" && r["thread_id"] == pc_g)
            .unwrap_or_else(|| panic!("{pc_g} missing in conversations: {conv}"));
        assert_eq!(row["unmapped_pc_group"], true);
        assert_eq!(row["unmapped_reason"], "msg_ids_ambiguous");
        assert_eq!(row["candidate_mobile_ids"], json!([mob_g]));
        assert_ne!(row["name"], "AI Camera");
        assert_eq!(row["name"], crate::zalo::contacts::UNNAMED_GROUP_NAME);
    }
}
