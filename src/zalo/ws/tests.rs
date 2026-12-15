use super::*;
use aes_gcm::aead::Aead;
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, tungstenite::protocol::{CloseFrame, frame::coding::CloseCode}};

fn packed(value: &Value, mode: u8, key: &[u8]) -> Value {
    use std::io::Write;
    let mut raw = serde_json::to_vec(value).unwrap();
    if mode == 0 { return json!({"encrypt":mode,"data":String::from_utf8(raw).unwrap()}); }
    if mode != 3 {
        let mut compressor = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        compressor.write_all(&raw).unwrap(); raw = compressor.finish().unwrap();
    }
    if matches!(mode, 2 | 3) {
        let iv = [8; 16]; let aad = [9; 16];
        let cipher = AesGcm::<Aes256, U16>::new_from_slice(key).unwrap();
        let encrypted = cipher.encrypt((&iv).into(), Payload { msg: &raw, aad: &aad }).unwrap();
        raw = [iv.as_slice(), aad.as_slice(), &encrypted].concat();
    }
    let data = percent_encoding::utf8_percent_encode(&STANDARD.encode(raw), percent_encoding::NON_ALPHANUMERIC).to_string();
    // encrypt=1 không percent encode.
    json!({"encrypt":mode,"data": if mode == 1 { percent_encoding::percent_decode_str(&data).decode_utf8().unwrap().into_owned() } else { data }})
}

#[test]
fn all_encryption_modes_reject_tampering_bad_frames_and_bombs() {
    let key = [7; 32]; let value = json!({"data":{"msgs":[{"msgId":"fake-id","content":"noi-dung-gia"}]}});
    for enc in 0..=3 {
        let body = packed(&value, enc, &key);
        let frame = encode(501, 1, &body);
        assert_eq!(&frame[..4], &[1, 245, 1, 1]);
        let (cmd, _, parsed) = parse(&frame).unwrap();
        assert_eq!(cmd, 501); assert_eq!(decode(&parsed, Some(&key)).unwrap(), value);
        if enc >= 2 { assert_eq!(decode(&parsed, Some(&[6;32])), Err(Error::Decrypt)); assert_eq!(decode(&parsed, None), Err(Error::Key)); }
    }
    assert!(parse(&[1, 2, 3]).is_err());
    assert!(decode(&json!({"encrypt":true,"data":"{}"}), None).is_err());
    assert!(decode(&json!({"encrypt":4,"data":"{}"}), None).is_err());
    assert!(decode(&json!({"encrypt":1,"data":"%%"}), None).is_err());
    let bomb = packed(&json!("x".repeat(MAX_PAYLOAD + 1)), 1, &key);
    assert_eq!(decode(&bomb, None), Err(Error::TooLarge));
}

#[test]
fn independent_python_gcm_vectors_with_gzip_and_raw_deflate() {
    // Sinh bởi tests/contract/tao_mau_ws.py, AES-GCM thuần Python; mọi byte khóa đều giả.
    let expected=json!({"data":{"pageMsgs":[{"msgId":"fake-python-vector","content":"Trang giả"}]}});
    let vectors=[
        (1,"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=","H4sIAAAAAAAC/6tWSkksSVSyqlYqSExP9S1OL1ayiq5Wyi1O90xRslJKS8xO1S2oLMnIz9MtS00uyS9S0lFKzs8rSc0rAUqHFCXmpSukZz7ctVipNra2FgDqaxnUTgAAAA=="),
        (1,"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=","q1ZKSSxJVLKqVipITE/1LU4vVrKKrlbKLU73TFGyUkpLzE7VLagsycjP0y1LTS7JL1LSUUrOzytJzSsBSocUJealK6RnPty1WKk2trYWAA=="),
        (2,"AAECAwQFBgcICQoLDA0ODw==","AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh%2FSNDjI08vliqUKvTiuN%2BSwsczyjJ%2FrR85x6%2F2rEtm6whzL%2Bw3DDo3IanWEwWKXjWNBy%2F7hic5lw0yB20SkiCjFyXYklrzccjFdTFtKzjDUambUcUApkKt5yUyTtKPOyhAvxX4oBw%3D%3D"),
        (2,"AAECAwQFBgcICQoLDA0ODxAREhMUFRYX","AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh%2Bf0TN7usn6jEtbPlZnV8fDKB1lO24vfXuxV8aMJDHYLt4L%2BDLWUEIRyfrQUWX%2Bv4j5Aenj%2B2KCdAUl7v%2FUTrhHagrN9GUDeTTMGfWmX9Devj6MxTAs0vOdhUv%2BxUpOZWQi9tSlZ0SdVutW%2Bfp6S6bZfg%3D%3D"),
        (3,"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=","AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8cTsQXTYVoEubdq0gywWHAM8BJmzz28S43WQSxrMPurAkU7NkNOaSmjUcbIIRVkR0lUmZ473su9cXT0jnbCRb0coUchKcNZiWcc91rDwLLOKDhWHYFGKTc6wVZsS5k"),
    ];
    for (encrypt,key,data) in vectors {assert_eq!(decode(&json!({"encrypt":encrypt,"data":data}),Some(&STANDARD.decode(key).unwrap())).unwrap(),expected);}
}

