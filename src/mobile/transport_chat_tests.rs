use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::net::TcpListener;

const TEST_IO_TIMEOUT: Duration = Duration::from_secs(3);

async fn pair() -> (MobileSocket, mpsc::Receiver<TimelinePushRaw>, TcpStream, SocketCrypto) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (client, server) = tokio::time::timeout(TEST_IO_TIMEOUT, async {
        tokio::join!(TcpStream::connect(listener.local_addr().unwrap()), listener.accept())
    })
    .await
    .expect("timed out accepting test socket pair");
    let key = STANDARD.encode([0x61_u8; 32]);
    let (socket, timeline) = MobileSocket::spawn_loops(100, client.unwrap(), Vec::new(),
        SocketCrypto::new("ks_test_00000001", &key).unwrap(), Duration::ZERO, None, true);
    (socket, timeline, server.unwrap().0, SocketCrypto::new("ks_test_00000001", &key).unwrap())
}

async fn read_frame(stream: &mut TcpStream, crypto: &SocketCrypto) -> ChatElementFrame {
    tokio::time::timeout(TEST_IO_TIMEOUT, async {
        let size = stream.read_u32_le().await.unwrap() as usize;
        assert!(size >= 4, "short frame size: {size}");
        let mut bytes = vec![0; size];
        bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
        stream.read_exact(&mut bytes[4..]).await.unwrap();
        unpack_chat_element_frame(&crypto.open_data_frame(&bytes).unwrap(), SOCKET_KEY_DATA).unwrap()
    })
    .await
    .expect("timed out waiting for socket frame")
}

async fn next_event(sub: &crate::events::Subscription) -> serde_json::Value {
    tokio::time::timeout(TEST_IO_TIMEOUT, sub.next())
        .await
        .expect("timed out waiting for SSE event")
}

async fn reply(stream: &mut TcpStream, crypto: &SocketCrypto, cmd: i16, seq: i32, msg_type: i8, body: &[u8]) {
    let frame = pack_chat_element_frame(body, 100, 3, msg_type, cmd, 0, seq, 0, 0, 0, 0, 0,
        CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
    stream.write_all(&crypto.seal_data_frame(&frame).unwrap()).await.unwrap();
}

fn request(body: &[u8]) -> BinaryCommand<'_> {
    BinaryCommand { cmd: 201, sub_cmd: 1, msg_type: 2, destination: 42,
        destination_type: 4, client_id: 123456, response_type: 4, body }
}

#[tokio::test]
async fn binary_ack_matches_seq_and_type_with_concurrent_commands() {
    let (socket, _timeline, mut server, crypto) = pair().await;
    let server_task = tokio::spawn(async move {
        let a = read_frame(&mut server, &crypto).await;
        let b = read_frame(&mut server, &crypto).await;
        assert_eq!((a.msg_type, a.des_id, a.des_type, a.global_msg_id), (2, 42, 4, 123456));
        assert_eq!(a.decoded_body_data, b"first");
        assert_eq!(b.decoded_body_data, b"second");
        // Neither zero sequence nor a push with the same sequence can settle a waiter.
        reply(&mut server, &crypto, 201, 0, 4, b"wrong").await;
        reply(&mut server, &crypto, 201, a.seq_id, 3, b"push").await;
        // ACK command may differ: sequence and expected response type identify the operation.
        reply(&mut server, &crypto, 999, b.seq_id, 4, &[0xff, 0x00, 0x80]).await;
        reply(&mut server, &crypto, 999, a.seq_id, 4, b"").await;
        let mut end = [0];
        let _ = tokio::time::timeout(TEST_IO_TIMEOUT, server.read(&mut end)).await;
    });
    let mut chat = socket.take_chat_pushes().unwrap();
    assert!(socket.take_chat_pushes().is_none());
    let (a, b) = tokio::join!(socket.send_frame(request(b"first"), Duration::from_secs(2)),
        socket.send_frame(request(b"second"), Duration::from_secs(2)));
    assert!(a.unwrap().body_data.is_empty());
    assert_eq!(b.unwrap().decoded_body_data, [0xff, 0, 0x80]);
    assert_eq!(
        tokio::time::timeout(TEST_IO_TIMEOUT, chat.recv())
            .await
            .expect("timed out waiting for chat push")
            .unwrap()
            .decoded_body_data,
        b"push"
    );
    assert!(socket.waiters.lock().unwrap().is_empty());
    socket.close();
    server_task.abort();
}

