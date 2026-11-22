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
        let result=timeout(Duration::from_secs(1),connection(&ZaloEndpoints::loopback(addr),&opt,&opt.urls[0],&tx,&state)).await.unwrap();
        assert_eq!(result,Err(if hello{Error::PongTimeout}else{Error::HelloTimeout}));fake.abort();
    }
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let addr=listener.local_addr().unwrap();
    let fake=tokio::spawn(async move{let (stream,_)=listener.accept().await.unwrap();let mut ws=accept_async(stream).await.unwrap();ws.send(Message::Binary(encode(3003,1,&json!({})))).await.unwrap();});
    let mut opt=options(addr);opt.urls.insert(0,"wss://zalo.me.evil.invalid/ws".into());let (tx,_rx)=mpsc::channel(1);let state=Arc::new(Mutex::new(Status::default()));
    timeout(Duration::from_secs(1),listen(ZaloEndpoints::loopback(addr),opt,tx,state.clone())).await.unwrap();fake.await.unwrap();
    assert_eq!(state.lock().unwrap().reconnects,1);assert_eq!(state.lock().unwrap().last_error,"ws_bi_da");
}