#[tokio::test]
async fn target_policy_blocks_every_non_zalo_scheme_host_and_private_address() {
    let policy = ZaloEndpoints::default();
    assert!(policy.ws_url("wss://ws1-msg.chat.zalo.me/ws").is_ok());
    for raw in ["ws://ws1-msg.chat.zalo.me/", "wss://zalo.me.evil.invalid/", "wss://127.0.0.1/", "wss://[::1]/", "wss://169.254.169.254/", "wss://user:fake@ws1-msg.chat.zalo.me/", "wss://ws1-msg.chat.zalo.me:444/", "file:///fake"] {
        assert!(policy.ws_url(raw).is_err());
        assert!(policy.ws_addresses(raw).await.is_err());
    }
}

fn options(addr: std::net::SocketAddr) -> Options {
    let mut opt = Options::new(vec![format!("ws://{addr}/ws")], "zpw_sek=fake-cookie".into(), "fake-agent".into(), (24,697), Duration::from_millis(15));
    opt.backoff = Duration::from_millis(5); opt.standdown = Duration::from_millis(5); opt.hello = Duration::from_millis(100); opt
}

#[tokio::test]
async fn fake_ws_auth_headers_ping_application_ping_and_kick() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_hdr_async(stream, |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
            assert_eq!(request.headers()["Cookie"], "zpw_sek=fake-cookie");
            assert_eq!(request.headers()["Origin"], "https://chat.zalo.me");
            assert!(request.uri().query().unwrap().contains("zpw_type=24")); Ok(response)
        }).await.unwrap();
        ws.send(Message::Binary(encode(1,1,&json!({"key":STANDARD.encode([7;32])})))).await.unwrap();
        let payload = json!({"data":{"msgs":[{"msgId":"fake-id"}]}});
        for enc in 0..=3 { ws.send(Message::Binary(encode(501,1,&packed(&payload,enc,&[7;32])))).await.unwrap(); }
        let mut ping = false; let mut app_ping = false;
        while !(ping && app_ping) {
            match ws.next().await.unwrap().unwrap() {
                Message::Ping(p) => { ping = true; ws.send(Message::Pong(p)).await.unwrap(); }
                Message::Binary(b) => { assert_eq!(parse(&b).unwrap().0,2); app_ping = true; }
                _ => (),
            }
        }
        ws.close(Some(CloseFrame { code: CloseCode::Library(3003), reason: "fake-kick".into() })).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8); let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    for _ in 0..4 { assert!(rx.recv().await.unwrap()["msgs"].is_array()); }
    let state = state.lock().unwrap(); assert_eq!(state.state,"disabled"); assert_eq!(state.events,4); assert_eq!(state.last_error,"ws_bi_da");
}

#[tokio::test]
async fn duplicate_stands_down_three_times_and_network_retry_rotates_and_stops() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        for _ in 0..3 { let (stream, _) = listener.accept().await.unwrap(); let mut ws = accept_async(stream).await.unwrap();
            ws.close(Some(CloseFrame { code: CloseCode::Library(3000), reason: "fake-duplicate".into() })).await.unwrap(); }
    });
    let (tx, _rx) = mpsc::channel(1); let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2),listen(ZaloEndpoints::loopback(addr),options(addr),tx,state.clone())).await.unwrap();
    fake.await.unwrap(); assert_eq!(state.lock().unwrap().duplicates,3);
    let mut opt = options(addr); opt.urls = vec!["ws://foreign.invalid/".into(), format!("ws://{addr}/")]; opt.retries = 3;
    let (tx, _rx) = mpsc::channel(1); let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2),listen(ZaloEndpoints::loopback(addr),opt,tx,state.clone())).await.unwrap();
    assert_eq!(state.lock().unwrap().reconnects,2); assert_eq!(state.lock().unwrap().state,"disabled");
}