#[tokio::test]
async fn json_waiter_ignores_empty_ack_and_keeps_timeline_route() {
    let (socket, mut timeline, mut server, crypto) = pair().await;
    let task = tokio::spawn(async move {
        let req = read_frame(&mut server, &crypto).await;
        assert_eq!(req.msg_type, 1);
        reply(&mut server, &crypto, req.cmd, req.seq_id, 4, b"").await;
        reply(&mut server, &crypto, 600, 99, 3, b"timeline").await;
        reply(&mut server, &crypto, req.cmd, req.seq_id, 3, br#"{"error_code":0,"data":42}"#).await;
        let mut end = [0];
        let _ = tokio::time::timeout(TEST_IO_TIMEOUT, server.read(&mut end)).await;
    });
    let result = socket.send_command(1230, 6, b"json", Duration::from_secs(2)).await.unwrap();
    assert_eq!(result["data"], 42);
    assert_eq!(
        tokio::time::timeout(TEST_IO_TIMEOUT, timeline.recv())
            .await
            .expect("timed out waiting for timeline push")
            .unwrap()
            .body,
        b"timeline"
    );
    socket.close();
    task.abort();
}

#[tokio::test]
async fn pending_cmd392_does_not_block_or_steal_chat_send_ack() {
    let (socket, _timeline, mut server, crypto) = pair().await;
    let (send_seq_tx, send_seq_rx) = oneshot::channel();
    let server_task = tokio::spawn(async move {
        let f1 = read_frame(&mut server, &crypto).await;
        let f2 = read_frame(&mut server, &crypto).await;
        let (req_392, req_send) = match (f1.cmd, f2.cmd) {
            (392, 201) => (f1, f2),
            (201, 392) => (f2, f1),
            other => panic!("unexpected command pair: {other:?}"),
        };
        assert_ne!(req_392.seq_id, req_send.seq_id);
        let _ = send_seq_tx.send(req_send.seq_id);
        reply(&mut server, &crypto, req_send.cmd, req_send.seq_id, 4, b"").await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        reply(&mut server, &crypto, 392, req_392.seq_id, 3, br#"{"error_code":0,"data":[42]}"#).await;
        let mut end = [0];
        let _ = tokio::time::timeout(TEST_IO_TIMEOUT, server.read(&mut end)).await;
    });
    let (res_392, res_send) = tokio::join!(
        socket.send_command(392, 1, &[], Duration::from_secs(2)),
        socket.send_frame(request(b"chat"), Duration::from_secs(2)),
    );
    let send_seq = tokio::time::timeout(TEST_IO_TIMEOUT, send_seq_rx)
        .await
        .expect("timed out waiting for server send seq")
        .unwrap();
    let frame = res_send.unwrap();
    assert_eq!(frame.msg_type, 4);
    assert_eq!(frame.seq_id, send_seq);
    let val = res_392.unwrap();
    assert_eq!(val["data"], serde_json::json!([42]));
    assert!(socket.waiters.lock().unwrap().is_empty());
    socket.close();
    server_task.abort();
}

#[tokio::test]
async fn missing_ack_times_out_without_retry_and_removes_waiter() {
    let (socket, _timeline, mut server, crypto) = pair().await;
    let (response, frame) = tokio::join!(socket.send_frame(request(b"once"), Duration::from_millis(80)),
        read_frame(&mut server, &crypto));
    assert_eq!(frame.decoded_body_data, b"once");
    assert!(matches!(response, Err(MobileError::Timeout(_))));
    assert!(socket.waiters.lock().unwrap().is_empty());
    let mut byte = [0];
    assert!(tokio::time::timeout(Duration::from_millis(80), server.read(&mut byte)).await.is_err());
    socket.close();
}

#[tokio::test]
async fn live_and_offline_chat_keep_binary_body_without_transport_ack() {
    let (socket, _timeline, mut server, crypto) = pair().await;
    let mut chat = socket.take_chat_pushes().unwrap();
    for cmd in [101, 113, 201, 121, 224, 114, 204] {
        reply(&mut server, &crypto, cmd, 88, 3, &[0xff, 0, 1]).await;
        let frame = tokio::time::timeout(Duration::from_secs(1), chat.recv()).await.unwrap().unwrap();
        assert_eq!(frame.cmd, cmd);
        assert_eq!(frame.decoded_body_data, [0xff, 0, 1]);
    }
    let mut byte = [0];
    assert!(tokio::time::timeout(Duration::from_millis(80), server.read(&mut byte)).await.is_err());
    socket.close();
}

#[tokio::test]
async fn dropped_request_removes_waiter_and_late_ack_cannot_settle_next_request() {
    let (socket, _timeline, mut server, crypto) = pair().await;
    let mut pending = Box::pin(socket.send_frame(request(b"cancel"), Duration::from_secs(2)));
    let first = tokio::select! {
        frame = read_frame(&mut server, &crypto) => frame,
        _ = &mut pending => panic!("must wait for ACK"),
    };
    drop(pending);
    assert!(socket.waiters.lock().unwrap().is_empty());
    let task = tokio::spawn(async move {
        let next = read_frame(&mut server, &crypto).await;
        reply(&mut server, &crypto, 201, first.seq_id, 4, b"late").await;
        reply(&mut server, &crypto, 201, next.seq_id, 4, b"current").await;
        let mut end = [0];
        let _ = tokio::time::timeout(TEST_IO_TIMEOUT, server.read(&mut end)).await;
    });
    let response = socket.send_frame(request(b"next"), Duration::from_secs(2)).await.unwrap();
    assert_eq!(response.decoded_body_data, b"current");
    socket.close();
    task.abort();
}

#[tokio::test]
async fn full_chat_queue_closes_without_ack_instead_of_silently_losing_frames() {
    let (socket, _timeline, mut server, crypto) = pair().await;
    for seq in 0..=PUSH_QUEUE_CAP {
        reply(&mut server, &crypto, 201, seq as i32, 3, b"uncommitted").await;
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        while !socket.is_closed() { tokio::task::yield_now().await; }
    }).await.unwrap();
    let mut byte = [0];
    assert!(tokio::time::timeout(Duration::from_millis(80), server.read(&mut byte)).await.is_err());
    socket.close();
}

#[tokio::test]
async fn binary_waiter_surfaces_session_expiry_even_with_different_response_type() {
    let (socket, _timeline, mut server, crypto) = pair().await;
    let task = tokio::spawn(async move {
        let req = read_frame(&mut server, &crypto).await;
        let frame = pack_chat_element_frame(b"", 100, 3, 3, req.cmd, 0, req.seq_id,
            0, 0, 0, 0, ERR_SESSION_EXPIRED, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
        server.write_all(&crypto.seal_data_frame(&frame).unwrap()).await.unwrap();
        let mut end = [0];
        let _ = tokio::time::timeout(TEST_IO_TIMEOUT, server.read(&mut end)).await;
    });
    assert!(matches!(socket.send_frame(request(b"expire"), Duration::from_secs(2)).await,
        Err(MobileError::SessionExpired { code: ERR_SESSION_EXPIRED, .. })));
    socket.close();
    task.abort();
}

#[tokio::test]
async fn runtime_text_send_and_push_persist_before_delivered_ack() {
    use crate::mobile::{MobileRuntime, ActiveSocket, session::MobileSession};
    let (socket,_timeline,mut server,crypto)=pair().await;
    let socket=Arc::new(socket);
    let dir=std::env::current_dir().unwrap().join(format!("target/mobile-wire-test-{}",crate::zalo::chat::new_client_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let events=Arc::new(crate::events::EventHub::default());
    let sub=events.subscribe(Some("100".into())).unwrap();
    let runtime=MobileRuntime::new(dir.clone(),dir.join("proxy.json"),events,Some("100".into()));
    runtime.set_auto_reconcile_enabled(false);
    let session:MobileSession=serde_json::from_value(serde_json::json!({"uid":100,"session_key":"fake","crypt_key":[17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]})).unwrap();
    runtime.inner.core.lock().unwrap().file.session=Some(session.clone());
    *runtime.inner.socket.lock().await=Some(ActiveSocket{session_gen:0,zcid:String::new(),sock:socket.clone()});
    let ingress=runtime.configure_chat(&dir,crate::webhooks::Webhooks::open(&dir,&serde_json::json!([]))).unwrap();
    crate::mobile::chat::spawn_listener(&runtime.inner,&socket,&session,0);
    let (ready_tx,ready_rx)=tokio::sync::oneshot::channel();
    let peer=tokio::spawn(async move {
        let offline=read_frame(&mut server,&crypto).await;
        assert_eq!((offline.cmd,offline.sub_cmd,offline.msg_type,offline.des_id,offline.des_type),(121,1,1,0,0));
        assert_eq!(offline.decoded_body_data, [0_i64.to_le_bytes().as_slice(), &[50_u8]].concat());
        let offline_group=read_frame(&mut server,&crypto).await;
        assert_eq!((offline_group.cmd,offline_group.sub_cmd,offline_group.msg_type,offline_group.des_id,offline_group.des_type),(224,1,1,0,0));
        assert_eq!(offline_group.decoded_body_data, [0_i64.to_le_bytes().as_slice(), &[50_u8]].concat());
        let batch=br#"{"more":0,"msgs":[{"id":455,"cliMsgId":122,"fromU":43,"to":100,"ts":1730538721000,"msgType":"webchat","msg":"offline"}]}"#;
        reply(&mut server,&crypto,121,offline.seq_id,3,batch).await;
        let offline_ack=read_frame(&mut server,&crypto).await;
        assert_eq!((offline_ack.cmd,offline_ack.sub_cmd),(102,3));
        assert!(ingress.store.has_message_id("user","43","455").unwrap());
        let req=read_frame(&mut server,&crypto).await;
        assert_eq!((req.cmd,req.sub_cmd,req.msg_type,req.des_id,req.des_type),(113,41,2,42,3));
        assert_eq!(&req.decoded_body_data[..3],&[41,0,2]);
        reply(&mut server,&crypto,113,req.seq_id,4,b"").await;
        let raw=br#"{"id":456,"cliMsgId":123,"fromU":42,"to":100,"ts":1730538722000,"msgType":"webchat","msg":"Alo"}"#;
        for _ in 0..2 {
            reply(&mut server,&crypto,101,55,3,raw).await;
            let ack=read_frame(&mut server,&crypto).await;
            assert_eq!((ack.cmd,ack.sub_cmd,ack.msg_type,ack.des_id,ack.des_type),(102,3,1,0,0));
            assert!(ingress.store.has_message_id("user","42","456").unwrap());
            let v:serde_json::Value=serde_json::from_slice(&ack.decoded_body_data).unwrap();
            assert_eq!(v["seen"],0);assert_eq!(v["data"][0]["gmi"],456);
        }
        ready_tx.send(()).unwrap();
        let ambiguous=read_frame(&mut server,&crypto).await;
        assert_eq!(ambiguous.cmd,113);
        // Lose ACK after acceptance; closing the socket must not trigger a retry.
        drop(server);
    });
    assert_eq!(next_event(&sub).await["msg"]["text"],"offline");
    runtime.send_text_1to1(42,"hello").await.unwrap();
    assert_eq!(next_event(&sub).await["msg"]["text"],"Alo");
    tokio::time::timeout(TEST_IO_TIMEOUT, ready_rx)
        .await
        .expect("timed out waiting for peer ready signal")
        .unwrap();
    let err=runtime.send_text_1to1(42,"lost ACK").await.unwrap_err();
    assert!(err.to_string().contains("chua_ro_da_gui client_id="));
    tokio::time::timeout(Duration::from_secs(3),peer).await.unwrap().unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(30),sub.next()).await.is_err());
    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

struct TestHarness {
    runtime: crate::mobile::MobileRuntime,
    ingress: Arc<crate::ingress::Ingress>,
    sub: crate::events::Subscription,
    server: TcpStream,
    crypto: SocketCrypto,
    dir: std::path::PathBuf,
}

async fn setup_runtime() -> TestHarness {
    use crate::mobile::{ActiveSocket, MobileRuntime, session::MobileSession};
    let (socket, _timeline, mut server, crypto) = pair().await;
    let socket = Arc::new(socket);
    let dir = std::env::current_dir()
        .unwrap()
        .join(format!("target/mobile-dot3-test-{}", crate::zalo::chat::new_client_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let events = Arc::new(crate::events::EventHub::default());
    let sub = events.subscribe(Some("100".into())).unwrap();
    let runtime = MobileRuntime::new(dir.clone(), dir.join("proxy.json"), events, Some("100".into()));
    runtime.set_auto_reconcile_enabled(false);
    let session: MobileSession = serde_json::from_value(serde_json::json!({
        "uid": 100,
        "session_key": "fake",
        "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
    }))
    .unwrap();
    runtime.inner.core.lock().unwrap().file.session = Some(session.clone());
    *runtime.inner.socket.lock().await = Some(ActiveSocket {
        session_gen: 0,
        zcid: String::new(),
        sock: socket.clone(),
    });
    let ingress = runtime
        .configure_chat(&dir, crate::webhooks::Webhooks::open(&dir, &serde_json::json!([])))
        .unwrap();
    crate::mobile::chat::spawn_listener(&runtime.inner, &socket, &session, 0);
    let init_1to1 = read_frame(&mut server, &crypto).await;
    assert_eq!(init_1to1.cmd, 121);
    let init_group = read_frame(&mut server, &crypto).await;
    assert_eq!(init_group.cmd, 224);
    TestHarness {
        runtime,
        ingress,
        sub,
        server,
        crypto,
        dir,
    }
}

#[tokio::test]
async fn group_text_wire_and_live_offline_receive_persist_before_ack() {
    use crate::mobile::chat::group_text_body;
    assert_eq!(group_text_body("hello", &[], 0).unwrap(), (201, b"hello".to_vec()));
    let (cmd, body) = group_text_body(
        "hi @All",
        &[json!({"pos": 3, "len": 4, "uid": "-1", "type": 1})],
        60_000,
    )
    .unwrap();
    assert_eq!(cmd, 207);
    assert_eq!(&body[..3], &[1, 0, 2]);
    assert_eq!(body[3], 11); // Tag 11 mentions
    assert_eq!(&body[4..11], &[1, 0, 1, 3, 0, 4, 0]);
    assert_eq!(body[11], 8); // Tag 8 ttl
    assert_eq!(&body[12..20], &60_000_i64.to_le_bytes());
    assert_eq!(&body[20..], b"hi @All");
    assert!(
        group_text_body("hi", &[json!({"pos": 0, "len": 99, "uid": "42"})], 0).is_err()
    );

    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;
    let peer = tokio::spawn(async move {
        // 1. Outgoing group text with mention + ttl -> cmd=207, des_type=4
        let req207 = read_frame(&mut server, &crypto).await;
        assert_eq!(
            (req207.cmd, req207.sub_cmd, req207.msg_type, req207.des_id, req207.des_type),
            (207, 1, 2, 9001, 4)
        );
        assert_eq!(&req207.decoded_body_data[..3], &[1, 0, 2]);
        reply(&mut server, &crypto, 207, req207.seq_id, 4, b"").await;

        // 2. Outgoing plain group text -> cmd=201, des_type=4
        let req201 = read_frame(&mut server, &crypto).await;
        assert_eq!(
            (req201.cmd, req201.sub_cmd, req201.msg_type, req201.des_id, req201.des_type),
            (201, 1, 2, 9001, 4)
        );
        assert_eq!(req201.decoded_body_data, b"plain group");
        reply(&mut server, &crypto, 201, req201.seq_id, 4, b"").await;

        // 3. Offline group batch (224) with more=1 -> persist -> 202/3 ACK -> 224/0 next page
        let batch = br#"{"more":1,"lastGlobalMsgId":700,"groupMsgs":[{"id":700,"cliMsgId":222,"fromU":43,"to":9001,"ts":1730538721000,"msgType":"webchat","msg":"offline group"}]}"#;
        reply(&mut server, &crypto, 224, 1, 3, batch).await;
        let ack = read_frame(&mut server, &crypto).await;
        assert_eq!((ack.cmd, ack.sub_cmd, ack.msg_type, ack.des_id, ack.des_type), (202, 3, 1, 0, 0));
        assert!(ingress.store.has_message_id("group", "9001", "700").unwrap());
        let ack_json: Value = serde_json::from_slice(&ack.decoded_body_data).unwrap();
        assert_eq!(ack_json["seen"], 0);
        assert_eq!(ack_json["data"][0]["gmi"], 700);
        assert_eq!(ack_json["data"][0]["di"], 9001);

        let next_page = read_frame(&mut server, &crypto).await;
        assert_eq!((next_page.cmd, next_page.sub_cmd), (224, 0));
        assert_eq!(
            next_page.decoded_body_data,
            [700_i64.to_le_bytes().as_slice(), &[50_u8]].concat()
        );

        // 4. Live group push (201) -> persist -> 202/3 ACK
        let live = br#"{"id":701,"cliMsgId":223,"fromU":44,"to":9001,"ts":1730538722000,"msgType":"webchat","msg":"live group"}"#;
        reply(&mut server, &crypto, 201, 77, 3, live).await;
        let live_ack = read_frame(&mut server, &crypto).await;
        assert_eq!((live_ack.cmd, live_ack.sub_cmd), (202, 3));
        assert!(ingress.store.has_message_id("group", "9001", "701").unwrap());
    });

    runtime
        .send_text_group(
            9001,
            "hi @Bao",
            &[json!({"pos": 3, "len": 4, "uid": "42", "type": 0})],
            30_000,
        )
        .await
        .unwrap();
    runtime.send_text_group(9001, "plain group", &[], 0).await.unwrap();
    assert_eq!(next_event(&sub).await["msg"]["text"], "offline group");
    assert_eq!(next_event(&sub).await["msg"]["text"], "live group");
    tokio::time::timeout(Duration::from_secs(3), peer).await.unwrap().unwrap();
    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn seen_status_receipts_and_typing_signals() {
    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;
    // Seed an unread incoming message in user thread 42 so own-device seen reduces unread.
    ingress
        .handle_from(
            json!({"msgs":[{"msgId":"500","cliMsgId":"50","uidFrom":"42","idTo":"100","ts":1730538720000_i64,"msgType":"webchat","content":"unread"}]}),
            "mobile",
        )
        .await
        .unwrap();
    assert_eq!(next_event(&sub).await["msg"]["text"], "unread");

    let peer = tokio::spawn(async move {
        // 1. Outgoing seen 1-1 (102/3 seen:1) & group (202/3 seen:1)
        let s1 = read_frame(&mut server, &crypto).await;
        assert_eq!((s1.cmd, s1.sub_cmd, s1.msg_type), (102, 3, 1));
        let v1: Value = serde_json::from_slice(&s1.decoded_body_data).unwrap();
        assert_eq!(v1["seen"], 1);
        assert_eq!(v1["data"][0]["gmi"], 500);

        let s2 = read_frame(&mut server, &crypto).await;
        assert_eq!((s2.cmd, s2.sub_cmd, s2.msg_type), (202, 3, 1));
        let v2: Value = serde_json::from_slice(&s2.decoded_body_data).unwrap();
        assert_eq!(v2["seen"], 1);
        assert_eq!(v2["data"][0]["di"], 9001);

        // 2. Outgoing typing 1-1 (106/1) & group (206/1)
        let t1 = read_frame(&mut server, &crypto).await;
        assert_eq!((t1.cmd, t1.sub_cmd, t1.msg_type, t1.des_id, t1.des_type), (106, 1, 2, 42, 3));
        assert_eq!(t1.decoded_body_data, [0_u8]);

        let t2 = read_frame(&mut server, &crypto).await;
        assert_eq!((t2.cmd, t2.sub_cmd, t2.msg_type, t2.des_id, t2.des_type), (206, 1, 2, 9001, 3));
        assert_eq!(t2.decoded_body_data, [0_u8]);

        // 3. Incoming 1-1 seen receipt (107) with own sid=100 & more=1 -> 108/1 ACK + 1996/0 pull
        let r107 = br#"{"more":1,"data":[{"di":42,"seen":1,"msg":[{"sid":100,"cmi":50,"gmi":500}]}]}"#;
        reply(&mut server, &crypto, 107, 10, 3, r107).await;
        let ack108 = read_frame(&mut server, &crypto).await;
        assert_eq!((ack108.cmd, ack108.sub_cmd, ack108.msg_type), (108, 1, 1));
        let pull1996 = read_frame(&mut server, &crypto).await;
        assert_eq!((pull1996.cmd, pull1996.sub_cmd, pull1996.msg_type), (1996, 0, 1));

        // 4. Incoming group seen receipt (203) -> 211/1 ACK
        let r203 = br#"{"more":0,"data":[{"di":9001,"msg":[{"sid":43,"cmi":60,"gmi":600}]}]}"#;
        reply(&mut server, &crypto, 203, 11, 3, r203).await;
        let ack211 = read_frame(&mut server, &crypto).await;
        assert_eq!((ack211.cmd, ack211.sub_cmd, ack211.msg_type), (211, 1, 1));

        // 5. Incoming typing 106 & 206 -> SSE typing events
        let typ106 = pack_chat_element_frame(
            &[0_u8], 42, 3, 3, 106, 1, 12, 0, 0, 0, 0, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
        );
        server.write_all(&crypto.seal_data_frame(&typ106).unwrap()).await.unwrap();
        let typ206 = pack_chat_element_frame(
            br#"{"uid":43}"#, 9001, 3, 3, 206, 1, 13, 0, 0, 0, 0, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
        );
        server.write_all(&crypto.seal_data_frame(&typ206).unwrap()).await.unwrap();
    });

    runtime
        .send_seen(false, vec![json!({"gmi": 500, "cmi": 50, "si": 42, "di": 100})])
        .await
        .unwrap();
    runtime
        .send_seen(true, vec![json!({"gmi": 600, "cmi": 60, "si": 42, "di": 9001})])
        .await
        .unwrap();
    runtime.send_typing(false, 42).await.unwrap();
    runtime.send_typing(true, 9001).await.unwrap();

    let ev_seen = next_event(&sub).await;
    assert_eq!(ev_seen["type"], "mark_seen");
    assert_eq!(ev_seen["thread_type"], "user");
    assert_eq!(ev_seen["thread_id"], "42");
    assert_eq!(ev_seen["unread"], 0);

    let ev_t1 = next_event(&sub).await;
    assert_eq!(ev_t1["type"], "typing");
    assert_eq!(ev_t1["thread_type"], "user");
    assert_eq!(ev_t1["thread_id"], "42");
    assert_eq!(ev_t1["uid"], "42");

    let ev_t2 = next_event(&sub).await;
    assert_eq!(ev_t2["type"], "typing");
    assert_eq!(ev_t2["thread_type"], "group");
    assert_eq!(ev_t2["thread_id"], "9001");
    assert_eq!(ev_t2["uid"], "43");

    tokio::time::timeout(Duration::from_secs(3), peer).await.unwrap().unwrap();
    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn recall_1to1_and_group_ignores_empty_receipt_and_handles_incoming_undo() {
    use crate::mobile::chat::recall_body;
    let body28 = recall_body(42, 123, 456, 32, 100);
    assert_eq!(body28.len(), 28);
    assert_eq!(&body28[0..4], &42_i32.to_le_bytes());
    assert_eq!(&body28[4..12], &123_i64.to_le_bytes());
    assert_eq!(&body28[12..20], &456_i64.to_le_bytes());
    assert_eq!(&body28[20..24], &32_i32.to_le_bytes());
    assert_eq!(&body28[24..28], &100_i32.to_le_bytes());

    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;
    ingress
        .handle_from(
            json!({"msgs":[{"msgId":"456","cliMsgId":"123","uidFrom":"42","idTo":"100","ts":1730538720000_i64,"msgType":"webchat","content":"will recall"}]}),
            "mobile",
        )
        .await
        .unwrap();
    assert_eq!(next_event(&sub).await["msg"]["text"], "will recall");

    let peer = tokio::spawn(async move {
        // 1. Outgoing 1-1 recall (114/2 des_type=3) ignores empty msgType=4 receipt and waits for JSON
        let r1 = read_frame(&mut server, &crypto).await;
        assert_eq!((r1.cmd, r1.sub_cmd, r1.msg_type, r1.des_id, r1.des_type), (114, 2, 2, 42, 3));
        assert_eq!(r1.decoded_body_data, recall_body(42, 123, 456, 1, 100));
        reply(&mut server, &crypto, 114, r1.seq_id, 4, b"").await;
        reply(&mut server, &crypto, 114, r1.seq_id, 3, br#"{"error_code":0}"#).await;

        // 2. Outgoing group recall (204/2 des_type=4)
        let r2 = read_frame(&mut server, &crypto).await;
        assert_eq!((r2.cmd, r2.sub_cmd, r2.msg_type, r2.des_id, r2.des_type), (204, 2, 2, 9001, 4));
        assert_eq!(r2.decoded_body_data, recall_body(9001, 124, 457, 32, 100));
        reply(&mut server, &crypto, 204, r2.seq_id, 3, br#"{"error_code":0}"#).await;

        // 3. Incoming chat.undo updates stored message and sends 102/3 ACK
        let undo = br#"{"id":900,"cliMsgId":901,"fromU":42,"to":100,"ts":1730538725000,"msgType":"chat.undo","attach":{"globalMsgId":"456","cliMsgId":"123"}}"#;
        reply(&mut server, &crypto, 113, 33, 3, undo).await;
        let ack = read_frame(&mut server, &crypto).await;
        assert_eq!((ack.cmd, ack.sub_cmd), (102, 3));
    });

    let res1 = runtime.recall_message(false, 42, 123, 456, 1, 100).await.unwrap();
    assert_eq!(res1["error_code"], 0);
    let res2 = runtime.recall_message(true, 9001, 124, 457, 32, 100).await.unwrap();
    assert_eq!(res2["error_code"], 0);

    let ev = next_event(&sub).await;
    assert_eq!(ev["type"], "recall");
    assert_eq!(ev["thread_type"], "user");
    assert_eq!(ev["thread_id"], "42");
    assert_eq!(ev["msg_ids"], json!(["456"]));

    tokio::time::timeout(Duration::from_secs(3), peer).await.unwrap().unwrap();
    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn delete_for_me_1to1_and_group_and_incoming_chat_delete() {
    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;
    ingress
        .handle_from(
            json!({"msgs":[{"msgId":"456","cliMsgId":"123","uidFrom":"42","idTo":"100","ts":1730538720000_i64,"msgType":"webchat","content":"will delete"}]}),
            "mobile",
        )
        .await
        .unwrap();
    assert_eq!(next_event(&sub).await["msg"]["text"], "will delete");

    let peer = tokio::spawn(async move {
        // 1. Outgoing 1-1 delete_for_me (118/3, il=1)
        let d1 = read_frame(&mut server, &crypto).await;
        assert_eq!((d1.cmd, d1.sub_cmd, d1.msg_type), (118, 3, 1));
        let v1: Value = serde_json::from_slice(&d1.decoded_body_data).unwrap();
        assert_eq!(v1["il"], 1);
        assert_eq!(v1["data"][0]["t"], 1);
        assert_eq!(v1["data"][0]["ti"], 42);
        assert_eq!(v1["data"][0]["si"], 42);
        assert_eq!(v1["data"][0]["di"], 100);
        assert_eq!(v1["data"][0]["cmi"], "123");
        assert_eq!(v1["data"][0]["gmi"], "456");
        assert_eq!(v1["data"][0]["mt"], 1);
        reply(&mut server, &crypto, 118, d1.seq_id, 3, br#"{"error_code":0}"#).await;

        // 2. Outgoing group delete_for_me (205/3, il=1)
        let d2 = read_frame(&mut server, &crypto).await;
        assert_eq!((d2.cmd, d2.sub_cmd, d2.msg_type), (205, 3, 1));
        let v2: Value = serde_json::from_slice(&d2.decoded_body_data).unwrap();
        assert_eq!(v2["il"], 1);
        assert_eq!(v2["data"][0]["t"], 3);
        assert_eq!(v2["data"][0]["ti"], 9001);
        assert_eq!(v2["data"][0]["di"], 9001);
        assert_eq!(v2["data"][0]["mt"], 32);
        reply(&mut server, &crypto, 205, d2.seq_id, 3, br#"{"error_code":0}"#).await;

        // 3. Incoming chat.delete removes stored row and ACKs 102/3
        let del = br#"{"id":910,"cliMsgId":911,"fromU":42,"to":100,"ts":1730538725000,"msgType":"chat.delete","attach":{"contents":[{"globalMsgId":"456","cliMsgId":"123"}]}}"#;
        reply(&mut server, &crypto, 113, 34, 3, del).await;
        let ack = read_frame(&mut server, &crypto).await;
        assert_eq!((ack.cmd, ack.sub_cmd), (102, 3));
        assert!(!ingress.store.has_message_id("user", "42", "456").unwrap());
    });

    runtime.delete_message(false, 42, 42, "123", "456", 1, true).await.unwrap();
    runtime.delete_message(true, 9001, 42, "124", "457", 32, true).await.unwrap();

    let ev = next_event(&sub).await;
    assert_eq!(ev["type"], "delete");
    assert_eq!(ev["thread_type"], "user");
    assert_eq!(ev["thread_id"], "42");
    assert_eq!(ev["msg_ids"], json!(["456"]));

    tokio::time::timeout(Duration::from_secs(3), peer).await.unwrap().unwrap();
    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn reactions_send_and_incoming_update_store_and_ack() {
    use crate::mobile::chat::reaction_body;
    let rb = reaction_body(r#"{"msgSender":"42","rIcon":"/-heart","rType":5,"rMsg":[{"cMsgID":123,"gMsgID":456,"msgType":1}],"source":6}"#).unwrap();
    assert_eq!(&rb[..3], &[55, 0, 0]);

    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;

    let peer = tokio::spawn(async move {
        // 1. Outgoing 1-1 reaction (1780/55 des_type=3)
        let r1 = read_frame(&mut server, &crypto).await;
        assert_eq!((r1.cmd, r1.sub_cmd, r1.msg_type, r1.des_id, r1.des_type), (1780, 55, 2, 42, 3));
        assert_eq!(&r1.decoded_body_data[..3], &[55, 0, 0]);
        reply(&mut server, &crypto, 1780, r1.seq_id, 4, b"").await;

        // 2. Outgoing group reaction (1785/55 des_type=4)
        let r2 = read_frame(&mut server, &crypto).await;
        assert_eq!((r2.cmd, r2.sub_cmd, r2.msg_type, r2.des_id, r2.des_type), (1785, 55, 2, 9001, 4));
        assert_eq!(&r2.decoded_body_data[..3], &[55, 0, 0]);
        reply(&mut server, &crypto, 1785, r2.seq_id, 4, b"").await;

        // 3. Incoming 1-1 reaction (1780) -> Reactions store + 1781/0 i64LE ACK
        let in1 = serde_json::to_vec(&json!({
            "msg": [{
                "text": {
                    "data": {
                        "id": 8001_i64,
                        "fromU": 42,
                        "to": 100,
                        "msg": r#"{"rIcon":"/-heart","rType":5,"rMsg":[{"cMsgID":123,"gMsgID":456,"msgType":1}]}"#
                    }
                }
            }]
        }))
        .unwrap();
        reply(&mut server, &crypto, 1780, 41, 3, &in1).await;
        let ack1 = read_frame(&mut server, &crypto).await;
        assert_eq!((ack1.cmd, ack1.sub_cmd, ack1.msg_type), (1781, 0, 1));
        assert_eq!(ack1.decoded_body_data, 8001_i64.to_le_bytes());
        assert_eq!(ingress.reactions.for_thread("user", "42")["456"]["42"], "/-heart");

        // 4. Incoming group reaction (1785) -> Reactions store + 1786/1 i64LE ACK
        let in2 = serde_json::to_vec(&json!({
            "msg": [{
                "text": {
                    "data": {
                        "id": 8002_i64,
                        "fromU": 42,
                        "to": 9001,
                        "msg": r#"{"rIcon":"/-strong","rType":3,"rMsg":[{"cMsgID":124,"gMsgID":457,"msgType":32}]}"#
                    }
                }
            }]
        }))
        .unwrap();
        reply(&mut server, &crypto, 1785, 42, 3, &in2).await;
        let ack2 = read_frame(&mut server, &crypto).await;
        assert_eq!((ack2.cmd, ack2.sub_cmd, ack2.msg_type), (1786, 1, 1));
        assert_eq!(ack2.decoded_body_data, 8002_i64.to_le_bytes());
        assert_eq!(ingress.reactions.for_thread("group", "9001")["457"]["42"], "/-strong");
    });

    runtime.add_reaction(false, 42, "42", 456, 123, 1, 5, "/-heart").await.unwrap();
    runtime.add_reaction(true, 9001, "42", 457, 124, 32, 3, "/-strong").await.unwrap();

    let ev1 = next_event(&sub).await;
    assert_eq!(ev1["type"], "reaction");
    assert_eq!(ev1["data"]["thread_id"], "42");
    assert_eq!(ev1["data"]["message_id"], "456");
    assert_eq!(ev1["data"]["icon"], "/-heart");

    let ev2 = next_event(&sub).await;
    assert_eq!(ev2["type"], "reaction");
    assert_eq!(ev2["data"]["thread_id"], "9001");
    assert_eq!(ev2["data"]["message_id"], "457");
    assert_eq!(ev2["data"]["icon"], "/-strong");

    tokio::time::timeout(Duration::from_secs(3), peer).await.unwrap().unwrap();
    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn media_bubbles_send_and_incoming_persist_before_ack() {
    use crate::mobile::chat::{build_media_bubble_body, build_sticker_body};
    use axum::{
        Json, Router,
        body::Bytes,
        extract::State,
        http::Uri,
        routing::{get, post},
    };

    let sb_no_prefix = build_sticker_body(false, 1, "", 101, 9, 7, 0).unwrap();
    assert_eq!(sb_no_prefix.len(), 13);
    let mb_prefix = build_media_bubble_body(
        32,
        true,
        555,
        "00000000000000000000000000000000",
        "",
        "cap",
        "https://p.zdn.vn/a.jpg",
        "https://p.zdn.vn/t.jpg",
        "chat.photo",
        r#"{"url":"https://p.zdn.vn/a.jpg"}"#,
        0,
        None,
    )
    .unwrap();
    assert_eq!(&mb_prefix[..3], &[32, 0, 1]);

    #[derive(Default)]
    struct MediaUploadMock {
        base_url: String,
    }
    let st = Arc::new(Mutex::new(MediaUploadMock::default()));
    let app = Router::new()
        .route(
            "/upload-config",
            get(|State(st): State<Arc<Mutex<MediaUploadMock>>>| async move {
                let base = st.lock().unwrap().base_url.clone();
                Json(json!({"error_code": 0, "data": {"listUrls": [format!("{base}/upload")]}}))
            }),
        )
        .route(
            "/upload",
            post(|_uri: Uri, _body: Bytes| async move {
                Json(json!({
                    "error_code": 0,
                    "data": {
                        "hdUrl": "https://photo-1.zdn.vn/hd.jpg",
                        "thumbUrl": "https://photo-1.zdn.vn/thumb.jpg",
                        "fileUrl": "https://f24-zpc.zdn.vn/doc/report.pdf",
                        "normalUrl": "https://voice-1.zadn.vn/abc123",
                        "m4aUrl": "https://f1.dlmd.me/xyz789"
                    }
                }))
            }),
        )
        .with_state(Arc::clone(&st));
    let fake = crate::test_support::FakeZalo::spawn(app).await;
    let base_url = format!("http://{}", fake.addr);
    st.lock().unwrap().base_url = base_url.clone();
    let cfg_url = format!("{base_url}/upload-config");

    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;

    let peer = tokio::spawn(async move {
        // 1. Photo 1-1 (113/32)
        let f_photo = read_frame(&mut server, &crypto).await;
        assert_eq!((f_photo.cmd, f_photo.sub_cmd, f_photo.msg_type, f_photo.des_id, f_photo.des_type), (113, 32, 2, 42, 3));
        reply(&mut server, &crypto, 113, f_photo.seq_id, 4, b"").await;

        // 2. File group (207/46 because tracking tag 5 is present)
        let f_file = read_frame(&mut server, &crypto).await;
        assert_eq!((f_file.cmd, f_file.sub_cmd, f_file.msg_type, f_file.des_id, f_file.des_type), (207, 46, 2, 9001, 4));
        reply(&mut server, &crypto, 207, f_file.seq_id, 4, b"").await;

        // 3. Voice 1-1 (113/31)
        let f_voice = read_frame(&mut server, &crypto).await;
        assert_eq!((f_voice.cmd, f_voice.sub_cmd, f_voice.msg_type, f_voice.des_id, f_voice.des_type), (113, 31, 2, 42, 3));
        reply(&mut server, &crypto, 113, f_voice.seq_id, 4, b"").await;

        // 4. Sticker group (207/36)
        let f_sticker = read_frame(&mut server, &crypto).await;
        assert_eq!((f_sticker.cmd, f_sticker.sub_cmd, f_sticker.msg_type, f_sticker.des_id, f_sticker.des_type), (207, 36, 2, 9001, 4));
        reply(&mut server, &crypto, 207, f_sticker.seq_id, 4, b"").await;

        // 5. Incoming media pushes (photo 32, file 46, voice 31, sticker 36) persist before ACK
        let in_photo = br#"{"id":801,"cliMsgId":301,"fromU":42,"to":100,"ts":1730538730000,"msgType":"chat.photo","attach":{"href":"https://photo-1.zdn.vn/hd.jpg","thumb":"https://photo-1.zdn.vn/thumb.jpg","description":"sunset"}}"#;
        reply(&mut server, &crypto, 113, 61, 3, in_photo).await;
        let ack_p = read_frame(&mut server, &crypto).await;
        assert_eq!((ack_p.cmd, ack_p.sub_cmd), (102, 3));
        assert!(ingress.store.has_message_id("user", "42", "801").unwrap());

        let in_file = br#"{"id":802,"cliMsgId":302,"fromU":43,"to":9001,"ts":1730538731000,"msgType":"share.file","attach":{"href":"https://f24-zpc.zdn.vn/doc/report.pdf","title":"report.pdf","params":"{\"fileExt\":\"pdf\",\"fileSize\":12}"}}"#;
        reply(&mut server, &crypto, 201, 62, 3, in_file).await;
        let ack_f = read_frame(&mut server, &crypto).await;
        assert_eq!((ack_f.cmd, ack_f.sub_cmd), (202, 3));
        assert!(ingress.store.has_message_id("group", "9001", "802").unwrap());

        let in_voice = br#"{"id":803,"cliMsgId":303,"fromU":42,"to":100,"ts":1730538732000,"msgType":"chat.voice","attach":{"href":"https://voice-1.zadn.vn/abc123/voice.aac","params":"{\"duration\":1500}"}}"#;
        reply(&mut server, &crypto, 113, 63, 3, in_voice).await;
        let ack_v = read_frame(&mut server, &crypto).await;
        assert_eq!((ack_v.cmd, ack_v.sub_cmd), (102, 3));
        assert!(ingress.store.has_message_id("user", "42", "803").unwrap());

        let in_sticker = br#"{"id":804,"cliMsgId":304,"fromU":43,"to":9001,"ts":1730538733000,"msgType":"chat.sticker","attach":{"id":101,"catId":9,"type":7}}"#;
        reply(&mut server, &crypto, 201, 64, 3, in_sticker).await;
        let ack_s = read_frame(&mut server, &crypto).await;
        assert_eq!((ack_s.cmd, ack_s.sub_cmd), (202, 3));
        assert!(ingress.store.has_message_id("group", "9001", "804").unwrap());
    });

    let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
    let (_cid_p, _ack_p, up_p) = runtime
        .send_photo_with_upload_override(false, 42, "pic.jpg", jpeg, "cap", 800, 600, &[], 0, None, Some(&cfg_url))
        .await
        .unwrap();
    assert_eq!(up_p.url, "https://photo-1.zdn.vn/hd.jpg");

    let (_cid_f, _ack_f, up_f) = runtime
        .send_file_with_upload_override(true, 9001, "report.pdf", b"%PDF-1.4", 0, Some(&cfg_url))
        .await
        .unwrap();
    assert_eq!(up_f.url, "https://f24-zpc.zdn.vn/doc/report.pdf");

    let (_cid_v, _ack_v, up_v) = runtime
        .send_voice_with_upload_override(false, 42, b"\xff\xf1\x50\x80\x02\x00\xfc\x01", 0, Some(&cfg_url))
        .await
        .unwrap();
    assert_eq!(up_v.url, "https://voice-1.zadn.vn/abc123/voice.aac");

    runtime.send_sticker(true, 9001, 101, 9, 7, 0).await.unwrap();

    assert_eq!(next_event(&sub).await["msg"]["kind"], "photo");
    assert_eq!(next_event(&sub).await["msg"]["kind"], "file");
    assert_eq!(next_event(&sub).await["msg"]["kind"], "voice");
    assert_eq!(next_event(&sub).await["msg"]["kind"], "sticker");

    tokio::time::timeout(Duration::from_secs(3), peer).await.unwrap().unwrap();
    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn spawn_listener_simulated_frame_updates_ingest_counters_last_event_ago_and_trace() {
    let TestHarness {
        runtime,
        ingress,
        sub: _sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;
    runtime.inner.core.lock().unwrap().connected = true;
    runtime.inner.record_socket_connected();

    tokio::time::timeout(Duration::from_secs(2), async {
        while runtime.status().offline_pages_pulled < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let raw = br#"{"id":901,"cliMsgId":301,"fromU":42,"to":100,"ts":1730538722000,"msgType":"webchat","msg":"Noi dung bi mat 123"}"#;
    reply(&mut server, &crypto, 101, 55, 3, raw).await;
    let ack = read_frame(&mut server, &crypto).await;
    assert_eq!(ack.cmd, 102);

    let st = runtime.status();
    assert!(st.chat_frames_received >= 1);
    assert!(st.chat_frames_ingested >= 1);
    assert_eq!(st.chat_messages_saved, 1);
    assert!(st.last_event_ago.is_some());

    let traces = runtime.trace_snapshot();
    assert!(
        traces
            .iter()
            .any(|e| e.cmd == 101 && e.ok && e.note.contains("res=saved"))
    );
    assert!(
        traces
            .iter()
            .all(|e| !e.note.contains("Noi dung bi mat 123"))
    );

    reply(&mut server, &crypto, 101, 56, 3, raw).await;
    let dup_ack = read_frame(&mut server, &crypto).await;
    assert_eq!(dup_ack.cmd, 102);

    let st2 = runtime.status();
    assert_eq!(st2.chat_messages_duplicate, 1);
    assert_eq!(st2.chat_messages_saved, 1);

    let traces2 = runtime.trace_snapshot();
    assert!(
        traces2
            .iter()
            .any(|e| e.cmd == 101 && e.ok && e.note.contains("res=duplicate"))
    );
    assert!(
        traces2
            .iter()
            .all(|e| !e.note.contains("Noi dung bi mat 123"))
    );

    let status_json = runtime.receive_status_json(&ingress.hooks);
    assert!(status_json["ws"]["events_total"].as_u64().unwrap_or(0) >= 2);
    assert!(status_json["ws"]["routed"]["sync"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(status_json["ws"]["duplicates"], 1);
    assert!(status_json["ws"]["last_event_ago"].is_u64());

    runtime.pause().await;
    drop(ingress);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn spawn_listener_simulated_ingest_error_logs_redacted_reason_and_increments_counter() {
    use crate::mobile::{ActiveSocket, MobileRuntime, session::MobileSession};
    let (socket, _timeline, mut server, crypto) = pair().await;
    let socket = Arc::new(socket);
    let dir = std::env::current_dir()
        .unwrap()
        .join(format!("target/mobile-ingest-err-test-{}", crate::zalo::chat::new_client_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let events = Arc::new(crate::events::EventHub::default());
    let runtime = MobileRuntime::new(dir.clone(), dir.join("proxy.json"), events, Some("100".into()));
    let session: MobileSession = serde_json::from_value(serde_json::json!({
        "uid": 100,
        "session_key": "sk_secret_do_not_leak_999",
        "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
    }))
    .unwrap();
    {
        let mut core = runtime.inner.core.lock().unwrap();
        core.file.session = Some(session.clone());
        core.connected = true;
    }
    runtime.inner.record_socket_connected();
    *runtime.inner.socket.lock().await = Some(ActiveSocket {
        session_gen: 0,
        zcid: String::new(),
        sock: socket.clone(),
    });
    let ingress = runtime
        .configure_chat(&dir, crate::webhooks::Webhooks::open(&dir, &serde_json::json!([])))
        .unwrap();
    crate::mobile::chat::spawn_listener(&runtime.inner, &socket, &session, 0);

    let init_1to1 = read_frame(&mut server, &crypto).await;
    assert_eq!(init_1to1.cmd, 121);
    let init_group = read_frame(&mut server, &crypto).await;
    assert_eq!(init_group.cmd, 224);

    let malformed = br#"{"id":998,"fromU":42,"to":100,"mcrypt":2,"msg":"ciphertext"}"#;
    reply(&mut server, &crypto, 101, 57, 3, malformed).await;

    tokio::time::timeout(Duration::from_secs(2), async {
        while !socket.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let st = runtime.status();
    assert_eq!(st.chat_ingest_errors, 1);
    assert!(st.last_close_reason.is_some());
    assert!(st.last_ingest_error.is_some());
    assert!(!st.connected);

    let traces = runtime.trace_snapshot();
    assert!(
        traces
            .iter()
            .any(|e| e.cmd == 101 && !e.ok && e.note.contains("chat_ingest_err"))
    );
    assert!(
        traces
            .iter()
            .all(|e| !e.note.contains("sk_secret_do_not_leak_999"))
    );

    let status_json = runtime.receive_status_json(&ingress.hooks);
    assert_eq!(status_json["ws"]["decode_errors"], 1);
    assert!(status_json["ws"]["last_close"]["reason"].is_string());

    runtime.pause().await;
    drop(ingress);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn spawn_voip_listener_counts_signals_and_logs_redacted_trace() {
    use crate::mobile::{MobileRuntime, session::MobileSession};
    let (socket, _timeline, mut server, crypto) = pair().await;
    let socket = Arc::new(socket);
    let dir = std::env::current_dir()
        .unwrap()
        .join(format!("target/mobile-voip-trace-test-{}", crate::zalo::chat::new_client_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let events = Arc::new(crate::events::EventHub::default());
    let runtime = MobileRuntime::new(dir.clone(), dir.join("proxy.json"), events, Some("100".into()));
    let session: MobileSession = serde_json::from_value(serde_json::json!({
        "uid": 100,
        "session_key": "fake",
        "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
    }))
    .unwrap();
    runtime.inject_test_socket(session.clone(), socket.clone()).await;

    reply(
        &mut server,
        &crypto,
        402,
        70,
        2,
        br#"{"data":{"id":7788,"callerId":42,"needACK":0}}"#,
    )
    .await;
    reply(&mut server, &crypto, 409, 71, 3, b"").await;

    tokio::time::timeout(Duration::from_secs(2), async {
        while runtime.status().voip_signals_received < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let st = runtime.status();
    assert!(st.voip_signals_received >= 2);
    assert!(st.voip_signals_handled >= 1);
    assert!(st.last_event_ago.is_some());

    let traces = runtime.trace_snapshot();
    assert!(traces.iter().any(|e| e.note.contains("voip_rx res=handled")));
    assert!(traces.iter().any(|e| e.note.contains("voip_rx res=skipped:")));

    runtime.pause().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn mobile_chat_ingests_recommended_location_call_records_and_unknown_msg_types_over_101_and_121() {
    use axum::{Json, Router, routing::post};
    use serde_json::{Value, json};

    let webhook_hits = Arc::new(Mutex::new(Vec::<Value>::new()));
    let wh_clone = Arc::clone(&webhook_hits);
    let sink = crate::test_support::FakeZalo::spawn(Router::new().route(
        "/hook",
        post(move |Json(body): Json<Value>| {
            let wh = Arc::clone(&wh_clone);
            async move {
                wh.lock().unwrap().push(body);
                Json(json!({"ok": true}))
            }
        }),
    ))
    .await;

    let TestHarness {
        runtime,
        ingress: _default_ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;
    let hooks = crate::webhooks::Webhooks::open(
        &dir,
        &json!({"message_webhook_url": format!("http://{}/hook", sink.addr)}),
    );
    let ingress = runtime.configure_chat(&dir, hooks).unwrap();

    tokio::time::timeout(Duration::from_secs(2), async {
        while runtime.status().offline_pages_pulled < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    // 1. Offline 121 containing chat.recommended link + chat.location.new
    let batch_121 = serde_json::to_vec(&json!({
        "more": 0,
        "msgs": [
            {
                "id": 6101,
                "cliMsgId": 2101,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_801_000_i64,
                "msgType": "chat.recommended",
                "content": {
                    "action": "recommened.link",
                    "title": "Bai viet lien ket",
                    "href": "https://example.invalid/post"
                }
            },
            {
                "id": 6102,
                "cliMsgId": 2102,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_802_000_i64,
                "msgType": "chat.location.new",
                "params": {
                    "lat": 10.77,
                    "lon": 106.69,
                    "locationName": "Cho Ben Thanh"
                }
            }
        ]
    }))
    .unwrap();
    reply(&mut server, &crypto, 121, 51, 3, &batch_121).await;
    let ack_121 = read_frame(&mut server, &crypto).await;
    assert_eq!((ack_121.cmd, ack_121.sub_cmd), (102, 3));
    let ack_121_json: Value = serde_json::from_slice(&ack_121.decoded_body_data).unwrap();
    assert_eq!(ack_121_json["data"].as_array().unwrap().len(), 2);
    assert!(ingress.store.has_message_id("user", "42", "6101").unwrap());
    assert!(ingress.store.has_message_id("user", "42", "6102").unwrap());

    let ev_link = next_event(&sub).await;
    assert_eq!(ev_link["msg"]["id"], "6101");
    assert_eq!(ev_link["msg"]["file_url"], "https://example.invalid/post");
    let ev_loc = next_event(&sub).await;
    assert_eq!(ev_loc["msg"]["id"], "6102");
    assert_eq!(ev_loc["msg"]["kind"], "unknown");

    // 2. Live 101 sub=3 with voice (calltype:0) and video (calltype:1) misscall + calltime call records
    let call_cases = [
        (6201_i64, 2201_i64, "recommened.misscall", 0_i64, 0_i64, "Cuộc gọi nhỡ", false, "user"),
        (6202_i64, 2202_i64, "recommened.calltime", 0_i64, 62_i64, "Cuộc gọi · 1:02", false, "user"),
        (6203_i64, 2203_i64, "recommened.misscall", 1_i64, 0_i64, "Cuộc gọi video nhỡ", true, "video"),
        (6204_i64, 2204_i64, "recommened.calltime", 1_i64, 45_i64, "Cuộc gọi video · 0:45", true, "video"),
    ];
    for (idx, (mid, cmi, action, calltype, duration, expected_text, expected_video, expected_call_type)) in
        call_cases.iter().enumerate()
    {
        let payload = serde_json::to_vec(&json!({
            "id": mid,
            "cliMsgId": cmi,
            "fromU": 42,
            "to": 100,
            "ts": 1_730_538_810_000_i64 + (idx as i64) * 1000,
            "msgType": "chat.recommended",
            "content": {
                "action": action,
                "title": "sendBubbleMessage",
                "params": json!({
                    "callId": format!("call-{mid}"),
                    "calltype": calltype,
                    "duration": duration,
                    "isCaller": 0
                })
                .to_string()
            }
        }))
        .unwrap();
        reply(&mut server, &crypto, 101, 60 + idx as i32, 3, &payload).await;
        let ack = read_frame(&mut server, &crypto).await;
        assert_eq!((ack.cmd, ack.sub_cmd), (102, 3));
        assert!(ingress.store.has_message_id("user", "42", &mid.to_string()).unwrap());

        let ev = next_event(&sub).await;
        assert_eq!(ev["type"], "message");
        assert_eq!(ev["msg"]["kind"], "system");
        assert_eq!(ev["msg"]["text"], *expected_text);
        assert_eq!(ev["msg"]["call_record"]["is_video"], *expected_video);
        assert_eq!(ev["msg"]["call_record"]["call_type"], *expected_call_type);
    }

    // 3. Live 101 with unknown msgType "chat.alien.future" -> kind == "unknown" with raw + ACK 102/3
    let alien_payload = serde_json::to_vec(&json!({
        "id": 6301,
        "cliMsgId": 2301,
        "fromU": 42,
        "to": 100,
        "ts": 1_730_538_820_000_i64,
        "msgType": "chat.alien.future",
        "content": { "alienField": "alpha" }
    }))
    .unwrap();
    reply(&mut server, &crypto, 101, 65, 3, &alien_payload).await;
    let ack_alien = read_frame(&mut server, &crypto).await;
    assert_eq!((ack_alien.cmd, ack_alien.sub_cmd), (102, 3));
    assert!(ingress.store.has_message_id("user", "42", "6301").unwrap());

    let ev_alien = next_event(&sub).await;
    assert_eq!(ev_alien["msg"]["kind"], "unknown");
    assert_eq!(ev_alien["msg"]["raw"]["msgType"], "chat.alien.future");
    assert_eq!(ev_alien["msg"]["raw"]["content"]["alienField"], "alpha");

    let (history, _) = ingress.store.history("user", "42", 20, 0, None).unwrap();
    assert_eq!(history.len(), 7);
    let stored_6204 = history.iter().find(|m| m["id"] == "6204").unwrap();
    assert_eq!(stored_6204["kind"], "system");
    assert_eq!(stored_6204["call_record"]["is_video"], true);
    let stored_6301 = history.iter().find(|m| m["id"] == "6301").unwrap();
    assert_eq!(stored_6301["kind"], "unknown");
    assert_eq!(stored_6301["raw"]["msgType"], "chat.alien.future");

    // Wait for regular message webhooks to arrive, and verify call records never trigger message webhook
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let hits = webhook_hits.lock().unwrap();
            let got_link = hits.iter().any(|b| b["message_id"] == "6101");
            let got_loc = hits.iter().any(|b| b["message_id"] == "6102");
            let got_alien = hits.iter().any(|b| b["message_id"] == "6301");
            if got_link && got_loc && got_alien {
                break;
            }
            drop(hits);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let hits = webhook_hits.lock().unwrap().clone();
    for call_mid in ["6201", "6202", "6203", "6204"] {
        assert!(
            hits.iter().all(|b| b["message_id"] != call_mid),
            "call record {call_mid} must not be sent to message webhook: {hits:?}"
        );
    }

    runtime.pause().await;
    drop(ingress);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn mobile_chat_skipped_frame_logs_msg_type_without_content() {
    let TestHarness {
        runtime,
        ingress,
        sub: _sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;

    tokio::time::timeout(Duration::from_secs(2), async {
        while runtime.status().offline_pages_pulled < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let missing_photo = br#"{"id":6401,"cliMsgId":2401,"fromU":42,"to":100,"ts":1730538830000,"msgType":"chat.photo","msg":"Noi dung anh bi mat khong duoc lo 999"}"#;
    reply(&mut server, &crypto, 101, 71, 3, missing_photo).await;

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if runtime
                .trace_snapshot()
                .iter()
                .any(|e| e.cmd == 101 && e.note.contains("skipped:media_missing_attach"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let traces = runtime.trace_snapshot();
    assert!(
        traces
            .iter()
            .any(|e| e.cmd == 101 && e.ok && e.note.contains("msgType=chat.photo"))
    );
    assert!(
        traces
            .iter()
            .all(|e| !e.note.contains("Noi dung anh bi mat khong duoc lo 999"))
    );
    assert!(!ingress.store.has_message_id("user", "42", "6401").unwrap());

    runtime.pause().await;
    drop(ingress);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn mobile_chat_ingests_group_admin_and_ttl_msginfo_as_system_without_ttl_badge() {
    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;

    tokio::time::timeout(Duration::from_secs(2), async {
        while runtime.status().offline_pages_pulled < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    // 1. Khung 201 group.add.admin với senderId=100, ttl=604800000 -> kind=system, giữ ttl từ khung theo APK, ACK 202/3
    let admin_frame = serde_json::to_vec(&json!({
        "id": 7101,
        "cliMsgId": 3101,
        "groupId": 901,
        "senderId": 100,
        "ts": 1_730_538_901_000_i64,
        "msgType": "group.add.admin",
        "updateMems": [{ "id": 202, "dName": "Bot Thử" }],
        "ttl": 604_800_000_i64
    }))
    .unwrap();
    reply(&mut server, &crypto, 201, 81, 3, &admin_frame).await;
    let ack1 = read_frame(&mut server, &crypto).await;
    assert_eq!((ack1.cmd, ack1.sub_cmd), (202, 3));
    assert!(ingress.store.has_message_id("group", "901", "7101").unwrap());

    let ev1 = next_event(&sub).await;
    assert_eq!(ev1["type"], "message");
    assert_eq!(ev1["msg"]["kind"], "system");
    assert_eq!(
        ev1["msg"]["text"],
        "Bạn đã bổ nhiệm Bot Thử làm phó nhóm"
    );
    assert_eq!(ev1["msg"]["system_event"]["icon"], "key");
    // APK giữ TTL của khung group.add.admin trên dữ liệu (f0h.java:1282, ko3.java:474,492, p6d.java:24, pzk.java:168);
    // UI ẩn huy hiệu TTL trên dòng hệ thống (ChatRow.java:3406 / ry3.java:9148-9150 i4()).
    assert_eq!(ev1["msg"]["ttl"], 604_800_000_i64);

    // 2. Khung 201 group.add.admin với senderId=0 (server event) không bị bỏ qua (skipped_count == 0)
    let server_admin_frame = serde_json::to_vec(&json!({
        "id": 7102,
        "cliMsgId": 3102,
        "groupId": 901,
        "senderId": 0,
        "ts": 1_730_538_902_000_i64,
        "msgType": "group.add.admin",
        "updateMems": [{ "id": 203, "dName": "A Bảo" }]
    }))
    .unwrap();
    reply(&mut server, &crypto, 201, 82, 3, &server_admin_frame).await;
    let ack2 = read_frame(&mut server, &crypto).await;
    assert_eq!((ack2.cmd, ack2.sub_cmd), (202, 3));
    assert!(ingress.store.has_message_id("group", "901", "7102").unwrap());
    let ev2 = next_event(&sub).await;
    assert_eq!(ev2["type"], "message");
    assert_eq!(ev2["msg"]["kind"], "system");
    assert_eq!(runtime.status().chat_frames_skipped, 0);
    assert!(
        runtime
            .trace_snapshot()
            .iter()
            .filter(|e| e.cmd == 201)
            .all(|e| e.note.contains("skipped=0"))
    );

    // 3. Khung 201 webchat layoutType=1 với attach msginfo.actionlist + highLightsV2 + ttl_section=1
    let msginfo_frame = serde_json::to_vec(&json!({
        "id": 7103,
        "cliMsgId": 3103,
        "fromU": 100,
        "to": 901,
        "ts": 1_730_538_903_000_i64,
        "msgType": "webchat",
        "layoutType": 1,
        "attach": {
            "action": "msginfo.actionlist",
            "ttl_section": 1,
            "ttl": 86_400_000_i64,
            "params": {
                "msg": {
                    "vi": "%s đặt thời gian tự xóa là %s",
                    "en": "%s set disappearing messages to %s"
                },
                "highLightsV2": [
                    { "type": 0, "uid": 100, "dpn": "Tôi" },
                    { "type": 0, "uid": "", "dpn": "1 ngày" }
                ],
                "actions": [
                    {
                        "actionType": "action.open.setting.disappear.msg",
                        "actionData": "{\"ttl\":86400000}",
                        "actionLabel": "Thay đổi",
                        "actionLabelv2": { "vi": "Thay đổi", "en": "Change" }
                    }
                ]
            }
        }
    }))
    .unwrap();
    reply(&mut server, &crypto, 201, 83, 3, &msginfo_frame).await;
    let ack3 = read_frame(&mut server, &crypto).await;
    assert_eq!((ack3.cmd, ack3.sub_cmd), (202, 3));
    assert!(ingress.store.has_message_id("group", "901", "7103").unwrap());
    assert_eq!(
        ingress.store.get_conversation_ttl("group", "901"),
        Ok(Some(86_400_000))
    );

    let ev3_a = next_event(&sub).await;
    let ev3_b = next_event(&sub).await;
    let evs = [ev3_a, ev3_b];
    let msg_ev = evs
        .iter()
        .find(|e| e["type"] == "message")
        .expect("missing message SSE event for msginfo");
    assert_eq!(msg_ev["msg"]["kind"], "system");
    assert!(
        msg_ev["msg"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("Bạn đặt thời gian tự xóa là 1 ngày")),
        "unexpected text: {}",
        msg_ev["msg"]["text"]
    );
    assert_eq!(
        msg_ev["msg"]["system_event"]["section_header"],
        "TIN NHẮN TỰ XÓA"
    );
    assert_eq!(
        msg_ev["msg"]["system_event"]["action"]["label"],
        "Thay đổi"
    );

    let ttl_ev = evs
        .iter()
        .find(|e| e["type"] == "auto_delete_ttl")
        .expect("missing auto_delete_ttl SSE event");
    assert_eq!(ttl_ev["thread_type"], "group");
    assert_eq!(ttl_ev["thread_id"], "901");
    assert_eq!(ttl_ev["ttl"], 86_400_000);

    // 4. Khung 201 webchat layoutType=1 với msg thuần (không phải JSON/params) và ttl
    let plain_sys_frame = serde_json::to_vec(&json!({
        "id": 7104,
        "cliMsgId": 3104,
        "fromU": 202,
        "fromD": "Nguyễn Thử",
        "to": 901,
        "ts": 1_730_538_904_000_i64,
        "msgType": "webchat",
        "layoutType": 1,
        "ttl": 518_400_000_i64,
        "msg": "Bạn đã trở thành phó nhóm"
    }))
    .unwrap();
    reply(&mut server, &crypto, 201, 84, 3, &plain_sys_frame).await;
    let ack4 = read_frame(&mut server, &crypto).await;
    assert_eq!((ack4.cmd, ack4.sub_cmd), (202, 3));
    assert!(ingress.store.has_message_id("group", "901", "7104").unwrap());
    let ev4 = next_event(&sub).await;
    assert_eq!(ev4["type"], "message");
    assert_eq!(ev4["msg"]["kind"], "system");
    assert_eq!(ev4["msg"]["text"], "Bạn đã trở thành phó nhóm");
    assert_eq!(ev4["msg"]["system_event"]["icon"], "key");
    assert_eq!(
        ev4["msg"]["raw"]["content"]["msg"],
        "Bạn đã trở thành phó nhóm"
    );
    // APK giữ TTL trên tin hệ thống layoutType=1 thông thường (ry3.java:419-421, y2y.java:65, pzk.java:168);
    // chỉ thông báo đặt/tắt tự xoá mới bỏ TTL (g8n.java:158-179, ny3.java:32).
    assert_eq!(ev4["msg"]["ttl"], 518_400_000_i64);

    runtime.pause().await;
    drop(ingress);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn mobile_chat_ingests_group_add_admin_cmd_201_and_245_preserving_update_mems_and_mapping_ids() {
    use crate::mobile::{
        chat::ingest_frame_with_id_map,
        id_map::{IdKind, IdMapStore},
        session::MobileSession,
    };
    use crate::zalo::contacts::ContactBook;

    let root = crate::test_support::Fixture::new();
    let events = Arc::new(crate::events::EventHub::default());
    let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
    let store = Arc::new(crate::store::Store::open(&root.0, "7000000000000000999").unwrap());

    let id_map = Arc::new(IdMapStore::open(&root.0));
    id_map
        .upsert_manual(IdKind::User, "7000000000000000699", "699000111", None, 1.0)
        .unwrap();
    id_map
        .upsert_manual(IdKind::User, "7000000000000000999", "699000999", None, 1.0)
        .unwrap();
    id_map
        .upsert_manual(IdKind::Group, "3133000000000001234", "9001", None, 1.0)
        .unwrap();

    let book = Arc::new(ContactBook::default());
    book.set_id_map(Arc::clone(&id_map));
    book.set_own_mobile_uid("699000999");
    book.update_contacts(&json!({
        "friends": {
            "rows": [{ "id": "7000000000000000699", "name": "Trần Minh" }]
        },
        "groups": { "rows": [] }
    }));
    store.set_contacts(Arc::clone(&book));

    let ingress = crate::ingress::Ingress::new(
        Arc::clone(&store),
        events,
        hooks,
        "7000000000000000999".into(),
    );
    ingress.set_contacts(Arc::clone(&book));

    let session: MobileSession = serde_json::from_value(json!({
        "uid": 699_000_999_i64,
        "session_key": "fake",
        "crypt_key": [17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17, 17]
    }))
    .unwrap();

    let make_frame = |cmd: i16, global_msg_id: i64, payload: Value| -> ChatElementFrame {
        let raw_bytes = serde_json::to_vec(&payload).unwrap();
        let wire = pack_chat_element_frame(
            &raw_bytes,
            699_000_111,
            3,
            3,
            cmd,
            0,
            1,
            1,
            9001,
            4,
            0,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        let mut frame = unpack_chat_element_frame(&wire, SOCKET_KEY_DATA).unwrap();
        frame.global_msg_id = global_msg_id;
        frame
    };

    // Case A: cmd = 201 với text.data là object JSON
    let frame_a = make_frame(
        201_i16,
        8801_i64,
        json!({
            "text": {
                "type": "group.add.admin",
                "data": {
                    "id": "ev1",
                    "groupId": 9001,
                    "senderId": 699_000_111_i64,
                    "ts": 1_734_194_000_000_i64,
                    "updateMems": [{ "id": 699_000_999_i64, "dName": "Mình" }]
                }
            }
        }),
    );
    let out_a = ingest_frame_with_id_map(&ingress, &session, &frame_a, Some(&id_map))
        .await
        .unwrap();
    assert_eq!(out_a.saved_count, 1_usize);
    assert!(out_a.chat_ack.is_some());

    // Case B: cmd = 245 với text.data là chuỗi JSON đã stringify (không gửi delivered ACK)
    let frame_b = make_frame(
        245_i16,
        8802_i64,
        json!({
            "text": {
                "type": "group.add.admin",
                "data": r#"{"id":"ev2","groupId":9001,"senderId":699000111,"ts":1734194001000,"updateMems":[{"id":699000222,"dName":"Lê Hoa"}]}"#
            }
        }),
    );
    let out_b = ingest_frame_with_id_map(&ingress, &session, &frame_b, Some(&id_map))
        .await
        .unwrap();
    assert_eq!(out_b.saved_count, 1_usize);
    assert!(out_b.chat_ack.is_none());

    let (hist, _) = store
        .history("group", "3133000000000001234", 10_usize, 0_usize, None)
        .unwrap();
    assert_eq!(hist.len(), 2_usize);

    let m_a = hist.iter().find(|m| m["id"] == "8801").unwrap();
    assert_eq!(m_a["kind"], "system");
    assert_eq!(m_a["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
    assert_eq!(m_a["system_event"]["actor_id"], "7000000000000000699");
    assert_eq!(
        m_a["system_event"]["target_ids"],
        json!(["7000000000000000999"])
    );

    let m_b = hist.iter().find(|m| m["id"] == "8802").unwrap();
    assert_eq!(m_b["kind"], "system");
    assert_eq!(m_b["text"], "Trần Minh đã bổ nhiệm Lê Hoa làm phó nhóm");
    assert_eq!(m_b["system_event"]["actor_id"], "7000000000000000699");
    assert_eq!(m_b["system_event"]["target_ids"], json!(["699000222"]));
}

#[tokio::test]
async fn delete_for_me_body_supports_unsigned_32bit_uids_and_delete_message_guards() {
    let body = crate::mobile::chat::delete_for_me_body(
        true,
        900001796_i64,
        100_i64,
        2_500_000_000_i64,
        "8105",
        "9105",
        32,
        false,
        99999_i64,
    );
    assert_eq!(body["il"], 2);
    assert_eq!(body["data"][0]["t"], 3);
    assert_eq!(body["data"][0]["ti"], 900001796_i64);
    assert_eq!(body["data"][0]["si"], 2_500_000_000_i64);
    assert!(body["data"][0]["si"].as_i64().is_some_and(|v| v > 0));
    assert_eq!(body["data"][0]["di"], 900001796_i64);
    assert_eq!(body["data"][0]["cmi"], "8105");
    assert_eq!(body["data"][0]["gmi"], "9105");
    assert_eq!(body["data"][0]["mt"], 32);

    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;

    let err_1to1 = runtime
        .delete_message(false, 42, 42, "123", "456", 1, false)
        .await;
    assert!(matches!(err_1to1, Err(MobileError::InvalidArgument(_))));

    let err_missing_cmi = runtime
        .delete_message(true, 9001, 42, "", "456", 1, false)
        .await;
    assert!(matches!(err_missing_cmi, Err(MobileError::InvalidArgument(_))));

    let err_bad_gmi = runtime
        .delete_message(true, 9001, 42, "124", "not-a-num", 1, false)
        .await;
    assert!(matches!(err_bad_gmi, Err(MobileError::InvalidArgument(_))));

    let mut probe = [0_u8; 1];
    assert!(
        tokio::time::timeout(Duration::from_millis(50), server.read(&mut probe))
            .await
            .is_err(),
        "invalid delete_message calls must not send any socket frame"
    );

    let peer = tokio::spawn(async move {
        let d1 = read_frame(&mut server, &crypto).await;
        assert_eq!((d1.cmd, d1.sub_cmd, d1.msg_type), (205, 3, 1));
        let v1: Value = serde_json::from_slice(&d1.decoded_body_data).unwrap();
        assert_eq!(v1["il"], 2);
        assert_eq!(v1["data"][0]["t"], 3);
        assert_eq!(v1["data"][0]["ti"], 9001_i64);
        assert_eq!(v1["data"][0]["si"], 2_500_000_000_i64);
        assert_eq!(v1["data"][0]["di"], 9001_i64);
        assert_eq!(v1["data"][0]["cmi"], "124");
        assert_eq!(v1["data"][0]["gmi"], "457");
        assert_eq!(v1["data"][0]["mt"], 32);
        reply(&mut server, &crypto, 205, d1.seq_id, 3, br#"{"error_code":0}"#).await;

        let d2 = read_frame(&mut server, &crypto).await;
        assert_eq!((d2.cmd, d2.sub_cmd, d2.msg_type), (205, 3, 1));
        let v2: Value = serde_json::from_slice(&d2.decoded_body_data).unwrap();
        assert_eq!(v2["il"], 2);
        assert_eq!(v2["data"][0]["t"], 3);
        assert_eq!(v2["data"][0]["ti"], 9001_i64);
        assert_eq!(v2["data"][0]["si"], 100_i64);
        assert_eq!(v2["data"][0]["di"], 9001_i64);
        assert_eq!(v2["data"][0]["cmi"], "125");
        assert_eq!(v2["data"][0]["gmi"], "");
        assert_eq!(v2["data"][0]["mt"], 1);
        reply(&mut server, &crypto, 205, d2.seq_id, 3, br#"{"error_code":0}"#).await;
    });

    runtime
        .delete_message(true, 9001, 2_500_000_000_i64, "124", "457", 32, false)
        .await
        .unwrap();

    runtime
        .delete_message(true, 9001, 100, "125", "125", 1, false)
        .await
        .unwrap();

    tokio::time::timeout(TEST_IO_TIMEOUT, peer)
        .await
        .unwrap()
        .unwrap();
    runtime.pause().await;
    drop(ingress);
    drop(sub);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn delivered_receipt_cmd_202_backfills_global_msg_id_for_outgoing_mobile_msg() {
    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;

    ingress
        .handle_from(
            json!({
                "groupMsgs": [{
                    "msgId": "",
                    "cliMsgId": "88001",
                    "uidFrom": "100",
                    "idTo": "9001",
                    "ts": 1_730_538_800_000_i64,
                    "msgType": "webchat",
                    "content": "outgoing group mobile msg"
                }]
            }),
            "mobile",
        )
        .await
        .unwrap();

    let ev = next_event(&sub).await;
    assert_eq!(ev["type"], "message");
    assert_eq!(ev["msg"]["text"], "outgoing group mobile msg");
    assert!(!ingress.store.has_message_id("group", "9001", "770099").unwrap());

    let r202 = br#"{"data":[{"di":9001,"seen":0,"msg":[{"si":100,"cmi":"88001","gmi":"770099"}]}]}"#;
    reply(&mut server, &crypto, 202, 20, 3, r202).await;

    let ack210 = read_frame(&mut server, &crypto).await;
    assert_eq!((ack210.cmd, ack210.sub_cmd, ack210.msg_type), (210, 3, 1));
    assert_eq!(
        ingress.store.resolve_msg_id("group", "9001", "88001"),
        Ok(Some("770099".to_owned()))
    );
    assert!(
        ingress
            .store
            .has_message_id("group", "9001", "770099")
            .unwrap()
    );

    runtime.pause().await;
    drop(ingress);
    drop(sub);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn mobile_chat_stop_disappearing_notice_resets_ttl_to_zero() {
    let TestHarness {
        runtime,
        ingress,
        sub,
        mut server,
        crypto,
        dir,
    } = setup_runtime().await;

    assert!(
        ingress
            .store
            .set_conversation_ttl("group", "901", 86_400_000_i64, 1_730_538_800.0)
            .unwrap()
    );

    let stop_frame = serde_json::to_vec(&json!({
        "id": 7105,
        "cliMsgId": 3105,
        "fromU": 100,
        "to": 901,
        "ts": 1_730_538_950_000_i64,
        "msgType": "webchat",
        "layoutType": 1,
        "ttl": 86_400_000_i64,
        "attach": {
            "action": "msginfo.actionlist",
            "ttl_section": 2,
            "params": {
                "msg": {
                    "vi": "Bạn ngừng Tin nhắn tự xóa.",
                    "en": "You stopped disappearing messages."
                },
                "actions": [
                    {
                        "actionType": "action.open.setting.disappear.msg",
                        "actionData": "{\"ttl\":0}",
                        "actionLabel": "Thay đổi",
                        "actionLabelv2": { "vi": "Thay đổi", "en": "Change" }
                    }
                ]
            }
        }
    }))
    .unwrap();
    reply(&mut server, &crypto, 201, 85, 3, &stop_frame).await;

    let ack = read_frame(&mut server, &crypto).await;
    assert_eq!((ack.cmd, ack.sub_cmd), (202, 3));
    assert!(ingress.store.has_message_id("group", "901", "7105").unwrap());
    assert_eq!(
        ingress.store.get_conversation_ttl("group", "901"),
        Ok(Some(0_i64))
    );

    let ev_a = next_event(&sub).await;
    let ev_b = next_event(&sub).await;
    let evs = [ev_a, ev_b];

    let msg_ev = evs
        .iter()
        .find(|e| e["type"] == "message")
        .expect("missing message SSE event for stop disappearing notice");
    assert_eq!(msg_ev["msg"]["kind"], "system");
    assert!(
        msg_ev["msg"].get("ttl").is_none(),
        "stop disappearing notice must strip ttl: {}",
        msg_ev["msg"]
    );
    assert_eq!(
        msg_ev["msg"]["system_event"]["section_header"],
        "ĐÃ TẮT TIN NHẮN TỰ XÓA"
    );
    assert!(
        msg_ev["msg"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("Bạn ngừng Tin nhắn tự xóa.")),
        "unexpected text: {}",
        msg_ev["msg"]["text"]
    );

    let ttl_ev = evs
        .iter()
        .find(|e| e["type"] == "auto_delete_ttl")
        .expect("missing auto_delete_ttl SSE event");
    assert_eq!(ttl_ev["thread_type"], "group");
    assert_eq!(ttl_ev["thread_id"], "901");
    assert_eq!(ttl_ev["ttl"], 0_i64);

    runtime.pause().await;
    drop(ingress);
    drop(sub);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn send_text_for_gen_rejects_session_change_during_ensure_connected() {
    use crate::mobile::ActiveSocket;

    let h = setup_runtime().await;
    let rt = Arc::new(h.runtime);
    *rt.inner.socket.lock().await = None;
    let connect_hold = rt.inner.connect_lock.lock().await;

    let t1 = tokio::spawn({
        let rt = Arc::clone(&rt);
        async move {
            rt.send_text_1to1_ext_for_gen(42_i64, "stale 1to1", None, 0_u64, None, Some(0_u64))
                .await
        }
    });
    let t2 = tokio::spawn({
        let rt = Arc::clone(&rt);
        async move {
            rt.send_text_group_ext_for_gen(
                555_i64,
                "stale group",
                &[],
                0_u64,
                None,
                None,
                Some(0_u64),
            )
            .await
        }
    });

    tokio::time::sleep(Duration::from_millis(30)).await;

    let (sock2, _tl2, mut server2, crypto2) = pair().await;
    {
        let mut core = rt.inner.core.lock().unwrap();
        core.session_gen = 1_u64;
        core.connected = true;
    }
    *rt.inner.socket.lock().await = Some(ActiveSocket {
        session_gen: 1_u64,
        zcid: String::new(),
        sock: Arc::new(sock2),
    });
    drop(connect_hold);

    assert_eq!(
        t1.await.unwrap(),
        Err(MobileError::InvalidArgument("phien_da_dong".into()))
    );
    assert_eq!(
        t2.await.unwrap(),
        Err(MobileError::InvalidArgument("phien_da_dong".into()))
    );

    assert!(
        tokio::time::timeout(Duration::from_millis(80), server2.read_u32_le())
            .await
            .is_err()
    );

    let peer2 = tokio::spawn(async move {
        let f1 = read_frame(&mut server2, &crypto2).await;
        assert_eq!(
            (f1.cmd, f1.sub_cmd, f1.des_id, f1.des_type),
            (113_i16, 41_i8, 42_i32, 3_i8)
        );
        reply(&mut server2, &crypto2, 113_i16, f1.seq_id, 4_i8, b"").await;

        let f2 = read_frame(&mut server2, &crypto2).await;
        assert_eq!(
            (f2.cmd, f2.sub_cmd, f2.des_id, f2.des_type),
            (201_i16, 1_i8, 555_i32, 4_i8)
        );
        reply(&mut server2, &crypto2, 201_i16, f2.seq_id, 4_i8, b"").await;
    });

    let (cid_1to1, ack_1to1) = rt
        .send_text_1to1_ext_for_gen(42_i64, "fresh 1to1", None, 0_u64, None, Some(1_u64))
        .await
        .unwrap();
    assert!(cid_1to1 > 0_i64);
    assert_eq!(ack_1to1.ret_code, 0_i32);

    let (cid_group, ack_group) = rt
        .send_text_group_ext_for_gen(
            555_i64,
            "fresh group",
            &[],
            0_u64,
            None,
            None,
            Some(1_u64),
        )
        .await
        .unwrap();
    assert!(cid_group > 0_i64);
    assert_eq!(ack_group.ret_code, 0_i32);

    tokio::time::timeout(TEST_IO_TIMEOUT, peer2)
        .await
        .unwrap()
        .unwrap();

    rt.pause().await;
    drop(h.ingress);
    std::fs::remove_dir_all(&h.dir).unwrap();
}