#[tokio::test]
async fn hello_and_pong_deadlines_and_rotating_to_a_validated_fake_endpoint() {
    for hello in [false,true] {
        let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let addr=listener.local_addr().unwrap();
        let fake=tokio::spawn(async move{let (stream,_)=listener.accept().await.unwrap();let mut ws=accept_async(stream).await.unwrap();
            if hello{ws.send(Message::Binary(encode(1,1,&json!({"key":STANDARD.encode([7;32])})))).await.unwrap();}
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        let (tx,_rx)=mpsc::channel(1);let state=Mutex::new(Status::default());let mut opt=options(addr);opt.hello=Duration::from_millis(20);opt.ping=Duration::from_millis(10);
        let noop = StateHook { last: Mutex::new("idle"), callback: |_: &'static str, _: &str| {} };
        let result=timeout(Duration::from_secs(1),connection(&ZaloEndpoints::loopback(addr),&opt,&opt.urls[0],&tx,&state,&noop)).await.unwrap();
        assert_eq!(result,Err(if hello{Error::PongTimeout}else{Error::HelloTimeout}));fake.abort();
    }
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let addr=listener.local_addr().unwrap();
    let fake=tokio::spawn(async move{let (stream,_)=listener.accept().await.unwrap();let mut ws=accept_async(stream).await.unwrap();ws.send(Message::Binary(encode(3003,1,&json!({})))).await.unwrap();});
    let mut opt=options(addr);opt.urls.insert(0,"wss://zalo.me.evil.invalid/ws".into());let (tx,_rx)=mpsc::channel(1);let state=Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(1),listen(ZaloEndpoints::loopback(addr),opt,tx,state.clone())).await.unwrap();fake.await.unwrap();
    assert_eq!(state.lock().unwrap().reconnects,1);assert_eq!(state.lock().unwrap().last_error,"ws_bi_da");
}

#[tokio::test]
async fn ws_default_options_recover_after_more_than_eight_transient_errors_capped_at_60s() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        for attempt in 0..11 {
            let (stream, _) = listener.accept().await.unwrap();
            if attempt < 10 {
                drop(stream);
                continue;
            }
            let mut ws = accept_async(stream).await.unwrap();
            ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
            let payload = json!({"data": {"msgs": [{"msgId": "recovered-ws"}]}});
            ws.send(Message::Binary(encode(501, 1, &packed(&payload, 0, &[7; 32])))).await.unwrap();
            ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
        }
    });
    let mut opt = options(addr);
    assert_eq!(opt.retries, 0);
    assert_eq!(opt.max_backoff, Duration::from_secs(60));
    opt.backoff = Duration::from_millis(2);
    opt.max_backoff = Duration::from_millis(8);
    let (tx, mut rx) = mpsc::channel(4);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(3), listen(ZaloEndpoints::loopback(addr), opt, tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    assert_eq!(state.lock().unwrap().reconnects, 10);
    assert_eq!(rx.recv().await.unwrap()["msgs"][0]["msgId"], "recovered-ws");
}

#[tokio::test]
async fn ws_status_json_exposes_active_events_dict_routed_and_kick_3003_triggers_hook_without_reconnect() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let acc = accepts.clone();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        acc.fetch_add(1, Ordering::Relaxed);
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let sync_payload = json!({"data": {"msgs": [{"msgId": "s1"}]}});
        ws.send(Message::Binary(encode(501, 1, &packed(&sync_payload, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(501, 1, &packed(&sync_payload, 0, &[7; 32])))).await.unwrap();
        let ctrl_payload = json!({"data": {"controls": []}});
        ws.send(Message::Binary(encode(601, 1, &packed(&ctrl_payload, 0, &[7; 32])))).await.unwrap();
        let _ = done_rx.await;
        ws.close(Some(CloseFrame { code: CloseCode::Library(3003), reason: "kick-test".into() })).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    });

    let opt = options(addr);
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    let transitions = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let tr = transitions.clone();
    let task = tokio::spawn(listen_with_hooks(
        ZaloEndpoints::loopback(addr),
        opt,
        tx,
        state.clone(),
        move |st, note| {
            tr.lock().unwrap().push((st.to_owned(), note.to_owned()));
        },
    ));

    for _ in 0..3 {
        assert!(rx.recv().await.is_some());
    }
    let mid_json = state.lock().unwrap().to_status_json();
    assert_eq!(mid_json["state"], "connected");
    assert_eq!(mid_json["active"], true);
    assert_eq!(mid_json["events"]["1"], 1);
    assert_eq!(mid_json["events"]["501"], 2);
    assert_eq!(mid_json["events"]["601"], 1);
    assert_eq!(mid_json["routed"], json!({"sync": 2, "ctrl": 1}));

    let _ = done_tx.send(());
    timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
    fake.await.unwrap();

    assert_eq!(accepts.load(Ordering::Relaxed), 1);
    let end_json = serde_json::to_value(&*state.lock().unwrap()).unwrap();
    assert_eq!(end_json["state"], "disabled");
    assert_eq!(end_json["active"], false);
    assert_eq!(end_json["kicked"], true);
    assert_eq!(end_json["last_close"]["code"], 3003);
    assert_eq!(end_json["last_error"], "ws_bi_da");
    let tr = transitions.lock().unwrap();
    assert!(tr.iter().any(|(s, _)| s == "connected"));
    assert_eq!(tr.last().unwrap().0, "disabled");
}

#[tokio::test]
async fn ws_routes_seen_and_group_event_frames_502_522_603_with_cmd_and_sub() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let seen_user = json!({"data": [{"idTo": "peer-1", "seenUids": ["own-1"], "ts": 1700000100000i64}]});
        let seen_group = json!({"data": {"groupId": "grp-1", "seenUids": ["own-1"], "ts": 1700000200000i64}});
        let group_ev = json!({"data": {"groupId": "grp-1", "act": "remove_member", "updateMembers": [{"id": "own-1"}]}});
        ws.send(Message::Binary(encode(502, 2, &packed(&seen_user, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(522, 2, &packed(&seen_group, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(603, 1, &packed(&group_ev, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    let p502 = rx.recv().await.unwrap();
    let p522 = rx.recv().await.unwrap();
    let p603 = rx.recv().await.unwrap();
    assert_eq!((p502["_ws_cmd"].as_u64(), p502["_ws_sub"].as_u64()), (Some(502), Some(2)));
    assert_eq!(p502["items"][0]["idTo"], "peer-1");
    assert_eq!((p522["_ws_cmd"].as_u64(), p522["_ws_sub"].as_u64(), p522["groupId"].as_str()), (Some(522), Some(2), Some("grp-1")));
    assert_eq!((p603["_ws_cmd"].as_u64(), p603["_ws_sub"].as_u64(), p603["act"].as_str()), (Some(603), Some(1), Some("remove_member")));
    let st = state.lock().unwrap();
    assert_eq!((st.routed_ctrl, st.routed_sync, st.decode_errors), (3, 0, 0));
}

#[tokio::test]
async fn ws_routes_read_state_by_content_for_unlisted_cmd_613_and_ignores_other_unlisted() {
    // Đo thật 28/11 15:52 & 16:21: đọc trên điện thoại ⇒ cmd=613 {data:{clearUnreads:[{idTo,isGroup,lastCliMsgId,lastMsgId,ts,type}],lastActionId,more}}
    // — trước đây bị bỏ vì 613 không nằm trong danh sách số cmd ⇒ web kẹt «chưa đọc».
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let other = json!({"data": {"wallpaper": {"id": 3}}});
        let clear = json!({"data": {"clearUnreads": [{"idTo": "grp-9", "isGroup": 1, "lastCliMsgId": "1", "lastMsgId": "8537", "ts": 1700000300000i64, "type": 0}],
            "lastActionId": "42", "more": 0}});
        ws.send(Message::Binary(encode(620, 0, &packed(&other, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(613, 0, &packed(&clear, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    let p = rx.recv().await.expect("gói 613 mang clearUnreads phải được chuyển vào ingress");
    assert_eq!(p["clearUnreads"][0]["idTo"], "grp-9");
    assert!(rx.try_recv().is_err(), "gói lạ không mang trạng thái đã đọc (620) không được chuyển");
    let st = state.lock().unwrap();
    assert_eq!((st.routed_ctrl, st.routed_sync, st.decode_errors), (1, 0, 0));
}

#[tokio::test]
async fn ws_routes_reaction_frames_612_sub_0_and_1_with_cmd_sub_and_routed_ctrl() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let react_user = json!({"data": {"reacts": [{"uidFrom": "peer-1", "idTo": "0", "content": {"rType": 5, "rIcon": "/-heart", "rMsg": [{"gMsgID": "8537370937379", "cMsgID": 1793984341063_u64}]}}], "reactGroups": []}});
        let react_group = json!({"data": {"reacts": [], "reactGroups": [{"uidFrom": "peer-2", "idTo": "7500000000000006113", "content": {"rType": 3, "rMsg": [{"gMsgID": "8537370937380"}]}}]}});
        ws.send(Message::Binary(encode(612, 0, &packed(&react_user, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(612, 1, &packed(&react_group, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    let p_sub0 = rx.recv().await.unwrap();
    let p_sub1 = rx.recv().await.unwrap();
    assert_eq!((p_sub0["_ws_cmd"].as_u64(), p_sub0["_ws_sub"].as_u64()), (Some(612), Some(0)));
    assert!(p_sub0["reacts"].is_array());
    assert_eq!((p_sub1["_ws_cmd"].as_u64(), p_sub1["_ws_sub"].as_u64()), (Some(612), Some(1)));
    assert!(p_sub1["reactGroups"].is_array());
    let st = state.lock().unwrap();
    assert_eq!((st.routed_ctrl, st.routed_sync, st.decode_errors), (2, 0, 0));
}

#[tokio::test]
async fn ws_uses_active_http_connect_proxy_with_auth_instead_of_direct_connect() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let ws_fake = tokio::spawn(async move {
        let (stream, _) = ws_listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let payload = json!({"data": {"msgs": [{"msgId": "via-proxy"}]}});
        ws.send(Message::Binary(encode(501, 1, &packed(&payload, 0, &[7; 32])))).await.unwrap();
        ws.close(Some(CloseFrame { code: CloseCode::Library(3003), reason: "done".into() })).await.unwrap();
    });

    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let proxy_hits = Arc::new(AtomicUsize::new(0));
    let seen_auth = Arc::new(Mutex::new(None::<String>));
    let hits_clone = proxy_hits.clone();
    let auth_clone = seen_auth.clone();
    let proxy = tokio::spawn(async move {
        let (mut client_stream, _) = proxy_listener.accept().await.unwrap();
        hits_clone.fetch_add(1, Ordering::Relaxed);
        let mut head = Vec::new();
        let mut buf = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let n = client_stream.read(&mut buf).await.unwrap();
            assert!(n > 0);
            head.push(buf[0]);
        }
        let head_str = String::from_utf8(head).unwrap();
        let expected_connect = format!("CONNECT {ws_addr} HTTP/1.1");
        assert!(head_str.starts_with(&expected_connect), "head={head_str}");
        let auth_line = head_str
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with("proxy-authorization:"))
            .map(str::to_owned);
        *auth_clone.lock().unwrap() = auth_line;
        let mut upstream_stream = TcpStream::connect(ws_addr).await.unwrap();
        client_stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut client_stream, &mut upstream_stream).await;
    });

    let root = crate::test_support::Fixture::new();
    let store = crate::proxy::ProxyStore::new(&root.0);
    let public = store.update(&json!({"action": "add", "url": format!("http://fake-u:fake-p@{proxy_addr}")})).unwrap();
    let id = public["items"][0]["id"].as_str().unwrap();
    store.update(&json!({"action": "activate", "id": id})).unwrap();

    let endpoints = ZaloEndpoints::loopback(ws_addr).with_proxy_store(root.0.join("proxy.json"));
    let (tx, mut rx) = mpsc::channel(4);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(endpoints, options(ws_addr), tx, state.clone())).await.unwrap();
    ws_fake.await.unwrap();
    proxy.await.unwrap();

    assert_eq!(proxy_hits.load(Ordering::Relaxed), 1);
    let expected_auth = format!("Basic {}", STANDARD.encode("fake-u:fake-p"));
    let auth_line = seen_auth.lock().unwrap().clone().expect("missing Proxy-Authorization");
    assert!(auth_line.contains(&expected_auth), "auth_line={auth_line}");
    assert_eq!(rx.recv().await.unwrap()["msgs"][0]["msgId"], "via-proxy");
    let st = state.lock().unwrap();
    assert_eq!(st.state, "disabled");
    assert!(st.kicked);
}

#[tokio::test]
async fn ws_stops_when_events_receiver_is_dropped_and_resets_pong_on_hello() {
    let listener_a = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_a = listener_a.local_addr().unwrap();
    let fake_a = tokio::spawn(async move {
        if let Ok((stream, _)) = listener_a.accept().await {
            if let Ok(mut ws) = accept_async(stream).await {
                let _ = ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await;
                let payload = json!({"data": {"msgs": [{"msgId": "dropped-rx"}]}});
                let _ = ws.send(Message::Binary(encode(501, 1, &packed(&payload, 0, &[7; 32])))).await;
            }
        }
    });
    let (tx_a, rx_a) = mpsc::channel(1);
    drop(rx_a);
    let state_a = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr_a), options(addr_a), tx_a, state_a.clone()))
        .await
        .unwrap();
    fake_a.abort();
    {
        let st = state_a.lock().unwrap();
        assert_eq!(st.state, "disabled");
        assert_eq!(st.reconnects, 0);
    }

    let listener_b = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_b = listener_b.local_addr().unwrap();
    let fake_b = tokio::spawn(async move {
        let (stream, _) = listener_b.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        tokio::time::sleep(Duration::from_millis(45)).await;
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Ping(p) = msg {
                ws.send(Message::Pong(p)).await.unwrap();
                tokio::time::sleep(Duration::from_millis(15)).await;
                ws.close(Some(CloseFrame { code: CloseCode::Library(3003), reason: "pong-ok".into() })).await.unwrap();
                break;
            }
        }
    });
    let mut opt_b = options(addr_b);
    opt_b.ping = Duration::from_millis(12);
    opt_b.hello = Duration::from_millis(100);
    let (tx_b, _rx_b) = mpsc::channel(4);
    let state_b = Mutex::new(Status::default());
    let noop = StateHook { last: Mutex::new("idle"), callback: |_: &'static str, _: &str| {} };
    let result = timeout(
        Duration::from_secs(2),
        connection(&ZaloEndpoints::loopback(addr_b), &opt_b, &opt_b.urls[0], &tx_b, &state_b, &noop),
    )
    .await
    .unwrap();
    fake_b.await.unwrap();
    assert_eq!(result, Err(Error::Kicked));
}

#[tokio::test]
async fn ws_routes_offline_message_frames_510_and_511_with_cmd_sub_and_routed_sync() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let offline_dm = json!({"data": {"msgs": [{"msgId": "off-dm-1", "content": "chao offline"}]}});
        let offline_grp = json!({"data": {"groupMsgs": [{"msgId": "off-grp-1", "content": "nhom offline"}]}});
        ws.send(Message::Binary(encode(510, 0, &packed(&offline_dm, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(511, 1, &packed(&offline_grp, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    let p510 = rx.recv().await.unwrap();
    let p511 = rx.recv().await.unwrap();
    assert_eq!((p510["_ws_cmd"].as_u64(), p510["_ws_sub"].as_u64()), (Some(510), Some(0)));
    assert_eq!(p510["msgs"][0]["msgId"], "off-dm-1");
    assert_eq!((p511["_ws_cmd"].as_u64(), p511["_ws_sub"].as_u64()), (Some(511), Some(1)));
    assert_eq!(p511["groupMsgs"][0]["msgId"], "off-grp-1");
    let st = state.lock().unwrap();
    assert_eq!((st.routed_sync, st.routed_ctrl, st.decode_errors), (2, 0, 0));
}

#[tokio::test]
async fn ws_routes_page_msgs_on_unlisted_cmd_550_as_routed_sync() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let page = json!({"data": {"pageMsgs": [{"msgId": "oa-1", "uidFrom": "page-1", "content": {"msg": "Thong bao OA"}}]}});
        let other = json!({"data": {"empty": true}});
        ws.send(Message::Binary(encode(550, 0, &packed(&other, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(550, 1, &packed(&page, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    let p = rx.recv().await.expect("pageMsgs on unlisted cmd 550 must be routed");
    assert_eq!(p["pageMsgs"][0]["msgId"], "oa-1");
    assert!(rx.try_recv().is_err());
    let st = state.lock().unwrap();
    assert_eq!((st.routed_sync, st.routed_ctrl, st.decode_errors), (1, 0, 0));
}

#[tokio::test]
async fn ws_routes_voip_controls_by_content_for_unlisted_cmd_and_preserves_controls_array() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let empty_controls = json!({"data": {"controls": []}});
        let voip_controls = json!({"data": {"controls": [{"content": {"act_type": "voip", "data": "{\"act\":\"request\",\"callId\":777}"}}]}});
        ws.send(Message::Binary(encode(619, 0, &packed(&empty_controls, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(601, 1, &packed(&voip_controls, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(619, 2, &packed(&voip_controls, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    let p601 = rx.recv().await.expect("cmd 601 voip controls must be routed");
    let p619 = rx.recv().await.expect("unlisted cmd 619 voip controls must be routed");
    assert!(rx.try_recv().is_err(), "empty controls on unlisted cmd 619 must not be routed");
    let expected_controls = json!([{"content": {"act_type": "voip", "data": "{\"act\":\"request\",\"callId\":777}"}}]);
    assert_eq!((p601["_ws_cmd"].as_u64(), p601["_ws_sub"].as_u64()), (Some(601), Some(1)));
    assert_eq!(p601["controls"], expected_controls);
    assert_eq!((p619["_ws_cmd"].as_u64(), p619["_ws_sub"].as_u64()), (Some(619), Some(2)));
    assert_eq!(p619["controls"], expected_controls);
    let st = state.lock().unwrap();
    assert_eq!((st.routed_ctrl, st.routed_sync, st.decode_errors), (2, 0, 0));
}

fn sample_media_sync_frame(is_e2ee: u8, glb_msg_id: &str, cli_msg_id: u64) -> Value {
    json!({
        "data": {
            "action": 1,
            "actionType": 2,
            "ts": 1795914720500_u64,
            "msgInfo": {
                "srcId": "111122223333",
                "destId": "444455556666",
                "destType": 3,
                "msgType": "chat.photo",
                "isE2EE": is_e2ee,
                "glbMsgId": glb_msg_id,
                "cliMsgId": cli_msg_id,
                "ts": 1795914720100_u64
            },
            "mediaInfo": {
                "mediaSize": 245760,
                "encryptKey": "secret-aes-key-base64",
                "noiseId": "secret-noise-id-999",
                "checksum": "secret-checksum-abc",
                "mediaExtInfo": {
                    "data": "secret-ext-payload-xyz"
                }
            }
        }
    })
}

#[tokio::test]
async fn ws_routes_media_sync_620_by_content_when_e2ee_and_ignores_plain_620_and_621() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let mycloud = json!({"data": {"mycloudMedia": {"enabled": true}}});
        let plain_620 = sample_media_sync_frame(0, "9000123455", 1795914720000_u64);
        let e2ee_620 = sample_media_sync_frame(1, "9000123456", 1795914720001_u64);
        let e2ee_699 = sample_media_sync_frame(1, "9000998877", 1795914720002_u64);
        ws.send(Message::Binary(encode(621, 0, &packed(&mycloud, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(620, 0, &packed(&plain_620, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(620, 0, &packed(&e2ee_620, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(699, 0, &packed(&e2ee_699, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });
    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), options(addr), tx, state.clone())).await.unwrap();
    fake.await.unwrap();
    let p620 = rx.recv().await.expect("gói 620 e2ee phải được chuyển vào ingress");
    let p699 = rx.recv().await.expect("gói 699 mang msgInfo e2ee + mediaInfo phải được chuyển theo nội dung");
    assert!(rx.try_recv().is_err(), "gói 621 và 620 isE2EE=0 không URL phải bị bỏ qua");
    assert_eq!(p620["msgInfo"]["glbMsgId"], "9000123456");
    assert_eq!(p620["msgInfo"]["cliMsgId"], 1795914720001_u64);
    assert_eq!(p620["msgInfo"]["msgType"], "chat.photo");
    assert_eq!(p699["msgInfo"]["glbMsgId"], "9000998877");
    let st = state.lock().unwrap();
    assert_eq!((st.routed_sync, st.routed_ctrl, st.decode_errors), (2, 0, 0));
}

#[test]
fn ws_media_sync_trace_masks_ids_and_omits_secrets_and_suppresses_known_cau_truc() {
    let payload = sample_media_sync_frame(0, "9000123456", 1795914720001_u64)["data"].clone();
    let line = media_sync_trace_line(620, &payload, false);
    assert!(line.contains("cmd=620"), "line={line}");
    assert!(line.contains("isE2EE=0"), "line={line}");
    assert!(line.contains("glb=\"…3456\""), "line={line}");
    assert!(line.contains("cli=\"…0001\""), "line={line}");
    assert!(line.contains("routed=0"), "line={line}");
    for forbidden in [
        "9000123456",
        "1795914720001",
        "encryptKey",
        "secret-aes-key-base64",
        "noiseId",
        "secret-noise-id-999",
        "checksum",
        "secret-checksum-abc",
        "srcId",
        "111122223333",
        "destId",
        "444455556666",
        "mediaExtInfo",
        "secret-ext-payload-xyz",
    ] {
        assert!(!line.contains(forbidden), "trace không được lộ {forbidden}: {line}");
    }
    assert_eq!(mask_id(""), "");
    assert_eq!(mask_id("1234"), "****");
    assert_eq!(mask_id("aáạb1234"), "…1234");
    assert!(!should_log_unknown_structure(&payload));
    assert!(!should_log_unknown_structure(&json!({"mycloudMedia": {"enabled": true}})));
    assert!(!should_log_unknown_structure(&json!({"clearUnreads": [{"idTo": "grp-9"}]})));
    assert!(should_log_unknown_structure(&json!({"wallpaper": {"id": 3}})));
}

#[test]
fn outbound_queue_is_bounded_and_guard_clears_the_slot() {
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(OUTBOUND_CAPACITY);
    let slot = Arc::new(Mutex::new(Some(tx.clone())));
    for _ in 0..OUTBOUND_CAPACITY { tx.try_send(vec![0]).unwrap(); }
    assert!(tx.try_send(vec![0]).is_err(), "hàng đợi gửi đi phải có trần");
    drop(OutboundGuard(Some(slot.clone())));
    assert!(slot.lock().unwrap().is_none(), "OutboundGuard phải trả slot về None khi kết nối đóng");
    assert!(rx.try_recv().is_ok());
}

#[test]
fn resync_signal_request_current_if_active_tracks_generations() {
    let sig = ResyncSignal::new();
    assert!(!sig.request_current_if_active());

    let gen1 = sig.next_connection();
    assert_eq!(gen1, 1);
    assert!(!sig.is_stale(gen1));
    assert!(sig.request_current_if_active());
    assert!(sig.is_stale(gen1));
    assert!(!sig.request_current_if_active());

    let gen2 = sig.next_connection();
    assert_eq!(gen2, 2);
    assert!(!sig.is_stale(gen2));
    assert!(sig.request_current_if_active());
    assert!(sig.is_stale(gen2));
    assert!(!sig.request_current_if_active());
    sig.clear_active(gen2);
    assert!(!sig.request_current_if_active());
}

#[test]
fn status_silence_helpers_and_deaf_reconnects_json() {
    let mut st = Status::default();
    assert_eq!(st.deaf_reconnects, 0);
    assert_eq!(st.last_event_ago_at(100.0), None);
    assert_eq!(st.current_silence_secs(100.0), None);

    st.state = "connected";
    assert_eq!(st.current_silence_secs(100.0), None);

    st.connected_at = Some(100.0);
    assert_eq!(st.current_silence_secs(112.5), Some(12.5));
    assert_eq!(st.current_silence_secs(90.0), Some(0.0));

    st.last_event_at = Some(80.0);
    assert_eq!(st.last_event_ago_at(115.0), Some(35));
    assert_eq!(st.current_silence_secs(115.0), Some(15.0));

    st.last_event_at = Some(110.0);
    assert_eq!(st.last_event_ago_at(115.5), Some(5));
    assert_eq!(st.current_silence_secs(115.5), Some(5.5));

    st.state = "backoff";
    assert_eq!(st.current_silence_secs(120.0), None);

    st.deaf_reconnects = 3;
    let json = st.to_status_json();
    assert_eq!(json["deaf_reconnects"], 3);
}

#[tokio::test]
async fn listen_with_outbound_resync_reconnects_immediately_increments_reconnects_and_rotates_url() {
    let listener1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = listener1.local_addr().unwrap();
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();

    let (conn2_accepted_tx, conn2_accepted_rx) = tokio::sync::oneshot::channel::<()>();
    let (conn2_proceed_tx, conn2_proceed_rx) = tokio::sync::oneshot::channel::<()>();

    let fake1 = tokio::spawn(async move {
        let (stream, _) = listener1.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        while let Some(Ok(_)) = ws.next().await {}
    });

    let fake2 = tokio::spawn(async move {
        let (stream, _) = listener2.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        let _ = conn2_accepted_tx.send(());
        let _ = conn2_proceed_rx.await;
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        let payload = json!({"data": {"msgs": [{"msgId": "after-resync"}]}});
        ws.send(Message::Binary(encode(501, 1, &packed(&payload, 0, &[7; 32])))).await.unwrap();
        ws.send(Message::Binary(encode(3003, 1, &json!({})))).await.unwrap();
    });

    let mut opt = options(addr1);
    opt.urls = vec![format!("ws://{addr1}/ws"), format!("ws://{addr2}/ws")];
    opt.ping = Duration::from_secs(5);
    opt.hello = Duration::from_secs(2);
    opt.backoff = Duration::from_secs(30);
    opt.max_backoff = Duration::from_secs(30);
    opt.retries = 2;

    let (tx, mut rx) = mpsc::channel(8);
    let state = Arc::new(Mutex::new(Status::default()));
    let resync = ResyncSignal::new();
    let connected1 = Arc::new(tokio::sync::Notify::new());
    let connected1_hook = connected1.clone();

    let task = tokio::spawn(listen_with_outbound_resync(
        ZaloEndpoints::loopback_multi(addr1, &[addr2]),
        opt,
        tx,
        state.clone(),
        None,
        Some(resync.clone()),
        |conn_gen| conn_gen,
        |conn_gen, val, _| (*conn_gen, val),
        move |st, _| {
            if st == "connected" {
                connected1_hook.notify_one();
            }
        },
    ));

    timeout(Duration::from_secs(2), connected1.notified()).await.unwrap();
    assert!(resync.request_current_if_active());

    timeout(Duration::from_secs(2), conn2_accepted_rx).await.unwrap().unwrap();
    {
        let st = state.lock().unwrap();
        assert_eq!(st.reconnects, 1);
        assert_eq!(st.last_error, Error::Resync.to_string());
    }
    let _ = conn2_proceed_tx.send(());

    timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
    fake1.await.unwrap();
    fake2.await.unwrap();

    let (conn_gen, ev) = rx.recv().await.unwrap();
    assert_eq!(conn_gen, 2);
    assert_eq!(ev["msgs"][0]["msgId"], "after-resync");
    let st = state.lock().unwrap();
    assert_eq!(st.reconnects, 1);
    assert_eq!(st.state, "disabled");
    assert_eq!(st.last_error, "ws_bi_da");
}

#[test]
fn ws_heartbeat_60s_cadence_and_pong_timeout_with_fake_clock() {
    assert_eq!(DEFAULT_PING_SECONDS, 60);
    assert_eq!(Status::default().ping_seconds, 60.0);
    assert_eq!(pong_timeout_limit(Duration::from_secs(60)), Duration::from_secs(150));

    let t0 = Instant::now();
    let mut tracker = HeartbeatTracker::new(Duration::from_secs(DEFAULT_PING_SECONDS), t0);
    assert_eq!(tracker.poll_due(t0 + Duration::from_secs(59)), HeartbeatAction::Wait);
    assert_eq!(tracker.poll_due(t0 + Duration::from_secs(60)), HeartbeatAction::SendKeepalive);
    assert_eq!(tracker.next_ping(), t0 + Duration::from_secs(120));

    tracker.on_pong(t0 + Duration::from_millis(60_100));
    assert_eq!(tracker.poll_due(t0 + Duration::from_secs(119)), HeartbeatAction::Wait);
    assert_eq!(tracker.poll_due(t0 + Duration::from_secs(120)), HeartbeatAction::SendKeepalive);
    assert_eq!(tracker.next_ping(), t0 + Duration::from_secs(180));

    assert_eq!(tracker.poll_due(t0 + Duration::from_secs(180)), HeartbeatAction::SendKeepalive);
    assert_eq!(tracker.poll_due(t0 + Duration::from_secs(240)), HeartbeatAction::PongTimeout);

    let frame = keepalive_frame(1_765_000_000_000_u64);
    assert_eq!(frame.len(), 29);
    assert_eq!(parse(&frame), Ok((2, 1, json!({"eventId": 1_765_000_000_000_u64}))));
}

#[tokio::test]
async fn ws_periodic_keepalive_sends_multiple_pings_and_increments_heartbeats() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let counts = Arc::new(Mutex::new((0usize, 0usize)));
    let counts_srv = counts.clone();
    let fake = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(stream).await.unwrap();
        ws.send(Message::Binary(encode(1, 1, &json!({"key": STANDARD.encode([7; 32])})))).await.unwrap();
        loop {
            match ws.next().await {
                Some(Ok(Message::Ping(p))) => {
                    counts_srv.lock().unwrap().0 += 1;
                    ws.send(Message::Pong(p)).await.unwrap();
                }
                Some(Ok(Message::Binary(b))) => {
                    let (cmd, sub, body) = parse(&b).unwrap();
                    assert_eq!((cmd, sub), (2, 1));
                    assert!(body["eventId"].as_u64().is_some());
                    counts_srv.lock().unwrap().1 += 1;
                }
                Some(Ok(_)) => {}
                _ => break,
            }
            let (pings, app_pings) = *counts_srv.lock().unwrap();
            if pings >= 2 && app_pings >= 2 {
                break;
            }
        }
        ws.close(Some(CloseFrame { code: CloseCode::Library(3003), reason: "keepalive-ok".into() })).await.unwrap();
    });

    let mut opt = options(addr);
    opt.ping = Duration::from_millis(15);
    let (tx, _rx) = mpsc::channel(4);
    let state = Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(2), listen(ZaloEndpoints::loopback(addr), opt, tx, state.clone())).await.unwrap();
    fake.await.unwrap();

    let st = state.lock().unwrap();
    let (pings, app_pings) = *counts.lock().unwrap();
    assert!(st.heartbeats >= 2, "heartbeats={}", st.heartbeats);
    assert!(pings >= 2, "pings={pings}");
    assert!(app_pings >= 2, "app_pings={app_pings}");
}
